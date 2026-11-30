//! Selector de emojis (Super+.): panel con buscador, categorías, recientes
//! y tono de piel. Elegir uno lo escribe en la ventana que tenía el foco
//! (con `wtype`); Ctrl+Intro solo lo copia.
//!
//! Los datos son los que trae GTK (/usr/share/gtk-4.0/emoji/<idioma>.gresource):
//! nombres y palabras clave en español y en inglés, ya agrupados.

use crate::barra::clase;
use crate::panel::{Opciones, Panel};
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

const COLUMNAS: i32 = 10;
const RECIENTES_MAX: usize = 40;
const RESULTADOS_MAX: usize = 300;

/// (clave, icono de la pestaña, nombre). La clave es el grupo de GTK;
/// -1 son los recientes. El grupo 2 (componentes sueltos) no se enseña.
const CATEGORIAS: [(i32, &str, &str); 10] = [
    (-1, "🕘", "Recientes"),
    (0, "😀", "Caras y emociones"),
    (1, "👋", "Personas y cuerpo"),
    (3, "🐵", "Animales y naturaleza"),
    (4, "🍇", "Comida y bebida"),
    (5, "🌍", "Viajes y lugares"),
    (6, "🎃", "Actividades"),
    (7, "👓", "Objetos"),
    (8, "🏧", "Símbolos"),
    (9, "🏁", "Banderas"),
];

/// Modificadores de tono (ninguno + los cinco de Unicode).
const TONOS: [u32; 6] = [0, 0x1F3FB, 0x1F3FC, 0x1F3FD, 0x1F3FE, 0x1F3FF];

struct Emoji {
    codigos: Vec<u32>,
    nombre: String,
    /// Todo lo que se busca, en minúsculas y sin tildes: nombre en español,
    /// palabras en español, nombre y palabras en inglés.
    nombre_b: String,
    palabras_b: String,
    ingles_b: String,
    grupo: i32,
}

impl Emoji {
    /// El texto final con el tono pedido. Igual que GTK: el 0 marca dónde va
    /// el tono (o el selector de variante si no hay), y 0x1F3FB lo sustituye.
    fn texto(&self, tono: u32) -> String {
        let mut s = String::new();
        for &c in &self.codigos {
            let c = match c {
                0 if tono != 0 => tono,
                0 => 0xFE0F,
                0x1F3FB => tono,
                c => c,
            };
            if let Some(ch) = char::from_u32(c).filter(|_| c != 0) {
                s.push(ch);
            }
        }
        s
    }
}

pub struct Emojis {
    panel: Panel,
    buscador: gtk::SearchEntry,
    rejilla: gtk::FlowBox,
    rollo: gtk::ScrolledWindow,
    titulo: gtk::Label,
    nombre: gtk::Label,
    vacio: gtk::Label,
    pestanas: Vec<gtk::Button>,
    b_tono: gtk::Button,
    datos: RefCell<Vec<Emoji>>,
    categoria: Cell<i32>,
    tono: Cell<usize>,
    /// Texto de cada casilla visible, en orden, con su nombre.
    visibles: RefCell<Vec<(String, String)>>,
}

impl Emojis {
    pub fn nuevo(app: &gtk::Application) -> Rc<Self> {
        let tarjeta = gtk::Box::new(gtk::Orientation::Vertical, 10);
        tarjeta.add_css_class("tarjeta");
        tarjeta.add_css_class("emojis");
        tarjeta.set_size_request(560, 520);

        let arriba = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let buscador = gtk::SearchEntry::new();
        buscador.set_placeholder_text(Some("Buscar emojis…"));
        buscador.set_search_delay(0);
        buscador.set_hexpand(true);
        arriba.append(&buscador);
        let b_tono = gtk::Button::new();
        b_tono.add_css_class("plano");
        b_tono.add_css_class("emoji-tono");
        b_tono.set_focusable(false);
        b_tono.set_tooltip_text(Some("Tono de piel"));
        arriba.append(&b_tono);
        tarjeta.append(&arriba);

        let tira = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        tira.set_homogeneous(true);
        let pestanas: Vec<gtk::Button> = CATEGORIAS
            .iter()
            .map(|(_, icono, nombre)| {
                let b = gtk::Button::with_label(icono);
                b.add_css_class("plano");
                b.add_css_class("emoji-pestana");
                b.set_focusable(false);
                b.set_tooltip_text(Some(nombre));
                tira.append(&b);
                b
            })
            .collect();
        tarjeta.append(&tira);

        let titulo = gtk::Label::new(None);
        titulo.add_css_class("tenue");
        titulo.add_css_class("emoji-titulo");
        titulo.set_xalign(0.0);
        tarjeta.append(&titulo);

        let rejilla = gtk::FlowBox::new();
        rejilla.set_homogeneous(true);
        rejilla.set_min_children_per_line(COLUMNAS as u32);
        rejilla.set_max_children_per_line(COLUMNAS as u32);
        rejilla.set_selection_mode(gtk::SelectionMode::Single);
        rejilla.set_activate_on_single_click(true);
        rejilla.set_valign(gtk::Align::Start);
        rejilla.set_focusable(false);
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&rejilla)
            .build();
        tarjeta.append(&rollo);
        let vacio = gtk::Label::new(Some("Ningún emoji coincide"));
        vacio.add_css_class("tenue");
        vacio.set_vexpand(true);
        vacio.set_visible(false);
        tarjeta.append(&vacio);

        let pie = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let nombre = gtk::Label::new(None);
        nombre.set_xalign(0.0);
        nombre.set_hexpand(true);
        nombre.set_ellipsize(gtk::pango::EllipsizeMode::End);
        pie.append(&nombre);
        let ayuda = gtk::Label::new(Some("Intro escribe · Ctrl+Intro copia · Tab cambia de grupo"));
        ayuda.add_css_class("tenue");
        ayuda.add_css_class("emoji-ayuda");
        pie.append(&ayuda);
        tarjeta.append(&pie);

        let panel = Panel::nuevo(
            app,
            Opciones {
                nombre: "emojis",
                halign: gtk::Align::Center,
                valign: gtk::Align::Center,
                transicion: gtk::RevealerTransitionType::Crossfade,
                velo: false,
            },
            &tarjeta,
        );

        let yo = Rc::new(Self {
            panel,
            buscador,
            rejilla,
            rollo,
            titulo,
            nombre,
            vacio,
            pestanas,
            b_tono,
            datos: RefCell::default(),
            categoria: Cell::new(0),
            tono: Cell::new(leer_tono()),
            visibles: RefCell::default(),
        });
        yo.pintar_tono();

        for (i, b) in yo.pestanas.iter().enumerate() {
            let debil = Rc::downgrade(&yo);
            b.connect_clicked(move |_| {
                if let Some(yo) = debil.upgrade() {
                    yo.ir_a(CATEGORIAS[i].0);
                }
            });
        }
        yo.b_tono.connect_clicked({
            let yo = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = yo.upgrade() {
                    yo.tono.set((yo.tono.get() + 1) % TONOS.len());
                    guardar_tono(yo.tono.get());
                    yo.pintar_tono();
                    yo.refrescar();
                }
            }
        });
        yo.buscador.connect_search_changed({
            let yo = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = yo.upgrade() {
                    yo.refrescar();
                }
            }
        });
        yo.buscador.connect_activate({
            let yo = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = yo.upgrade() {
                    yo.usar(yo.elegida().unwrap_or(0), false);
                }
            }
        });
        yo.rejilla.connect_child_activated({
            let yo = Rc::downgrade(&yo);
            move |_, casilla| {
                if let Some(yo) = yo.upgrade() {
                    yo.usar(casilla.index(), false);
                }
            }
        });
        yo.rejilla.connect_selected_children_changed({
            let yo = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = yo.upgrade() {
                    yo.pintar_nombre();
                }
            }
        });

        let teclas = gtk::EventControllerKey::new();
        teclas.set_propagation_phase(gtk::PropagationPhase::Capture);
        teclas.connect_key_pressed({
            let yo = Rc::downgrade(&yo);
            move |_, tecla, _, estado| {
                let Some(yo) = yo.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let ctrl = estado.contains(gdk::ModifierType::CONTROL_MASK);
                if ctrl && matches!(tecla, gdk::Key::Return | gdk::Key::KP_Enter) {
                    yo.usar(yo.elegida().unwrap_or(0), true);
                    return glib::Propagation::Stop;
                }
                let vacio = yo.buscador.text().is_empty();
                match tecla {
                    gdk::Key::Tab if vacio => {
                        yo.saltar_categoria(1);
                        return glib::Propagation::Stop;
                    }
                    gdk::Key::ISO_Left_Tab if vacio => {
                        yo.saltar_categoria(-1);
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
                let paso = match tecla {
                    gdk::Key::Down => COLUMNAS,
                    gdk::Key::Up => -COLUMNAS,
                    gdk::Key::Right if vacio => 1,
                    gdk::Key::Left if vacio => -1,
                    gdk::Key::Tab => 1,
                    gdk::Key::ISO_Left_Tab => -1,
                    _ => return glib::Propagation::Proceed,
                };
                let total = yo.visibles.borrow().len() as i32;
                let destino = yo.elegida().unwrap_or(0) + paso;
                if (0..total).contains(&destino) {
                    yo.elegir(destino);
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
        if self.datos.borrow().is_empty() {
            *self.datos.borrow_mut() = cargar();
        }
        let hay_recientes = !leer_recientes().is_empty();
        self.categoria.set(if hay_recientes { -1 } else { 0 });
        if self.buscador.text().is_empty() {
            self.refrescar();
        } else {
            self.buscador.set_text("");
        }
        self.panel.abrir();
        self.buscador.grab_focus();
    }

    fn ir_a(&self, categoria: i32) {
        self.categoria.set(categoria);
        if self.buscador.text().is_empty() {
            self.refrescar();
        } else {
            self.buscador.set_text("");
        }
        self.buscador.grab_focus();
    }

    fn saltar_categoria(&self, paso: i32) {
        let n = CATEGORIAS.len() as i32;
        let i = CATEGORIAS.iter().position(|c| c.0 == self.categoria.get()).unwrap_or(0) as i32;
        self.ir_a(CATEGORIAS[(i + paso).rem_euclid(n) as usize].0);
    }

    fn pintar_tono(&self) {
        let t = TONOS[self.tono.get()];
        let mut s = String::from('✋');
        if let Some(c) = char::from_u32(t).filter(|_| t != 0) {
            s.push(c);
        }
        self.b_tono.set_label(&s);
    }

    fn pintar_nombre(&self) {
        let v = self.visibles.borrow();
        match self.elegida().and_then(|i| v.get(i as usize)) {
            Some((texto, nombre)) => self.nombre.set_text(&format!("{texto}  {nombre}")),
            None => self.nombre.set_text(""),
        }
    }

    fn refrescar(&self) {
        let consulta = plegar(self.buscador.text().trim());
        let tono = TONOS[self.tono.get()];
        let datos = self.datos.borrow();
        let mut v: Vec<(String, String)> = Vec::new();
        if !consulta.is_empty() {
            self.titulo.set_text("Resultados");
            let palabras: Vec<&str> = consulta.split_whitespace().collect();
            let mut hallados: Vec<(u8, usize)> = datos
                .iter()
                .enumerate()
                .filter(|(_, e)| e.grupo != 2)
                .filter_map(|(i, e)| nota(e, &palabras).map(|n| (n, i)))
                .collect();
            hallados.sort_by_key(|(n, i)| (*n, *i));
            v.extend(
                hallados
                    .into_iter()
                    .take(RESULTADOS_MAX)
                    .map(|(_, i)| (datos[i].texto(tono), datos[i].nombre.clone())),
            );
        } else if self.categoria.get() == -1 {
            self.titulo.set_text("Recientes");
            for texto in leer_recientes() {
                let nombre = datos
                    .iter()
                    .find(|e| quitar_tono(&e.texto(0)) == quitar_tono(&texto))
                    .map(|e| e.nombre.clone())
                    .unwrap_or_default();
                v.push((texto, nombre));
            }
        } else {
            let g = self.categoria.get();
            let nombre = CATEGORIAS.iter().find(|c| c.0 == g).map(|c| c.2).unwrap_or("");
            self.titulo.set_text(nombre);
            v.extend(
                datos
                    .iter()
                    .filter(|e| e.grupo == g)
                    .map(|e| (e.texto(tono), e.nombre.clone())),
            );
        }
        drop(datos);

        let buscando = !consulta.is_empty();
        for (b, c) in self.pestanas.iter().zip(CATEGORIAS) {
            clase(b, "activa", !buscando && c.0 == self.categoria.get());
        }
        self.rejilla.remove_all();
        for (texto, nombre) in &v {
            let l = gtk::Label::new(Some(texto));
            l.add_css_class("emoji");
            let casilla = gtk::FlowBoxChild::new();
            casilla.set_child(Some(&l));
            casilla.set_focusable(false);
            casilla.set_tooltip_text(Some(nombre));
            self.rejilla.append(&casilla);
        }
        let hay = !v.is_empty();
        *self.visibles.borrow_mut() = v;
        self.rollo.set_visible(hay);
        self.vacio.set_visible(!hay);
        self.vacio.set_text(if buscando {
            "Ningún emoji coincide"
        } else {
            "Aún no has usado ningún emoji"
        });
        self.rollo.vadjustment().set_value(0.0);
        if hay {
            self.elegir(0);
        }
        self.pintar_nombre();
    }

    fn elegida(&self) -> Option<i32> {
        self.rejilla.selected_children().first().map(|c| c.index())
    }

    fn elegir(&self, i: i32) {
        let Some(casilla) = self.rejilla.child_at_index(i) else {
            return;
        };
        self.rejilla.select_child(&casilla);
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

    /// Escribe (o copia) el emoji `i` de la rejilla y cierra el panel.
    fn usar(&self, i: i32, solo_copiar: bool) {
        let Some((texto, _)) = self.visibles.borrow().get(i.max(0) as usize).cloned() else {
            return;
        };
        anotar_reciente(&texto);
        self.panel.cerrar();
        if solo_copiar {
            copiar(texto);
            return;
        }
        // Se espera a que el panel suelte el teclado: así el texto llega a la
        // ventana que tenía el foco y no al panel.
        glib::timeout_add_local_once(Duration::from_millis(260), move || {
            let lanzado = std::process::Command::new("wtype")
                .arg("--")
                .arg(&texto)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn();
            match lanzado {
                // Se recoge en un hilo para no dejar procesos zombi.
                Ok(mut hijo) => {
                    std::thread::spawn(move || hijo.wait());
                }
                Err(_) => {
                    eprintln!("lumen: emojis: falta wtype; se copia al portapapeles");
                    copiar(texto);
                }
            }
        });
    }
}

fn copiar(texto: String) {
    std::thread::spawn(move || {
        if !crate::clip_datos::copiar("text/plain;charset=utf-8", texto.as_bytes()) {
            eprintln!("lumen: emojis: wl-copy falló");
        }
    });
}

/// Puntuación de un emoji para la búsqueda (menor = mejor); None si no casa.
fn nota(e: &Emoji, palabras: &[&str]) -> Option<u8> {
    let mut peor = 0;
    for p in palabras {
        let n = if e.nombre_b.starts_with(p) {
            0
        } else if e.nombre_b.split([' ', '-']).any(|t| t.starts_with(p)) {
            1
        } else if e.palabras_b.split('|').any(|t| t.starts_with(p)) {
            2
        } else if e.nombre_b.contains(p) || e.palabras_b.contains(p) {
            3
        } else if e.ingles_b.split([' ', '|']).any(|t| t.starts_with(p)) {
            4
        } else {
            return None;
        };
        peor = peor.max(n);
    }
    Some(peor)
}

/// Minúsculas y sin tildes, para buscar «corazon» y hallar «corazón».
fn plegar(s: &str) -> String {
    s.to_lowercase()
        .chars()
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            c => c,
        })
        .collect()
}

fn quitar_tono(s: &str) -> String {
    s.chars()
        .filter(|c| !(0x1F3FB..=0x1F3FF).contains(&(*c as u32)) && *c != '\u{FE0F}')
        .collect()
}

fn cargar() -> Vec<Emoji> {
    let idioma = std::env::var("LANG")
        .ok()
        .and_then(|l| l.get(..2).map(str::to_string))
        .unwrap_or_default();
    let base = PathBuf::from("/usr/share/gtk-4.0/emoji");
    let mut ruta = base.join(format!("{idioma}.gresource"));
    if !ruta.exists() {
        ruta = base.join("es.gresource");
    }
    let Ok(recurso) = gio::Resource::load(&ruta) else {
        eprintln!("lumen: emojis: no pude abrir {}", ruta.display());
        return Vec::new();
    };
    let nombre = ruta.file_stem().and_then(|s| s.to_str()).unwrap_or("es");
    let Ok(bytes) = recurso.lookup_data(
        &format!("/org/gtk/libgtk/emoji/{nombre}.data"),
        gio::ResourceLookupFlags::NONE,
    ) else {
        return Vec::new();
    };
    let tipo = glib::VariantTy::new("a(aussasasu)").expect("tipo de variante");
    let v = glib::Variant::from_bytes_with_type(&bytes, tipo);
    let mut lista = Vec::with_capacity(v.n_children());
    for item in v.iter() {
        let codigos: Vec<u32> = item.child_value(0).get().unwrap_or_default();
        let ingles: String = item.child_value(1).get().unwrap_or_default();
        let propio: String = item.child_value(2).get().unwrap_or_default();
        let pal_en: Vec<String> = item.child_value(3).get().unwrap_or_default();
        let pal: Vec<String> = item.child_value(4).get().unwrap_or_default();
        let grupo: u32 = item.child_value(5).get().unwrap_or_default();
        if codigos.is_empty() {
            continue;
        }
        let nombre = if propio.is_empty() { ingles.clone() } else { propio };
        lista.push(Emoji {
            codigos,
            nombre_b: plegar(&nombre),
            palabras_b: plegar(&pal.join("|")),
            ingles_b: format!("{} {}", ingles.to_lowercase(), pal_en.join("|").to_lowercase()),
            nombre,
            grupo: grupo as i32,
        });
    }
    lista
}

fn carpeta() -> PathBuf {
    glib::home_dir().join(".local/state/lumen")
}

fn leer_recientes() -> Vec<String> {
    std::fs::read_to_string(carpeta().join("emojis-recientes"))
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

fn anotar_reciente(texto: &str) {
    let mut v = leer_recientes();
    v.retain(|t| quitar_tono(t) != quitar_tono(texto));
    v.insert(0, texto.to_string());
    v.truncate(RECIENTES_MAX);
    let _ = std::fs::create_dir_all(carpeta());
    let _ = std::fs::write(carpeta().join("emojis-recientes"), v.join("\n") + "\n");
}

fn leer_tono() -> usize {
    std::fs::read_to_string(carpeta().join("emoji-tono"))
        .ok()
        .and_then(|s| s.trim().parse().ok())
        .filter(|&t: &usize| t < TONOS.len())
        .unwrap_or(0)
}

fn guardar_tono(t: usize) {
    let _ = std::fs::create_dir_all(carpeta());
    let _ = std::fs::write(carpeta().join("emoji-tono"), t.to_string());
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn emojis_datos_y_busqueda() {
        let d = cargar();
        assert!(d.len() > 1500, "{}", d.len());
        let busca = |q: &str| -> Vec<String> {
            let q = plegar(q);
            let p: Vec<&str> = q.split_whitespace().collect();
            let mut h: Vec<(u8, usize)> =
                d.iter().enumerate().filter_map(|(i, e)| nota(e, &p).map(|n| (n, i))).collect();
            h.sort();
            h.iter().take(5).map(|(_, i)| d[*i].texto(0)).collect()
        };
        assert!(busca("corazon").contains(&"💘".to_string()), "{:?}", busca("corazon"));
        assert!(busca("corazon rojo").iter().any(|t| t.contains('❤')), "{:?}", busca("corazon rojo"));
        assert!(!busca("heart").is_empty());
        assert!(!busca("gato").is_empty());
        // Tonos: la mano que saluda sin tono y con tono oscuro.
        let mano = d.iter().find(|e| e.codigos[0] == 0x1F44B).expect("mano");
        assert_eq!(mano.texto(0), "👋");
        assert_eq!(mano.texto(0x1F3FF), "👋🏿");
    }
}
