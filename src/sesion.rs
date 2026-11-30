//! Menú de sesión: bloquear, suspender, salir, reiniciar, apagar.

use crate::panel::{Opciones, Panel};
use crate::{niri, sistema};
use gtk::prelude::*;
use std::rc::Rc;

pub struct Sesion {
    panel: Panel,
    primero: gtk::Button,
}

pub fn bloquear() {
    crate::bloqueo::bloquear();
}

impl Sesion {
    pub fn nuevo(app: &gtk::Application) -> Rc<Self> {
        let tarjeta = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        tarjeta.add_css_class("tarjeta");
        tarjeta.add_css_class("sesion");

        let panel = Panel::nuevo(
            app,
            Opciones {
                nombre: "sesion",
                halign: gtk::Align::Center,
                valign: gtk::Align::Center,
                transicion: gtk::RevealerTransitionType::Crossfade,
                velo: true,
            },
            &tarjeta,
        );

        let acciones: [(&str, &str, fn()); 5] = [
            ("system-lock-screen-symbolic", "Bloquear", bloquear),
            ("weather-clear-night-symbolic", "Suspender", || {
                bloquear();
                sistema::lanzar(&format!("sleep 1; {}", sistema::orden_energia("suspend")));
            }),
            ("system-log-out-symbolic", "Salir", niri::salir),
            ("system-reboot-symbolic", "Reiniciar", || {
                sistema::lanzar(&sistema::orden_energia("reboot"))
            }),
            ("system-shutdown-symbolic", "Apagar", || {
                sistema::lanzar(&sistema::orden_energia("poweroff"))
            }),
        ];
        let mut primero = None;
        for (icono, nombre, hacer) in acciones {
            let b = gtk::Button::new();
            b.add_css_class("accion");
            if nombre == "Apagar" {
                b.add_css_class("peligro");
            }
            let col = gtk::Box::new(gtk::Orientation::Vertical, 10);
            col.set_valign(gtk::Align::Center);
            let img = gtk::Image::from_icon_name(icono);
            img.set_pixel_size(28);
            col.append(&img);
            col.append(&gtk::Label::new(Some(nombre)));
            b.set_child(Some(&col));
            b.connect_clicked({
                let panel = panel.clone();
                move |_| {
                    panel.cerrar();
                    hacer();
                }
            });
            tarjeta.append(&b);
            primero.get_or_insert(b);
        }

        Rc::new(Self {
            panel,
            primero: primero.unwrap(),
        })
    }

    pub fn alternar(&self) {
        if self.panel.alternar() {
            self.primero.grab_focus();
        }
    }
}
