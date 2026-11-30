//! Ayuda de atajos (Ctrl+? o F1 en BIAcodigo, Ctrl+? en la terminal): todos
//! los de BIAcodigo y los de la terminal en una ventana, con buscador. Las
//! listas se sacan de los manejadores de teclas (`biacodigo/mod.rs`,
//! `terminal/mod.rs`, `terminal/editor.rs`): si se cambia un atajo allí, aquí.

use gtk::prelude::*;
use gtk::{gdk, glib};

/// (grupo, [(teclas, qué hace)]).
type Seccion = (&'static str, &'static [(&'static str, &'static str)]);

pub const TERMINAL: &[Seccion] = &[
    (
        "Ventanas, pestañas y paneles",
        &[
            ("Ctrl+Mayús+T", "Pestaña nueva"),
            ("Ctrl+Mayús+N", "Ventana nueva"),
            ("Ctrl+Mayús+D", "Dividir: un panel al lado del otro"),
            ("Ctrl+Mayús+E", "Dividir: un panel encima del otro"),
            ("Ctrl+Mayús+W", "Cerrar el panel (pregunta si hay algo en marcha)"),
            ("Alt+flechas", "Pasar de un panel a otro"),
            ("Ctrl+Tab · Ctrl+AvPág", "Pestaña siguiente"),
            ("Ctrl+Mayús+Tab · Ctrl+RePág", "Pestaña anterior"),
            ("Ctrl++ · Ctrl+− · Ctrl+0", "Letra más grande, más pequeña, normal"),
        ],
    ),
    (
        "Texto y bloques",
        &[
            ("Ctrl+Mayús+C · Ctrl+Mayús+V", "Copiar · pegar"),
            ("Ctrl+Mayús+A", "Seleccionar todo"),
            ("Ctrl+Mayús+F", "Buscar en la salida"),
            ("Ctrl+Mayús+↑ · Ctrl+Mayús+↓", "Orden anterior · siguiente (bloques)"),
        ],
    ),
    (
        "Herramientas",
        &[
            ("Ctrl+Mayús+P", "Paleta: órdenes guardadas, temas, carpetas…"),
            ("Ctrl+Mayús+B", "Barra lateral (archivos, historial, guardadas)"),
            ("Ctrl+Mayús+I", "Quitar o poner el editor de órdenes"),
            ("Ctrl+?", "Esta ayuda"),
        ],
    ),
    (
        "Editor de órdenes",
        &[
            ("Intro", "Ejecutar"),
            ("Mayús+Intro", "Otra línea"),
            ("Tab", "Completar (con varias, lista)"),
            ("→ · Fin", "Aceptar la sugerencia gris"),
            ("↑ · ↓", "Órdenes anteriores"),
            ("Ctrl+R", "Buscar en el historial"),
            ("Ctrl+A · Ctrl+E", "Al principio · al final"),
            ("Ctrl+U · Ctrl+K · Ctrl+W", "Borrar hasta el principio · hasta el final · la palabra"),
            ("Ctrl+L", "Limpiar la pantalla"),
        ],
    ),
];

/// ¿Es la tecla de la ayuda? Ctrl+? (en el teclado español, Ctrl+Mayús+')
/// y, si `f1`, también F1.
pub fn es_ayuda(tecla: gdk::Key, mods: gdk::ModifierType, f1: bool) -> bool {
    let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
    (ctrl && matches!(tecla, gdk::Key::question | gdk::Key::questiondown)) || (f1 && !ctrl && tecla == gdk::Key::F1)
}

/// Abre la ventana de ayuda. `primero`: la parte que sale arriba
/// ("biacodigo" o "terminal"); la otra va después.
pub fn mostrar(padre: &impl IsA<gtk::Window>, primero: &str) {
    let win = gtk::Window::builder()
        .title("Atajos de teclado")
        .transient_for(padre)
        .modal(true)
        .default_width(620)
        .default_height(720)
        .build();
    win.add_css_class("atajos");
    let caja = gtk::Box::new(gtk::Orientation::Vertical, 8);
    caja.set_margin_top(14);
    caja.set_margin_bottom(14);
    caja.set_margin_start(16);
    caja.set_margin_end(16);
    let buscar = gtk::SearchEntry::new();
    buscar.set_placeholder_text(Some("Buscar un atajo («guardar», «F5», «git»…)"));
    caja.append(&buscar);
    let lista = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let rollo = gtk::ScrolledWindow::builder().child(&lista).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
    caja.append(&rollo);
    win.set_child(Some(&caja));

    let _ = primero;
    let partes: [(&str, &[Seccion]); 1] = [("Terminal", TERMINAL)];
    let pintar = {
        let lista = lista.clone();
        move |filtro: &str| {
            while let Some(h) = lista.first_child() {
                lista.remove(&h);
            }
            let f = filtro.trim().to_lowercase();
            let mut alguno = false;
            for (programa, secciones) in partes {
                let mut titulo_puesto = false;
                for (grupo, filas) in secciones {
                    let vale: Vec<_> = filas
                        .iter()
                        .filter(|(t, q)| f.is_empty() || t.to_lowercase().contains(&f) || q.to_lowercase().contains(&f) || grupo.to_lowercase().contains(&f))
                        .collect();
                    if vale.is_empty() {
                        continue;
                    }
                    alguno = true;
                    if !titulo_puesto {
                        let l = gtk::Label::new(Some(programa));
                        l.add_css_class("atajos-programa");
                        l.set_xalign(0.0);
                        lista.append(&l);
                        titulo_puesto = true;
                    }
                    let g = gtk::Label::new(Some(grupo));
                    g.add_css_class("atajos-grupo");
                    g.set_xalign(0.0);
                    lista.append(&g);
                    for (teclas, que) in vale {
                        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                        fila.add_css_class("atajos-fila");
                        let t = gtk::Label::new(Some(teclas));
                        t.add_css_class("atajos-teclas");
                        t.set_xalign(0.0);
                        t.set_width_chars(31);
                        t.set_max_width_chars(31);
                        t.set_wrap(true);
                        let q = gtk::Label::new(Some(que));
                        q.set_xalign(0.0);
                        q.set_wrap(true);
                        q.set_hexpand(true);
                        fila.append(&t);
                        fila.append(&q);
                        lista.append(&fila);
                    }
                }
            }
            if !alguno {
                let l = gtk::Label::new(Some("Ningún atajo con eso."));
                l.add_css_class("tenue");
                l.set_margin_top(20);
                lista.append(&l);
            }
        }
    };
    pintar("");
    buscar.connect_search_changed(move |b| pintar(&b.text()));
    // Escape cierra (también con el foco en el buscador).
    let teclas = gtk::EventControllerKey::new();
    teclas.set_propagation_phase(gtk::PropagationPhase::Capture);
    teclas.connect_key_pressed({
        let w = win.downgrade();
        move |_, tecla, _, mods| {
            if tecla == gdk::Key::Escape || es_ayuda(tecla, mods, true) {
                if let Some(w) = w.upgrade() {
                    w.close();
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        }
    });
    win.add_controller(teclas);
    win.present();
    buscar.grab_focus();
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn la_tecla_de_la_ayuda() {
        let ctrl = gdk::ModifierType::CONTROL_MASK | gdk::ModifierType::SHIFT_MASK;
        assert!(es_ayuda(gdk::Key::question, ctrl, false));
        assert!(es_ayuda(gdk::Key::F1, gdk::ModifierType::empty(), true));
        assert!(!es_ayuda(gdk::Key::F1, gdk::ModifierType::empty(), false), "en la terminal F1 es del programa");
        assert!(!es_ayuda(gdk::Key::question, gdk::ModifierType::SHIFT_MASK, true), "«?» a secas se escribe");
    }

    #[test]
    fn todo_tiene_teclas_y_explicacion() {
        for (_, filas) in TERMINAL.iter() {
            assert!(!filas.is_empty());
            for (t, q) in *filas {
                assert!(!t.is_empty() && !q.is_empty());
            }
        }
    }
}
