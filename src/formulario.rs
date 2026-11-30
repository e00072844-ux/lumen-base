//! Ventana de formulario (sacada de Discos): campos, un renglón de error y Cancelar / Aceptar.

use gtk::prelude::*;
use gtk::{gdk, glib};

fn boton(texto: &str, clase_css: &str, ayuda: &str) -> gtk::Button {
    let b = gtk::Button::with_label(texto);
    b.add_css_class("ajustes-boton");
    if !clase_css.is_empty() {
        b.add_css_class(clase_css);
    }
    if !ayuda.is_empty() {
        b.set_tooltip_text(Some(ayuda));
    }
    b
}

/// Ventana de formulario: campos, un renglón de error y Cancelar / Aceptar.
pub struct Dialogo {
    pub ventana: gtk::Window,
    pub caja: gtk::Box,
    pub error: gtk::Label,
    pub aceptar: gtk::Button,
    rx: async_channel::Receiver<bool>,
}

impl Dialogo {
    pub fn nuevo(padre: &gtk::ApplicationWindow, titulo_txt: &str, explicacion: &str, aceptar: &str, peligro: bool) -> Self {
        let ventana = gtk::Window::builder()
            .transient_for(padre)
            .modal(true)
            .resizable(false)
            .title(titulo_txt)
            .build();
        ventana.add_css_class("dialogo");
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 10);
        caja.add_css_class("dialogo-caja");
        caja.set_size_request(460, -1);
        let t = gtk::Label::new(Some(titulo_txt));
        t.add_css_class("subtitulo");
        t.set_xalign(0.0);
        caja.append(&t);
        if !explicacion.is_empty() {
            caja.append(&Self::texto(explicacion, ""));
        }
        ventana.set_child(Some(&caja));
        let error = Self::texto("", "aviso-texto");
        let aceptar = boton(aceptar, if peligro { "peligroso" } else { "destacado" }, "");
        let (tx, rx) = async_channel::bounded(1);
        aceptar.connect_clicked({
            let tx = tx.clone();
            move |_| {
                let _ = tx.try_send(true);
            }
        });
        ventana.connect_close_request({
            let tx = tx.clone();
            move |_| {
                let _ = tx.try_send(false);
                glib::Propagation::Proceed
            }
        });
        let teclas = gtk::EventControllerKey::new();
        teclas.connect_key_pressed({
            let tx = tx.clone();
            move |_, tecla, _, _| {
                if tecla == gdk::Key::Escape {
                    let _ = tx.try_send(false);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        ventana.add_controller(teclas);
        ventana.set_default_widget(Some(&aceptar));
        // El botón «Cancelar» se crea en `esperar`, al cerrar el formulario.
        std::mem::forget(tx);
        Self {
            ventana,
            caja,
            error,
            aceptar,
            rx,
        }
    }

    pub fn texto(texto: &str, clase_css: &str) -> gtk::Label {
        let l = gtk::Label::new(Some(texto));
        l.add_css_class(if clase_css.is_empty() { "tenue" } else { clase_css });
        l.set_xalign(0.0);
        l.set_wrap(true);
        l.set_max_width_chars(52);
        l
    }

    pub fn entrada(sugerencia: &str) -> gtk::Entry {
        let e = gtk::Entry::new();
        e.add_css_class("dialogo-entrada");
        e.set_placeholder_text(Some(sugerencia));
        e.set_activates_default(true);
        e.set_hexpand(true);
        e
    }

    /// Añade una fila «nombre: control».
    pub fn fila(&self, nombre: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
        let f = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let l = gtk::Label::new(Some(nombre));
        l.set_xalign(0.0);
        l.set_width_chars(11);
        l.set_valign(gtk::Align::Center);
        f.append(&l);
        f.append(control);
        self.caja.append(&f);
        f
    }

    /// El error (vacío = todo bien) decide si se puede aceptar.
    pub fn validar(&self, error: Option<String>, listo: bool) {
        self.error.set_text(error.as_deref().unwrap_or(""));
        self.aceptar.set_sensitive(error.is_none() && listo);
    }

    /// Enseña la ventana y espera. `true` si se aceptó.
    pub async fn esperar(&self) -> bool {
        self.caja.append(&self.error);
        let pie = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        pie.set_halign(gtk::Align::End);
        pie.set_margin_top(4);
        let cancelar = boton("Cancelar", "", "");
        cancelar.connect_clicked({
            let ventana = self.ventana.clone();
            move |_| ventana.close()
        });
        pie.append(&cancelar);
        pie.append(&self.aceptar);
        self.caja.append(&pie);
        self.ventana.present();
        let aceptado = self.rx.recv().await.unwrap_or(false);
        self.ventana.destroy();
        aceptado
    }
}
