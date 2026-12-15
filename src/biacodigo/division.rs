//! Editor dividido (Ctrl+Mayús+D) e historial de saltos (Alt+← / Alt+→ y los
//! botones de atrás/adelante del ratón).
//!
//! La segunda vista enseña cualquier pestaña abierta (se elige en su
//! cabecera): es otra vista del MISMO texto, así que lo que se escribe en una
//! sale en la otra. Se puede tener el mismo archivo a los dos lados (arriba y
//! abajo de un archivo largo) o dos distintos. El cursor es del texto, no de
//! la vista: con el mismo archivo a los dos lados, se mueve en los dos.

use super::{Pestana, Ventana, prefs};
use crate::barra::boton_icono;
use crate::documento::{self, Documento};
use crate::menu::Menu;
use gtk::prelude::*;
use gtk::pango;
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

/// Un sitio del código: para volver atrás.
#[derive(Clone, Debug, PartialEq)]
pub struct Lugar {
    pub ruta: PathBuf,
    pub linea: i32,
    pub columna: i32,
}

const MAX_HISTORIAL: usize = 60;

pub struct Segunda {
    pub caja: gtk::Box,
    pub vista: sourceview5::View,
    boton: gtk::Button,
    titulo: gtk::Label,
    cerrar: gtk::Button,
    pub doc: RefCell<Option<Rc<Documento>>>,
}

impl Segunda {
    pub fn nueva() -> Segunda {
        let vista = sourceview5::View::new();
        documento::preparar_vista(&vista);
        documento::aplicar_prefs_vista(&vista, &prefs());
        let rollo = gtk::ScrolledWindow::builder().child(&vista).hexpand(true).vexpand(true).build();
        let titulo = gtk::Label::new(None);
        titulo.set_ellipsize(pango::EllipsizeMode::Middle);
        let flecha = gtk::Image::from_icon_name("pan-down-symbolic");
        let dentro = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        dentro.append(&titulo);
        dentro.append(&flecha);
        let boton = gtk::Button::new();
        boton.set_child(Some(&dentro));
        boton.add_css_class("plano");
        boton.set_tooltip_text(Some("Qué archivo se ve en este lado"));
        boton.set_hexpand(true);
        let cerrar = boton_icono("window-close-symbolic", "Quitar la división (Ctrl+Mayús+D)");
        cerrar.add_css_class("mini");
        let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        cabeza.add_css_class("biacodigo-segunda-cabeza");
        cabeza.append(&boton);
        cabeza.append(&cerrar);
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 0);
        caja.add_css_class("biacodigo-segunda");
        caja.append(&cabeza);
        caja.append(&rollo);
        caja.set_visible(false);
        Segunda { caja, vista, boton, titulo, cerrar, doc: RefCell::new(None) }
    }

    fn es(&self, d: &Rc<Documento>) -> bool {
        self.doc.borrow().as_ref().is_some_and(|x| Rc::ptr_eq(x, d))
    }
}

impl Ventana {
    /// Lo que la segunda vista necesita de la ventana (una vez, al crearla).
    pub(super) fn conectar_segunda(self: &Rc<Self>) {
        let foco = gtk::EventControllerFocus::new();
        foco.connect_enter({
            let w = Rc::downgrade(self);
            move |_| {
                let Some(v) = w.upgrade() else { return };
                let Some(d) = v.segunda.doc.borrow().clone() else { return };
                d.poner_vista_activa(Some(&v.segunda.vista));
                if let Some(p) = v.pestana_de(&d) {
                    v.fijar_actual(&p);
                }
            }
        });
        self.segunda.vista.add_controller(foco);
        self.segunda.boton.connect_clicked({
            let w = Rc::downgrade(self);
            move |b| {
                if let Some(v) = w.upgrade() {
                    v.menu_segunda(b);
                }
            }
        });
        self.segunda.cerrar.connect_clicked({
            let w = Rc::downgrade(self);
            move |_| {
                if let Some(v) = w.upgrade() {
                    v.cerrar_segunda();
                }
            }
        });
    }

    pub(super) fn pestana_de(&self, d: &Rc<Documento>) -> Option<Rc<Pestana>> {
        self.pestanas.borrow().iter().find(|p| Rc::ptr_eq(&p.doc, d)).cloned()
    }

    /// Ctrl+Mayús+D: dividir (con el archivo actual a los dos lados) o quitar la división.
    pub(super) fn dividir(self: &Rc<Self>) {
        if self.segunda.caja.is_visible() {
            self.cerrar_segunda();
            return;
        }
        let Some(p) = self.actual.borrow().clone() else {
            self.avisar("Abre un archivo para dividir el editor.");
            return;
        };
        self.segunda.caja.set_visible(true);
        let ancho = self.division.width();
        if ancho > 0 {
            self.division.set_position(ancho / 2);
        }
        self.poner_en_segunda(&p.doc);
        // El mismo sitio que en la principal.
        let (l, c) = p.doc.posicion();
        let d = p.doc.clone();
        let vista = self.segunda.vista.clone();
        gtk::glib::idle_add_local_once(move || {
            vista.grab_focus();
            d.ir_a(l, c);
        });
    }

    pub(super) fn poner_en_segunda(self: &Rc<Self>, d: &Rc<Documento>) {
        if let Some(antes) = self.segunda.doc.borrow_mut().replace(d.clone()) {
            antes.poner_vista_activa(None);
        }
        self.segunda.vista.set_buffer(Some(&d.buf));
        self.segunda.titulo.set_text(&documento::titulo_ficha(d));
    }

    pub(super) fn cerrar_segunda(self: &Rc<Self>) {
        if let Some(d) = self.segunda.doc.borrow_mut().take() {
            d.poner_vista_activa(None);
        }
        self.segunda.vista.set_buffer(None::<&gtk::TextBuffer>);
        self.segunda.caja.set_visible(false);
        // El foco vuelve a la principal.
        let visible = self.pestanas.borrow().iter().find(|p| self.pila.visible_child().as_ref() == Some(p.doc.pagina.upcast_ref())).cloned();
        if let Some(p) = visible {
            self.mostrar(&p);
        }
    }

    /// Un documento se cierra: si estaba en la segunda vista, esta pasa a
    /// enseñar el actual (o se quita la división si no queda ninguno).
    pub(super) fn segunda_sin(self: &Rc<Self>, d: &Rc<Documento>) {
        if !self.segunda.es(d) {
            return;
        }
        let otro = self.pestanas.borrow().iter().find(|p| !Rc::ptr_eq(&p.doc, d)).map(|p| p.doc.clone());
        match otro {
            Some(o) => self.poner_en_segunda(&o),
            None => self.cerrar_segunda(),
        }
    }

    /// El título de la segunda vista sigue al del documento («●» si cambia).
    pub(super) fn pintar_segunda(&self, d: &Rc<Documento>) {
        if self.segunda.es(d) {
            self.segunda.titulo.set_text(&documento::titulo_ficha(d));
        }
    }

    fn menu_segunda(self: &Rc<Self>, boton: &gtk::Button) {
        let m = Menu::nuevo(boton);
        m.titulo("Ver en este lado");
        for p in self.pestanas.borrow().iter() {
            let (w, d) = (Rc::downgrade(self), p.doc.clone());
            let marca = if self.segunda.es(&p.doc) { "✓  " } else { "     " };
            m.opcion(&format!("{marca}{}", p.doc.nombre()), "", move || {
                if let Some(v) = w.upgrade() {
                    v.poner_en_segunda(&d);
                    v.segunda.vista.grab_focus();
                }
            });
        }
        m.abrir(boton.width() as f64 / 2.0, boton.height() as f64);
    }

    // ── Historial de saltos ──

    pub(super) fn lugar_actual(&self) -> Option<Lugar> {
        let p = self.actual.borrow().clone()?;
        let ruta = p.doc.ruta()?;
        let (linea, columna) = p.doc.posicion();
        Some(Lugar { ruta, linea, columna })
    }

    /// Antes de saltar a otro sitio: apuntar dónde estábamos.
    pub(super) fn apuntar_salto(&self) {
        let Some(l) = self.lugar_actual() else { return };
        let mut atras = self.atras.borrow_mut();
        if atras.last().is_some_and(|u| u.ruta == l.ruta && u.linea == l.linea) {
            return;
        }
        atras.push(l);
        if atras.len() > MAX_HISTORIAL {
            atras.remove(0);
        }
        self.adelante.borrow_mut().clear();
    }

    pub(super) fn ir_atras(self: &Rc<Self>) {
        self.moverse(true);
    }

    pub(super) fn ir_adelante(self: &Rc<Self>) {
        self.moverse(false);
    }

    fn moverse(self: &Rc<Self>, hacia_atras: bool) {
        let (de, a) = if hacia_atras { (&self.atras, &self.adelante) } else { (&self.adelante, &self.atras) };
        // Se saltan los sitios de archivos que ya no existen.
        let destino = loop {
            let Some(l) = de.borrow_mut().pop() else {
                self.avisar(if hacia_atras { "No hay más atrás." } else { "No hay más adelante." });
                return;
            };
            if l.ruta.is_file() {
                break l;
            }
        };
        if let Some(aqui) = self.lugar_actual() {
            a.borrow_mut().push(aqui);
        }
        self.abrir_con(destino.ruta, Some((destino.linea, destino.columna)), None, false);
    }
}
