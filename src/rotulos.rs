//! Rótulos sobre un dibujo: una capa transparente con etiquetas colocadas en
//! coordenadas del lienzo. Se pone encima de un `DrawingArea` con un
//! `gtk::Overlay`, y así el texto lo pinta GTK (con su tipografía y su
//! recorte con puntos suspensivos) en vez de dibujarlo a mano.

use gtk::pango;
use gtk::prelude::*;
use std::cell::RefCell;

pub struct Rotulos {
    pub capa: gtk::Fixed,
    etiquetas: RefCell<Vec<gtk::Label>>,
}

impl Rotulos {
    pub fn nuevo() -> Self {
        let capa = gtk::Fixed::new();
        // Los clics y el puntero son para el dibujo de debajo.
        capa.set_can_target(false);
        capa.set_overflow(gtk::Overflow::Hidden);
        Self {
            capa,
            etiquetas: RefCell::default(),
        }
    }

    /// Coloca un rótulo por elemento: (x, y, ancho, texto). Las etiquetas se
    /// reaprovechan de una vez para otra.
    pub fn poner(&self, rotulos: &[(f64, f64, f64, String)]) {
        let mut etiquetas = self.etiquetas.borrow_mut();
        while etiquetas.len() < rotulos.len() {
            let l = gtk::Label::new(None);
            l.add_css_class("rotulo");
            l.set_xalign(0.0);
            l.set_ellipsize(pango::EllipsizeMode::End);
            // Con esto su ancho natural es mínimo y manda el que se le pide.
            l.set_max_width_chars(1);
            self.capa.put(&l, 0.0, 0.0);
            etiquetas.push(l);
        }
        for (i, l) in etiquetas.iter().enumerate() {
            match rotulos.get(i) {
                Some((x, y, ancho, texto)) => {
                    l.set_text(texto);
                    l.set_size_request(ancho.max(1.0) as i32, -1);
                    self.capa.move_(l, *x, *y);
                    l.set_visible(true);
                }
                None => l.set_visible(false),
            }
        }
    }
}
