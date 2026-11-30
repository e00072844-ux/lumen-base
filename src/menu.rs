//! Menús contextuales con el estilo de LUMEN (para las aplicaciones).

use gtk::prelude::*;
use gtk::{gdk, glib};

pub struct Menu {
    globo: gtk::Popover,
    lista: gtk::Box,
}

impl Menu {
    pub fn nuevo(padre: &impl IsA<gtk::Widget>) -> Self {
        let globo = gtk::Popover::new();
        globo.add_css_class("globo");
        globo.add_css_class("menu");
        globo.set_has_arrow(false);
        globo.set_halign(gtk::Align::Start);
        let lista = gtk::Box::new(gtk::Orientation::Vertical, 2);
        globo.set_child(Some(&lista));
        globo.set_parent(padre);
        globo.connect_closed(|g| {
            // Se suelta en el siguiente ciclo: GTK aún lo está usando en este.
            let g = g.clone();
            glib::idle_add_local_once(move || g.unparent());
        });
        Self { globo, lista }
    }

    /// Una opción; `atajo` se enseña a la derecha («Ctrl+C») o se deja vacío.
    pub fn opcion(&self, texto: &str, atajo: &str, hacer: impl Fn() + 'static) -> gtk::Button {
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 24);
        let t = gtk::Label::new(Some(texto));
        t.set_halign(gtk::Align::Start);
        t.set_hexpand(true);
        fila.append(&t);
        if !atajo.is_empty() {
            let a = gtk::Label::new(Some(atajo));
            a.add_css_class("tenue");
            fila.append(&a);
        }
        let b = gtk::Button::new();
        b.set_child(Some(&fila));
        b.add_css_class("plano");
        b.add_css_class("menu-opcion");
        // Débil: el botón cuelga del globo; si su manejador sujetara el globo,
        // ninguno se soltaría nunca, ni lo que guarden las opciones. En la
        // terminal eso dejaba vivo el panel entero tras usar el clic derecho:
        // al cerrarlo, su shell y lo que corría seguían en marcha (2026-11-25).
        let globo = self.globo.downgrade();
        b.connect_clicked(move |_| {
            if let Some(g) = globo.upgrade() {
                g.popdown();
            }
            hacer();
        });
        self.lista.append(&b);
        b
    }

    pub fn separador(&self) {
        // Nunca dos seguidos ni uno al principio.
        if self.lista.last_child().is_some_and(|u| !u.is::<gtk::Separator>()) {
            self.lista.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        }
    }

    pub fn titulo(&self, texto: &str) {
        let t = gtk::Label::new(Some(texto));
        t.add_css_class("menu-titulo");
        t.set_halign(gtk::Align::Start);
        self.lista.append(&t);
    }

    /// Lo abre en un punto del widget padre (coordenadas del clic).
    pub fn abrir(self, x: f64, y: f64) {
        if self.lista.last_child().is_some_and(|u| u.is::<gtk::Separator>())
            && let Some(u) = self.lista.last_child()
        {
            self.lista.remove(&u);
        }
        self.globo
            .set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        self.globo.popup();
    }
}
