//! Un panel: un programa con su motor, su lienzo y su barra de desplazamiento.
//! Una pestaña tiene uno o varios, repartidos con `gtk::Paned`.

use super::editor::Editor;
use super::lienzo::{Cabecera, Estado, Lienzo};
use super::motor::{Aviso, Motor, Tamano};
use super::{rutas, situacion};
use gtk::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

pub struct Panel {
    pub lienzo: Lienzo,
    pub estado: Rc<Estado>,
    /// Lo que se mete en el árbol de paneles.
    pub caja: gtk::Box,
    /// Título que puso el programa (OSC 0/2).
    pub titulo_programa: RefCell<Option<String>>,
    botonera: Botonera,
    /// Para avisar en la barra de estado de la ventana.
    pub al_avisar: RefCell<Option<Rc<dyn Fn(&str)>>>,
    /// El editor de órdenes (abajo; solo cuando el shell espera una orden).
    pub editor: Rc<Editor>,
    /// Se quiere el editor (Ctrl+Mayús+I lo quita y lo pone).
    editor_si: Cell<bool>,
    /// Ctrl+R en el editor: buscar en el historial (lo hace la ventana).
    pub al_buscar: RefCell<Option<Rc<dyn Fn()>>>,
    /// «Guardar esta orden» (la ventana pregunta el nombre).
    pub al_guardar: RefCell<Option<Rc<dyn Fn(String)>>>,
    /// «Explicar con BIA» (id de la orden).
    /// «# …» en el editor: preguntar a BIA por una orden.
    /// Las carpetas de la última orden consultada: (id, ya terminó) → rutas.
    rutas_vistas: RefCell<Option<((i64, bool), Vec<PathBuf>)>>,
}

/// La cabecera flotante de un bloque: resultado y acciones.
struct Botonera {
    caja: gtk::Box,
    texto: gtk::Label,
    resultado: gtk::Label,
    copiar: gtk::Button,
    salida: gtk::Button,
    repetir: gtk::Button,
    plegar: gtk::Button,
    guardar: gtk::Button,
    /// «Abrir en Archivos»: solo si la orden menciona alguna carpeta.
    archivos: gtk::Button,
    rutas: RefCell<Vec<PathBuf>>,
    id: Cell<Option<i64>>,
}

impl Botonera {
    fn nueva() -> Botonera {
        let boton = |icono: &str, ayuda: &str| {
            let b = gtk::Button::from_icon_name(icono);
            b.set_tooltip_text(Some(ayuda));
            b.add_css_class("terminal-cabecera-boton");
            // Que el teclado siga en la terminal (si no, el espacio «pulsa» el botón).
            b.set_focusable(false);
            b.set_focus_on_click(false);
            b
        };
        let texto = gtk::Label::new(None);
        texto.set_xalign(0.0);
        texto.set_hexpand(true);
        texto.set_ellipsize(gtk::pango::EllipsizeMode::End);
        texto.add_css_class("terminal-cabecera-orden");
        let resultado = gtk::Label::new(None);
        resultado.add_css_class("terminal-cabecera-resultado");
        let copiar = boton("edit-copy-symbolic", "Copiar la orden");
        let salida = boton("text-x-generic-symbolic", "Copiar la salida");
        let repetir = boton("view-refresh-symbolic", "Repetir la orden");
        let plegar = boton("pan-up-symbolic", "Plegar la salida");
        let guardar = boton("starred-symbolic", "Guardar esta orden");
        let archivos = boton("folder-open-symbolic", "Abrir en Archivos");
        archivos.set_visible(false);
        let caja = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        caja.add_css_class("terminal-cabecera");
        caja.set_valign(gtk::Align::Start);
        caja.set_halign(gtk::Align::End);
        caja.set_margin_end(14);
        caja.set_visible(false);
        for w in [
            texto.upcast_ref::<gtk::Widget>(),
            resultado.upcast_ref(),
            copiar.upcast_ref(),
            salida.upcast_ref(),
            repetir.upcast_ref(),
            archivos.upcast_ref(),
            guardar.upcast_ref(),
            plegar.upcast_ref(),
        ] {
            caja.append(w);
        }
        Botonera {
            caja,
            texto,
            resultado,
            copiar,
            salida,
            repetir,
            plegar,
            guardar,
            archivos,
            rutas: RefCell::default(),
            id: Cell::new(None),
        }
    }

    /// «Abrir en Archivos» se ve solo si la orden menciona alguna carpeta.
    fn poner_rutas(&self, rutas: Vec<PathBuf>) {
        let ayuda = match rutas.as_slice() {
            [] => String::new(),
            [una] => format!("Abrir {} en Archivos", situacion::ruta_bonita(&una.to_string_lossy())),
            varias => format!("Abrir en Archivos ({} carpetas)", varias.len()),
        };
        self.archivos.set_tooltip_text(Some(&ayuda));
        self.archivos.set_visible(!rutas.is_empty());
        *self.rutas.borrow_mut() = rutas;
    }

    fn poner(&self, c: Option<Cabecera>) {
        let Some(c) = c else {
            self.caja.set_visible(false);
            self.id.set(None);
            return;
        };
        self.id.set(Some(c.id));
        // Pegada arriba (el prompt no se ve): ocupa el ancho y dice qué orden es.
        self.texto.set_visible(c.pegada);
        self.caja.set_halign(if c.pegada { gtk::Align::Fill } else { gtk::Align::End });
        self.caja.set_margin_start(if c.pegada { 14 } else { 0 });
        crate::barra::clase(&self.caja, "pegada", c.pegada);
        let primera = c.texto.as_deref().and_then(|t| t.lines().next()).unwrap_or("");
        self.texto.set_text(primera);
        let tiempo = c.duracion.map(|d| situacion::duracion(d.as_secs()));
        let (res, clase) = match (c.en_marcha, c.codigo) {
            (true, _) => ("▶ en marcha".to_string(), "corre"),
            (false, Some(0)) => (format!("✓ {}", tiempo.unwrap_or_default()), "bien"),
            (false, Some(n)) => (format!("✗ {n} · {}", tiempo.unwrap_or_default()), "mal"),
            (false, None) => (tiempo.unwrap_or_default(), "corre"),
        };
        self.resultado.set_text(res.trim());
        for c in ["corre", "bien", "mal"] {
            crate::barra::clase(&self.resultado, c, c == clase);
        }
        self.copiar.set_sensitive(c.texto.is_some());
        self.guardar.set_sensitive(c.texto.is_some());
        self.salida.set_sensitive(c.con_salida);
        self.repetir.set_sensitive(!c.en_marcha && c.texto.is_some());
        self.plegar.set_sensitive(c.con_salida && !c.en_marcha);
        self.plegar.set_icon_name(if c.plegada { "pan-down-symbolic" } else { "pan-up-symbolic" });
        self.plegar.set_tooltip_text(Some(if c.plegada { "Desplegar la salida" } else { "Plegar la salida" }));
        self.caja.set_margin_top(c.y.round() as i32 + if c.pegada { 4 } else { 0 });
        self.caja.set_visible(true);
    }
}

/// Varias rutas listas para el shell: entre comillas, separadas y con un espacio al final.
pub fn rutas_para_el_shell(rutas: &[String]) -> String {
    if rutas.is_empty() {
        return String::new();
    }
    let mut s = rutas.iter().map(|r| situacion::citar(r)).collect::<Vec<_>>().join(" ");
    s.push(' ');
    s
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn rutas_soltadas() {
        let r = vec!["/home/edip/mi carpeta".to_string(), "/tmp/it's.txt".to_string()];
        assert_eq!(super::rutas_para_el_shell(&r), r"'/home/edip/mi carpeta' '/tmp/it'\''s.txt' ");
        assert_eq!(super::rutas_para_el_shell(&[]), "");
    }
}

impl Panel {
    /// Arranca `orden` (o el shell) en `carpeta`, con las variables de
    /// `entorno` de más (BIAcodigo pide la suya, ver `SIN_FASTFETCH`).
    pub fn nuevo(
        orden: &[String],
        carpeta: Option<String>,
        escala: f64,
        con_editor: bool,
        entorno: &[(&str, &str)],
    ) -> std::io::Result<(Rc<Panel>, async_channel::Receiver<Aviso>)> {
        // El shell de la cuenta, con la integración (marcas de cada orden).
        let orden: Vec<String> = if orden.is_empty() {
            super::integracion::orden(&super::situacion::shell())
        } else {
            orden.to_vec()
        };
        // Si la carpeta pedida ya no existe, el shell arranca en la personal.
        let carpeta = carpeta
            .filter(|c| std::path::Path::new(c).is_dir())
            .or_else(|| std::env::var("HOME").ok());
        let tam = Tamano { columnas: 80, filas: 24, ancho_celda: 8.0, alto_celda: 16.0 };
        let (motor, avisos) = Motor::nuevo(&orden, carpeta.as_deref(), tam, entorno)?;
        let (lienzo, estado) = Lienzo::nuevo(Rc::new(motor), escala);
        let barra = gtk::Scrollbar::new(gtk::Orientation::Vertical, Some(&estado.ajuste));
        barra.add_css_class("terminal-desliza");
        let botonera = Botonera::nueva();
        let encima = gtk::Overlay::new();
        encima.set_child(Some(&lienzo));
        encima.add_overlay(&botonera.caja);
        encima.set_hexpand(true);
        let arriba = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        arriba.append(&encima);
        arriba.append(&barra);
        arriba.set_vexpand(true);
        let editor = Editor::nuevo();
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 0);
        caja.add_css_class("terminal-panel");
        caja.append(&arriba);
        caja.append(&editor.raiz);
        let p = Rc::new(Panel {
            lienzo,
            estado,
            caja,
            titulo_programa: RefCell::default(),
            botonera,
            al_avisar: RefCell::default(),
            editor,
            editor_si: Cell::new(con_editor),
            al_buscar: RefCell::default(),
            al_guardar: RefCell::default(),
            rutas_vistas: RefCell::default(),
        });
        p.conectar_botonera();
        p.conectar_editor();
        p.conectar_soltar();
        Ok((p, avisos))
    }

    /// Soltar archivos encima (desde Archivos o de donde sea): se escribe su ruta.
    fn conectar_soltar(self: &Rc<Self>) {
        let soltar = gtk::DropTarget::new(gtk::glib::Type::INVALID, gtk::gdk::DragAction::COPY);
        soltar.set_types(&[gtk::gdk::FileList::static_type(), gtk::glib::Type::STRING]);
        soltar.connect_drop({
            let p = Rc::downgrade(self);
            move |_, valor, _, _| {
                let Some(p) = p.upgrade() else { return false };
                let texto = if let Ok(lista) = valor.get::<gtk::gdk::FileList>() {
                    let rutas: Vec<String> =
                        lista.files().iter().filter_map(|f| f.path()).map(|r| r.to_string_lossy().into_owned()).collect();
                    rutas_para_el_shell(&rutas)
                } else if let Ok(t) = valor.get::<String>() {
                    t
                } else {
                    return false;
                };
                if texto.is_empty() {
                    return false;
                }
                if p.editor.visible() {
                    p.editor.insertar(&texto);
                } else {
                    // Sin editor (o con un programa delante): como si se pegara.
                    p.estado.motor.escribir(texto.into_bytes());
                    p.lienzo.grab_focus();
                }
                true
            }
        });
        self.caja.add_controller(soltar);
    }

    fn conectar_editor(self: &Rc<Self>) {
        let ed = &self.editor;
        *ed.al_enviar.borrow_mut() = Some(Rc::new({
            let p = Rc::downgrade(self);
            move |texto: String| {
                if let Some(p) = p.upgrade() {
                    p.enviar(&texto);
                }
            }
        }));
        *ed.al_shell.borrow_mut() = Some(Rc::new({
            let e = Rc::downgrade(&self.estado);
            move |bytes: &'static [u8]| {
                if let Some(e) = e.upgrade() {
                    e.motor.escribir(bytes.to_vec());
                }
            }
        }));
        *ed.al_buscar.borrow_mut() = Some(Rc::new({
            let p = Rc::downgrade(self);
            move |()| {
                let f = p.upgrade().and_then(|p| p.al_buscar.borrow().clone());
                if let Some(f) = f {
                    f();
                }
            }
        }));
        // El editor con foco también hace activo al panel.
        *ed.al_foco.borrow_mut() = Some(Rc::new({
            let e = Rc::downgrade(&self.estado);
            move |()| {
                let f = e.upgrade().and_then(|e| e.al_foco.borrow().clone());
                if let Some(f) = f {
                    f();
                }
            }
        }));
        // Si se escribe en la terminal con el editor a la vista, va al editor.
        *self.estado.al_desviar.borrow_mut() = Some(Rc::new({
            let p = Rc::downgrade(self);
            move |texto: Option<&str>| {
                if let Some(p) = p.upgrade() {
                    if let Some(t) = texto {
                        p.editor.insertar(t);
                    }
                    p.editor.enfocar();
                }
            }
        }));
        // Tras seleccionar en la terminal con el ratón, el teclado vuelve al editor.
        *self.estado.al_soltar.borrow_mut() = Some(Rc::new({
            let p = Rc::downgrade(self);
            move || {
                if let Some(p) = p.upgrade()
                    && p.editor.visible()
                {
                    p.editor.enfocar();
                }
            }
        }));
    }

    /// Enseña o esconde el editor según si el shell espera una orden.
    pub fn actualizar_editor(&self) {
        let esperando = {
            let t = self.estado.motor.term.lock();
            let alterna = t.mode().contains(alacritty_terminal::term::TermMode::ALT_SCREEN);
            !alterna && self.estado.motor.ordenes.lock().is_ok_and(|o| o.esperando())
        };
        let activo = self.editor_si.get() && esperando;
        // `is_focus` y no `has_focus`: al arrancar la ventana aún no está activa.
        let teniamos_foco = self.lienzo.is_focus() || self.editor.tiene_foco();
        if activo {
            let s = self.situacion();
            let rama = s.carpeta.as_deref().and_then(situacion::rama_git);
            self.editor.poner_contexto(s.carpeta, rama);
        }
        if activo == self.editor.visible() {
            return;
        }
        if activo {
            self.editor.cargar_historial();
        }
        self.editor.mostrar(activo);
        self.estado.ocultar_prompt.set(activo);
        self.estado.refrescar();
        if teniamos_foco {
            if activo {
                self.editor.enfocar();
            } else {
                self.lienzo.grab_focus();
            }
        }
    }

    /// Quita o pone el editor de órdenes.
    pub fn poner_editor(&self, si: bool) {
        self.editor_si.set(si);
        self.actualizar_editor();
    }

    /// Manda al shell lo escrito en el editor y deja el teclado a la terminal
    /// (por si la orden pide algo: una contraseña, ssh…).
    fn enviar(&self, texto: &str) {
        let corchetes = self.estado.motor.term.lock().mode().contains(alacritty_terminal::term::TermMode::BRACKETED_PASTE);
        // Ctrl+E Ctrl+U: que no quede nada a medias en la línea del shell.
        let mut bytes = b"\x05\x15".to_vec();
        if texto.contains('\n') && corchetes {
            // Varias líneas: pegadas de una vez, y luego Intro.
            bytes.extend_from_slice(b"\x1b[200~");
            bytes.extend_from_slice(texto.replace("\x1b[201~", "").as_bytes());
            bytes.extend_from_slice(b"\x1b[201~");
        } else {
            bytes.extend_from_slice(texto.replace('\n', "\r").as_bytes());
        }
        bytes.push(b'\r');
        self.editor.mostrar(false);
        self.estado.ocultar_prompt.set(false);
        self.estado.motor.escribir(bytes);
        self.lienzo.grab_focus();
        self.estado.refrescar();
    }

    /// Pone el teclado en el panel: en el editor si está a la vista.
    pub fn enfocar(&self) {
        if self.editor.visible() {
            self.editor.enfocar();
        } else {
            self.lienzo.grab_focus();
        }
    }

    /// Copiar: lo seleccionado en el editor o, si no, en la terminal.
    pub fn copiar(&self) {
        if !(self.editor.visible() && self.editor.tiene_foco() && self.editor.copiar()) {
            self.estado.copiar();
        }
    }

    /// Pegar: en el editor si está a la vista; si no, a la terminal.
    pub fn pegar(&self) {
        if self.editor.visible() {
            self.editor.pegar();
            self.editor.enfocar();
        } else {
            self.estado.pegar(false);
        }
    }

    fn conectar_botonera(self: &Rc<Self>) {
        let b = &self.botonera;
        *self.estado.al_cabecera.borrow_mut() = Some(Rc::new({
            let p = Rc::downgrade(self);
            move |c: Option<Cabecera>| {
                if let Some(p) = p.upgrade() {
                    let rutas = c.as_ref().map(|c| p.rutas(c.id)).unwrap_or_default();
                    p.botonera.poner(c);
                    p.botonera.poner_rutas(rutas);
                }
            }
        }));
        let accion = |boton: &gtk::Button, f: fn(&Panel, i64)| {
            let p = Rc::downgrade(self);
            boton.connect_clicked(move |_| {
                if let Some(p) = p.upgrade()
                    && let Some(id) = p.botonera.id.get()
                {
                    f(&p, id);
                }
            });
        };
        accion(&b.copiar, |p, id| p.copiar_orden(id));
        accion(&b.salida, |p, id| p.copiar_salida(id));
        accion(&b.repetir, |p, id| p.repetir(id));
        accion(&b.plegar, |p, id| p.estado.plegar(id));
        accion(&b.guardar, |p, id| p.guardar_orden(id));
        b.archivos.connect_clicked({
            let p = Rc::downgrade(self);
            move |boton| {
                let Some(p) = p.upgrade() else { return };
                let rutas = p.botonera.rutas.borrow().clone();
                match rutas.as_slice() {
                    [] => {}
                    [una] => p.abrir_en_archivos(una),
                    varias => {
                        // El menú cuelga del lienzo y no del botón: la cabecera
                        // se esconde al sacar el puntero del bloque y se lo llevaría.
                        let punto = gtk::graphene::Point::new(0.0, boton.height() as f32);
                        let (x, y) = boton
                            .compute_point(&p.lienzo, &punto)
                            .map(|q| (q.x() as f64, q.y() as f64))
                            .unwrap_or_default();
                        let m = crate::menu::Menu::nuevo(&p.lienzo);
                        m.titulo("Abrir en Archivos");
                        for r in varias {
                            let r = r.clone();
                            let p2 = Rc::downgrade(&p);
                            m.opcion(&situacion::ruta_bonita(&r.to_string_lossy()), "", move || {
                                if let Some(p) = p2.upgrade() {
                                    p.abrir_en_archivos(&r);
                                }
                            });
                        }
                        m.abrir(x, y);
                    }
                }
            }
        });
        // Mientras el puntero está en la cabecera, el bloque sigue señalado.
        let encima = gtk::EventControllerMotion::new();
        encima.connect_enter({
            let e = Rc::downgrade(&self.estado);
            move |_, _, _| {
                if let Some(e) = e.upgrade() {
                    e.sobre_cabecera.set(true);
                }
            }
        });
        encima.connect_leave({
            let e = Rc::downgrade(&self.estado);
            move |_| {
                if let Some(e) = e.upgrade() {
                    e.sobre_cabecera.set(false);
                }
            }
        });
        b.caja.add_controller(encima);
    }

    fn avisar(&self, texto: &str) {
        let f = self.al_avisar.borrow().clone();
        if let Some(f) = f {
            f(texto);
        }
    }

    pub fn copiar_orden(&self, id: i64) {
        if let Some(t) = self.estado.texto_orden(id) {
            self.estado.copiar_texto(&t);
            self.avisar("Orden copiada");
        }
    }

    pub fn copiar_salida(&self, id: i64) {
        match self.estado.texto_salida(id) {
            Some(t) => {
                self.estado.copiar_texto(&t);
                let n = t.lines().count();
                self.avisar(&if n == 1 { "Salida copiada (1 línea)".to_string() } else { format!("Salida copiada ({n} líneas)") });
            }
            None => self.avisar("Esa orden no tiene salida"),
        }
    }

    /// Carpetas que menciona esa orden (`cd ~/x`, `ls fotos`, `cat a/b.txt`) o
    /// su salida, si es solo una ruta (`pwd`), para «Abrir en Archivos». Se
    /// guarda la última consulta: mirar el disco a cada movimiento del ratón sobra.
    pub fn rutas(&self, id: i64) -> Vec<PathBuf> {
        let (texto, carpeta, terminada) = {
            let Ok(o) = self.estado.motor.ordenes.lock() else { return Vec::new() };
            let Some(x) = o.buscar(id) else { return Vec::new() };
            (x.texto.clone(), x.carpeta.clone(), x.fin.is_some())
        };
        if let Some((clave, r)) = &*self.rutas_vistas.borrow()
            && *clave == (id, terminada)
        {
            return r.clone();
        }
        let mut r = Vec::new();
        // Sin carpeta (una orden de otro equipo, dentro de ssh): nada que abrir aquí.
        if let Some(c) = carpeta.as_deref() {
            if let Some(t) = texto.as_deref() {
                r = rutas::de_orden(t, Path::new(c));
            }
            if terminada
                && r.is_empty()
                && self.estado.filas_de_salida(id).is_some_and(|n| n <= 3)
                && let Some(s) = self.estado.texto_salida(id).as_deref().and_then(rutas::de_salida)
            {
                r.push(s);
            }
        }
        *self.rutas_vistas.borrow_mut() = Some(((id, terminada), r.clone()));
        r
    }

    pub fn abrir_en_archivos(&self, carpeta: &Path) {
        let texto = carpeta.to_string_lossy();
        crate::abrir_modo(&["archivos", &texto]);
        self.avisar(&format!("Abriendo {} en Archivos", situacion::ruta_bonita(&texto)));
    }

    /// Pide a la ventana guardar esa orden (con un nombre).
    pub fn guardar_orden(&self, id: i64) {
        let Some(t) = self.estado.texto_orden(id) else { return };
        let f = self.al_guardar.borrow().clone();
        if let Some(f) = f {
            f(t);
        }
    }

    /// Vuelve a ejecutar una orden (si el shell está libre).
    pub fn repetir(&self, id: i64) {
        let Some(t) = self.estado.texto_orden(id) else { return };
        if self.libre() {
            self.estado.elegir(None);
            self.orden(&t, true, true);
        } else {
            self.avisar("Hay un programa en marcha en este panel: no escribo en él");
        }
    }

    pub fn pid(&self) -> i32 {
        self.estado.motor.pid
    }

    pub fn situacion(&self) -> situacion::Situacion {
        situacion::de(self.pid())
    }

    /// ¿El shell acaba de escribir el prompt y espera una orden? (con la integración)
    pub fn esperando(&self) -> bool {
        self.estado.motor.ordenes.lock().map(|o| o.esperando()).unwrap_or(false)
    }

    /// ¿Está el shell esperando órdenes (sin otro programa delante)?
    pub fn libre(&self) -> bool {
        self.situacion().programa.is_none()
    }

    /// La orden en marcha (texto, tiempo) y la última terminada (código,
    /// duración, texto), si el shell está integrado.
    pub fn ordenes(&self) -> (Option<(Option<String>, Duration)>, Option<(Option<i32>, Duration, Option<String>)>) {
        let Ok(o) = self.estado.motor.ordenes.lock() else {
            return (None, None);
        };
        let en_marcha = o
            .en_marcha()
            .map(|x| (x.texto.clone(), x.inicio.map(|i| i.elapsed()).unwrap_or_default()));
        let ultima = o
            .ultima_terminada()
            .map(|x| (x.codigo, x.duracion.unwrap_or_default(), x.texto.clone()));
        (en_marcha, ultima)
    }

    /// Escribe una orden en el shell. Con `limpiar`, borra antes lo que
    /// hubiera a medio escribir (queda en Ctrl+Y); con `intro`, la ejecuta.
    pub fn orden(&self, texto: &str, limpiar: bool, intro: bool) {
        // Con el editor a la vista, va al editor (o se manda desde él).
        if self.editor.visible() {
            if intro {
                self.enviar(texto);
            } else {
                self.editor.insertar(texto);
            }
            return;
        }
        let mut bytes = Vec::new();
        if limpiar {
            // Ctrl+E (al final) y Ctrl+U (borrar hasta el principio).
            bytes.extend_from_slice(b"\x05\x15");
        }
        bytes.extend_from_slice(texto.as_bytes());
        if intro {
            bytes.push(b'\r');
        }
        self.estado.motor.escribir(bytes);
        self.lienzo.grab_focus();
    }
}
