//! Base común de los paneles flotantes (lanzador, centro de control, sesión).
//!
//! Cada panel es una capa a pantalla completa y transparente con una tarjeta
//! dentro: así un clic fuera de la tarjeta, o Escape, lo cierra.

use gtk::prelude::*;
use gtk::{gdk, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::Cell;
use std::rc::Rc;

const MS: u32 = 180;

#[derive(Clone)]
pub struct Panel {
    pub ventana: gtk::ApplicationWindow,
    revelador: gtk::Revealer,
    tarjeta: gtk::Widget,
    abierto: Rc<Cell<bool>>,
}

pub struct Opciones<'a> {
    pub nombre: &'a str,
    pub halign: gtk::Align,
    pub valign: gtk::Align,
    pub transicion: gtk::RevealerTransitionType,
    /// Oscurece el resto de la pantalla.
    pub velo: bool,
}

impl Panel {
    /// Cambia la alineación vertical de la tarjeta (p. ej. si la barra pasa abajo).
    pub fn alinear(&self, halign: gtk::Align, valign: gtk::Align) {
        self.revelador.set_halign(halign);
        self.revelador.set_valign(valign);
    }

    pub fn nuevo(app: &gtk::Application, op: Opciones, tarjeta: &impl IsA<gtk::Widget>) -> Self {
        let ventana = gtk::ApplicationWindow::new(app);
        ventana.init_layer_shell();
        ventana.set_namespace(Some(&format!("lumen-{}", op.nombre)));
        ventana.set_layer(Layer::Overlay);
        for borde in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            ventana.set_anchor(borde, true);
        }
        ventana.set_exclusive_zone(-1);
        ventana.set_keyboard_mode(KeyboardMode::Exclusive);
        ventana.add_css_class("panel");
        if op.velo {
            ventana.add_css_class("velo");
        }

        let revelador = gtk::Revealer::builder()
            .transition_type(op.transicion)
            .transition_duration(MS)
            .halign(op.halign)
            .valign(op.valign)
            .child(tarjeta)
            .build();
        ventana.set_child(Some(&revelador));

        let panel = Self {
            ventana,
            revelador,
            tarjeta: tarjeta.clone().upcast(),
            abierto: Rc::new(Cell::new(false)),
        };

        // Clic fuera de la tarjeta.
        let fuera = gtk::GestureClick::new();
        fuera.connect_pressed({
            let p = panel.clone();
            move |gesto, _, x, y| {
                // Los márgenes de la tarjeta cuentan como «fuera».
                let dentro = p
                    .tarjeta
                    .compute_bounds(&p.ventana)
                    .is_some_and(|r| r.contains_point(&gtk::graphene::Point::new(x as f32, y as f32)));
                if !dentro {
                    gesto.set_state(gtk::EventSequenceState::Claimed);
                    p.cerrar();
                }
            }
        });
        panel.ventana.add_controller(fuera);

        let teclas = gtk::EventControllerKey::new();
        teclas.set_propagation_phase(gtk::PropagationPhase::Capture);
        teclas.connect_key_pressed({
            let p = panel.clone();
            move |_, tecla, _, _| {
                if tecla == gdk::Key::Escape {
                    p.cerrar();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        panel.ventana.add_controller(teclas);
        panel
    }

    pub fn visible(&self) -> bool {
        self.abierto.get()
    }

    pub fn abrir(&self) {
        if self.abierto.replace(true) {
            return;
        }
        self.ventana.present();
        self.revelador.set_reveal_child(true);
    }

    pub fn cerrar(&self) {
        if !self.abierto.replace(false) {
            return;
        }
        self.revelador.set_reveal_child(false);
        let p = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(MS as u64 + 20), move || {
            // Puede haberse reabierto durante la animación.
            if !p.abierto.get() {
                p.ventana.set_visible(false);
            }
        });
    }

    /// Devuelve `true` si queda abierto.
    pub fn alternar(&self) -> bool {
        if self.visible() {
            self.cerrar();
        } else {
            self.abrir();
        }
        self.visible()
    }
}
