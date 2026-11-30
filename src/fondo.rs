//! Fondo de pantalla: la imagen elegida (su ruta se guarda en
//! ~/.config/lumen/fondo) o, si no hay ninguna, un degradado propio.

use gtk::gdk;
use gtk::prelude::*;
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::path::{Path, PathBuf};

thread_local! {
    /// Una ventana de fondo por monitor.
    static VENTANAS: RefCell<Vec<gtk::ApplicationWindow>> = const { RefCell::new(Vec::new()) };
}

pub const EXTENSIONES: [&str; 4] = ["jpg", "jpeg", "png", "webp"];

pub fn dir_config() -> PathBuf {
    let base = std::env::var("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".config"));
    base.join("lumen")
}

pub fn imagen() -> Option<PathBuf> {
    if let Ok(texto) = std::fs::read_to_string(dir_config().join("fondo")) {
        let ruta = PathBuf::from(texto.trim());
        // Un archivo vacío significa «degradado», elegido a propósito.
        return (ruta.is_file()).then_some(ruta);
    }
    EXTENSIONES
        .iter()
        .map(|ext| dir_config().join(format!("fondo.{ext}")))
        .find(|p| p.exists())
}

fn pintar(ventana: &gtk::ApplicationWindow, ruta: Option<&Path>) {
    match ruta {
        Some(ruta) => {
            let foto = gtk::Picture::for_filename(ruta);
            foto.set_content_fit(gtk::ContentFit::Cover);
            foto.set_can_shrink(true);
            ventana.set_child(Some(&foto));
        }
        None => ventana.set_child(gtk::Widget::NONE),
    }
}

/// ¿Se puede usar este archivo como fondo? (por su extensión)
pub fn es_imagen(ruta: &Path) -> bool {
    ruta.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTENSIONES.contains(&e.to_lowercase().as_str()))
}

/// Guarda la elección (None = degradado) sin pintarla. La imagen se queda
/// donde esté: solo se apunta su ruta, no se copia.
pub fn guardar(ruta: Option<&Path>) -> bool {
    let dir = dir_config();
    let _ = std::fs::create_dir_all(&dir);
    let texto = ruta.map(|r| r.to_string_lossy().into_owned()).unwrap_or_default();
    match std::fs::write(dir.join("fondo"), texto) {
        Ok(()) => true,
        Err(e) => {
            eprintln!("lumen: no pude guardar el fondo: {e}");
            false
        }
    }
}

/// Vuelve a pintar todos los monitores con lo guardado (orden «fondo-recargar»).
pub fn repintar() {
    let ruta = imagen();
    VENTANAS.with(|v| {
        for ventana in v.borrow().iter() {
            pintar(ventana, ruta.as_deref());
        }
    });
}

/// Guarda la elección (None = degradado) y la aplica en todos los monitores.
pub fn cambiar(ruta: Option<&Path>) {
    guardar(ruta);
    VENTANAS.with(|v| {
        for ventana in v.borrow().iter() {
            pintar(ventana, ruta);
        }
    });
}

pub fn montar(app: &gtk::Application, monitor: &gdk::Monitor) -> gtk::ApplicationWindow {
    let ventana = gtk::ApplicationWindow::new(app);
    ventana.init_layer_shell();
    ventana.set_namespace(Some("lumen-fondo"));
    ventana.set_layer(Layer::Background);
    ventana.set_monitor(Some(monitor));
    for borde in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        ventana.set_anchor(borde, true);
    }
    ventana.set_exclusive_zone(-1);
    ventana.set_keyboard_mode(KeyboardMode::None);
    ventana.add_css_class("fondo");
    pintar(&ventana, imagen().as_deref());
    ventana.present();
    VENTANAS.with(|v| v.borrow_mut().push(ventana.clone()));
    ventana
}

/// Cierra el fondo de un monitor que se desconectó.
pub fn desmontar(ventana: &gtk::ApplicationWindow) {
    VENTANAS.with(|v| v.borrow_mut().retain(|x| x != ventana));
    ventana.destroy();
}
