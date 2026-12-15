//! Herramienta para comprobar que las apps caben en media pantalla.
//!
//! `LUMEN_MEDIR=1 lumen pulso` abre la app, espera a que se monte y escribe el
//! ancho mínimo de cada ventana; con `LUMEN_MEDIR=arbol`, también las piezas
//! que piden más ancho que `LUMEN_MEDIR_UMBRAL` (por defecto 300). Luego sale.
//! Con `LUMEN_MEDIR_FOTO=carpeta` abre las ventanas con `LUMEN_MEDIR_ANCHO`
//! (por defecto 600) y guarda en la carpeta una imagen de cada una.
//! La usa `herramientas/medir-anchos.sh`, que la corre en un servidor
//! gráfico invisible (broadway).

use gtk::glib;
use gtk::prelude::*;
use std::time::Duration;

pub fn preparar() {
    let Some(modo) = std::env::var_os("LUMEN_MEDIR") else { return };
    let arbol = modo == "arbol";
    let umbral: i32 = std::env::var("LUMEN_MEDIR_UMBRAL")
        .ok()
        .and_then(|u| u.parse().ok())
        .unwrap_or(300);
    let foto = std::env::var("LUMEN_MEDIR_FOTO").ok().filter(|f| !f.is_empty());
    if foto.is_some() {
        let ancho: i32 = std::env::var("LUMEN_MEDIR_ANCHO")
            .ok()
            .and_then(|a| a.parse().ok())
            .unwrap_or(600);
        // Cada ventana nueva se abre con ese ancho (la app pone el suyo antes).
        // Para vigilarlas hace falta GTK ya arrancado (la app lo vuelve a
        // arrancar después, sin problema).
        if gtk::init().is_err() {
            return;
        }
        let ventanas = gtk::Window::toplevels();
        ventanas.connect_items_changed(move |lista, pos, _, nuevas| {
            for i in pos..pos + nuevas {
                if let Some(v) = lista.item(i).and_downcast::<gtk::Window>() {
                    v.connect_realize(move |v| v.set_default_size(ancho, 800));
                }
            }
        });
        // Que la lista viva mientras dure la app.
        std::mem::forget(ventanas);
    }
    glib::timeout_add_local_once(Duration::from_secs(3), move || {
        for w in gtk::Window::list_toplevels() {
            let Ok(v) = w.downcast::<gtk::Window>() else { continue };
            if !v.is_visible() {
                continue;
            }
            let (min, nat, _, _) = v.measure(gtk::Orientation::Horizontal, -1);
            let titulo = v.title().map(|t| t.to_string()).unwrap_or_default();
            println!("VENTANA\t{min}\t{nat}\t{titulo}");
            if let Some(carpeta) = &foto {
                let nombre: String = titulo.chars().map(|c| if c.is_alphanumeric() { c } else { '-' }).collect();
                guardar_foto(&v, &format!("{carpeta}/{nombre}-{}x{}.png", v.width(), v.height()));
            }
            if arbol {
                piezas(v.upcast_ref(), 1, umbral);
            }
        }
        std::process::exit(0);
    });
}

fn piezas(w: &gtk::Widget, nivel: usize, umbral: i32) {
    let mut hijo = w.first_child();
    while let Some(h) = hijo {
        if h.is_visible() {
            let (min, _, _, _) = h.measure(gtk::Orientation::Horizontal, -1);
            if min >= umbral {
                let texto = h
                    .downcast_ref::<gtk::Label>()
                    .map(|l| format!(" «{}»", l.label()))
                    .unwrap_or_default();
                let clases = h.css_classes().join(".");
                println!(
                    "{}{min}\t{}{}{}",
                    "  ".repeat(nivel),
                    h.type_().name(),
                    if clases.is_empty() { String::new() } else { format!(" .{clases}") },
                    texto
                );
                piezas(&h, nivel + 1, umbral);
            }
        }
        hijo = h.next_sibling();
    }
}

fn guardar_foto(v: &gtk::Window, ruta: &str) {
    let (w, h) = (v.width(), v.height());
    let pintura = gtk::WidgetPaintable::new(Some(v));
    let foto = gtk::Snapshot::new();
    pintura.snapshot(&foto, w as f64, h as f64);
    let (Some(nodo), Some(nativa)) = (foto.to_node(), v.native()) else { return };
    let Some(pintor) = nativa.renderer() else { return };
    let textura = pintor.render_texture(&nodo, None);
    match textura.save_to_png(ruta) {
        Ok(()) => println!("FOTO\t{ruta}"),
        Err(e) => println!("FOTO\tno se pudo guardar {ruta}: {e}"),
    }
}
