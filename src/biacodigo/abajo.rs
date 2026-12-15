//! El panel de abajo (Ctrl+J o Ctrl+Ñ): terminales de Lumen dentro de
//! Código de Lumen, la pestaña «Problemas» y las tareas (Ctrl+Mayús+B, F5 repite).
//!
//! Las terminales son las de `lumen terminal` (`terminal::panel::Panel`):
//! bloques, editor de órdenes, colores del tema. Cada orden que termina se
//! lee: si es de compilar/probar (cargo, pytest, make…) o salen errores con
//! archivo y línea, pasan a «Problemas» y al margen del editor. F8 / Mayús+F8
//! van de uno a otro.

use super::problemas::{self, Nivel, PanelProblemas, Problema};
use super::tareas;
use super::Ventana;
use crate::barra::{boton_icono, clase};
use crate::documento::{self, Documento};
use crate::terminal::guardadas;
use crate::terminal::marcas::Evento;
use crate::terminal::motor::Aviso;
use crate::terminal::paleta::Elemento;
use crate::terminal::panel::Panel;
use gtk::prelude::*;
use gtk::{glib, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

pub struct Term {
    pub panel: Rc<Panel>,
    boton: gtk::ToggleButton,
    ficha: gtk::Box,
    pub nombre: String,
}

pub struct Abajo {
    pub raiz: gtk::Box,
    fichas: gtk::Box,
    pila: gtk::Stack,
    b_problemas: gtk::ToggleButton,
    b_nueva: gtk::Button,
    b_tareas: gtk::Button,
    b_cerrar: gtk::Button,
    pub problemas: Rc<PanelProblemas>,
    pub terminales: RefCell<Vec<Rc<Term>>>,
    contador: Cell<u32>,
    /// Último problema elegido con F8.
    pub problema: Cell<Option<usize>>,
}

impl Abajo {
    pub fn nuevo() -> Rc<Self> {
        let b_problemas = gtk::ToggleButton::with_label("Problemas");
        b_problemas.add_css_class("terminal-ficha");
        b_problemas.add_css_class("biacodigo-abajo-ficha");
        let fichas = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let b_nueva = boton_icono("list-add-symbolic", "Terminal nueva");
        let b_tareas = boton_icono("media-playback-start-symbolic", "Tareas (Ctrl+Mayús+B)");
        let b_cerrar = boton_icono("window-close-symbolic", "Ocultar el panel (Ctrl+J)");
        for b in [&b_nueva, &b_tareas, &b_cerrar] {
            b.add_css_class("mini");
        }
        let hueco = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        hueco.set_hexpand(true);
        let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        cabeza.add_css_class("biacodigo-abajo-cabeza");
        cabeza.append(&b_problemas);
        cabeza.append(&fichas);
        cabeza.append(&b_nueva);
        cabeza.append(&hueco);
        cabeza.append(&b_tareas);
        cabeza.append(&b_cerrar);
        let problemas = PanelProblemas::nuevo();
        let pila = gtk::Stack::new();
        pila.set_vexpand(true);
        pila.add_named(&problemas.raiz, Some("problemas"));
        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 0);
        raiz.add_css_class("biacodigo-abajo");
        raiz.append(&cabeza);
        raiz.append(&pila);
        raiz.set_visible(false);
        Rc::new(Self {
            raiz,
            fichas,
            pila,
            b_problemas,
            b_nueva,
            b_tareas,
            b_cerrar,
            problemas,
            terminales: RefCell::default(),
            contador: Cell::new(0),
            problema: Cell::new(None),
        })
    }

    fn marcar(&self, activo: Option<&Rc<Term>>) {
        let en_diagnostico = false;
        self.b_problemas.set_active(activo.is_none() && !en_diagnostico);
        for t in self.terminales.borrow().iter() {
            let si = activo.is_some_and(|a| Rc::ptr_eq(a, t));
            t.boton.set_active(si);
            clase(&t.ficha, "activa", si);
        }
    }

    pub fn visible(&self) -> bool {
        self.raiz.is_visible()
    }
}

impl Ventana {
    pub(super) fn conectar_abajo(self: &Rc<Self>) {
        let a = &self.abajo;
        a.b_problemas.connect_clicked({
            let w = Rc::downgrade(self);
            move |_| {
                if let Some(v) = w.upgrade() {
                    v.ver_problemas();
                }
            }
        });
        a.b_nueva.connect_clicked({
            let w = Rc::downgrade(self);
            move |_| {
                if let Some(v) = w.upgrade()
                    && let Some(t) = v.nueva_terminal("Terminal")
                {
                    t.panel.enfocar();
                }
            }
        });
        a.b_tareas.connect_clicked({
            let w = Rc::downgrade(self);
            move |_| {
                if let Some(v) = w.upgrade() {
                    v.menu_tareas();
                }
            }
        });
        a.b_cerrar.connect_clicked({
            let w = Rc::downgrade(self);
            move |_| {
                if let Some(v) = w.upgrade() {
                    v.poner_abajo(false);
                }
            }
        });
        *a.problemas.ir.borrow_mut() = Some({
            let w = Rc::downgrade(self);
            Rc::new(move |p: &Problema| {
                if let Some(v) = w.upgrade() {
                    v.abrir_con(p.ruta.clone(), Some((p.linea, p.columna)), None, true);
                }
            })
        });
    }

    /// Enseña u oculta el panel de abajo. La primera vez, con una terminal.
    pub(super) fn poner_abajo(self: &Rc<Self>, si: bool) {
        if si == self.abajo.visible() {
            return;
        }
        self.abajo.raiz.set_visible(si);
        if si {
            let alto = self.vertical.height();
            if alto > 0 && (self.vertical.position() <= 0 || self.vertical.position() > alto - 120) {
                self.vertical.set_position(alto - 260);
            }
            if self.abajo.terminales.borrow().is_empty() {
                self.nueva_terminal("Terminal");
            }
        } else if let Some(p) = self.actual.borrow().as_ref() {
            p.doc.vista_enfocada().grab_focus();
        }
    }

    /// Ctrl+J: si está oculto, se enseña con el foco en la terminal; si la
    /// terminal tiene el foco, se oculta; si no, se le da el foco.
    pub(super) fn alternar_abajo(self: &Rc<Self>) {
        if !self.abajo.visible() {
            self.poner_abajo(true);
            if let Some(t) = self.terminal_visible() {
                t.panel.enfocar();
            }
        } else if self.terminal_con_foco().is_some() {
            self.poner_abajo(false);
        } else if let Some(t) = self.terminal_visible() {
            t.panel.enfocar();
        } else {
            self.poner_abajo(false);
        }
    }

    fn terminal_visible(&self) -> Option<Rc<Term>> {
        let hijo = self.abajo.pila.visible_child()?;
        self.abajo.terminales.borrow().iter().find(|t| t.panel.caja.upcast_ref::<gtk::Widget>() == &hijo).cloned()
    }

    /// La terminal que tiene el foco del teclado (sus atajos son de bash).
    pub(super) fn terminal_con_foco(&self) -> Option<Rc<Term>> {
        let foco = gtk::prelude::RootExt::focus(&self.win)?;
        self.abajo.terminales.borrow().iter().find(|t| foco.is_ancestor(&t.panel.caja)).cloned()
    }

    pub(super) fn ver_problemas(self: &Rc<Self>) {
        self.poner_abajo(true);
        self.abajo.pila.set_visible_child_name("problemas");
        self.abajo.marcar(None);
    }

    pub(super) fn ver_terminal(&self, t: &Rc<Term>) {
        self.abajo.pila.set_visible_child(&t.panel.caja);
        self.abajo.marcar(Some(t));
    }

    /// Una terminal nueva en la carpeta del proyecto.
    pub(super) fn nueva_terminal(self: &Rc<Self>, nombre: &str) -> Option<Rc<Term>> {
        let carpeta = self.raiz().map(|r| r.to_string_lossy().into_owned());
        let (panel, avisos) = match Panel::nuevo(&[], carpeta, super::prefs().zoom, true, &[crate::terminal::integracion::SIN_FASTFETCH]) {
            Ok(x) => x,
            Err(e) => {
                self.avisar(&format!("No pude abrir una terminal: {e}"));
                return None;
            }
        };
        let n = self.abajo.contador.get() + 1;
        self.abajo.contador.set(n);
        let nombre = if self.abajo.terminales.borrow().iter().any(|t| t.nombre == nombre) { format!("{nombre} {n}") } else { nombre.to_string() };
        let titulo = gtk::Label::new(Some(&nombre));
        titulo.set_ellipsize(pango::EllipsizeMode::End);
        let boton = gtk::ToggleButton::new();
        boton.set_child(Some(&titulo));
        boton.add_css_class("terminal-ficha");
        boton.add_css_class("biacodigo-abajo-ficha");
        boton.set_group(Some(&self.abajo.b_problemas));
        let cierre = boton_icono("window-close-symbolic", "Cerrar esta terminal");
        cierre.add_css_class("mini");
        let ficha = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        ficha.add_css_class("terminal-ficha-caja");
        ficha.append(&boton);
        ficha.append(&cierre);
        self.abajo.fichas.append(&ficha);
        self.abajo.pila.add_child(&panel.caja);
        let t = Rc::new(Term { panel: panel.clone(), boton: boton.clone(), ficha, nombre });
        self.abajo.terminales.borrow_mut().push(t.clone());

        boton.connect_clicked({
            let (w, t) = (Rc::downgrade(self), Rc::downgrade(&t));
            move |_| {
                if let (Some(v), Some(t)) = (w.upgrade(), t.upgrade()) {
                    v.ver_terminal(&t);
                    t.panel.enfocar();
                }
            }
        });
        cierre.connect_clicked({
            let (w, t) = (Rc::downgrade(self), Rc::downgrade(&t));
            move |_| {
                if let (Some(v), Some(t)) = (w.upgrade(), t.upgrade()) {
                    v.cerrar_terminal(&t, true);
                }
            }
        });
        *panel.al_avisar.borrow_mut() = Some(Rc::new({
            let w = Rc::downgrade(self);
            move |texto: &str| {
                if let Some(v) = w.upgrade() {
                    v.avisar(texto);
                }
            }
        }));

        // Lo que cuenta el motor (como en la ventana de la terminal).
        glib::spawn_future_local({
            let (w, tt) = (Rc::downgrade(self), Rc::downgrade(&t));
            async move {
                while let Ok(aviso) = avisos.recv().await {
                    let (Some(v), Some(t)) = (w.upgrade(), tt.upgrade()) else { break };
                    match t.panel.estado.atender(aviso) {
                        Some(Aviso::Titulo(tp)) => *t.panel.titulo_programa.borrow_mut() = tp,
                        Some(Aviso::Orden(evento)) => {
                            t.panel.actualizar_editor();
                            if let Evento::Termina { codigo, texto, .. } = evento {
                                v.orden_terminada(&t, codigo, texto);
                            }
                        }
                        Some(Aviso::Fin) => {
                            v.cerrar_terminal(&t, false);
                            break;
                        }
                        _ => {}
                    }
                }
            }
        });
        self.ver_terminal(&t);
        Some(t)
    }

    /// Cierra una terminal. Con `preguntar`, si tiene un programa en marcha.
    fn cerrar_terminal(self: &Rc<Self>, t: &Rc<Term>, preguntar: bool) {
        let v = self.clone();
        let t = t.clone();
        glib::spawn_future_local(async move {
            if preguntar && !t.panel.libre() {
                let (r, _) = crate::dialogo::preguntar(
                    &v.win,
                    "¿Cerrar esta terminal?",
                    "Tiene un programa en marcha y se cortará.",
                    &[("Cancelar", crate::dialogo::Tono::Normal), ("Cerrar", crate::dialogo::Tono::Peligro)],
                    None,
                )
                .await;
                if r != Some(1) {
                    return;
                }
            }
            let i = v.abajo.terminales.borrow().iter().position(|x| Rc::ptr_eq(x, &t));
            let Some(i) = i else { return };
            v.abajo.terminales.borrow_mut().remove(i);
            v.abajo.fichas.remove(&t.ficha);
            v.abajo.pila.remove(&t.panel.caja);
            let otra = v.abajo.terminales.borrow().get(i.saturating_sub(1)).cloned();
            match otra {
                Some(o) => v.ver_terminal(&o),
                None => v.ver_problemas(),
            }
        });
    }

    /// ¿Alguna terminal de abajo tiene un programa en marcha?
    pub(super) fn hay_programas_abajo(&self) -> bool {
        self.abajo.terminales.borrow().iter().any(|t| !t.panel.libre())
    }

    // ── Problemas ──

    /// Una orden terminó en una terminal de abajo: ¿hay problemas en su salida?
    fn orden_terminada(self: &Rc<Self>, t: &Rc<Term>, codigo: Option<i32>, texto: Option<String>) {
        let orden = texto.unwrap_or_default();
        // Una orden puede cambiar archivos o hacer cosas con git.
        self.refrescar_git();
        let Some(id) = t.panel.estado.ultima_terminada() else { return };
        let salida = t.panel.estado.texto_salida(id).unwrap_or_default();
        let carpeta = t.panel.situacion().carpeta.map(std::path::PathBuf::from).or_else(|| self.raiz()).unwrap_or_default();
        let v = problemas::leer(&salida, &carpeta);
        if !problemas::es_de_compilar(&orden) && v.is_empty() {
            return;
        }
        self.poner_problemas(v, &orden, codigo);
    }

    fn poner_problemas(self: &Rc<Self>, v: Vec<Problema>, orden: &str, codigo: Option<i32>) {
        let resumen = problemas::resumen(&v);
        self.abajo.problemas.poner(v, orden, codigo);
        self.problemas_cambiados();
        self.avisar(&format!("«{}»: {resumen}", orden.lines().next().unwrap_or(orden)));
    }

    /// Tras cambiar los problemas (de una orden o del analizador): la ficha,
    /// F8 desde el principio y las marcas de las pestañas.
    pub(super) fn problemas_cambiados(&self) {
        let v = self.abajo.problemas.problemas.borrow().clone();
        let errores = v.iter().filter(|p| p.nivel == Nivel::Error).count();
        let texto = if v.is_empty() { "Problemas".to_string() } else { format!("Problemas · {}", v.len()) };
        self.abajo.b_problemas.set_label(&texto);
        clase(&self.abajo.b_problemas, "biacodigo-con-errores", errores > 0);
        clase(&self.abajo.b_problemas, "biacodigo-con-avisos", errores == 0 && !v.is_empty());
        self.abajo.problema.set(None);
        for p in self.pestanas.borrow().iter() {
            self.marcar_problemas(&p.doc);
        }
    }

    /// Pone en el documento los problemas que son suyos.
    pub(super) fn marcar_problemas(&self, d: &Documento) {
        let Some(ruta) = d.ruta() else { return };
        let suyos: Vec<Problema> = self.abajo.problemas.problemas.borrow().iter().filter(|p| p.ruta == ruta).cloned().collect();
        // Los calculados sobre el disco, a donde están ahora en la pestaña.
        let traslado = if d.buf.is_modified() && suyos.iter().any(|p| p.en_disco) {
            std::fs::read_to_string(&ruta).ok().map(|disco| super::git::cambios(&disco, &d.texto()))
        } else {
            None
        };
        let marcas: Vec<documento::Marca> = suyos
            .iter()
            .map(|p| {
                let linea = match (&traslado, p.en_disco) {
                    (Some(c), true) => super::git::trasladar(c, (p.linea - 1).max(0) as usize) as i32 + 1,
                    _ => p.linea,
                };
                documento::Marca { linea, columna: p.columna, error: p.nivel == Nivel::Error, mensaje: p.mensaje.clone() }
            })
            .collect();
        d.poner_problemas(&marcas);
    }

    /// F8 (siguiente) / Mayús+F8 (anterior).
    pub(super) fn ir_problema(self: &Rc<Self>, adelante: bool) {
        let n = self.abajo.problemas.problemas.borrow().len();
        if n == 0 {
            self.avisar("No hay problemas.");
            return;
        }
        let i = match (self.abajo.problema.get(), adelante) {
            (None, true) => 0,
            (None, false) => n - 1,
            (Some(i), true) => (i + 1) % n,
            (Some(i), false) => (i + n - 1) % n,
        };
        self.abajo.problema.set(Some(i));
        let p = self.abajo.problemas.problemas.borrow()[i].clone();
        if self.abajo.visible() {
            self.abajo.problemas.marcar(i);
        }
        self.abrir_con(p.ruta.clone(), Some((p.linea, p.columna)), None, true);
        self.avisar(&format!("{}/{n} · {}", i + 1, p.mensaje));
    }

    // ── Tareas ──

    /// Ctrl+Mayús+B: elegir una tarea.
    pub(super) fn menu_tareas(self: &Rc<Self>) {
        let Some(raiz) = self.raiz() else {
            self.avisar("Abre un proyecto para ver sus tareas.");
            return;
        };
        let mut elementos = Vec::new();
        if let Some(u) = self.ultima_tarea.borrow().clone() {
            let w = Rc::downgrade(self);
            elementos.push(Elemento {
                titulo: "Repetir la última tarea".into(),
                detalle: u.clone(),
                atajo: "F5".into(),
                icono: "view-refresh-symbolic",
                grupo: 0,
                solo_buscando: false,
                hacer: Rc::new(move || {
                    if let Some(v) = w.upgrade() {
                        v.ejecutar_tarea(&u);
                    }
                }),
            });
        }
        for t in tareas::del_proyecto(&raiz) {
            let w = Rc::downgrade(self);
            let orden = t.orden.clone();
            let nombre = t.nombre.clone();
            elementos.push(Elemento {
                titulo: t.nombre,
                detalle: t.orden.lines().next().unwrap_or("").to_string(),
                atajo: t.grupo,
                icono: "media-playback-start-symbolic",
                grupo: 1,
                solo_buscando: false,
                hacer: Rc::new(move || {
                    if let Some(v) = w.upgrade() {
                        v.preparar_tarea(&nombre, &orden);
                    }
                }),
            });
        }
        let w = Rc::downgrade(self);
        elementos.push(Elemento {
            titulo: "Editar las tareas de este proyecto…".into(),
            detalle: ".lumen/tareas".into(),
            atajo: String::new(),
            icono: "document-edit-symbolic",
            grupo: 2,
            solo_buscando: false,
            hacer: Rc::new(move || {
                if let Some(v) = w.upgrade() {
                    v.editar_tareas();
                }
            }),
        });
        self.paleta.poner_ayuda("¿Qué tarea? (compilar, probar, ejecutar…)");
        self.paleta.abrir_lista(elementos);
    }

    /// Con huecos, se piden antes (como las órdenes guardadas de la terminal).
    fn preparar_tarea(self: &Rc<Self>, nombre: &str, orden: &str) {
        let huecos = guardadas::huecos(orden);
        if huecos.is_empty() {
            self.ejecutar_tarea(orden);
            return;
        }
        let campos = huecos.into_iter().map(|h| (h.nombre, h.defecto)).collect();
        let w = Rc::downgrade(self);
        let o = orden.to_string();
        self.paleta.abrir_formulario(nombre, orden, campos, "Ejecutar", false, move |valores, _| {
            if let Some(v) = w.upgrade() {
                v.ejecutar_tarea(&guardadas::rellenar(&o, &valores));
            }
        });
    }

    /// La ejecuta en la terminal «Tareas» (si está ocupada, en otra).
    pub(super) fn ejecutar_tarea(self: &Rc<Self>, orden: &str) {
        self.poner_abajo(true);
        let libre = self.abajo.terminales.borrow().iter().find(|t| t.nombre.starts_with("Tareas") && t.panel.libre()).cloned();
        let t = match libre {
            Some(t) => t,
            None => {
                let Some(t) = self.nueva_terminal("Tareas") else { return };
                t
            }
        };
        self.ver_terminal(&t);
        *self.ultima_tarea.borrow_mut() = Some(orden.to_string());
        // Recién abierta, el shell aún no espera órdenes: se le da un momento.
        let orden = orden.to_string();
        let tt = Rc::downgrade(&t);
        let intentos = Cell::new(0);
        glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
            let Some(t) = tt.upgrade() else { return glib::ControlFlow::Break };
            intentos.set(intentos.get() + 1);
            if t.panel.esperando() || intentos.get() > 30 {
                t.panel.orden(&orden, true, true);
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    /// F5.
    pub(super) fn repetir_tarea(self: &Rc<Self>) {
        match self.ultima_tarea.borrow().clone() {
            Some(o) => self.ejecutar_tarea(&o),
            None => self.menu_tareas(),
        }
    }

    fn editar_tareas(self: &Rc<Self>) {
        let Some(raiz) = self.raiz() else { return };
        let ruta = tareas::ruta_propias(&raiz);
        if !ruta.exists() {
            let _ = std::fs::create_dir_all(ruta.parent().unwrap_or(&raiz));
            let _ = std::fs::write(&ruta, tareas::MUESTRA);
        }
        self.abrir(ruta, None);
    }
}
