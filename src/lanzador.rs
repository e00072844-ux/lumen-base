//! Lanzador de aplicaciones: rejilla de iconos a pantalla completa con
//! buscador. Se escribe y Enter abre la primera; las flechas recorren la rejilla.

use crate::panel::{Opciones, Panel};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::RefCell;
use std::rc::Rc;

const COLUMNAS: i32 = 6;
const ICONO: i32 = 72;

pub struct Lanzador {
    panel: Panel,
    buscador: gtk::SearchEntry,
    rejilla: gtk::FlowBox,
    rollo: gtk::ScrolledWindow,
    vacio: gtk::Label,
    /// Tarjeta de la calculadora y su resultado ya escrito.
    calculo: gtk::Button,
    resultado: gtk::Label,
    cuenta: gtk::Label,
    valor: RefCell<Option<String>>,
    apps: RefCell<Vec<gio::AppInfo>>,
    /// Aplicaciones de las casillas visibles, en el mismo orden.
    visibles: RefCell<Vec<gio::AppInfo>>,
}

impl Lanzador {
    pub fn nuevo(app: &gtk::Application) -> Rc<Self> {
        let columna = gtk::Box::new(gtk::Orientation::Vertical, 22);
        columna.add_css_class("lanzador");
        columna.set_margin_top(76);
        columna.set_margin_bottom(48);

        let buscador = gtk::SearchEntry::new();
        buscador.set_placeholder_text(Some("Buscar aplicaciones…"));
        buscador.set_search_delay(0);
        buscador.set_size_request(440, -1);
        buscador.set_halign(gtk::Align::Center);
        columna.append(&buscador);

        // Calculadora: aparece cuando lo escrito es una cuenta.
        let cuenta = gtk::Label::new(None);
        cuenta.add_css_class("tenue");
        cuenta.set_ellipsize(pango::EllipsizeMode::Start);
        cuenta.set_xalign(0.0);
        let resultado = gtk::Label::new(None);
        resultado.add_css_class("calculo-resultado");
        resultado.set_ellipsize(pango::EllipsizeMode::End);
        resultado.set_xalign(0.0);
        resultado.set_selectable(false);
        let pista = gtk::Label::new(Some("Enter copia"));
        pista.add_css_class("tenue");
        pista.add_css_class("calculo-pista");
        let textos = gtk::Box::new(gtk::Orientation::Vertical, 2);
        textos.set_hexpand(true);
        textos.append(&cuenta);
        textos.append(&resultado);
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let icono = gtk::Image::from_icon_name("accessories-calculator-symbolic");
        icono.set_pixel_size(28);
        fila.append(&icono);
        fila.append(&textos);
        fila.append(&pista);
        let calculo = gtk::Button::builder()
            .child(&fila)
            .halign(gtk::Align::Center)
            .focusable(false)
            .visible(false)
            .build();
        calculo.set_size_request(440, -1);
        calculo.add_css_class("calculo");
        columna.append(&calculo);

        let rejilla = gtk::FlowBox::new();
        rejilla.set_homogeneous(true);
        rejilla.set_min_children_per_line(COLUMNAS as u32);
        rejilla.set_max_children_per_line(COLUMNAS as u32);
        rejilla.set_selection_mode(gtk::SelectionMode::Single);
        rejilla.set_activate_on_single_click(true);
        rejilla.set_row_spacing(6);
        rejilla.set_column_spacing(6);
        rejilla.set_valign(gtk::Align::Start);
        // El foco se queda siempre en el buscador.
        rejilla.set_focusable(false);
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&rejilla)
            .build();
        columna.append(&rollo);
        let vacio = gtk::Label::new(Some("Ninguna aplicación coincide"));
        vacio.add_css_class("tenue");
        vacio.set_visible(false);
        vacio.set_vexpand(true);
        vacio.set_valign(gtk::Align::Start);
        columna.append(&vacio);

        let panel = Panel::nuevo(
            app,
            Opciones {
                nombre: "lanzador",
                halign: gtk::Align::Center,
                valign: gtk::Align::Fill,
                transicion: gtk::RevealerTransitionType::Crossfade,
                velo: true,
            },
            &columna,
        );

        let yo = Rc::new(Self {
            panel,
            buscador,
            rejilla,
            rollo,
            vacio,
            calculo,
            resultado,
            cuenta,
            valor: RefCell::default(),
            apps: RefCell::default(),
            visibles: RefCell::default(),
        });

        yo.buscador.connect_search_changed({
            let yo = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = yo.upgrade() {
                    yo.filtrar();
                }
            }
        });
        yo.buscador.connect_activate({
            let yo = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = yo.upgrade() {
                    if yo.valor.borrow().is_some() {
                        yo.copiar_resultado();
                    } else {
                        yo.lanzar(yo.elegida().unwrap_or(0));
                    }
                }
            }
        });
        yo.calculo.connect_clicked({
            let yo = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = yo.upgrade() {
                    yo.copiar_resultado();
                }
            }
        });
        yo.rejilla.connect_child_activated({
            let yo = Rc::downgrade(&yo);
            move |_, casilla| {
                if let Some(yo) = yo.upgrade() {
                    yo.lanzar(casilla.index());
                }
            }
        });

        // Las flechas mueven la selección sin sacar el cursor del buscador.
        let teclas = gtk::EventControllerKey::new();
        teclas.set_propagation_phase(gtk::PropagationPhase::Capture);
        teclas.connect_key_pressed({
            let yo = Rc::downgrade(&yo);
            move |_, tecla, _, _| {
                let Some(yo) = yo.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let paso = match tecla {
                    gdk::Key::Down => COLUMNAS,
                    gdk::Key::Up => -COLUMNAS,
                    // Con texto escrito, izquierda y derecha son para editarlo.
                    gdk::Key::Right if yo.buscador.text().is_empty() => 1,
                    gdk::Key::Left if yo.buscador.text().is_empty() => -1,
                    gdk::Key::Tab => 1,
                    gdk::Key::ISO_Left_Tab => -1,
                    _ => return glib::Propagation::Proceed,
                };
                let total = yo.visibles.borrow().len() as i32;
                if total > 0 {
                    let actual = yo.elegida().unwrap_or(0);
                    let destino = actual + paso;
                    // En el borde no salta de fila: se queda donde está.
                    if (0..total).contains(&destino) {
                        yo.elegir(destino);
                    }
                }
                glib::Propagation::Stop
            }
        });
        yo.buscador.add_controller(teclas);
        yo
    }

    pub fn alternar(&self) {
        if self.panel.visible() {
            self.panel.cerrar();
            return;
        }
        // Se relee cada vez: así aparecen las apps recién instaladas.
        let mut apps: Vec<_> = gio::AppInfo::all()
            .into_iter()
            .filter(|a| a.should_show())
            .collect();
        apps.sort_by_key(|a| a.display_name().to_lowercase());
        *self.apps.borrow_mut() = apps;
        self.buscador.set_text("");
        self.filtrar();
        self.panel.abrir();
        self.buscador.grab_focus();
    }

    fn elegida(&self) -> Option<i32> {
        self.rejilla.selected_children().first().map(|c| c.index())
    }

    fn elegir(&self, i: i32) {
        let Some(casilla) = self.rejilla.child_at_index(i) else {
            return;
        };
        self.rejilla.select_child(&casilla);
        // Mantiene la casilla a la vista sin robar el foco.
        let adj = self.rollo.vadjustment();
        if let Some(r) = casilla.compute_bounds(&self.rejilla) {
            let (y, alto) = (r.y() as f64, r.height() as f64);
            if y < adj.value() {
                adj.set_value(y);
            } else if y + alto > adj.value() + adj.page_size() {
                adj.set_value(y + alto - adj.page_size());
            }
        }
    }

    fn copiar_resultado(&self) {
        let Some(v) = self.valor.borrow().clone() else {
            return;
        };
        self.panel.cerrar();
        // En un hilo: wl-copy bloquea hasta recoger el texto.
        std::thread::spawn(move || {
            if !crate::clip_datos::copiar("text/plain;charset=utf-8", v.as_bytes()) {
                eprintln!("lumen: calculadora: wl-copy falló");
            }
        });
    }

    fn calcular(&self) {
        let texto = self.buscador.text();
        let valor = crate::calculo::evaluar(&texto).map(crate::calculo::formatear);
        if let Some(v) = &valor {
            self.cuenta.set_text(texto.trim().trim_start_matches('=').trim());
            self.resultado.set_text(&format!("= {v}"));
        }
        self.calculo.set_visible(valor.is_some());
        *self.valor.borrow_mut() = valor;
    }

    fn filtrar(&self) {
        self.calcular();
        let texto = self.buscador.text().to_lowercase();
        let palabras: Vec<&str> = texto.split_whitespace().collect();
        let mut hallados: Vec<(u8, gio::AppInfo)> = self
            .apps
            .borrow()
            .iter()
            .filter_map(|a| {
                let nombre = a.display_name().to_lowercase();
                let resto = format!(
                    "{} {}",
                    a.description().unwrap_or_default().to_lowercase(),
                    // `commandline` y no `executable`: este último aborta si la
                    // aplicación no declara ejecutable.
                    a.commandline().map(|c| c.to_string_lossy().to_lowercase()).unwrap_or_default()
                );
                let mut peor = 0u8;
                for p in &palabras {
                    let nota = if nombre.starts_with(p) {
                        0
                    } else if nombre.split_whitespace().any(|t| t.starts_with(p)) {
                        1
                    } else if nombre.contains(p) {
                        2
                    } else if resto.contains(p) {
                        3
                    } else {
                        return None;
                    };
                    peor = peor.max(nota);
                }
                Some((peor, a.clone()))
            })
            .collect();
        // Orden estable: dentro de cada nota se conserva el alfabético.
        hallados.sort_by_key(|(nota, _)| *nota);

        self.rejilla.remove_all();
        let mut visibles = self.visibles.borrow_mut();
        visibles.clear();
        for (_, a) in hallados {
            self.rejilla.append(&casilla(&a));
            visibles.push(a);
        }
        let hay = !visibles.is_empty();
        drop(visibles);
        self.rollo.set_visible(hay);
        // Con una cuenta en pantalla no hace falta decir que no hay apps.
        self.vacio.set_visible(!hay && self.valor.borrow().is_none());
        self.rollo.vadjustment().set_value(0.0);
        if hay {
            self.elegir(0);
        }
    }

    fn lanzar(&self, i: i32) {
        let Some(a) = self.visibles.borrow().get(i.max(0) as usize).cloned() else {
            return;
        };
        self.panel.cerrar();
        let ctx = crate::grupos::contexto();
        if let Err(e) = a.launch(&[], ctx.as_ref()) {
            eprintln!("lumen: no pude abrir {}: {e}", a.display_name());
        }
    }
}

fn casilla(a: &gio::AppInfo) -> gtk::FlowBoxChild {
    let caja = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let icono = match a.icon() {
        Some(i) => gtk::Image::from_gicon(&i),
        None => gtk::Image::from_icon_name("application-x-executable"),
    };
    icono.set_pixel_size(ICONO);
    caja.append(&icono);
    let nombre = gtk::Label::new(Some(&a.display_name()));
    nombre.set_justify(gtk::Justification::Center);
    nombre.set_wrap(true);
    nombre.set_wrap_mode(pango::WrapMode::WordChar);
    nombre.set_lines(2);
    nombre.set_ellipsize(pango::EllipsizeMode::End);
    nombre.set_width_chars(14);
    nombre.set_max_width_chars(14);
    nombre.set_valign(gtk::Align::Start);
    caja.append(&nombre);

    let casilla = gtk::FlowBoxChild::new();
    casilla.set_child(Some(&caja));
    casilla.set_focusable(false);
    // Clic derecho: fijar en el dock o quitarla.
    if let Some(id) = a.id().map(|i| i.to_string()) {
        let clic = gtk::GestureClick::new();
        clic.set_button(gdk::BUTTON_SECONDARY);
        let c = casilla.downgrade();
        clic.connect_pressed(move |g, _, x, y| {
            g.set_state(gtk::EventSequenceState::Claimed);
            if let Some(c) = c.upgrade() {
                menu_fijar(&c, &id, x, y);
            }
        });
        casilla.add_controller(clic);
    }
    if let Some(d) = a.description().filter(|d| !d.is_empty()) {
        casilla.set_tooltip_text(Some(&d));
    }
    casilla
}

fn menu_fijar(casilla: &gtk::FlowBoxChild, id: &str, x: f64, y: f64) {
    let globo = gtk::Popover::new();
    globo.add_css_class("globo");
    globo.add_css_class("menu");
    globo.set_has_arrow(false);
    globo.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    let fijada = crate::ajustes::actual().fijadas().iter().any(|f| f == id);
    let b = gtk::Button::new();
    let t = gtk::Label::new(Some(if fijada { "Quitar del dock" } else { "Fijar en el dock" }));
    t.set_halign(gtk::Align::Start);
    b.set_child(Some(&t));
    b.add_css_class("plano");
    b.add_css_class("menu-opcion");
    b.connect_clicked({
        let (globo, id) = (globo.downgrade(), id.to_string());
        move |_| {
            crate::ajustes::alternar_fijada(&id);
            if let Some(g) = globo.upgrade() {
                g.popdown();
            }
        }
    });
    globo.set_child(Some(&b));
    globo.set_parent(casilla);
    globo.connect_closed(|g| {
        let g = g.clone();
        glib::idle_add_local_once(move || g.unparent());
    });
    globo.popup();
}
