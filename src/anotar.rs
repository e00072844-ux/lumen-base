//! `lumen anotar ARCHIVO`: anotar una imagen (pensado para capturas).
//!
//! Lápiz, resaltador, flecha, recuadro, texto, pixelar y recortar. Todo se
//! guarda como una lista de elementos sobre la imagen original, así deshacer
//! es quitar el último. Al guardar se crea «NOMBRE (anotada).png» al lado
//! del original, que nunca se pisa.

use crate::barra::boton_icono;
use crate::dialogo::{self, Tono};
use gtk::prelude::*;
use gtk::{cairo, gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
enum Herr {
    Lapiz,
    Resaltar,
    Flecha,
    Recuadro,
    Texto,
    Pixelar,
    Recortar,
}

const HERRAMIENTAS: [(Herr, &str, &str); 7] = [
    (Herr::Lapiz, "Lápiz (P)", "p"),
    (Herr::Resaltar, "Resaltador (H)", "h"),
    (Herr::Flecha, "Flecha (A)", "a"),
    (Herr::Recuadro, "Recuadro (R)", "r"),
    (Herr::Texto, "Texto (T)", "t"),
    (Herr::Pixelar, "Pixelar (X)", "x"),
    (Herr::Recortar, "Recortar (C)", "c"),
];

const COLORES: [(&str, (f64, f64, f64)); 6] = [
    ("Rojo", (0.93, 0.20, 0.23)),
    ("Naranja", (1.0, 0.58, 0.0)),
    ("Amarillo", (0.98, 0.84, 0.15)),
    ("Verde", (0.20, 0.82, 0.48)),
    ("Azul", (0.21, 0.52, 0.89)),
    ("Blanco", (1.0, 1.0, 1.0)),
];

const GROSORES: [(&str, f64); 3] = [("Fino", 3.0), ("Medio", 6.0), ("Grueso", 11.0)];

type Punto = (f64, f64);

enum Forma {
    Trazo(Vec<Punto>),
    Flecha(Punto, Punto),
    Recuadro(Punto, Punto),
    Texto(Punto, String),
    /// La zona ya pixelada, para no recalcularla en cada dibujo.
    Pixelado(Punto, cairo::ImageSurface),
    Recorte(Punto, Punto),
    /// Mientras se arrastra con Pixelar.
    ZonaPixelar(Punto, Punto),
}

struct Elemento {
    forma: Forma,
    color: (f64, f64, f64),
    grosor: f64,
    resaltar: bool,
}

struct Editor {
    win: gtk::ApplicationWindow,
    lienzo: gtk::DrawingArea,
    pie: gtk::Label,
    ruta: PathBuf,
    ancho: i32,
    alto: i32,
    pixeles: Rc<Vec<u8>>,
    base: cairo::ImageSurface,
    elementos: RefCell<Vec<Elemento>>,
    rehacer: RefCell<Vec<Elemento>>,
    actual: RefCell<Option<Elemento>>,
    herr: Cell<Herr>,
    color: Cell<(f64, f64, f64)>,
    grosor: Cell<f64>,
    /// Escala y desplazamiento de la imagen en el lienzo.
    vista: Cell<(f64, f64, f64)>,
    cambios: Cell<bool>,
    inicio: Cell<Punto>,
    botones_herr: RefCell<Vec<(Herr, gtk::ToggleButton)>>,
}

pub fn ejecutar(args: &[String]) -> glib::ExitCode {
    let Some(archivo) = args.first().cloned() else {
        eprintln!("uso: lumen anotar ARCHIVO");
        return glib::ExitCode::FAILURE;
    };
    let app = gtk::Application::builder()
        .application_id("dev.lumen.Anotar")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_startup(|_| {
        crate::estilo();
    });
    app.connect_activate(move |app| {
        let ruta = std::fs::canonicalize(&archivo).unwrap_or_else(|_| PathBuf::from(&archivo));
        match crate::visor::decodificar(&ruta) {
            Ok((w, h, px)) => Editor::nuevo(app, ruta, w, h, px),
            Err(e) => {
                eprintln!("lumen anotar: {}: {e}", ruta.display());
                app.quit();
            }
        }
    });
    app.run_with_args::<&str>(&["lumen-anotar"])
}

impl Editor {
    fn nuevo(app: &gtk::Application, ruta: PathBuf, ancho: i32, alto: i32, px: Vec<u8>) {
        let pixeles = Rc::new(px);
        let base = cairo::ImageSurface::create_for_data(
            (*pixeles).clone(),
            cairo::Format::ARgb32,
            ancho,
            alto,
            ancho * 4,
        )
        .expect("superficie de la imagen");

        let win = gtk::ApplicationWindow::new(app);
        let nombre = ruta.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        win.set_title(Some(&format!("Anotar · {nombre}")));
        win.add_css_class("archivos");
        win.add_css_class("anotar");
        // Del tamaño de la imagen, sin pasarse de la pantalla.
        win.set_default_size((ancho + 60).clamp(700, 1400), (alto + 140).clamp(500, 900));

        let herramientas = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        herramientas.add_css_class("anotar-grupo");
        let colores = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        colores.add_css_class("anotar-grupo");
        let grosores = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        grosores.add_css_class("anotar-grupo");
        // Los grupos bajan de línea si no caben: Anotar cabe en media pantalla.
        let grupos = crate::pulso::fila_que_baja(&[
            herramientas.upcast_ref(),
            colores.upcast_ref(),
            grosores.upcast_ref(),
        ]);
        grupos.set_column_spacing(4);
        grupos.set_row_spacing(4);
        grupos.set_hexpand(true);
        // Deshacer, rehacer, copiar y guardar, siempre arriba a la derecha.
        let acciones = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        acciones.set_valign(gtk::Align::Start);
        let superior = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        superior.add_css_class("archivos-superior");
        superior.append(&grupos);
        superior.append(&acciones);
        let b_deshacer = boton_icono("edit-undo-symbolic", "Deshacer (Ctrl+Z)");
        let b_rehacer = boton_icono("edit-redo-symbolic", "Rehacer (Ctrl+Mayús+Z)");
        let b_copiar = boton_icono("edit-copy-symbolic", "Copiar la imagen (Ctrl+C)");
        let b_guardar = gtk::Button::with_label("Guardar");
        b_guardar.add_css_class("ajustes-boton");
        b_guardar.add_css_class("destacado");
        b_guardar.set_tooltip_text(Some("Guardar una copia anotada (Ctrl+S)"));
        b_guardar.set_valign(gtk::Align::Center);
        for b in [&b_deshacer, &b_rehacer, &b_copiar] {
            acciones.append(b);
        }
        b_guardar.set_margin_start(6);
        acciones.append(&b_guardar);

        let lienzo = gtk::DrawingArea::new();
        lienzo.set_hexpand(true);
        lienzo.set_vexpand(true);
        lienzo.set_focusable(true);

        let pie = gtk::Label::new(Some(&format!("{nombre} · {ancho} × {alto}")));
        pie.set_halign(gtk::Align::Start);
        pie.set_ellipsize(pango::EllipsizeMode::Middle);
        let pie_caja = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        pie_caja.add_css_class("archivos-pie");
        pie_caja.append(&pie);

        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        col.append(&superior);
        col.append(&lienzo);
        col.append(&pie_caja);
        win.set_child(Some(&col));

        let ed = Rc::new(Editor {
            win: win.clone(),
            lienzo: lienzo.clone(),
            pie,
            ruta,
            ancho,
            alto,
            pixeles,
            base,
            elementos: RefCell::default(),
            rehacer: RefCell::default(),
            actual: RefCell::default(),
            herr: Cell::new(Herr::Flecha),
            color: Cell::new(COLORES[0].1),
            grosor: Cell::new(GROSORES[1].1),
            vista: Cell::new((1.0, 0.0, 0.0)),
            cambios: Cell::new(false),
            inicio: Cell::new((0.0, 0.0)),
            botones_herr: RefCell::default(),
        });
        // La ventana guarda la referencia fuerte; lo demás va con débiles.
        win.connect_destroy({
            let ed = ed.clone();
            move |_| {
                let _ = &ed;
            }
        });

        // ── Herramientas ──
        let mut primero: Option<gtk::ToggleButton> = None;
        for (h, ayuda, _) in HERRAMIENTAS {
            let b = gtk::ToggleButton::new();
            b.add_css_class("plano");
            b.add_css_class("anotar-herr");
            b.set_tooltip_text(Some(ayuda));
            b.set_child(Some(&icono_herr(h)));
            match &primero {
                Some(p) => b.set_group(Some(p)),
                None => primero = Some(b.clone()),
            }
            b.set_active(h == ed.herr.get());
            let w = Rc::downgrade(&ed);
            b.connect_toggled(move |b| {
                if b.is_active()
                    && let Some(ed) = w.upgrade()
                {
                    ed.herr.set(h);
                }
            });
            herramientas.append(&b);
            ed.botones_herr.borrow_mut().push((h, b));
        }

        // ── Colores ──
        let mut primero: Option<gtk::ToggleButton> = None;
        for (i, (nombre, c)) in COLORES.iter().enumerate() {
            let b = gtk::ToggleButton::new();
            b.add_css_class("plano");
            b.add_css_class("anotar-color");
            b.set_tooltip_text(Some(nombre));
            let muestra = gtk::DrawingArea::new();
            muestra.set_content_width(16);
            muestra.set_content_height(16);
            let c = *c;
            muestra.set_draw_func(move |_, cr, w, h| {
                let r = w.min(h) as f64 / 2.0;
                cr.arc(w as f64 / 2.0, h as f64 / 2.0, r - 1.0, 0.0, std::f64::consts::TAU);
                cr.set_source_rgb(c.0, c.1, c.2);
                let _ = cr.fill_preserve();
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.35);
                cr.set_line_width(1.0);
                let _ = cr.stroke();
            });
            b.set_child(Some(&muestra));
            match &primero {
                Some(p) => b.set_group(Some(p)),
                None => primero = Some(b.clone()),
            }
            b.set_active(i == 0);
            let w = Rc::downgrade(&ed);
            b.connect_toggled(move |b| {
                if b.is_active()
                    && let Some(ed) = w.upgrade()
                {
                    ed.color.set(c);
                }
            });
            colores.append(&b);
        }

        // ── Grosores ──
        let mut primero: Option<gtk::ToggleButton> = None;
        for (i, (nombre, g)) in GROSORES.iter().enumerate() {
            let b = gtk::ToggleButton::new();
            b.add_css_class("plano");
            b.add_css_class("anotar-herr");
            b.set_tooltip_text(Some(nombre));
            let muestra = gtk::DrawingArea::new();
            muestra.set_content_width(18);
            muestra.set_content_height(18);
            let g = *g;
            muestra.set_draw_func(move |area, cr, w, h| {
                let c = area.color();
                cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
                cr.arc(w as f64 / 2.0, h as f64 / 2.0, (g / 1.5).max(1.5), 0.0, std::f64::consts::TAU);
                let _ = cr.fill();
            });
            b.set_child(Some(&muestra));
            match &primero {
                Some(p) => b.set_group(Some(p)),
                None => primero = Some(b.clone()),
            }
            b.set_active(i == 1);
            let w = Rc::downgrade(&ed);
            b.connect_toggled(move |b| {
                if b.is_active()
                    && let Some(ed) = w.upgrade()
                {
                    ed.grosor.set(g);
                }
            });
            grosores.append(&b);
        }

        // ── Lienzo ──
        lienzo.set_draw_func({
            let w = Rc::downgrade(&ed);
            move |_, cr, ancho, alto| {
                if let Some(ed) = w.upgrade() {
                    ed.dibujar(cr, ancho as f64, alto as f64);
                }
            }
        });
        let arrastre = gtk::GestureDrag::new();
        arrastre.connect_drag_begin({
            let w = Rc::downgrade(&ed);
            move |_, x, y| {
                if let Some(ed) = w.upgrade() {
                    ed.empezar(ed.a_imagen(x, y));
                }
            }
        });
        arrastre.connect_drag_update({
            let w = Rc::downgrade(&ed);
            move |g, dx, dy| {
                if let (Some(ed), Some((x, y))) = (w.upgrade(), g.start_point()) {
                    ed.mover(ed.a_imagen(x + dx, y + dy));
                }
            }
        });
        arrastre.connect_drag_end({
            let w = Rc::downgrade(&ed);
            move |g, dx, dy| {
                if let (Some(ed), Some((x, y))) = (w.upgrade(), g.start_point()) {
                    ed.terminar(x, y, dx.hypot(dy) < 4.0);
                }
            }
        });
        lienzo.add_controller(arrastre);
        // El puntero cambia según la herramienta.
        let movimiento = gtk::EventControllerMotion::new();
        movimiento.connect_enter({
            let w = Rc::downgrade(&ed);
            move |_, _, _| {
                if let Some(ed) = w.upgrade() {
                    let nombre = if ed.herr.get() == Herr::Texto { "text" } else { "crosshair" };
                    ed.lienzo.set_cursor_from_name(Some(nombre));
                }
            }
        });
        lienzo.add_controller(movimiento);

        // ── Botones ──
        let conectar = |b: &gtk::Button, f: fn(&Rc<Editor>)| {
            let w = Rc::downgrade(&ed);
            b.connect_clicked(move |_| {
                if let Some(ed) = w.upgrade() {
                    f(&ed);
                }
            });
        };
        conectar(&b_deshacer, |ed| ed.deshacer());
        conectar(&b_rehacer, |ed| ed.rehacer());
        conectar(&b_copiar, |ed| ed.copiar());
        conectar(&b_guardar, |ed| {
            ed.guardar();
        });

        // ── Teclado ──
        let teclas = gtk::EventControllerKey::new();
        teclas.connect_key_pressed({
            let w = Rc::downgrade(&ed);
            move |_, tecla, _, mods| {
                let Some(ed) = w.upgrade() else { return glib::Propagation::Proceed };
                let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
                let mayus = mods.contains(gdk::ModifierType::SHIFT_MASK);
                let letra = tecla.to_lower().name().map(|n| n.to_string()).unwrap_or_default();
                match (ctrl, letra.as_str()) {
                    (true, "z") if mayus => ed.rehacer(),
                    (true, "z") => ed.deshacer(),
                    (true, "y") => ed.rehacer(),
                    (true, "c") => ed.copiar(),
                    (true, "s") => {
                        ed.guardar();
                    }
                    (true, "w") | (true, "q") => ed.win.close(),
                    (false, l) => {
                        let Some((h, _, _)) = HERRAMIENTAS.iter().find(|(_, _, k)| *k == l) else {
                            return glib::Propagation::Proceed;
                        };
                        for (hh, b) in ed.botones_herr.borrow().iter() {
                            if hh == h {
                                b.set_active(true);
                            }
                        }
                    }
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        });
        win.add_controller(teclas);

        // Al cerrar con cambios sin guardar, se pregunta.
        win.connect_close_request({
            let w = Rc::downgrade(&ed);
            move |win| {
                let Some(ed) = w.upgrade() else { return glib::Propagation::Proceed };
                if !ed.cambios.get() {
                    return glib::Propagation::Proceed;
                }
                let win = win.clone();
                glib::spawn_future_local(async move {
                    let (r, _) = dialogo::preguntar(
                        &win,
                        "¿Guardar las anotaciones?",
                        "Si cierras sin guardar se pierden. La imagen original no se toca.",
                        &[("Cancelar", Tono::Normal), ("Descartar", Tono::Peligro), ("Guardar", Tono::Destacado)],
                        None,
                    )
                    .await;
                    match r {
                        Some(1) => win.destroy(),
                        Some(2) => {
                            if ed.guardar() {
                                win.destroy();
                            }
                        }
                        _ => {}
                    }
                });
                glib::Propagation::Stop
            }
        });

        win.present();
        lienzo.grab_focus();
    }

    // ── Coordenadas ──

    fn a_imagen(&self, x: f64, y: f64) -> Punto {
        let (s, ox, oy) = self.vista.get();
        ((x - ox) / s, (y - oy) / s)
    }

    fn dentro(&self, (x, y): Punto) -> Punto {
        (x.clamp(0.0, self.ancho as f64), y.clamp(0.0, self.alto as f64))
    }

    // ── Dibujo con el ratón ──

    fn empezar(&self, p: Punto) {
        self.inicio.set(p);
        let forma = match self.herr.get() {
            Herr::Lapiz | Herr::Resaltar => Forma::Trazo(vec![p]),
            Herr::Flecha => Forma::Flecha(p, p),
            Herr::Recuadro => Forma::Recuadro(p, p),
            Herr::Pixelar => Forma::ZonaPixelar(self.dentro(p), self.dentro(p)),
            Herr::Recortar => Forma::Recorte(self.dentro(p), self.dentro(p)),
            Herr::Texto => return,
        };
        *self.actual.borrow_mut() = Some(Elemento {
            forma,
            color: self.color.get(),
            grosor: self.grosor.get(),
            resaltar: self.herr.get() == Herr::Resaltar,
        });
    }

    fn mover(&self, p: Punto) {
        let fuera = self.dentro(p);
        if let Some(el) = self.actual.borrow_mut().as_mut() {
            match &mut el.forma {
                Forma::Trazo(pts) => pts.push(p),
                Forma::Flecha(_, b) | Forma::Recuadro(_, b) => *b = p,
                Forma::ZonaPixelar(_, b) | Forma::Recorte(_, b) => *b = fuera,
                _ => {}
            }
        }
        self.lienzo.queue_draw();
    }

    fn terminar(self: &Rc<Self>, x: f64, y: f64, quieto: bool) {
        if self.herr.get() == Herr::Texto {
            if quieto {
                self.pedir_texto(x, y);
            }
            return;
        }
        let Some(mut el) = self.actual.borrow_mut().take() else { return };
        // Un clic sin arrastrar no deja nada (salvo un punto con el lápiz).
        let sirve = match &el.forma {
            Forma::Trazo(_) => true,
            Forma::Flecha(a, b) | Forma::Recuadro(a, b) => (a.0 - b.0).hypot(a.1 - b.1) > 4.0,
            Forma::ZonaPixelar(a, b) | Forma::Recorte(a, b) => (a.0 - b.0).abs() > 4.0 && (a.1 - b.1).abs() > 4.0,
            _ => false,
        };
        if !sirve {
            self.lienzo.queue_draw();
            return;
        }
        if let Forma::ZonaPixelar(a, b) = el.forma {
            let (x0, y0, w, h) = rect(a, b);
            el.forma = Forma::Pixelado((x0, y0), self.pixelar(x0 as i32, y0 as i32, w as i32, h as i32));
        }
        self.anadir(el);
    }

    fn anadir(&self, el: Elemento) {
        self.elementos.borrow_mut().push(el);
        self.rehacer.borrow_mut().clear();
        self.cambios.set(true);
        self.lienzo.queue_draw();
    }

    fn pedir_texto(self: &Rc<Self>, x: f64, y: f64) {
        let globo = gtk::Popover::new();
        globo.set_parent(&self.lienzo);
        globo.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
        globo.set_position(gtk::PositionType::Bottom);
        let entrada = gtk::Entry::new();
        entrada.set_placeholder_text(Some("Texto e Intro"));
        entrada.set_width_chars(24);
        globo.set_child(Some(&entrada));
        let p = self.a_imagen(x, y);
        entrada.connect_activate({
            let (w, globo) = (Rc::downgrade(self), globo.downgrade());
            move |e| {
                let txt = e.text().trim().to_string();
                if let Some(ed) = w.upgrade()
                    && !txt.is_empty()
                {
                    ed.anadir(Elemento {
                        forma: Forma::Texto(p, txt),
                        color: ed.color.get(),
                        grosor: ed.grosor.get(),
                        resaltar: false,
                    });
                }
                if let Some(g) = globo.upgrade() {
                    g.popdown();
                }
            }
        });
        globo.connect_closed(|g| {
            let g = g.clone();
            glib::idle_add_local_once(move || g.unparent());
        });
        globo.popup();
        entrada.grab_focus();
    }

    /// La zona elegida, en bloques del color medio de cada uno.
    fn pixelar(&self, x0: i32, y0: i32, w: i32, h: i32) -> cairo::ImageSurface {
        let (w, h) = (w.max(1), h.max(1));
        let bloque = ((w.max(h) / 14).clamp(8, 28)) as usize;
        let mut datos = vec![0u8; (w * h * 4) as usize];
        let (ancho, px) = (self.ancho as usize, &self.pixeles);
        let (w_, h_) = (w as usize, h as usize);
        for by in (0..h_).step_by(bloque) {
            for bx in (0..w_).step_by(bloque) {
                let (ey, ex) = ((by + bloque).min(h_), (bx + bloque).min(w_));
                let mut suma = [0u64; 4];
                let mut n = 0u64;
                for y in by..ey {
                    for x in bx..ex {
                        let i = ((y0 as usize + y) * ancho + x0 as usize + x) * 4;
                        if let Some(c) = px.get(i..i + 4) {
                            for k in 0..4 {
                                suma[k] += c[k] as u64;
                            }
                            n += 1;
                        }
                    }
                }
                let n = n.max(1);
                for y in by..ey {
                    for x in bx..ex {
                        let i = (y * w_ + x) * 4;
                        for k in 0..4 {
                            datos[i + k] = (suma[k] / n) as u8;
                        }
                    }
                }
            }
        }
        cairo::ImageSurface::create_for_data(datos, cairo::Format::ARgb32, w, h, w * 4).expect("superficie pixelada")
    }

    // ── Pintar ──

    fn dibujar(&self, cr: &cairo::Context, w: f64, h: f64) {
        let margen = 24.0;
        let s = ((w - margen * 2.0) / self.ancho as f64)
            .min((h - margen * 2.0) / self.alto as f64)
            .min(1.0)
            .max(0.05);
        let (ox, oy) = ((w - self.ancho as f64 * s) / 2.0, (h - self.alto as f64 * s) / 2.0);
        self.vista.set((s, ox, oy));
        cr.save().ok();
        cr.translate(ox, oy);
        cr.scale(s, s);
        // Sombra suave bajo la imagen.
        cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
        cr.rectangle(2.0 / s, 4.0 / s, self.ancho as f64, self.alto as f64);
        let _ = cr.fill();
        self.pintar(cr, true);
        cr.restore().ok();
    }

    /// Pinta la imagen y los elementos en coordenadas de la imagen. Con
    /// `vista`, el recorte se enseña oscureciendo lo que queda fuera; sin
    /// ella (al guardar) el recorte lo hace quien llama.
    fn pintar(&self, cr: &cairo::Context, vista: bool) {
        let _ = cr.set_source_surface(&self.base, 0.0, 0.0);
        let _ = cr.paint();
        let elementos = self.elementos.borrow();
        let actual = self.actual.borrow();
        for el in elementos.iter().chain(actual.iter()) {
            pintar_elemento(cr, el);
        }
        if vista && let Some((x, y, w, h)) = self.recorte_con_actual() {
            cr.set_fill_rule(cairo::FillRule::EvenOdd);
            cr.rectangle(0.0, 0.0, self.ancho as f64, self.alto as f64);
            cr.rectangle(x, y, w, h);
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.6);
            let _ = cr.fill();
            cr.set_fill_rule(cairo::FillRule::Winding);
            let (s, _, _) = self.vista.get();
            cr.rectangle(x, y, w, h);
            cr.set_source_rgb(1.0, 1.0, 1.0);
            cr.set_line_width(1.5 / s);
            cr.set_dash(&[6.0 / s, 4.0 / s], 0.0);
            let _ = cr.stroke();
            cr.set_dash(&[], 0.0);
        }
    }

    fn recorte_con_actual(&self) -> Option<(f64, f64, f64, f64)> {
        if let Some(Elemento { forma: Forma::Recorte(a, b), .. }) = self.actual.borrow().as_ref() {
            return Some(rect(*a, *b));
        }
        self.recorte()
    }

    /// El último recorte hecho (el que vale).
    fn recorte(&self) -> Option<(f64, f64, f64, f64)> {
        self.elementos.borrow().iter().rev().find_map(|e| match e.forma {
            Forma::Recorte(a, b) => Some(rect(a, b)),
            _ => None,
        })
    }

    // ── Órdenes ──

    fn deshacer(&self) {
        if let Some(el) = self.elementos.borrow_mut().pop() {
            self.rehacer.borrow_mut().push(el);
            self.cambios.set(!self.elementos.borrow().is_empty());
            self.lienzo.queue_draw();
        }
    }

    fn rehacer(&self) {
        if let Some(el) = self.rehacer.borrow_mut().pop() {
            self.elementos.borrow_mut().push(el);
            self.cambios.set(true);
            self.lienzo.queue_draw();
        }
    }

    /// La imagen final en PNG.
    fn png(&self) -> Option<glib::Bytes> {
        let (x, y, w, h) = self.recorte().unwrap_or((0.0, 0.0, self.ancho as f64, self.alto as f64));
        let (x, y) = (x.round(), y.round());
        let (w, h) = (w.round().max(1.0) as i32, h.round().max(1.0) as i32);
        let sup = cairo::ImageSurface::create(cairo::Format::ARgb32, w, h).ok()?;
        {
            let cr = cairo::Context::new(&sup).ok()?;
            cr.translate(-x, -y);
            self.pintar(&cr, false);
        }
        sup.flush();
        let paso = sup.stride() as usize;
        let mut sup = sup;
        let datos = sup.data().ok()?.to_vec();
        let textura = gdk::MemoryTexture::new(w, h, gdk::MemoryFormat::B8g8r8a8Premultiplied, &glib::Bytes::from_owned(datos), paso);
        Some(textura.save_to_png_bytes())
    }

    fn copiar(&self) {
        let Some(png) = self.png() else { return };
        // wl-copy se queda sirviendo la imagen aunque se cierre esta ventana.
        let hijo = std::process::Command::new("wl-copy")
            .args(["--type", "image/png"])
            .stdin(std::process::Stdio::piped())
            .spawn();
        match hijo {
            Ok(mut h) => {
                if let Some(mut entrada) = h.stdin.take() {
                    let _ = entrada.write_all(&png);
                }
                std::thread::spawn(move || {
                    let _ = h.wait();
                });
                self.pie.set_text("Imagen copiada al portapapeles");
            }
            Err(e) => self.pie.set_text(&format!("No pude copiar: {e}")),
        }
    }

    /// Guarda «NOMBRE (anotada).png» junto al original; `true` si salió bien.
    fn guardar(&self) -> bool {
        let Some(png) = self.png() else { return false };
        let destino = destino_libre(&self.ruta);
        match std::fs::write(&destino, &png) {
            Ok(()) => {
                self.cambios.set(false);
                let nombre = destino.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
                self.pie.set_text(&format!("Guardada como «{nombre}»"));
                true
            }
            Err(e) => {
                self.pie.set_text(&format!("No pude guardar: {e}"));
                false
            }
        }
    }
}

fn destino_libre(original: &Path) -> PathBuf {
    let dir = original.parent().map(Path::to_path_buf).unwrap_or_default();
    let raiz = original.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "imagen".into());
    let raiz = raiz.trim_end_matches(" (anotada)").to_string();
    let mut n = 1;
    loop {
        let nombre = if n == 1 { format!("{raiz} (anotada).png") } else { format!("{raiz} (anotada {n}).png") };
        let p = dir.join(nombre);
        if !p.exists() {
            return p;
        }
        n += 1;
    }
}

/// (x, y, ancho, alto) de dos esquinas cualesquiera.
fn rect(a: Punto, b: Punto) -> (f64, f64, f64, f64) {
    (a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs())
}

fn pintar_elemento(cr: &cairo::Context, el: &Elemento) {
    let (r, g, b) = el.color;
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    match &el.forma {
        Forma::Trazo(pts) => {
            if el.resaltar {
                cr.set_source_rgba(r, g, b, 0.38);
                cr.set_line_width(el.grosor * 3.5);
                cr.set_line_cap(cairo::LineCap::Square);
            } else {
                cr.set_source_rgb(r, g, b);
                cr.set_line_width(el.grosor);
            }
            let Some(primero) = pts.first() else { return };
            cr.move_to(primero.0, primero.1);
            if pts.len() == 1 {
                cr.line_to(primero.0 + 0.1, primero.1);
            }
            for p in &pts[1..] {
                cr.line_to(p.0, p.1);
            }
            let _ = cr.stroke();
        }
        Forma::Flecha(a, bb) => {
            let ang = (bb.1 - a.1).atan2(bb.0 - a.0);
            let largo = (bb.0 - a.0).hypot(bb.1 - a.1);
            let punta = (el.grosor * 3.5 + 8.0).min(largo * 0.6);
            // El palo acaba donde empieza la punta, para que no asome.
            let fin = (bb.0 - ang.cos() * punta * 0.6, bb.1 - ang.sin() * punta * 0.6);
            sombra(cr, |cr| {
                cr.move_to(a.0, a.1);
                cr.line_to(fin.0, fin.1);
            }, el.grosor);
            cr.set_source_rgb(r, g, b);
            cr.set_line_width(el.grosor);
            cr.move_to(a.0, a.1);
            cr.line_to(fin.0, fin.1);
            let _ = cr.stroke();
            let abre = 0.42;
            cr.move_to(bb.0, bb.1);
            cr.line_to(bb.0 - punta * (ang - abre).cos(), bb.1 - punta * (ang - abre).sin());
            cr.line_to(bb.0 - punta * (ang + abre).cos(), bb.1 - punta * (ang + abre).sin());
            cr.close_path();
            let _ = cr.fill();
        }
        Forma::Recuadro(a, bb) => {
            let (x, y, w, h) = rect(*a, *bb);
            sombra(cr, |cr| cr.rectangle(x, y, w, h), el.grosor);
            cr.set_source_rgb(r, g, b);
            cr.set_line_width(el.grosor);
            cr.rectangle(x, y, w, h);
            let _ = cr.stroke();
        }
        Forma::Texto(p, txt) => {
            cr.select_font_face("Sans", cairo::FontSlant::Normal, cairo::FontWeight::Bold);
            cr.set_font_size(14.0 + el.grosor * 2.6);
            // Borde oscuro para que se lea sobre cualquier fondo.
            for (i, linea) in txt.lines().enumerate() {
                let alto = 14.0 + el.grosor * 2.6;
                cr.move_to(p.0, p.1 + alto * (0.85 + i as f64 * 1.2));
                cr.text_path(linea);
            }
            cr.set_source_rgba(0.0, 0.0, 0.0, 0.75);
            cr.set_line_width(3.0 + el.grosor * 0.3);
            let _ = cr.stroke_preserve();
            cr.set_source_rgb(r, g, b);
            let _ = cr.fill();
        }
        Forma::Pixelado(p, sup) => {
            let _ = cr.set_source_surface(sup, p.0, p.1);
            let _ = cr.paint();
        }
        Forma::ZonaPixelar(a, bb) => {
            let (x, y, w, h) = rect(*a, *bb);
            cr.rectangle(x, y, w, h);
            cr.set_source_rgba(0.5, 0.5, 0.5, 0.45);
            let _ = cr.fill_preserve();
            cr.set_source_rgba(1.0, 1.0, 1.0, 0.8);
            cr.set_line_width(1.0);
            let _ = cr.stroke();
        }
        // El recorte no se pinta: se aplica al guardar y se enseña aparte.
        Forma::Recorte(..) => {}
    }
}

/// Un contorno oscuro bajo la forma, para que destaque sobre fondos claros.
fn sombra(cr: &cairo::Context, camino: impl Fn(&cairo::Context), grosor: f64) {
    cr.save().ok();
    cr.translate(0.0, grosor * 0.25 + 0.5);
    camino(cr);
    cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
    cr.set_line_width(grosor + 2.0);
    let _ = cr.stroke();
    cr.restore().ok();
}

/// Iconos de las herramientas, dibujados (Adwaita no trae flecha, recuadro ni recorte).
fn icono_herr(h: Herr) -> gtk::DrawingArea {
    let a = gtk::DrawingArea::new();
    a.set_content_width(18);
    a.set_content_height(18);
    a.set_draw_func(move |area, cr, _, _| {
        let c = area.color();
        cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
        cr.set_line_width(1.7);
        cr.set_line_cap(cairo::LineCap::Round);
        cr.set_line_join(cairo::LineJoin::Round);
        match h {
            Herr::Lapiz => {
                cr.move_to(3.0, 14.0);
                cr.curve_to(6.0, 4.0, 9.0, 16.0, 15.0, 4.0);
                let _ = cr.stroke();
            }
            Herr::Resaltar => {
                cr.set_line_width(5.0);
                cr.set_line_cap(cairo::LineCap::Square);
                cr.move_to(4.0, 12.0);
                cr.line_to(14.0, 12.0);
                cr.push_group();
                let _ = cr.stroke();
                let _ = cr.pop_group_to_source();
                let _ = cr.paint_with_alpha(0.55);
                cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64);
                cr.set_line_width(1.7);
                cr.move_to(4.0, 6.0);
                cr.line_to(14.0, 6.0);
                let _ = cr.stroke();
            }
            Herr::Flecha => {
                cr.move_to(4.0, 14.0);
                cr.line_to(14.0, 4.0);
                cr.move_to(8.0, 4.0);
                cr.line_to(14.0, 4.0);
                cr.line_to(14.0, 10.0);
                let _ = cr.stroke();
            }
            Herr::Recuadro => {
                cr.rectangle(3.0, 4.5, 12.0, 9.0);
                let _ = cr.stroke();
            }
            Herr::Texto => {
                cr.move_to(4.0, 4.5);
                cr.line_to(14.0, 4.5);
                cr.move_to(9.0, 4.5);
                cr.line_to(9.0, 14.5);
                let _ = cr.stroke();
            }
            Herr::Pixelar => {
                for (i, j) in [(0, 0), (2, 0), (1, 1), (0, 2), (2, 2)] {
                    cr.rectangle(3.0 + i as f64 * 4.0, 3.0 + j as f64 * 4.0, 4.0, 4.0);
                }
                let _ = cr.fill();
            }
            Herr::Recortar => {
                cr.move_to(5.0, 2.0);
                cr.line_to(5.0, 13.0);
                cr.line_to(16.0, 13.0);
                cr.move_to(2.0, 5.0);
                cr.line_to(13.0, 5.0);
                cr.line_to(13.0, 16.0);
                let _ = cr.stroke();
            }
        }
    });
    a
}
