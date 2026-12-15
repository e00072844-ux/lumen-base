//! La barra lateral (Archivos, Buscar, Esquema) y lo que cuelga de ella:
//! buscar y reemplazar en el proyecto, el esquema del archivo y los saltos a
//! símbolos (Ctrl+Mayús+O del archivo, Ctrl+T del proyecto).

use super::buscar::{self, Consulta, PanelBuscar};
use super::simbolos::{self, Simbolo};
use super::{Ventana, proyecto};
use crate::dialogo::{self, Tono};
use crate::terminal::paleta::Elemento;
use gtk::prelude::*;
use gtk::{gio, glib};
use std::path::{Path, PathBuf};
use std::rc::Rc;

pub const PAGINAS: [(&str, &str, &str); 4] = [
    ("archivos", "folder-symbolic", "Archivos (Ctrl+Mayús+E)"),
    ("buscar", "system-search-symbolic", "Buscar en el proyecto (Ctrl+Mayús+F)"),
    ("cambios", super::cambios::ICONO_RAMA, "Cambios de git (Ctrl+Mayús+G)"),
    ("esquema", "view-list-symbolic", "Esquema del archivo (Ctrl+Mayús+O para saltar)"),
];

/// La barra lateral vacía: cabecera con las tres páginas y su pila.
pub fn construir() -> (gtk::Box, gtk::Stack, Vec<gtk::ToggleButton>) {
    let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    cabeza.add_css_class("terminal-lateral-cabeza");
    cabeza.set_homogeneous(true);
    let mut botones: Vec<gtk::ToggleButton> = Vec::new();
    for (_, icono, ayuda) in PAGINAS {
        let b = gtk::ToggleButton::new();
        b.set_icon_name(icono);
        b.set_tooltip_text(Some(ayuda));
        b.add_css_class("terminal-lateral-pestana");
        if let Some(primero) = botones.first() {
            b.set_group(Some(primero));
        }
        cabeza.append(&b);
        botones.push(b);
    }
    botones[0].set_active(true);
    let pila = gtk::Stack::new();
    pila.set_vexpand(true);
    let caja = gtk::Box::new(gtk::Orientation::Vertical, 6);
    caja.add_css_class("terminal-lateral");
    caja.add_css_class("biacodigo-lateral");
    caja.append(&cabeza);
    caja.append(&pila);
    (caja, pila, botones)
}

impl Ventana {
    pub(super) fn conectar_lateral(self: &Rc<Self>) {
        for (i, b) in self.botones_lateral.iter().enumerate() {
            let w = Rc::downgrade(self);
            let nombre = PAGINAS[i].0;
            b.connect_toggled(move |b| {
                if let Some(v) = w.upgrade()
                    && b.is_active()
                    && v.pila_lateral.visible_child_name().as_deref() != Some(nombre)
                {
                    v.mostrar_lateral(nombre);
                }
            });
        }
        let w = Rc::downgrade(self);
        *self.esquema.ir.borrow_mut() = Some(Rc::new(move |linea| {
            let Some(v) = w.upgrade() else { return };
            let Some(p) = v.actual.borrow().clone() else { return };
            v.apuntar_salto();
            p.doc.ir_a(linea, 1);
            p.doc.vista_enfocada().grab_focus();
        }));
        self.pila_lateral.add_named(&self.esquema.raiz, Some("esquema"));
    }

    /// Enseña una página de la barra lateral (y la barra, si estaba oculta).
    pub(super) fn mostrar_lateral(self: &Rc<Self>, pagina: &str) {
        if self.raiz().is_none() {
            return;
        }
        if !self.b_lateral.is_active() {
            self.b_lateral.set_active(true);
        }
        if self.pila_lateral.child_by_name(pagina).is_none() {
            return;
        }
        self.pila_lateral.set_visible_child_name(pagina);
        if let Some(i) = PAGINAS.iter().position(|(n, _, _)| *n == pagina) {
            self.botones_lateral[i].set_active(true);
        }
        match pagina {
            "buscar" => {
                // Lo seleccionado (una línea) es lo que se busca.
                let sel = self.actual.borrow().as_ref().and_then(|p| {
                    let (a, b) = p.doc.buf.selection_bounds()?;
                    Some(p.doc.buf.text(&a, &b, false).to_string())
                });
                if let Some(b) = self.buscador.borrow().as_ref() {
                    b.enfocar(sel.as_deref());
                }
            }
            "esquema" => self.refrescar_esquema(),
            "cambios" => self.refrescar_git_ya(),
            _ => {}
        }
    }

    /// Con el proyecto abierto: el árbol y el buscador entran en la barra.
    pub(super) fn montar_lateral(self: &Rc<Self>, raiz: &Path, arbol: &gtk::Box) {
        // Si la ventana ya tenía otro proyecto (no pasa hoy, pero por si acaso).
        for nombre in ["archivos", "buscar"] {
            if let Some(h) = self.pila_lateral.child_by_name(nombre) {
                self.pila_lateral.remove(&h);
            }
        }
        self.pila_lateral.add_named(arbol, Some("archivos"));
        let panel = PanelBuscar::nuevo(raiz);
        {
            let mut av = panel.avisos.borrow_mut();
            let w = Rc::downgrade(self);
            av.ir = Some(Rc::new(move |ruta, linea, desde, hasta| {
                if let Some(v) = w.upgrade() {
                    v.abrir_con(ruta, Some((linea, desde as i32 + 1)), Some((desde, hasta)), true);
                }
            }));
            let w = Rc::downgrade(self);
            av.reemplazar = Some(Rc::new(move |c, por| {
                if let Some(v) = w.upgrade() {
                    v.reemplazar_en_proyecto(c, por);
                }
            }));
            let w = Rc::downgrade(self);
            av.deshacer = Some(Rc::new(move || {
                if let Some(v) = w.upgrade() {
                    v.deshacer_reemplazo();
                }
            }));
        }
        self.pila_lateral.add_named(&panel.raiz, Some("buscar"));
        *self.buscador.borrow_mut() = Some(panel);
        self.pila_lateral.set_visible_child_name("archivos");
        self.botones_lateral[0].set_active(true);
        self.lado.set_start_child(Some(&self.lateral));
    }

    // ── Esquema ──

    fn esquema_visible(&self) -> bool {
        self.b_lateral.is_active() && self.pila_lateral.visible_child_name().as_deref() == Some("esquema")
    }

    /// Tras escribir: el esquema se rehace cuando se deja de teclear un momento.
    pub(super) fn programar_esquema(self: &Rc<Self>) {
        if !self.esquema_visible() {
            return;
        }
        let vuelta = self.vuelta_esquema.get() + 1;
        self.vuelta_esquema.set(vuelta);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(900), move || {
            if let Some(v) = w.upgrade()
                && v.vuelta_esquema.get() == vuelta
            {
                v.refrescar_esquema();
            }
        });
    }

    pub(super) fn refrescar_esquema(self: &Rc<Self>) {
        if !self.esquema_visible() {
            return;
        }
        let Some(p) = self.actual.borrow().clone() else {
            self.esquema.poner(Vec::new(), false);
            return;
        };
        let vuelta = self.vuelta_esquema.get() + 1;
        self.vuelta_esquema.set(vuelta);
        let nombre = p.doc.ruta().and_then(|r| r.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
        let w = Rc::downgrade(self);
        simbolos::en_segundo_plano(nombre, p.doc.texto().to_string(), move |v| {
            if let Some(ven) = w.upgrade()
                && ven.vuelta_esquema.get() == vuelta
            {
                ven.esquema.poner(v, true);
            }
        });
    }

    // ── Saltar a símbolos ──

    /// Ctrl+Mayús+O: un símbolo del archivo actual.
    pub(super) fn simbolos_archivo(self: &Rc<Self>) {
        let Some(p) = self.actual.borrow().clone() else { return };
        let nombre = p.doc.ruta().and_then(|r| r.file_name().map(|n| n.to_string_lossy().into_owned())).unwrap_or_default();
        let w = Rc::downgrade(self);
        let doc = Rc::downgrade(&p.doc);
        simbolos::en_segundo_plano(nombre, p.doc.texto().to_string(), move |lista| {
            let Some(v) = w.upgrade() else { return };
            if lista.is_empty() {
                v.avisar("No encuentro símbolos en este archivo.");
                return;
            }
            let elementos = lista
                .into_iter()
                .map(|s| {
                    let (w, doc) = (Rc::downgrade(&v), doc.clone());
                    let linea = s.linea;
                    elemento_simbolo(&s, None, Rc::new(move || {
                        if let (Some(v), Some(d)) = (w.upgrade(), doc.upgrade()) {
                            v.apuntar_salto();
                            d.ir_a(linea, 1);
                            d.vista_enfocada().grab_focus();
                        }
                    }))
                })
                .collect();
            v.paleta.poner_ayuda("Ir a un símbolo del archivo");
            v.paleta.abrir_lista(elementos);
        });
    }

    /// Ctrl+T: un símbolo de cualquier archivo del proyecto.
    pub(super) fn simbolos_proyecto(self: &Rc<Self>) {
        let Some(raiz) = self.raiz() else { return };
        if let Some(lista) = self.simbolos_proyecto.borrow().clone() {
            self.abrir_simbolos_proyecto(&raiz, &lista);
            return;
        }
        self.avisar("Buscando los símbolos del proyecto…");
        let archivos = self.archivos.borrow().clone();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let r = raiz.clone();
            let lista = gio::spawn_blocking(move || simbolos::del_proyecto(&r, &archivos)).await.unwrap_or_default();
            let Some(v) = w.upgrade() else { return };
            let lista = Rc::new(lista);
            *v.simbolos_proyecto.borrow_mut() = Some(lista.clone());
            v.avisar(&format!("{} símbolos en el proyecto.", lista.len()));
            v.abrir_simbolos_proyecto(&raiz, &lista);
        });
    }

    fn abrir_simbolos_proyecto(self: &Rc<Self>, raiz: &Path, lista: &Rc<Vec<Simbolo>>) {
        let elementos = lista
            .iter()
            .map(|s| {
                let w = Rc::downgrade(self);
                let ruta = raiz.join(&s.ruta);
                let linea = s.linea;
                elemento_simbolo(s, Some(&s.ruta), Rc::new(move || {
                    if let Some(v) = w.upgrade() {
                        v.abrir_con(ruta.clone(), Some((linea, 1)), None, true);
                    }
                }))
            })
            .collect();
        self.paleta.poner_ayuda("Ir a un símbolo del proyecto (escribe parte del nombre)");
        self.paleta.abrir_lista(elementos);
    }

    // ── Reemplazar en el proyecto ──

    pub(super) fn reemplazar_en_proyecto(self: &Rc<Self>, c: Consulta, por: String) {
        let Some(raiz) = self.raiz() else { return };
        let re = match buscar::regex_de(&c) {
            Ok(r) => r,
            Err(e) => {
                self.avisar(&e);
                return;
            }
        };
        let literal = !c.regex;
        let abiertos: Vec<PathBuf> = self.pestanas.borrow().iter().filter_map(|p| p.doc.ruta()).collect();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            // En otro hilo: qué archivos y qué quedaría en los cerrados.
            let (r2, c2, re2, por2, ab2) = (raiz.clone(), c.clone(), re.clone(), por.clone(), abiertos.clone());
            let (en_disco, en_pestana, sin_tocar) = gio::spawn_blocking(move || {
                let mut disco = Vec::new();
                let mut pestana = Vec::new();
                let mut saltados = 0;
                for ruta in buscar::archivos_con(&r2, &c2) {
                    if ab2.contains(&ruta) {
                        pestana.push(ruta);
                        continue;
                    }
                    match std::fs::read_to_string(&ruta) {
                        Ok(texto) => {
                            let (nuevo, n) = buscar::reemplazar_texto(&texto, &re2, &por2, literal);
                            if n > 0 {
                                disco.push((ruta, texto, nuevo, n));
                            }
                        }
                        // No es UTF-8: no se toca (se cuenta para avisar).
                        Err(_) => saltados += 1,
                    }
                }
                (disco, pestana, saltados)
            })
            .await
            .unwrap_or_default();
            let Some(v) = w.upgrade() else { return };

            // Los abiertos, sobre lo que hay en la pestaña (puede no estar guardado).
            let mut cambios_pestana = Vec::new();
            for ruta in &en_pestana {
                let Some(p) = v.pestanas.borrow().iter().find(|p| p.doc.ruta().as_ref() == Some(ruta)).cloned() else { continue };
                let (nuevo, n) = buscar::reemplazar_texto(&p.doc.texto(), &re, &por, literal);
                if n > 0 {
                    cambios_pestana.push((p, nuevo, n));
                }
            }
            let total: usize = en_disco.iter().map(|x| x.3).sum::<usize>() + cambios_pestana.iter().map(|x| x.2).sum::<usize>();
            let archivos = en_disco.len() + cambios_pestana.len();
            if total == 0 {
                v.avisar("No hay nada que reemplazar.");
                return;
            }
            let mut detalle = format!(
                "«{}» → «{}».\n\nLos archivos cerrados se guardan ya (podrás deshacerlo desde el panel). Los abiertos se cambian en su pestaña: revísalos y guárdalos tú.",
                c.texto, por
            );
            if sin_tocar > 0 {
                detalle.push_str(&format!("\n\n{sin_tocar} archivo(s) no son UTF-8 y no se tocan."));
            }
            let (r, _) = dialogo::preguntar(
                &v.win,
                &format!("¿Reemplazar {} en {}?", buscar::plural(total, "coincidencia", "coincidencias"), buscar::plural(archivos, "archivo", "archivos")),
                &detalle,
                &[("Cancelar", Tono::Normal), ("Reemplazar", Tono::Destacado)],
                None,
            )
            .await;
            if r != Some(1) {
                return;
            }
            let mut hechos = Vec::new();
            let mut fallos = 0;
            for (ruta, viejo, nuevo, _) in en_disco {
                let f = gio::File::for_path(&ruta);
                match f.replace_contents(nuevo.as_bytes(), None, false, gio::FileCreateFlags::NONE, gio::Cancellable::NONE) {
                    Ok(_) => hechos.push((ruta, viejo, nuevo)),
                    Err(_) => fallos += 1,
                }
            }
            for (p, nuevo, _) in &cambios_pestana {
                p.doc.cambiar_texto(nuevo);
            }
            let deshacer = !hechos.is_empty();
            *v.deshacer.borrow_mut() = hechos;
            if let Some(b) = v.buscador.borrow().clone() {
                b.buscar();
                b.poner_deshacer(deshacer);
            }
            v.simbolos_proyecto.borrow_mut().take();
            let mut t = format!("{} en {}.", buscar::plural(total, "reemplazo", "reemplazos"), buscar::plural(archivos, "archivo", "archivos"));
            if fallos > 0 {
                t.push_str(&format!(" {fallos} no se pudieron escribir."));
            }
            v.avisar(&t);
        });
    }

    /// Devuelve los archivos cerrados a como estaban, si nadie los tocó después.
    pub(super) fn deshacer_reemplazo(self: &Rc<Self>) {
        let lista = std::mem::take(&mut *self.deshacer.borrow_mut());
        let mut vueltos = 0;
        let mut cambiados = Vec::new();
        for (ruta, viejo, escrito) in lista {
            if std::fs::read_to_string(&ruta).ok().as_deref() != Some(escrito.as_str()) {
                cambiados.push(proyecto::relativa(&self.raiz().unwrap_or_default(), &ruta));
                continue;
            }
            let f = gio::File::for_path(&ruta);
            if f.replace_contents(viejo.as_bytes(), None, false, gio::FileCreateFlags::NONE, gio::Cancellable::NONE).is_ok() {
                vueltos += 1;
            }
        }
        if let Some(b) = self.buscador.borrow().clone() {
            b.poner_deshacer(false);
            b.buscar();
        }
        let mut t = format!("Deshecho en {}.", buscar::plural(vueltos, "archivo", "archivos"));
        if !cambiados.is_empty() {
            t.push_str(&format!(" No toqué {} porque cambiaron después: {}.", cambiados.len(), cambiados.join(", ")));
        }
        self.avisar(&t);
    }
}

fn elemento_simbolo(s: &Simbolo, ruta: Option<&str>, hacer: Rc<dyn Fn()>) -> Elemento {
    let ambito = s.ambito.as_deref().map(|a| format!(" · en {a}")).unwrap_or_default();
    let detalle = match ruta {
        Some(r) => format!("{}{ambito} · {r}", simbolos::tipo_es(&s.tipo)),
        None => format!("{}{ambito}", simbolos::tipo_es(&s.tipo)),
    };
    Elemento {
        titulo: s.nombre.clone(),
        detalle,
        atajo: format!("línea {}", s.linea),
        icono: simbolos::icono(&s.tipo),
        grupo: 0,
        solo_buscando: false,
        hacer,
    }
}
