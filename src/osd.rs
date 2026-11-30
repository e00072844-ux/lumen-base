//! Indicador en pantalla al cambiar volumen o brillo.

use gtk::prelude::*;
use gtk::glib;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

pub struct Osd {
    ventana: gtk::ApplicationWindow,
    icono: gtk::Image,
    nivel: gtk::ProgressBar,
    cifra: gtk::Label,
    turno: Cell<u32>,
}

impl Osd {
    pub fn nuevo(app: &gtk::Application) -> Rc<Self> {
        let ventana = gtk::ApplicationWindow::new(app);
        ventana.init_layer_shell();
        ventana.set_namespace(Some("lumen-osd"));
        ventana.set_layer(Layer::Overlay);
        ventana.set_anchor(Edge::Bottom, true);
        ventana.set_margin(Edge::Bottom, 72);
        ventana.set_keyboard_mode(KeyboardMode::None);
        ventana.add_css_class("panel");

        let caja = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        caja.add_css_class("tarjeta");
        caja.add_css_class("osd");
        let icono = gtk::Image::new();
        icono.set_pixel_size(20);
        let nivel = gtk::ProgressBar::new();
        nivel.set_valign(gtk::Align::Center);
        nivel.set_size_request(190, -1);
        let cifra = gtk::Label::new(None);
        cifra.add_css_class("cifra");
        cifra.set_width_chars(4);
        cifra.set_xalign(1.0);
        caja.append(&icono);
        caja.append(&nivel);
        caja.append(&cifra);
        ventana.set_child(Some(&caja));

        Rc::new(Self {
            ventana,
            icono,
            nivel,
            cifra,
            turno: Cell::new(0),
        })
    }

    pub fn mostrar(self: &Rc<Self>, icono: &str, pct: u32) {
        self.icono.set_icon_name(Some(icono));
        self.nivel.set_fraction(pct.min(100) as f64 / 100.0);
        self.cifra.set_text(&format!("{pct}"));
        self.ventana.present();

        let turno = self.turno.get().wrapping_add(1);
        self.turno.set(turno);
        let yo = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(1400), move || {
            if let Some(yo) = yo.upgrade()
                && yo.turno.get() == turno
            {
                yo.ventana.set_visible(false);
            }
        });
    }
}
