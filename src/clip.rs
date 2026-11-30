//! Portapapeles: panel con el historial de lo copiado.
//!
//! Se escribe para buscar; ↑↓ recorren la lista; Intro (o un clic) vuelve a
//! copiar el elemento y cierra; Tab cambia el filtro; Ctrl+P fija; Supr borra.
//! No guarda lo que las aplicaciones marcan como contraseña.

use crate::barra::{boton_icono, clase};
use crate::clip_datos::{self as datos, Fila, Historial};
use crate::panel::{Opciones, Panel};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

const FILTROS: [(&str, &str); 5] = [
    ("todo", "Todo"),
    ("texto", "Texto"),
    ("imagen", "Imágenes"),
    ("archivos", "Archivos"),
    ("fijados", "Fijados"),
];
/// Letras del texto que se enseñan en la vista previa.
const VISTA_MAX: usize = 6000;

pub struct Clip {
    panel: Panel,
    historial: Historial,
    buscador: gtk::SearchEntry,
    lista: gtk::ListBox,
    rollo: gtk::ScrolledWindow,
    filtros: Vec<(&'static str, gtk::Button)>,
    b_pausa: gtk::Button,
    b_auto: gtk::Button,
    b_vaciar: gtk::Button,
    info: gtk::Label,
    pila: gtk::Stack,
    texto: gtk::Label,
    imagen: gtk::Picture,
    filtro: Cell<&'static str>,
    /// Identificadores de las filas visibles, en el mismo orden.
    ids: RefCell<Vec<i64>>,
    /// Mientras se rehace la lista no se atiende a los cambios de selección.
    armando: Cell<bool>,
    vaciar_pedido: Cell<Option<Instant>>,
}

impl Clip {
    pub fn nuevo(app: &gtk::Application) -> Rc<Self> {
        let tarjeta = gtk::Box::new(gtk::Orientation::Vertical, 12);
        tarjeta.add_css_class("tarjeta");
        tarjeta.add_css_class("clip");
        tarjeta.set_size_request(940, 600);

        let buscador = gtk::SearchEntry::new();
        buscador.set_placeholder_text(Some("Buscar en el portapapeles…"));
        buscador.set_search_delay(0);
        tarjeta.append(&buscador);

        let tira = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let pastilla = |texto: &str, ayuda: Option<&str>| {
            let b = gtk::Button::with_label(texto);
            b.add_css_class("plano");
            b.add_css_class("pastilla");
            b.set_focusable(false);
            b.set_tooltip_text(ayuda);
            b
        };
        let filtros: Vec<(&'static str, gtk::Button)> = FILTROS
            .iter()
            .map(|(clave, nombre)| {
                let b = pastilla(nombre, None);
                tira.append(&b);
                (*clave, b)
            })
            .collect();
        let hueco = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        hueco.set_hexpand(true);
        tira.append(&hueco);
        let b_pausa = pastilla("Pausar", Some("Dejar de guardar lo que copies"));
        let b_auto = pastilla(
            "Copiar al seleccionar",
            Some("Seleccionar texto con el ratón ya lo copia, en todo el sistema"),
        );
        let b_vaciar = pastilla("Vaciar", Some("Borrar todo menos lo fijado"));
        tira.append(&b_pausa);
        tira.append(&b_auto);
        tira.append(&b_vaciar);
        tarjeta.append(&tira);

        let medio = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        medio.set_vexpand(true);
        let lista = gtk::ListBox::new();
        lista.set_selection_mode(gtk::SelectionMode::Single);
        // El foco se queda siempre en el buscador.
        lista.set_focusable(false);
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .hexpand(true)
            .child(&lista)
            .build();
        medio.append(&rollo);

        let lado = gtk::Box::new(gtk::Orientation::Vertical, 8);
        lado.add_css_class("clip-vista");
        lado.set_size_request(340, -1);
        lado.set_hexpand(false);
        let info = gtk::Label::new(None);
        info.add_css_class("tenue");
        info.add_css_class("cifra");
        info.set_xalign(0.0);
        info.set_ellipsize(pango::EllipsizeMode::End);
        lado.append(&info);
        let pila = gtk::Stack::new();
        pila.set_vexpand(true);
        let texto = gtk::Label::new(None);
        texto.add_css_class("clip-texto");
        texto.set_xalign(0.0);
        texto.set_yalign(0.0);
        texto.set_wrap(true);
        texto.set_wrap_mode(pango::WrapMode::WordChar);
        texto.set_max_width_chars(40);
        let rollo_texto = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&texto)
            .build();
        pila.add_named(&rollo_texto, Some("texto"));
        let imagen = gtk::Picture::new();
        imagen.set_content_fit(gtk::ContentFit::Contain);
        imagen.set_can_shrink(true);
        // Dentro de un rollo sin barras: así una imagen grande no ensancha
        // la vista previa a costa de la lista.
        let rollo_imagen = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::External)
            .child(&imagen)
            .build();
        pila.add_named(&rollo_imagen, Some("imagen"));
        lado.append(&pila);
        medio.append(&lado);
        tarjeta.append(&medio);

        let pie = gtk::Label::new(Some(
            "Intro copia  ·  Ctrl+P fija  ·  Supr borra  ·  Tab cambia el filtro  ·  Esc cierra",
        ));
        pie.add_css_class("tenue");
        pie.set_xalign(0.0);
        tarjeta.append(&pie);

        let panel = Panel::nuevo(
            app,
            Opciones {
                nombre: "portapapeles",
                halign: gtk::Align::Center,
                valign: gtk::Align::Center,
                transicion: gtk::RevealerTransitionType::Crossfade,
                velo: true,
            },
            &tarjeta,
        );

        let yo = Rc::new(Self {
            panel,
            historial: Historial::abrir(),
            buscador,
            lista,
            rollo,
            filtros,
            b_pausa,
            b_auto,
            b_vaciar,
            info,
            pila,
            texto,
            imagen,
            filtro: Cell::new("todo"),
            ids: RefCell::default(),
            armando: Cell::new(false),
            vaciar_pedido: Cell::new(None),
        });

        // Cada manejador guarda una referencia débil al panel.
        macro_rules! con_yo {
            (|$yo:ident $(, $arg:pat_param)*| $cuerpo:expr) => {{
                let debil = Rc::downgrade(&yo);
                move |$($arg),*| {
                    if let Some($yo) = debil.upgrade() {
                        $cuerpo
                    }
                }
            }};
        }

        yo.buscador.connect_search_changed(con_yo!(|yo, _| yo.refrescar(None)));
        yo.buscador.connect_activate(con_yo!(|yo, _| yo.usar()));
        yo.lista.connect_row_selected(con_yo!(|yo, _, fila| {
            if !yo.armando.get() {
                yo.mostrar(fila.map(|f| f.index() as usize));
            }
        }));
        yo.lista.connect_row_activated(con_yo!(|yo, _, _| yo.usar()));
        for (clave, boton) in &yo.filtros {
            let clave = *clave;
            boton.connect_clicked(con_yo!(|yo, _| yo.poner_filtro(clave)));
        }
        yo.b_pausa.connect_clicked(con_yo!(|yo, _| {
            datos::poner_pausa(!datos::en_pausa());
            yo.pintar_marcas();
        }));
        yo.b_auto.connect_clicked(con_yo!(|yo, _| {
            datos::poner_autocopia(!datos::autocopia());
            yo.pintar_marcas();
        }));
        yo.b_vaciar.connect_clicked(con_yo!(|yo, _| yo.vaciar()));

        let teclas = gtk::EventControllerKey::new();
        teclas.set_propagation_phase(gtk::PropagationPhase::Capture);
        teclas.connect_key_pressed({
            let debil = Rc::downgrade(&yo);
            move |_, tecla, _, estado| {
                let Some(yo) = debil.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let ctrl = estado.contains(gdk::ModifierType::CONTROL_MASK);
                let mayus = estado.contains(gdk::ModifierType::SHIFT_MASK);
                match tecla {
                    gdk::Key::Down => yo.mover(1),
                    gdk::Key::Up => yo.mover(-1),
                    gdk::Key::Page_Down => yo.mover(8),
                    gdk::Key::Page_Up => yo.mover(-8),
                    gdk::Key::Tab => yo.filtro_vecino(1),
                    gdk::Key::ISO_Left_Tab => yo.filtro_vecino(-1),
                    gdk::Key::p | gdk::Key::P if ctrl => yo.fijar(yo.actual()),
                    // Con texto escrito, Supr es para editarlo (Mayús+Supr borra siempre).
                    gdk::Key::Delete if mayus || yo.buscador.text().is_empty() => yo.borrar(yo.actual()),
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        });
        yo.buscador.add_controller(teclas);

        // Lo que se copie entra al historial, esté el panel abierto o no.
        let capturas = datos::vigilar();
        glib::spawn_future_local({
            let debil = Rc::downgrade(&yo);
            async move {
                while let Ok(c) = capturas.recv().await {
                    let Some(yo) = debil.upgrade() else { return };
                    yo.historial.agregar(&c);
                    if yo.panel.visible() {
                        yo.refrescar(yo.actual());
                    }
                }
            }
        });
        yo
    }

    pub fn alternar(self: &Rc<Self>) {
        if self.panel.visible() {
            self.cerrar();
            return;
        }
        self.filtro.set("todo");
        self.vaciar_pedido.set(None);
        self.b_vaciar.set_label("Vaciar");
        // Cambiar el texto ya refresca; si estaba vacío hay que hacerlo a mano.
        if self.buscador.text().is_empty() {
            self.refrescar(None);
        } else {
            self.buscador.set_text("");
        }
        self.pintar_marcas();
        self.panel.abrir();
        self.buscador.grab_focus();
    }

    fn cerrar(&self) {
        self.panel.cerrar();
        // No retener imágenes grandes en memoria.
        self.imagen.set_paintable(gdk::Paintable::NONE);
    }

    fn pintar_marcas(&self) {
        let pausa = datos::en_pausa();
        self.b_pausa.set_label(if pausa { "En pausa" } else { "Pausar" });
        clase(&self.b_pausa, "activa", pausa);
        clase(&self.b_auto, "activa", datos::autocopia());
    }

    // ── Lista ──

    fn poner_filtro(self: &Rc<Self>, clave: &'static str) {
        self.filtro.set(clave);
        self.refrescar(None);
    }

    fn filtro_vecino(self: &Rc<Self>, paso: i32) {
        let n = FILTROS.len() as i32;
        let i = FILTROS.iter().position(|(c, _)| *c == self.filtro.get()).unwrap_or(0) as i32;
        self.poner_filtro(FILTROS[((i + paso + n) % n) as usize].0);
    }

    /// Rehace la lista. Deja elegido `preferido` si sigue ahí; si no, el primero.
    fn refrescar(self: &Rc<Self>, preferido: Option<i64>) {
        for (clave, boton) in &self.filtros {
            clase(boton, "activa", *clave == self.filtro.get());
        }
        let filas = self.historial.buscar(&self.buscador.text(), self.filtro.get());
        self.armando.set(true);
        self.lista.remove_all();
        for f in &filas {
            self.lista.append(&self.fila(f));
        }
        let ids: Vec<i64> = filas.iter().map(|f| f.id).collect();
        let elegido = preferido.and_then(|p| ids.iter().position(|id| *id == p));
        *self.ids.borrow_mut() = ids;
        self.armando.set(false);
        if elegido.is_none() {
            self.rollo.vadjustment().set_value(0.0);
        }
        self.elegir(elegido.unwrap_or(0));
    }

    fn fila(self: &Rc<Self>, f: &Fila) -> gtk::ListBoxRow {
        let caja = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let icono = gtk::Image::from_icon_name(match f.clase.as_str() {
            "imagen" => "image-x-generic-symbolic",
            "archivos" => "folder-symbolic",
            _ => "text-x-generic-symbolic",
        });
        icono.add_css_class("clip-icono");
        caja.append(&icono);

        let nombre = gtk::Label::new(None);
        nombre.set_xalign(0.0);
        nombre.set_hexpand(true);
        nombre.set_ellipsize(pango::EllipsizeMode::End);
        nombre.set_single_line_mode(true);
        match f.clase.as_str() {
            "imagen" => {
                if let Some(t) = f.miniatura.as_deref().and_then(textura) {
                    let mini = gtk::Picture::for_paintable(&t);
                    mini.set_can_shrink(false);
                    mini.set_content_fit(gtk::ContentFit::Contain);
                    mini.add_css_class("clip-mini");
                    caja.append(&mini);
                }
                nombre.set_text(&format!("Imagen · {}", tam_humano(f.tam)));
                nombre.add_css_class("tenue");
            }
            "archivos" => {
                let nombres: Vec<String> = rutas(&f.texto)
                    .iter()
                    .map(|r| r.rsplit('/').next().unwrap_or(r).to_string())
                    .collect();
                nombre.set_text(&nombres.join(", "));
            }
            _ => {
                let plano: String = f
                    .texto
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .chars()
                    .take(300)
                    .collect();
                nombre.set_text(&plano);
            }
        }
        caja.append(&nombre);

        let cuando = gtk::Label::new(Some(&hace(f.ts)));
        cuando.add_css_class("tenue");
        cuando.add_css_class("cifra");
        caja.append(&cuando);

        let id = f.id;
        let fijar = boton_icono(
            "view-pin-symbolic",
            if f.fijado { "Soltar" } else { "Fijar: no se borra al vaciar" },
        );
        fijar.add_css_class("mini");
        fijar.add_css_class("clip-accion");
        fijar.set_focusable(false);
        clase(&fijar, "fijado", f.fijado);
        fijar.connect_clicked({
            let debil = Rc::downgrade(self);
            move |_| {
                if let Some(yo) = debil.upgrade() {
                    yo.fijar(Some(id));
                }
            }
        });
        caja.append(&fijar);
        let borrar = boton_icono("window-close-symbolic", "Borrar");
        borrar.add_css_class("mini");
        borrar.add_css_class("clip-accion");
        borrar.set_focusable(false);
        borrar.connect_clicked({
            let debil = Rc::downgrade(self);
            move |_| {
                if let Some(yo) = debil.upgrade() {
                    yo.borrar(Some(id));
                }
            }
        });
        caja.append(&borrar);

        let fila = gtk::ListBoxRow::new();
        fila.set_child(Some(&caja));
        fila.set_focusable(false);
        fila
    }

    fn indice(&self) -> Option<usize> {
        self.lista.selected_row().map(|f| f.index() as usize)
    }

    /// Identificador del elemento elegido.
    fn actual(&self) -> Option<i64> {
        let i = self.indice()?;
        self.ids.borrow().get(i).copied()
    }

    fn elegir(&self, i: usize) {
        let total = self.ids.borrow().len();
        if total == 0 {
            self.mostrar(None);
            return;
        }
        let Some(fila) = self.lista.row_at_index(i.min(total - 1) as i32) else {
            return;
        };
        if self.lista.selected_row().as_ref() == Some(&fila) {
            self.mostrar(Some(fila.index() as usize));
        } else {
            self.lista.select_row(Some(&fila));
        }
        // Mantiene la fila a la vista sin robar el foco.
        let adj = self.rollo.vadjustment();
        if let Some(r) = fila.compute_bounds(&self.lista) {
            let (y, alto) = (r.y() as f64, r.height() as f64);
            if y < adj.value() {
                adj.set_value(y);
            } else if y + alto > adj.value() + adj.page_size() {
                adj.set_value(y + alto - adj.page_size());
            }
        }
    }

    fn mover(&self, paso: i32) {
        let total = self.ids.borrow().len() as i32;
        if total > 0 {
            let i = self.indice().map_or(0, |i| i as i32 + paso);
            self.elegir(i.clamp(0, total - 1) as usize);
        }
    }

    /// Vista previa del elemento de la fila `i`.
    fn mostrar(&self, i: Option<usize>) {
        let id = i.and_then(|i| self.ids.borrow().get(i).copied());
        let Some(c) = id.and_then(|id| self.historial.contenido(id)) else {
            self.info.set_text("");
            self.imagen.set_paintable(gdk::Paintable::NONE);
            self.texto.set_text(if !self.buscador.text().is_empty() {
                "Sin resultados."
            } else if self.filtro.get() != "todo" {
                "Nada de este tipo."
            } else {
                "Todavía no has copiado nada."
            });
            self.texto.add_css_class("tenue");
            self.pila.set_visible_child_name("texto");
            return;
        };
        self.texto.remove_css_class("tenue");
        let peso = tam_humano(c.datos.len() as i64);
        match c.clase.as_str() {
            "imagen" => match textura(&c.datos) {
                Some(t) => {
                    self.info
                        .set_text(&format!("{} · {} × {} · {peso}", c.tipo, t.width(), t.height()));
                    self.imagen.set_paintable(Some(&t));
                    self.pila.set_visible_child_name("imagen");
                }
                None => {
                    self.info.set_text(&format!("{} · {peso}", c.tipo));
                    self.imagen.set_paintable(gdk::Paintable::NONE);
                    self.texto.set_text("No puedo mostrar esta imagen, pero se puede copiar.");
                    self.pila.set_visible_child_name("texto");
                }
            },
            clase_ => {
                self.imagen.set_paintable(gdk::Paintable::NONE);
                let entero = String::from_utf8_lossy(&c.datos);
                let visible = if clase_ == "archivos" {
                    let r = rutas(&entero);
                    self.info.set_text(&match r.len() {
                        1 => "1 archivo".to_string(),
                        n => format!("{n} archivos"),
                    });
                    r.join("\n")
                } else {
                    let letras = entero.chars().count();
                    let lineas = entero.lines().count();
                    self.info.set_text(&format!(
                        "{letras} {} · {lineas} {} · {peso}",
                        if letras == 1 { "letra" } else { "letras" },
                        if lineas == 1 { "línea" } else { "líneas" },
                    ));
                    entero.into_owned()
                };
                let mut corto: String = visible.chars().take(VISTA_MAX).collect();
                if corto.len() < visible.len() {
                    corto.push_str("\n…");
                }
                self.texto.set_text(&corto);
                self.pila.set_visible_child_name("texto");
            }
        }
    }

    // ── Acciones ──

    /// Vuelve a copiar el elemento elegido y cierra.
    fn usar(&self) {
        let contenido = self.actual().and_then(|id| self.historial.contenido(id));
        self.cerrar();
        if let Some(c) = contenido {
            std::thread::spawn(move || {
                if !datos::copiar(&c.tipo, &c.datos) {
                    eprintln!("lumen: portapapeles: wl-copy falló");
                }
            });
        }
    }

    fn fijar(self: &Rc<Self>, id: Option<i64>) {
        if let Some(id) = id {
            self.historial.fijar(id);
            self.refrescar(Some(id));
        }
    }

    fn borrar(self: &Rc<Self>, id: Option<i64>) {
        let Some(id) = id else { return };
        // Tras borrar queda elegido el que ocupa su sitio.
        let elegido = self.indice().unwrap_or(0);
        let sitio = self.ids.borrow().iter().position(|x| *x == id).unwrap_or(0);
        self.historial.borrar(id);
        let siguiente = if sitio == elegido {
            None
        } else {
            self.actual()
        };
        let desplazamiento = self.rollo.vadjustment().value();
        self.refrescar(siguiente);
        if siguiente.is_none() {
            self.rollo.vadjustment().set_value(desplazamiento);
            self.elegir(elegido);
        }
    }

    /// Pide confirmación: el botón hay que pulsarlo dos veces en tres segundos.
    fn vaciar(self: &Rc<Self>) {
        let confirmado = self
            .vaciar_pedido
            .take()
            .is_some_and(|t| t.elapsed() < Duration::from_secs(3));
        if confirmado {
            self.b_vaciar.set_label("Vaciar");
            self.historial.vaciar();
            self.refrescar(None);
            return;
        }
        self.vaciar_pedido.set(Some(Instant::now()));
        self.b_vaciar.set_label("¿Seguro?");
        let debil = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_secs(3), move || {
            if let Some(yo) = debil.upgrade()
                && yo.vaciar_pedido.get().is_some_and(|t| t.elapsed() >= Duration::from_secs(3))
            {
                yo.vaciar_pedido.set(None);
                yo.b_vaciar.set_label("Vaciar");
            }
        });
    }
}

fn textura(datos: &[u8]) -> Option<gdk::Texture> {
    gdk::Texture::from_bytes(&glib::Bytes::from(datos)).ok()
}

/// Rutas de una lista de URI (lo que copia un gestor de archivos).
fn rutas(lista: &str) -> Vec<String> {
    lista
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|l| match gio::File::for_uri(l).path() {
            Some(p) => p.to_string_lossy().into_owned(),
            None => l.to_string(),
        })
        .collect()
}

fn hace(ts: f64) -> String {
    let ahora = glib::real_time() as f64 / 1e6;
    let s = (ahora - ts).max(0.0) as u64;
    match s {
        0..60 => "ahora".into(),
        60..3600 => format!("{} min", s / 60),
        3600..86400 => format!("{} h", s / 3600),
        _ => format!("{} d", s / 86400),
    }
}

fn tam_humano(bytes: i64) -> String {
    glib::format_size(bytes.max(0) as u64).replace('\u{a0}', " ")
}
