//! Diálogos sencillos para las aplicaciones: una pregunta con botones y una
//! petición de texto. Se usan con `await` desde un futuro de la interfaz.

use gtk::prelude::*;
use gtk::{gdk, glib};

#[derive(Clone, Copy, PartialEq)]
pub enum Tono {
    Normal,
    /// La opción recomendada (color de acento).
    Destacado,
    /// Algo que no se puede deshacer.
    Peligro,
}

fn base(padre: &impl IsA<gtk::Window>, titulo: &str) -> (gtk::Window, gtk::Box) {
    let ventana = gtk::Window::builder()
        .transient_for(padre)
        .modal(true)
        .resizable(false)
        .title(titulo)
        .build();
    ventana.add_css_class("dialogo");
    let caja = gtk::Box::new(gtk::Orientation::Vertical, 12);
    caja.add_css_class("dialogo-caja");
    let t = gtk::Label::new(Some(titulo));
    t.add_css_class("subtitulo");
    t.set_halign(gtk::Align::Start);
    t.set_wrap(true);
    t.set_xalign(0.0);
    caja.append(&t);
    ventana.set_child(Some(&caja));
    (ventana, caja)
}

fn boton(texto: &str, tono: Tono) -> gtk::Button {
    let b = gtk::Button::with_label(texto);
    b.add_css_class("ajustes-boton");
    match tono {
        Tono::Destacado => b.add_css_class("destacado"),
        Tono::Peligro => b.add_css_class("peligroso"),
        Tono::Normal => {}
    }
    b
}

/// Pregunta con varios botones. Devuelve el índice del pulsado (None si se
/// cerró o se pulsó Escape) y el estado de la casilla, si se pidió una.
pub async fn preguntar(
    padre: &impl IsA<gtk::Window>,
    titulo: &str,
    texto: &str,
    botones: &[(&str, Tono)],
    casilla: Option<&str>,
) -> (Option<usize>, bool) {
    let (ventana, caja) = base(padre, titulo);
    if !texto.is_empty() {
        let cuerpo = gtk::Label::new(Some(texto));
        cuerpo.set_wrap(true);
        cuerpo.set_xalign(0.0);
        cuerpo.set_max_width_chars(46);
        cuerpo.add_css_class("tenue");
        caja.append(&cuerpo);
    }
    let marca = casilla.map(|texto| {
        let m = gtk::CheckButton::with_label(texto);
        m.add_css_class("dialogo-casilla");
        caja.append(&m);
        m
    });
    let fila = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    fila.set_halign(gtk::Align::End);
    fila.set_margin_top(6);
    caja.append(&fila);

    let (tx, rx) = async_channel::bounded::<Option<usize>>(1);
    for (i, (texto, tono)) in botones.iter().enumerate() {
        let b = boton(texto, *tono);
        let tx = tx.clone();
        b.connect_clicked(move |_| {
            let _ = tx.try_send(Some(i));
        });
        fila.append(&b);
        if *tono == Tono::Destacado {
            ventana.set_default_widget(Some(&b));
            b.grab_focus();
        }
    }
    al_cerrar(&ventana, tx);
    ventana.present();
    let elegido = rx.recv().await.ok().flatten();
    let marcada = marca.is_some_and(|m| m.is_active());
    ventana.destroy();
    (elegido, marcada)
}

/// Pide un texto (un nombre). `hasta` es cuántos caracteres dejar
/// seleccionados al abrir: el nombre sin la extensión, para sobrescribirlo.
pub async fn pedir_texto(
    padre: &impl IsA<gtk::Window>,
    titulo: &str,
    aceptar: &str,
    inicial: &str,
    hasta: usize,
) -> Option<String> {
    let (ventana, caja) = base(padre, titulo);
    let entrada = gtk::Entry::new();
    entrada.add_css_class("dialogo-entrada");
    entrada.set_text(inicial);
    entrada.set_width_chars(34);
    entrada.set_activates_default(true);
    caja.append(&entrada);
    let fila = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    fila.set_halign(gtk::Align::End);
    fila.set_margin_top(6);
    let cancelar = boton("Cancelar", Tono::Normal);
    let ok = boton(aceptar, Tono::Destacado);
    fila.append(&cancelar);
    fila.append(&ok);
    caja.append(&fila);
    ventana.set_default_widget(Some(&ok));

    let (tx, rx) = async_channel::bounded::<Option<usize>>(1);
    ok.connect_clicked({
        let tx = tx.clone();
        move |_| {
            let _ = tx.try_send(Some(0));
        }
    });
    cancelar.connect_clicked({
        let tx = tx.clone();
        move |_| {
            let _ = tx.try_send(None);
        }
    });
    // Sin nombre no hay nada que aceptar.
    ok.set_sensitive(!inicial.trim().is_empty());
    entrada.connect_changed({
        let ok = ok.clone();
        move |e| ok.set_sensitive(!e.text().trim().is_empty())
    });
    al_cerrar(&ventana, tx);
    ventana.present();
    entrada.grab_focus();
    entrada.select_region(0, hasta.min(inicial.chars().count()) as i32);
    let aceptado = rx.recv().await.ok().flatten().is_some();
    let texto = entrada.text().trim().to_string();
    ventana.destroy();
    (aceptado && !texto.is_empty()).then_some(texto)
}

/// Cerrar la ventana o pulsar Escape equivale a no elegir nada.
fn al_cerrar(ventana: &gtk::Window, tx: async_channel::Sender<Option<usize>>) {
    ventana.connect_close_request({
        let tx = tx.clone();
        move |_| {
            let _ = tx.try_send(None);
            glib::Propagation::Proceed
        }
    });
    let teclas = gtk::EventControllerKey::new();
    teclas.connect_key_pressed(move |_, tecla, _, _| {
        if tecla == gdk::Key::Escape {
            let _ = tx.try_send(None);
            return glib::Propagation::Stop;
        }
        glib::Propagation::Proceed
    });
    ventana.add_controller(teclas);
}
