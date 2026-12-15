//! Visor de imágenes y PDF (`lumen visor [archivo]`). Solo lee: nunca
//! modifica ni borra lo que enseña.
//!
//! Todo se pinta en un único lienzo con desplazamiento propio: una imagen es
//! un documento de una página y un PDF, una columna de páginas. Así el zoom,
//! el giro y el arrastre son los mismos para los dos.

use crate::barra::{boton_icono, clase};
use crate::dialogo;
use crate::menu::Menu;
use gtk::prelude::*;
use gtk::{cairo, gdk, gdk_pixbuf, gio, glib, pango};
use poppler::SelectionStyle;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const IMAGENES: [&str; 17] = [
    "png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "avif", "heic", "heif", "jxl", "svg", "ico", "qoi",
    "tga", "jfif",
];
const ZOOM_MIN: f64 = 0.02;
const ZOOM_MAX: f64 = 32.0;
/// Un PDF mide en puntos (72 por pulgada); a 100 % se pinta a 96.
const BASE_PDF: f64 = 96.0 / 72.0;
const SEPARACION: f64 = 14.0;
/// Lado máximo, en píxeles, de una página o imagen en memoria.
const LADO_MAX: f64 = 8000.0;
const ACENTO: (f64, f64, f64) = (0.47, 0.68, 0.93);

#[derive(Clone, Copy, PartialEq)]
enum Ajuste {
    /// La página entera cabe en la ventana.
    Pagina,
    /// La página ocupa el ancho de la ventana.
    Ancho,
    /// Zoom elegido a mano.
    Libre,
}

enum Contenido {
    Nada,
    Imagen(cairo::ImageSurface),
    Pdf(poppler::Document),
}

/// Texto seleccionado en una página de PDF, en puntos de esa página.
#[derive(Clone, Copy)]
struct Seleccion {
    pagina: usize,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
    estilo: SelectionStyle,
}

/// Una coincidencia de la búsqueda: página y recuadro en puntos (origen arriba).
#[derive(Clone, Copy)]
struct Hallazgo {
    pagina: usize,
    x1: f64,
    y1: f64,
    x2: f64,
    y2: f64,
}

/// Página ya dibujada, con el zoom y el giro con que se hizo.
struct Hecha {
    imagen: cairo::ImageSurface,
    zoom: f64,
    giro: i32,
}

struct Visor {
    win: gtk::ApplicationWindow,
    lienzo: gtk::DrawingArea,
    barra_v: gtk::Scrollbar,
    vacio: gtk::Label,
    titulo: gtk::Label,
    b_ant: gtk::Button,
    b_sig: gtk::Button,
    b_zoom: gtk::Button,
    b_buscar: gtk::Button,
    caja_pagina: gtk::Box,
    entrada_pagina: gtk::Entry,
    total_paginas: gtk::Label,
    barra_buscar: gtk::Revealer,
    buscador: gtk::SearchEntry,
    cuenta: gtk::Label,
    pie: gtk::Label,
    pie_derecha: gtk::Label,
    superior: gtk::Box,
    pie_caja: gtk::Box,

    contenido: RefCell<Contenido>,
    /// Tamaño de cada página a zoom 1 y sin girar, en píxeles.
    paginas: RefCell<Vec<(f64, f64)>>,
    archivo: RefCell<Option<gio::File>>,
    peso: Cell<i64>,
    /// Los demás archivos de la misma carpeta que se saben abrir.
    hermanos: RefCell<Vec<PathBuf>>,
    zoom: Cell<f64>,
    ajuste: Cell<Ajuste>,
    giro: Cell<i32>,
    /// Desplazamiento: qué punto del documento está en la esquina de la vista.
    ox: Cell<f64>,
    oy: Cell<f64>,
    raton: Cell<(f64, f64)>,
    hechas: RefCell<HashMap<usize, Hecha>>,
    afinar: RefCell<Option<glib::SourceId>>,
    seleccion: Cell<Option<Seleccion>>,
    hallazgos: RefCell<Vec<Hallazgo>>,
    hallazgo: Cell<usize>,
    /// Cambia con cada carga y cada búsqueda: lo que venga de una anterior se descarta.
    tanda: Cell<u64>,
    sincronizando: Cell<bool>,
    /// Estado al empezar un gesto: (ox, oy) o el zoom.
    agarre: Cell<(f64, f64)>,
    zoom_gesto: Cell<f64>,
}

pub fn ejecutar(args: &[String]) -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("dev.lumen.Visor")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    app.connect_startup(|_| {
        crate::estilo();
    });
    app.connect_command_line(|app, orden| {
        let pedidos: Vec<gio::File> = orden
            .arguments()
            .iter()
            .skip(1)
            .filter(|a| !a.to_string_lossy().starts_with('-'))
            .map(|a| orden.create_file_for_arg(a))
            .collect();
        if pedidos.is_empty() {
            Visor::nuevo(app, None);
        }
        // Una ventana por archivo; con muchos, solo los primeros.
        for f in pedidos.into_iter().take(6) {
            Visor::nuevo(app, Some(f));
        }
        0.into()
    });
    let mut todos = vec!["lumen-visor".to_string()];
    todos.extend_from_slice(args);
    app.run_with_args(&todos)
}

fn extension(ruta: &Path) -> String {
    ruta.extension()
        .map(|e| e.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}

fn se_abre(ruta: &Path) -> bool {
    let e = extension(ruta);
    e == "pdf" || IMAGENES.contains(&e.as_str())
}

/// Decodifica una imagen (fuera del hilo de la interfaz) y la deja en el
/// formato de cairo: BGRA con el color ya multiplicado por la opacidad.
pub fn decodificar(ruta: &Path) -> Result<(i32, i32, Vec<u8>), String> {
    let p = gdk_pixbuf::Pixbuf::from_file(ruta).map_err(|e| e.message().to_string())?;
    // Las fotos del teléfono vienen giradas y lo dicen en sus metadatos.
    let p = p.apply_embedded_orientation().unwrap_or(p);
    let mayor = p.width().max(p.height()) as f64;
    let p = if mayor > LADO_MAX {
        let k = LADO_MAX / mayor;
        p.scale_simple(
            (p.width() as f64 * k) as i32,
            (p.height() as f64 * k) as i32,
            gdk_pixbuf::InterpType::Bilinear,
        )
        .ok_or("imagen demasiado grande")?
    } else {
        p
    };
    let (w, h, paso, canales) = (p.width() as usize, p.height() as usize, p.rowstride() as usize, p.n_channels() as usize);
    let origen = p.read_pixel_bytes();
    let mut destino = vec![0u8; w * h * 4];
    for y in 0..h {
        let fila = &origen[y * paso..];
        let salida = &mut destino[y * w * 4..(y + 1) * w * 4];
        for x in 0..w {
            let px = &fila[x * canales..];
            let a = if canales == 4 { px[3] as u32 } else { 255 };
            let mul = |c: u8| ((c as u32 * a + 127) / 255) as u8;
            // ARGB32 en memoria, en un equipo little-endian, es B G R A.
            salida[x * 4] = mul(px[2]);
            salida[x * 4 + 1] = mul(px[1]);
            salida[x * 4 + 2] = mul(px[0]);
            salida[x * 4 + 3] = a as u8;
        }
    }
    Ok((w as i32, h as i32, destino))
}

/// Coloca el sistema de coordenadas de cairo sobre una página de `w`×`h`
/// (sin girar) pintada con escala `s` y giro `giro`, con su esquina en el origen.
fn colocar(cr: &cairo::Context, w: f64, h: f64, s: f64, giro: i32) {
    match giro {
        90 => cr.translate(h * s, 0.0),
        180 => cr.translate(w * s, h * s),
        270 => cr.translate(0.0, w * s),
        _ => {}
    }
    cr.rotate(giro as f64 * std::f64::consts::PI / 180.0);
    cr.scale(s, s);
}

/// Lo contrario de `colocar`: de un punto de la página girada (ya dividido
/// por la escala) al punto de la página sin girar.
fn descolocar(x: f64, y: f64, w: f64, h: f64, giro: i32) -> (f64, f64) {
    match giro {
        90 => (y, h - x),
        180 => (w - x, h - y),
        270 => (w - y, x),
        _ => (x, y),
    }
}

impl Visor {
    fn nuevo(app: &gtk::Application, archivo: Option<gio::File>) {
        let win = gtk::ApplicationWindow::new(app);
        win.set_title(Some("Visor"));
        win.set_default_size(1000, 720);
        win.add_css_class("archivos");
        win.add_css_class("visor");

        let b_ant = boton_icono("go-previous-symbolic", "Anterior (←)");
        let b_sig = boton_icono("go-next-symbolic", "Siguiente (→)");
        let titulo = gtk::Label::new(Some("Visor"));
        titulo.add_css_class("visor-titulo");
        titulo.set_ellipsize(pango::EllipsizeMode::Middle);
        titulo.set_hexpand(true);
        titulo.set_xalign(0.0);
        titulo.set_margin_start(6);

        let entrada_pagina = gtk::Entry::new();
        entrada_pagina.add_css_class("visor-pagina");
        entrada_pagina.set_width_chars(4);
        entrada_pagina.set_max_width_chars(4);
        gtk::prelude::EditableExt::set_alignment(&entrada_pagina, 1.0);
        entrada_pagina.set_tooltip_text(Some("Ir a la página"));
        let total_paginas = gtk::Label::new(None);
        total_paginas.add_css_class("tenue");
        let caja_pagina = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        caja_pagina.append(&entrada_pagina);
        caja_pagina.append(&total_paginas);
        caja_pagina.set_margin_end(8);
        caja_pagina.set_visible(false);

        let b_menos = boton_icono("zoom-out-symbolic", "Alejar (−)");
        let b_zoom = gtk::Button::with_label("100 %");
        b_zoom.add_css_class("plano");
        b_zoom.add_css_class("visor-zoom");
        b_zoom.set_tooltip_text(Some("Tamaño"));
        let b_mas = boton_icono("zoom-in-symbolic", "Acercar (+)");
        let b_girar = boton_icono("object-rotate-right-symbolic", "Girar (R)");
        let b_buscar = boton_icono("system-search-symbolic", "Buscar en el documento (Ctrl+F)");
        b_buscar.set_visible(false);
        let b_menu = boton_icono("open-menu-symbolic", "Opciones");

        let superior = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        superior.add_css_class("archivos-superior");
        for w in [b_ant.upcast_ref::<gtk::Widget>(), b_sig.upcast_ref(), titulo.upcast_ref(), caja_pagina.upcast_ref()] {
            superior.append(w);
        }
        for w in [&b_menos, &b_zoom, &b_mas, &b_girar, &b_buscar, &b_menu] {
            superior.append(w);
        }

        let buscador = gtk::SearchEntry::new();
        buscador.set_placeholder_text(Some("Buscar en el documento…"));
        buscador.set_search_delay(250);
        buscador.set_hexpand(true);
        let cuenta = gtk::Label::new(None);
        cuenta.add_css_class("tenue");
        let b_previa = boton_icono("go-up-symbolic", "Coincidencia anterior (Mayús+Intro)");
        let b_proxima = boton_icono("go-down-symbolic", "Coincidencia siguiente (Intro)");
        let caja_buscar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        caja_buscar.add_css_class("archivos-buscar");
        caja_buscar.append(&buscador);
        caja_buscar.append(&cuenta);
        caja_buscar.append(&b_previa);
        caja_buscar.append(&b_proxima);
        let barra_buscar = gtk::Revealer::builder().transition_duration(140).child(&caja_buscar).build();

        let lienzo = gtk::DrawingArea::new();
        lienzo.set_hexpand(true);
        lienzo.set_vexpand(true);
        lienzo.set_focusable(true);
        let barra_v = gtk::Scrollbar::new(gtk::Orientation::Vertical, None::<&gtk::Adjustment>);
        barra_v.set_halign(gtk::Align::End);
        barra_v.set_visible(false);
        let vacio = gtk::Label::new(Some("Arrastra aquí una imagen o un PDF\no pulsa Ctrl+O para elegir uno"));
        vacio.set_justify(gtk::Justification::Center);
        vacio.add_css_class("tenue");
        vacio.add_css_class("archivos-vacio");
        vacio.set_can_target(false);
        let capas = gtk::Overlay::new();
        capas.set_child(Some(&lienzo));
        capas.add_overlay(&barra_v);
        capas.add_overlay(&vacio);

        let pie = gtk::Label::new(None);
        pie.set_halign(gtk::Align::Start);
        pie.set_hexpand(true);
        pie.set_ellipsize(pango::EllipsizeMode::End);
        let pie_derecha = gtk::Label::new(None);
        let pie_caja = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        pie_caja.add_css_class("archivos-pie");
        pie_caja.append(&pie);
        pie_caja.append(&pie_derecha);

        let columna = gtk::Box::new(gtk::Orientation::Vertical, 0);
        columna.append(&superior);
        columna.append(&barra_buscar);
        columna.append(&capas);
        columna.append(&pie_caja);
        win.set_child(Some(&columna));

        let v = Rc::new(Self {
            win,
            lienzo,
            barra_v,
            vacio,
            titulo,
            b_ant,
            b_sig,
            b_zoom,
            b_buscar,
            caja_pagina,
            entrada_pagina,
            total_paginas,
            barra_buscar,
            buscador,
            cuenta,
            pie,
            pie_derecha,
            superior,
            pie_caja,
            contenido: RefCell::new(Contenido::Nada),
            paginas: RefCell::default(),
            archivo: RefCell::default(),
            peso: Cell::new(0),
            hermanos: RefCell::default(),
            zoom: Cell::new(1.0),
            ajuste: Cell::new(Ajuste::Pagina),
            giro: Cell::new(0),
            ox: Cell::new(0.0),
            oy: Cell::new(0.0),
            raton: Cell::new((0.0, 0.0)),
            hechas: RefCell::default(),
            afinar: RefCell::default(),
            seleccion: Cell::new(None),
            hallazgos: RefCell::default(),
            hallazgo: Cell::new(0),
            tanda: Cell::new(0),
            sincronizando: Cell::new(false),
            agarre: Cell::new((0.0, 0.0)),
            zoom_gesto: Cell::new(1.0),
        });
        // Los manejadores guardan referencias débiles; esta es la fuerte.
        v.win.connect_destroy({
            let v = v.clone();
            move |_| {
                let _viva = &v;
            }
        });

        v.conectar(&b_menos, &b_mas, &b_girar, &b_menu, &b_previa, &b_proxima, &capas);
        v.pintar_barra();
        v.win.present();
        v.lienzo.grab_focus();
        if let Some(f) = archivo {
            v.abrir(f, true);
        }
    }

    fn debil(self: &Rc<Self>) -> std::rc::Weak<Self> {
        Rc::downgrade(self)
    }

    fn es_pdf(&self) -> bool {
        matches!(*self.contenido.borrow(), Contenido::Pdf(_))
    }

    fn hay(&self) -> bool {
        !matches!(*self.contenido.borrow(), Contenido::Nada)
    }

    // ── Geometría ──

    fn margen(&self) -> f64 {
        if self.es_pdf() { SEPARACION } else { 0.0 }
    }

    fn vista(&self) -> (f64, f64) {
        (self.lienzo.width().max(1) as f64, self.lienzo.height().max(1) as f64)
    }

    /// Tamaño de una página a zoom 1, ya girada.
    fn base(&self, i: usize) -> (f64, f64) {
        let (w, h) = self.paginas.borrow().get(i).copied().unwrap_or((1.0, 1.0));
        if self.giro.get() % 180 == 0 { (w, h) } else { (h, w) }
    }

    /// Tamaño de todo el documento en píxeles, al zoom actual.
    fn extension_total(&self) -> (f64, f64) {
        let (z, m, n) = (self.zoom.get(), self.margen(), self.paginas.borrow().len());
        let mut ancho: f64 = 0.0;
        let mut alto = 0.0;
        for i in 0..n {
            let (w, h) = self.base(i);
            ancho = ancho.max(w * z);
            alto += h * z;
        }
        (ancho + 2.0 * m, alto + 2.0 * m + SEPARACION * n.saturating_sub(1) as f64)
    }

    /// Dónde cae la esquina del documento en la vista: centrado si cabe, y si no, desplazado.
    fn origen(&self) -> (f64, f64) {
        let ((vw, vh), (cw, ch)) = (self.vista(), self.extension_total());
        (
            if cw <= vw { ((vw - cw) / 2.0).floor() } else { -self.ox.get() },
            if ch <= vh { ((vh - ch) / 2.0).floor() } else { -self.oy.get() },
        )
    }

    /// Recuadro de cada página en la vista: (x, y, ancho, alto).
    fn recuadros(&self) -> Vec<(f64, f64, f64, f64)> {
        let (z, m) = (self.zoom.get(), self.margen());
        let ((x0, y0), (cw, _)) = (self.origen(), self.extension_total());
        let mut y = y0 + m;
        (0..self.paginas.borrow().len())
            .map(|i| {
                let (w, h) = self.base(i);
                let r = (x0 + ((cw - w * z) / 2.0).floor(), y.floor(), w * z, h * z);
                y += h * z + SEPARACION;
                r
            })
            .collect()
    }

    /// Página que ocupa el centro de la vista.
    fn pagina_actual(&self) -> usize {
        let centro = self.vista().1 / 2.0;
        let recuadros = self.recuadros();
        recuadros
            .iter()
            .position(|r| r.1 + r.3 + SEPARACION / 2.0 >= centro)
            .unwrap_or(recuadros.len().saturating_sub(1))
    }

    /// De un punto de la vista a (página, punto en la página sin girar, a zoom 1).
    fn a_pagina(&self, x: f64, y: f64, solo: Option<usize>) -> Option<(usize, f64, f64)> {
        let recuadros = self.recuadros();
        let i = match solo {
            Some(i) => i,
            None => recuadros.iter().position(|r| x >= r.0 && x < r.0 + r.2 && y >= r.1 && y < r.1 + r.3)?,
        };
        let r = recuadros.get(i)?;
        let z = self.zoom.get();
        let (w, h) = self.paginas.borrow().get(i).copied()?;
        let (px, py) = descolocar((x - r.0) / z, (y - r.1) / z, w, h, self.giro.get());
        Some((i, px.clamp(0.0, w), py.clamp(0.0, h)))
    }

    fn zoom_para(&self, ajuste: Ajuste) -> f64 {
        let ((vw, vh), m) = (self.vista(), self.margen());
        let i = self.pagina_actual();
        let (w, h) = self.base(i);
        let ancho_max = (0..self.paginas.borrow().len()).map(|i| self.base(i).0).fold(1.0, f64::max);
        let z = match ajuste {
            Ajuste::Ancho => (vw - 2.0 * m) / ancho_max,
            // Una imagen pequeña no se agranda para llenar la ventana.
            _ if !self.es_pdf() => ((vw - 2.0 * m) / w).min((vh - 2.0 * m) / h).min(1.0),
            _ => ((vw - 2.0 * m) / w).min((vh - 2.0 * m) / h),
        };
        z.clamp(ZOOM_MIN, ZOOM_MAX)
    }

    /// Mantiene el desplazamiento dentro del documento y pone al día barra, pie y dibujo.
    fn asentar(self: &Rc<Self>) {
        let ((vw, vh), (cw, ch)) = (self.vista(), self.extension_total());
        self.ox.set(self.ox.get().clamp(0.0, (cw - vw).max(0.0)));
        self.oy.set(self.oy.get().clamp(0.0, (ch - vh).max(0.0)));
        self.sincronizando.set(true);
        let aj = self.barra_v.adjustment();
        aj.configure(self.oy.get(), 0.0, ch.max(vh), 60.0, vh * 0.9, vh);
        self.sincronizando.set(false);
        self.barra_v.set_visible(self.hay() && ch > vh + 1.0);
        self.pintar_barra();
        self.lienzo.queue_draw();
    }

    /// Cambia el zoom dejando quieto el punto `ancla` de la vista (o su centro).
    fn poner_zoom(self: &Rc<Self>, z: f64, ancla: Option<(f64, f64)>) {
        let z = z.clamp(ZOOM_MIN, ZOOM_MAX);
        let (vw, vh) = self.vista();
        let (ax, ay) = ancla.unwrap_or((vw / 2.0, vh / 2.0));
        let ((x0, y0), (cw, ch)) = (self.origen(), self.extension_total());
        // Qué parte del documento hay bajo el ancla, de 0 a 1.
        let (u, w) = ((ax - x0) / cw.max(1.0), (ay - y0) / ch.max(1.0));
        self.zoom.set(z);
        let (cw, ch) = self.extension_total();
        self.ox.set(u * cw - ax);
        self.oy.set(w * ch - ay);
        self.asentar();
        self.pedir_afinado();
    }

    fn ajustar(self: &Rc<Self>, ajuste: Ajuste) {
        self.ajuste.set(ajuste);
        if ajuste != Ajuste::Libre {
            self.poner_zoom(self.zoom_para(ajuste), None);
        }
    }

    fn acercar(self: &Rc<Self>, factor: f64, ancla: Option<(f64, f64)>) {
        self.ajuste.set(Ajuste::Libre);
        self.poner_zoom(self.zoom.get() * factor, ancla);
    }

    fn girar(self: &Rc<Self>) {
        self.giro.set((self.giro.get() + 90) % 360);
        self.hechas.borrow_mut().clear();
        match self.ajuste.get() {
            Ajuste::Libre => self.asentar(),
            a => self.ajustar(a),
        }
    }

    fn desplazar(self: &Rc<Self>, dx: f64, dy: f64) {
        self.ox.set(self.ox.get() + dx);
        self.oy.set(self.oy.get() + dy);
        self.asentar();
    }

    /// Lleva la página `i` arriba de la vista.
    fn ir_a_pagina(self: &Rc<Self>, i: usize) {
        let n = self.paginas.borrow().len();
        if n == 0 {
            return;
        }
        let i = i.min(n - 1);
        let (z, m) = (self.zoom.get(), self.margen());
        let antes: f64 = (0..i).map(|k| self.base(k).1 * z + SEPARACION).sum();
        self.oy.set(antes + m - SEPARACION / 2.0);
        self.asentar();
    }

    // ── Abrir ──

    fn abrir(self: &Rc<Self>, archivo: gio::File, relistar: bool) {
        let tanda = self.tanda.get() + 1;
        self.tanda.set(tanda);
        let Some(ruta) = archivo.path() else {
            self.fallo(&archivo, "solo se abren archivos de este equipo");
            return;
        };
        if relistar {
            self.listar(&ruta);
        }
        let peso = archivo
            .query_info("standard::size", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
            .map_or(0, |i| i.size());
        if extension(&ruta) == "pdf" {
            self.abrir_pdf(archivo, peso, None);
            return;
        }
        self.pie.set_text("Abriendo…");
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(decodificar(&ruta));
        });
        let v = self.debil();
        glib::spawn_future_local(async move {
            let Ok(resultado) = rx.recv().await else { return };
            let Some(v) = v.upgrade() else { return };
            if v.tanda.get() != tanda {
                return;
            }
            let imagen = resultado.and_then(|(w, h, datos)| {
                cairo::ImageSurface::create_for_data(datos, cairo::Format::ARgb32, w, h, w * 4).map_err(|e| e.to_string())
            });
            match imagen {
                Ok(imagen) => {
                    let paginas = vec![(imagen.width() as f64, imagen.height() as f64)];
                    v.mostrar(archivo, peso, Contenido::Imagen(imagen), paginas);
                }
                Err(e) => v.fallo(&archivo, &e),
            }
        });
    }

    fn abrir_pdf(self: &Rc<Self>, archivo: gio::File, peso: i64, clave: Option<String>) {
        match poppler::Document::from_gfile(&archivo, clave.as_deref(), gio::Cancellable::NONE) {
            Ok(doc) => {
                let paginas: Vec<(f64, f64)> = (0..doc.n_pages())
                    .filter_map(|i| doc.page(i))
                    .map(|p| {
                        let (w, h) = p.size();
                        (w * BASE_PDF, h * BASE_PDF)
                    })
                    .collect();
                if paginas.is_empty() {
                    self.fallo(&archivo, "el documento no tiene páginas");
                } else {
                    self.mostrar(archivo, peso, Contenido::Pdf(doc), paginas);
                }
            }
            Err(e) if e.matches(poppler::Error::Encrypted) => {
                let v = self.clone();
                glib::spawn_future_local(async move {
                    let titulo = if clave.is_some() { "Contraseña incorrecta. Prueba otra vez" } else { "Este PDF pide una contraseña" };
                    match dialogo::pedir_texto(&v.win, titulo, "Abrir", "", 0).await {
                        Some(nueva) => v.abrir_pdf(archivo, peso, Some(nueva)),
                        None if !v.hay() => v.fallo(&archivo, "está protegido con contraseña"),
                        None => {}
                    }
                });
            }
            Err(e) => self.fallo(&archivo, e.message()),
        }
    }

    fn mostrar(self: &Rc<Self>, archivo: gio::File, peso: i64, contenido: Contenido, paginas: Vec<(f64, f64)>) {
        let pdf = matches!(contenido, Contenido::Pdf(_));
        *self.contenido.borrow_mut() = contenido;
        *self.paginas.borrow_mut() = paginas;
        *self.archivo.borrow_mut() = Some(archivo.clone());
        self.peso.set(peso);
        self.hechas.borrow_mut().clear();
        self.seleccion.set(None);
        self.hallazgos.borrow_mut().clear();
        self.giro.set(0);
        self.ox.set(0.0);
        self.oy.set(0.0);
        self.vacio.set_visible(false);
        self.caja_pagina.set_visible(pdf);
        self.b_buscar.set_visible(pdf);
        if !pdf && self.barra_buscar.reveals_child() {
            self.barra_buscar.set_reveal_child(false);
        }
        self.buscador.set_text("");
        self.cuenta.set_text("");
        let nombre = archivo.basename().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        self.titulo.set_text(&nombre);
        self.win.set_title(Some(&nombre));
        // Un PDF se lee a lo ancho; una imagen se ve entera.
        self.ajuste.set(if pdf { Ajuste::Ancho } else { Ajuste::Pagina });
        self.zoom.set(self.zoom_para(self.ajuste.get()));
        self.asentar();
        self.lienzo.grab_focus();
    }

    fn fallo(self: &Rc<Self>, archivo: &gio::File, motivo: &str) {
        let nombre = archivo.basename().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        *self.contenido.borrow_mut() = Contenido::Nada;
        self.paginas.borrow_mut().clear();
        self.hechas.borrow_mut().clear();
        *self.archivo.borrow_mut() = Some(archivo.clone());
        self.caja_pagina.set_visible(false);
        self.b_buscar.set_visible(false);
        self.titulo.set_text(&nombre);
        self.win.set_title(Some(&nombre));
        self.vacio.set_text(&format!("No se puede abrir «{nombre}»\n{motivo}"));
        self.vacio.set_visible(true);
        self.asentar();
    }

    /// Apunta los archivos de la carpeta que se saben abrir, en orden natural
    /// («foto2» antes que «foto10»).
    fn listar(&self, ruta: &Path) {
        let mut lista: Vec<PathBuf> = ruta
            .parent()
            .and_then(|c| std::fs::read_dir(c).ok())
            .map(|d| d.flatten().map(|e| e.path()).filter(|p| se_abre(p) && p.is_file()).collect())
            .unwrap_or_default();
        let clave = |p: &PathBuf| {
            glib::FilenameCollationKey::from(p.file_name().unwrap_or_default().to_string_lossy().to_lowercase())
        };
        lista.sort_by_key(clave);
        if !lista.iter().any(|p| p == ruta) {
            lista.push(ruta.to_path_buf());
        }
        *self.hermanos.borrow_mut() = lista;
    }

    fn posicion(&self) -> Option<usize> {
        let ruta = self.archivo.borrow().as_ref()?.path()?;
        self.hermanos.borrow().iter().position(|p| *p == ruta)
    }

    /// Pasa al archivo anterior o siguiente de la carpeta.
    fn vecino(self: &Rc<Self>, paso: i32) {
        let n = self.hermanos.borrow().len() as i32;
        let Some(i) = self.posicion() else { return };
        if n < 2 {
            return;
        }
        let destino = self.hermanos.borrow()[(i as i32 + paso).rem_euclid(n) as usize].clone();
        self.abrir(gio::File::for_path(destino), false);
    }

    /// ← y →: en un PDF pasan de página; en una imagen, de archivo.
    fn paso(self: &Rc<Self>, paso: i32) {
        if self.es_pdf() {
            let i = self.pagina_actual() as i32 + paso;
            if i >= 0 {
                self.ir_a_pagina(i as usize);
            }
        } else {
            self.vecino(paso);
        }
    }

    fn elegir(self: &Rc<Self>) {
        let filtro = gtk::FileFilter::new();
        filtro.set_name(Some("Imágenes y PDF"));
        filtro.add_suffix("pdf");
        for e in IMAGENES {
            filtro.add_suffix(e);
        }
        let filtros = gio::ListStore::new::<gtk::FileFilter>();
        filtros.append(&filtro);
        let dialogo = gtk::FileDialog::builder().title("Abrir").modal(true).filters(&filtros).build();
        if let Some(carpeta) = self.archivo.borrow().as_ref().and_then(|f| f.parent()) {
            dialogo.set_initial_folder(Some(&carpeta));
        }
        let v = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(f) = dialogo.open_future(Some(&v.win)).await {
                v.abrir(f, true);
            }
        });
    }

    // ── Barra y pie ──

    fn pintar_barra(&self) {
        let hay = self.hay();
        let pdf = self.es_pdf();
        self.b_zoom.set_label(&format!("{} %", (self.zoom.get() * 100.0).round() as i64));
        let (n, i) = (self.hermanos.borrow().len(), self.posicion());
        let varios = if pdf { self.paginas.borrow().len() > 1 } else { n > 1 };
        self.b_ant.set_sensitive(hay && varios);
        self.b_sig.set_sensitive(hay && varios);
        if !hay {
            self.pie.set_text("");
            self.pie_derecha.set_text("");
            return;
        }
        let peso = glib::format_size(self.peso.get().max(0) as u64);
        if pdf {
            let total = self.paginas.borrow().len();
            let actual = self.pagina_actual() + 1;
            if !self.entrada_pagina.has_focus() {
                self.entrada_pagina.set_text(&actual.to_string());
            }
            self.total_paginas.set_text(&format!("de {total}"));
            self.pie.set_text(&format!("Página {actual} de {total} · {peso}"));
        } else {
            let (w, h) = self.paginas.borrow().first().copied().unwrap_or((0.0, 0.0));
            self.pie.set_text(&format!("{} × {} · {peso}", w as i64, h as i64));
        }
        self.pie_derecha.set_text(&match i {
            Some(i) if n > 1 => format!("{} de {n}", i + 1),
            _ => String::new(),
        });
    }

    // ── Dibujo ──

    /// Tras cambiar el zoom, las páginas de PDF se enseñan estiradas un momento
    /// y se vuelven a dibujar nítidas cuando el zoom se queda quieto.
    fn pedir_afinado(self: &Rc<Self>) {
        if !self.es_pdf() {
            return;
        }
        if let Some(id) = self.afinar.borrow_mut().take() {
            id.remove();
        }
        let v = self.debil();
        let id = glib::timeout_add_local_once(std::time::Duration::from_millis(140), move || {
            if let Some(v) = v.upgrade() {
                v.afinar.borrow_mut().take();
                let (z, g) = (v.zoom.get(), v.giro.get());
                v.hechas.borrow_mut().retain(|_, h| (h.zoom - z).abs() < 1e-6 && h.giro == g);
                v.lienzo.queue_draw();
            }
        });
        *self.afinar.borrow_mut() = Some(id);
    }

    /// Dibuja una página de PDF en una imagen, al zoom actual.
    fn hacer_pagina(&self, doc: &poppler::Document, i: usize) -> Option<Hecha> {
        let pagina = doc.page(i as i32)?;
        let (w, h) = self.paginas.borrow().get(i).copied()?;
        let (z, giro) = (self.zoom.get(), self.giro.get());
        let (bw, bh) = self.base(i);
        // Más resolución en pantallas densas, con un tope para no agotar la memoria.
        let mut densidad = z * self.lienzo.scale_factor() as f64;
        let mayor = bw.max(bh) * densidad;
        if mayor > LADO_MAX {
            densidad *= LADO_MAX / mayor;
        }
        let imagen = cairo::ImageSurface::create(
            cairo::Format::Rgb24,
            (bw * densidad).ceil().max(1.0) as i32,
            (bh * densidad).ceil().max(1.0) as i32,
        )
        .ok()?;
        let cr = cairo::Context::new(&imagen).ok()?;
        cr.set_source_rgb(1.0, 1.0, 1.0);
        let _ = cr.paint();
        colocar(&cr, w, h, densidad, giro);
        cr.scale(BASE_PDF, BASE_PDF);
        pagina.render(&cr);
        drop(cr);
        Some(Hecha { imagen, zoom: z, giro })
    }

    fn dibujar(&self, cr: &cairo::Context, vw: f64, vh: f64) {
        let contenido = self.contenido.borrow();
        let (z, giro) = (self.zoom.get(), self.giro.get());
        let recuadros = self.recuadros();
        let visibles: Vec<usize> = recuadros
            .iter()
            .enumerate()
            .filter(|(_, r)| r.1 < vh && r.1 + r.3 > 0.0 && r.0 < vw && r.0 + r.2 > 0.0)
            .map(|(i, _)| i)
            .collect();
        match &*contenido {
            Contenido::Nada => {}
            Contenido::Imagen(imagen) => {
                let Some(r) = recuadros.first() else { return };
                let (w, h) = (imagen.width() as f64, imagen.height() as f64);
                let _ = cr.save();
                cr.rectangle(r.0, r.1, r.2, r.3);
                cr.clip();
                cr.translate(r.0, r.1);
                colocar(cr, w, h, z, giro);
                if cr.set_source_surface(imagen, 0.0, 0.0).is_ok() {
                    // Muy ampliada se ven los píxeles tal cual, sin emborronar.
                    cr.source().set_filter(if z >= 4.0 { cairo::Filter::Nearest } else { cairo::Filter::Good });
                    let _ = cr.paint();
                }
                let _ = cr.restore();
            }
            Contenido::Pdf(doc) => {
                let mut hechas = self.hechas.borrow_mut();
                // Solo se guardan las páginas a la vista y sus vecinas.
                if let (Some(a), Some(b)) = (visibles.first(), visibles.last()) {
                    hechas.retain(|i, _| *i + 2 >= *a && *i <= *b + 2);
                }
                for &i in &visibles {
                    let r = recuadros[i];
                    // Sombra suave y página.
                    cr.set_source_rgba(0.0, 0.0, 0.0, 0.35);
                    cr.rectangle(r.0 - 1.0, r.1 - 1.0, r.2 + 2.0, r.3 + 3.0);
                    let _ = cr.fill();
                    let vale = hechas.get(&i).is_some_and(|h| h.giro == giro);
                    if !vale && let Some(h) = self.hacer_pagina(doc, i) {
                        hechas.insert(i, h);
                    }
                    let Some(hecha) = hechas.get(&i) else {
                        cr.set_source_rgb(1.0, 1.0, 1.0);
                        cr.rectangle(r.0, r.1, r.2, r.3);
                        let _ = cr.fill();
                        continue;
                    };
                    let _ = cr.save();
                    cr.rectangle(r.0, r.1, r.2, r.3);
                    cr.clip();
                    cr.translate(r.0, r.1);
                    cr.scale(r.2 / hecha.imagen.width() as f64, r.3 / hecha.imagen.height() as f64);
                    if cr.set_source_surface(&hecha.imagen, 0.0, 0.0).is_ok() {
                        let _ = cr.paint();
                    }
                    let _ = cr.restore();

                    let Some((w, h)) = self.paginas.borrow().get(i).copied() else { continue };
                    // Coincidencias de la búsqueda.
                    let actual = self.hallazgo.get();
                    for (k, m) in self.hallazgos.borrow().iter().enumerate().filter(|(_, m)| m.pagina == i) {
                        let _ = cr.save();
                        cr.translate(r.0, r.1);
                        colocar(cr, w, h, z * BASE_PDF, giro);
                        if k == actual {
                            cr.set_source_rgba(1.0, 0.62, 0.0, 0.5);
                        } else {
                            cr.set_source_rgba(1.0, 0.85, 0.2, 0.32);
                        }
                        cr.rectangle(m.x1, m.y1, m.x2 - m.x1, m.y2 - m.y1);
                        let _ = cr.fill();
                        let _ = cr.restore();
                    }
                    // Texto seleccionado.
                    if let Some(s) = self.seleccion.get().filter(|s| s.pagina == i)
                        && let Some(pagina) = doc.page(i as i32)
                    {
                        let escala = z * BASE_PDF;
                        let mut rect = poppler::Rectangle::new();
                        rect.set_x1(s.x1);
                        rect.set_y1(s.y1);
                        rect.set_x2(s.x2);
                        rect.set_y2(s.y2);
                        if let Some(region) = pagina.selected_region(escala, s.estilo, &mut rect) {
                            let _ = cr.save();
                            cr.translate(r.0, r.1);
                            // La región ya viene en píxeles: solo falta el giro.
                            colocar(cr, w * z, h * z, 1.0, giro);
                            cr.set_source_rgba(ACENTO.0, ACENTO.1, ACENTO.2, 0.38);
                            for k in 0..region.num_rectangles() {
                                let t = region.rectangle(k);
                                cr.rectangle(t.x() as f64, t.y() as f64, t.width() as f64, t.height() as f64);
                            }
                            let _ = cr.fill();
                            let _ = cr.restore();
                        }
                    }
                }
            }
        }
    }

    // ── Selección de texto (PDF) ──

    fn texto_elegido(&self) -> Option<String> {
        let s = self.seleccion.get()?;
        let Contenido::Pdf(doc) = &*self.contenido.borrow() else { return None };
        let pagina = doc.page(s.pagina as i32)?;
        let mut rect = poppler::Rectangle::new();
        rect.set_x1(s.x1);
        rect.set_y1(s.y1);
        rect.set_x2(s.x2);
        rect.set_y2(s.y2);
        pagina.selected_text(s.estilo, &mut rect).map(|t| t.to_string()).filter(|t| !t.is_empty())
    }

    #[allow(deprecated)]
    fn copiar(&self) {
        if let Some(texto) = self.texto_elegido() {
            self.win.clipboard().set_text(&texto);
            self.pie.set_text("Texto copiado.");
        } else if let Contenido::Imagen(imagen) = &*self.contenido.borrow() {
            // La imagen entera, tal como está en el archivo.
            if let Some(p) = gdk::pixbuf_get_from_surface(imagen, 0, 0, imagen.width(), imagen.height()) {
                self.win.clipboard().set_texture(&gdk::Texture::for_pixbuf(&p));
                self.pie.set_text("Imagen copiada.");
            }
        }
    }

    fn elegir_pagina_entera(&self) {
        if !self.es_pdf() {
            return;
        }
        let i = self.pagina_actual();
        let Some((w, h)) = self.paginas.borrow().get(i).copied() else { return };
        self.seleccion.set(Some(Seleccion {
            pagina: i,
            x1: 0.0,
            y1: 0.0,
            x2: w / BASE_PDF,
            y2: h / BASE_PDF,
            estilo: SelectionStyle::Glyph,
        }));
        self.lienzo.queue_draw();
    }

    // ── Búsqueda (PDF) ──

    fn alternar_busqueda(&self) {
        if !self.es_pdf() {
            return;
        }
        let abrir = !self.barra_buscar.reveals_child();
        self.barra_buscar.set_reveal_child(abrir);
        if abrir {
            self.buscador.grab_focus();
        } else {
            self.buscador.set_text("");
            self.hallazgos.borrow_mut().clear();
            self.cuenta.set_text("");
            self.lienzo.queue_draw();
            self.lienzo.grab_focus();
        }
    }

    /// Busca en todo el documento, de página en página y sin parar la interfaz.
    fn buscar(self: &Rc<Self>) {
        let tanda = self.tanda.get() + 1;
        self.tanda.set(tanda);
        self.hallazgos.borrow_mut().clear();
        self.hallazgo.set(0);
        self.lienzo.queue_draw();
        let texto = self.buscador.text().to_string();
        if texto.trim().chars().count() < 2 {
            self.cuenta.set_text("");
            return;
        }
        self.cuenta.set_text("Buscando…");
        let (v, pagina) = (self.debil(), Cell::new(0usize));
        let desde = self.pagina_actual();
        glib::idle_add_local(move || {
            let Some(v) = v.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if v.tanda.get() != tanda {
                return glib::ControlFlow::Break;
            }
            let i = pagina.get();
            let total = v.paginas.borrow().len();
            if i >= total {
                let n = v.hallazgos.borrow().len();
                if n == 0 {
                    v.cuenta.set_text("Sin coincidencias");
                } else {
                    // Se empieza por la primera que haya de la página actual en adelante.
                    let primera = v.hallazgos.borrow().iter().position(|h| h.pagina >= desde).unwrap_or(0);
                    v.ir_a_hallazgo(primera);
                }
                return glib::ControlFlow::Break;
            }
            if let Contenido::Pdf(doc) = &*v.contenido.borrow()
                && let Some(p) = doc.page(i as i32)
            {
                let alto = p.size().1;
                let mut lista = v.hallazgos.borrow_mut();
                for r in p.find_text(&texto) {
                    // Poppler mide estas cajas desde abajo; aquí todo va desde arriba.
                    lista.push(Hallazgo {
                        pagina: i,
                        x1: r.x1(),
                        y1: alto - r.y2(),
                        x2: r.x2(),
                        y2: alto - r.y1(),
                    });
                }
            }
            pagina.set(i + 1);
            glib::ControlFlow::Continue
        });
    }

    fn ir_a_hallazgo(self: &Rc<Self>, k: usize) {
        let n = self.hallazgos.borrow().len();
        if n == 0 {
            return;
        }
        let k = k % n;
        self.hallazgo.set(k);
        self.cuenta.set_text(&format!("{} de {n}", k + 1));
        let h = self.hallazgos.borrow()[k];
        // Se deja la coincidencia a un tercio de la altura de la vista.
        let (z, m) = (self.zoom.get(), self.margen());
        let antes: f64 = (0..h.pagina).map(|i| self.base(i).1 * z + SEPARACION).sum();
        let dentro = if self.giro.get() == 0 { h.y1 * BASE_PDF * z } else { 0.0 };
        self.oy.set(antes + m + dentro - self.vista().1 / 3.0);
        self.asentar();
    }

    fn hallazgo_vecino(self: &Rc<Self>, paso: i32) {
        let n = self.hallazgos.borrow().len() as i32;
        if n > 0 {
            self.ir_a_hallazgo((self.hallazgo.get() as i32 + paso).rem_euclid(n) as usize);
        }
    }

    // ── Pantalla completa ──

    fn pantalla_completa(&self, poner: bool) {
        if poner {
            self.win.fullscreen();
        } else {
            self.win.unfullscreen();
        }
        // A pantalla completa solo queda el contenido.
        self.superior.set_visible(!poner);
        self.pie_caja.set_visible(!poner);
        clase(&self.win, "completa", poner);
    }

    // ── Señales ──

    #[allow(clippy::too_many_arguments)]
    fn conectar(
        self: &Rc<Self>,
        b_menos: &gtk::Button,
        b_mas: &gtk::Button,
        b_girar: &gtk::Button,
        b_menu: &gtk::Button,
        b_previa: &gtk::Button,
        b_proxima: &gtk::Button,
        capas: &gtk::Overlay,
    ) {
        macro_rules! al_pulsar {
            ($boton:expr, $v:ident => $cuerpo:expr) => {
                $boton.connect_clicked({
                    let v = self.debil();
                    move |_| {
                        if let Some($v) = v.upgrade() {
                            $cuerpo;
                        }
                    }
                });
            };
        }
        al_pulsar!(self.b_ant, v => v.paso(-1));
        al_pulsar!(self.b_sig, v => v.paso(1));
        al_pulsar!(b_menos, v => v.acercar(1.0 / 1.25, None));
        al_pulsar!(b_mas, v => v.acercar(1.25, None));
        al_pulsar!(b_girar, v => v.girar());
        al_pulsar!(self.b_buscar, v => v.alternar_busqueda());
        al_pulsar!(b_previa, v => v.hallazgo_vecino(-1));
        al_pulsar!(b_proxima, v => v.hallazgo_vecino(1));
        self.b_zoom.connect_clicked({
            let v = self.debil();
            move |b| {
                if let Some(v) = v.upgrade() {
                    v.menu_zoom(b);
                }
            }
        });
        b_menu.connect_clicked({
            let v = self.debil();
            move |b| {
                if let Some(v) = v.upgrade() {
                    v.menu_opciones(b);
                }
            }
        });

        self.lienzo.set_draw_func({
            let v = self.debil();
            move |_, cr, w, h| {
                if let Some(v) = v.upgrade() {
                    v.dibujar(cr, w as f64, h as f64);
                }
            }
        });
        // Al cambiar el tamaño de la ventana se mantiene el ajuste elegido.
        self.lienzo.connect_resize({
            let v = self.debil();
            move |_, _, _| {
                let v = v.clone();
                glib::idle_add_local_once(move || {
                    if let Some(v) = v.upgrade() {
                        match v.ajuste.get() {
                            Ajuste::Libre => v.asentar(),
                            a if v.hay() => v.ajustar(a),
                            _ => {}
                        }
                    }
                });
            }
        });
        self.barra_v.adjustment().connect_value_changed({
            let v = self.debil();
            move |aj| {
                if let Some(v) = v.upgrade()
                    && !v.sincronizando.get()
                {
                    v.oy.set(aj.value());
                    v.asentar();
                }
            }
        });

        let puntero = gtk::EventControllerMotion::new();
        puntero.connect_motion({
            let v = self.debil();
            move |_, x, y| {
                if let Some(v) = v.upgrade() {
                    v.raton.set((x, y));
                }
            }
        });
        self.lienzo.add_controller(puntero);

        // Rueda: desplaza; con Ctrl (o si la imagen cabe entera) cambia el zoom.
        let rueda = gtk::EventControllerScroll::new(
            gtk::EventControllerScrollFlags::BOTH_AXES | gtk::EventControllerScrollFlags::KINETIC,
        );
        rueda.connect_scroll({
            let v = self.debil();
            move |c, dx, dy| {
                let Some(v) = v.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if !v.hay() {
                    return glib::Propagation::Proceed;
                }
                let ctrl = c.current_event_state().contains(gdk::ModifierType::CONTROL_MASK);
                let ((vw, vh), (cw, ch)) = (v.vista(), v.extension_total());
                let cabe = cw <= vw + 1.0 && ch <= vh + 1.0;
                let suave = c.unit() == gdk::ScrollUnit::Surface;
                if ctrl || (cabe && !v.es_pdf()) {
                    let paso = if suave { dy / 120.0 } else { dy * 0.18 };
                    v.acercar((-paso).exp(), Some(v.raton.get()));
                } else if suave {
                    v.desplazar(dx, dy);
                } else {
                    v.desplazar(dx * 70.0, dy * 70.0);
                }
                glib::Propagation::Stop
            }
        });
        self.lienzo.add_controller(rueda);

        // Pellizco en el panel táctil.
        let pellizco = gtk::GestureZoom::new();
        pellizco.connect_begin({
            let v = self.debil();
            move |_, _| {
                if let Some(v) = v.upgrade() {
                    v.zoom_gesto.set(v.zoom.get());
                }
            }
        });
        pellizco.connect_scale_changed({
            let v = self.debil();
            move |_, escala| {
                if let Some(v) = v.upgrade()
                    && v.hay()
                {
                    v.ajuste.set(Ajuste::Libre);
                    v.poner_zoom(v.zoom_gesto.get() * escala, Some(v.raton.get()));
                }
            }
        });
        self.lienzo.add_controller(pellizco);

        // Arrastrar con el botón principal: en una imagen la mueve; en un PDF
        // selecciona texto. Con el botón central se mueve siempre.
        for boton in [gdk::BUTTON_PRIMARY, gdk::BUTTON_MIDDLE] {
            let arrastre = gtk::GestureDrag::new();
            arrastre.set_button(boton);
            let elige = boton == gdk::BUTTON_PRIMARY;
            arrastre.connect_drag_begin({
                let v = self.debil();
                move |_, x, y| {
                    let Some(v) = v.upgrade() else { return };
                    v.lienzo.grab_focus();
                    v.agarre.set((v.ox.get(), v.oy.get()));
                    if elige && v.es_pdf() {
                        v.seleccion.set(v.a_pagina(x, y, None).map(|(i, px, py)| Seleccion {
                            pagina: i,
                            x1: px / BASE_PDF,
                            y1: py / BASE_PDF,
                            x2: px / BASE_PDF,
                            y2: py / BASE_PDF,
                            estilo: SelectionStyle::Glyph,
                        }));
                        v.lienzo.queue_draw();
                    } else {
                        v.lienzo.set_cursor_from_name(Some("grabbing"));
                    }
                }
            });
            arrastre.connect_drag_update({
                let v = self.debil();
                move |g, dx, dy| {
                    let Some(v) = v.upgrade() else { return };
                    if elige && v.es_pdf() {
                        let (Some(mut s), Some((x0, y0))) = (v.seleccion.get(), g.start_point()) else { return };
                        if let Some((_, px, py)) = v.a_pagina(x0 + dx, y0 + dy, Some(s.pagina)) {
                            s.x2 = px / BASE_PDF;
                            s.y2 = py / BASE_PDF;
                            v.seleccion.set(Some(s));
                            v.lienzo.queue_draw();
                        }
                    } else {
                        let (ox, oy) = v.agarre.get();
                        v.ox.set(ox - dx);
                        v.oy.set(oy - dy);
                        v.asentar();
                    }
                }
            });
            arrastre.connect_drag_end({
                let v = self.debil();
                move |_, dx, dy| {
                    let Some(v) = v.upgrade() else { return };
                    v.lienzo.set_cursor(None::<&gdk::Cursor>);
                    // Un clic sin arrastre no deja selección.
                    if elige && v.es_pdf() && dx.abs() < 2.0 && dy.abs() < 2.0 {
                        v.seleccion.set(None);
                        v.lienzo.queue_draw();
                    }
                }
            });
            self.lienzo.add_controller(arrastre);
        }

        // Doble clic: palabra (PDF) o alternar entre ajustar y 100 % (imagen). Triple: línea.
        let clic = gtk::GestureClick::new();
        clic.set_button(gdk::BUTTON_PRIMARY);
        clic.connect_released({
            let v = self.debil();
            move |_, veces, x, y| {
                let Some(v) = v.upgrade() else { return };
                if veces < 2 || !v.hay() {
                    return;
                }
                if v.es_pdf() {
                    v.seleccion.set(v.a_pagina(x, y, None).map(|(i, px, py)| Seleccion {
                        pagina: i,
                        x1: px / BASE_PDF,
                        y1: py / BASE_PDF,
                        x2: px / BASE_PDF,
                        y2: py / BASE_PDF,
                        estilo: if veces >= 3 { SelectionStyle::Line } else { SelectionStyle::Word },
                    }));
                    v.lienzo.queue_draw();
                } else if v.ajuste.get() == Ajuste::Pagina {
                    v.ajuste.set(Ajuste::Libre);
                    v.poner_zoom(1.0, Some((x, y)));
                } else {
                    v.ajustar(Ajuste::Pagina);
                }
            }
        });
        self.lienzo.add_controller(clic);

        // Menú con el botón derecho.
        let derecho = gtk::GestureClick::new();
        derecho.set_button(gdk::BUTTON_SECONDARY);
        derecho.connect_pressed({
            let v = self.debil();
            move |g, _, x, y| {
                if let Some(v) = v.upgrade() {
                    g.set_state(gtk::EventSequenceState::Claimed);
                    v.menu_contexto(x, y);
                }
            }
        });
        self.lienzo.add_controller(derecho);

        // Soltar un archivo sobre la ventana lo abre.
        let soltar = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        soltar.connect_drop({
            let v = self.debil();
            move |_, valor, _, _| {
                let (Some(v), Ok(lista)) = (v.upgrade(), valor.get::<gdk::FileList>()) else {
                    return false;
                };
                match lista.files().into_iter().next() {
                    Some(f) => {
                        v.abrir(f, true);
                        true
                    }
                    None => false,
                }
            }
        });
        capas.add_controller(soltar);

        self.entrada_pagina.connect_activate({
            let v = self.debil();
            move |e| {
                let Some(v) = v.upgrade() else { return };
                if let Ok(n) = e.text().trim().parse::<usize>() {
                    v.ir_a_pagina(n.saturating_sub(1));
                }
                v.lienzo.grab_focus();
            }
        });

        self.buscador.connect_search_changed({
            let v = self.debil();
            move |_| {
                if let Some(v) = v.upgrade()
                    && v.barra_buscar.reveals_child()
                {
                    v.buscar();
                }
            }
        });
        self.buscador.connect_activate({
            let v = self.debil();
            move |_| {
                if let Some(v) = v.upgrade() {
                    v.hallazgo_vecino(1);
                }
            }
        });
        self.buscador.connect_stop_search({
            let v = self.debil();
            move |_| {
                if let Some(v) = v.upgrade() {
                    v.alternar_busqueda();
                }
            }
        });
        let mayus_intro = gtk::EventControllerKey::new();
        mayus_intro.set_propagation_phase(gtk::PropagationPhase::Capture);
        mayus_intro.connect_key_pressed({
            let v = self.debil();
            move |_, tecla, _, estado| {
                if matches!(tecla, gdk::Key::Return | gdk::Key::KP_Enter)
                    && estado.contains(gdk::ModifierType::SHIFT_MASK)
                    && let Some(v) = v.upgrade()
                {
                    v.hallazgo_vecino(-1);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        self.buscador.add_controller(mayus_intro);

        let teclas = gtk::EventControllerKey::new();
        teclas.connect_key_pressed({
            let v = self.debil();
            move |_, tecla, _, estado| {
                let Some(v) = v.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if v.atajo(tecla, estado) {
                    glib::Propagation::Stop
                } else {
                    glib::Propagation::Proceed
                }
            }
        });
        self.win.add_controller(teclas);
    }

    fn atajo(self: &Rc<Self>, tecla: gdk::Key, estado: gdk::ModifierType) -> bool {
        let ctrl = estado.contains(gdk::ModifierType::CONTROL_MASK);
        let escribiendo = gtk::prelude::GtkWindowExt::focus(&self.win).is_some_and(|w| w.is::<gtk::Text>());
        let tecla = tecla.to_lower();
        let alto = self.vista().1;
        match tecla {
            gdk::Key::Escape => {
                if self.barra_buscar.reveals_child() {
                    self.alternar_busqueda();
                } else if escribiendo {
                    self.lienzo.grab_focus();
                } else if self.win.is_fullscreen() {
                    self.pantalla_completa(false);
                } else if self.seleccion.get().is_some() {
                    self.seleccion.set(None);
                    self.lienzo.queue_draw();
                } else {
                    return false;
                }
            }
            gdk::Key::F11 => self.pantalla_completa(!self.win.is_fullscreen()),
            gdk::Key::o if ctrl => self.elegir(),
            gdk::Key::f if ctrl => self.alternar_busqueda(),
            gdk::Key::w | gdk::Key::q if ctrl => self.win.close(),
            _ if escribiendo => return false,
            gdk::Key::c if ctrl => self.copiar(),
            gdk::Key::a if ctrl => self.elegir_pagina_entera(),
            // Con Alt se cambia siempre de archivo, también dentro de un PDF.
            gdk::Key::Right if estado.contains(gdk::ModifierType::ALT_MASK) => self.vecino(1),
            gdk::Key::Left if estado.contains(gdk::ModifierType::ALT_MASK) => self.vecino(-1),
            gdk::Key::Right => self.paso(1),
            gdk::Key::Left => self.paso(-1),
            gdk::Key::Down => self.desplazar(0.0, 70.0),
            gdk::Key::Up => self.desplazar(0.0, -70.0),
            gdk::Key::Page_Down | gdk::Key::space => {
                if self.es_pdf() { self.desplazar(0.0, alto * 0.9) } else { self.vecino(1) }
            }
            gdk::Key::Page_Up | gdk::Key::BackSpace => {
                if self.es_pdf() { self.desplazar(0.0, -alto * 0.9) } else { self.vecino(-1) }
            }
            gdk::Key::Home => {
                self.oy.set(0.0);
                self.asentar();
            }
            gdk::Key::End => {
                self.oy.set(f64::MAX);
                self.asentar();
            }
            gdk::Key::plus | gdk::Key::KP_Add | gdk::Key::equal => self.acercar(1.25, None),
            gdk::Key::minus | gdk::Key::KP_Subtract => self.acercar(1.0 / 1.25, None),
            gdk::Key::_0 | gdk::Key::KP_0 => self.ajustar(Ajuste::Pagina),
            gdk::Key::_1 | gdk::Key::KP_1 => {
                self.ajuste.set(Ajuste::Libre);
                self.poner_zoom(1.0, None);
            }
            gdk::Key::a => self.ajustar(Ajuste::Ancho),
            gdk::Key::r => self.girar(),
            gdk::Key::f => self.pantalla_completa(!self.win.is_fullscreen()),
            _ => return false,
        }
        true
    }

    // ── Menús ──

    fn menu_zoom(self: &Rc<Self>, boton: &gtk::Button) {
        let m = Menu::nuevo(boton);
        let opciones: [(&str, &str, Option<Ajuste>, f64); 5] = [
            ("Ajustar a la ventana", "0", Some(Ajuste::Pagina), 0.0),
            ("Ajustar al ancho", "A", Some(Ajuste::Ancho), 0.0),
            ("50 %", "", None, 0.5),
            ("100 %", "1", None, 1.0),
            ("200 %", "", None, 2.0),
        ];
        for (texto, atajo, ajuste, zoom) in opciones {
            let v = self.debil();
            m.opcion(texto, atajo, move || {
                let Some(v) = v.upgrade() else { return };
                match ajuste {
                    Some(a) => v.ajustar(a),
                    None => {
                        v.ajuste.set(Ajuste::Libre);
                        v.poner_zoom(zoom, None);
                    }
                }
            });
        }
        m.abrir(boton.width() as f64 / 2.0, boton.height() as f64);
    }

    fn llenar_menu(self: &Rc<Self>, m: &Menu) {
        macro_rules! opcion {
            ($texto:expr, $atajo:expr, $v:ident => $cuerpo:expr) => {
                m.opcion($texto, $atajo, {
                    let v = self.debil();
                    move || {
                        if let Some($v) = v.upgrade() {
                            $cuerpo;
                        }
                    }
                })
            };
        }
        opcion!("Abrir…", "Ctrl+O", v => v.elegir());
        let archivo = self.archivo.borrow().clone();
        let ruta = archivo.as_ref().and_then(|f| f.path());
        if self.hay() {
            if self.texto_elegido().is_some() {
                opcion!("Copiar el texto", "Ctrl+C", v => v.copiar());
            } else if !self.es_pdf() {
                opcion!("Copiar la imagen", "Ctrl+C", v => v.copiar());
            }
            if self.es_pdf() {
                opcion!("Seleccionar toda la página", "Ctrl+A", v => v.elegir_pagina_entera());
            }
        }
        if let Some(ruta) = &ruta {
            let texto = ruta.to_string_lossy().into_owned();
            opcion!("Copiar la ruta", "", v => v.win.clipboard().set_text(&texto));
            let texto = ruta.to_string_lossy().into_owned();
            m.opcion("Mostrar en Archivos", "", move || crate::abrir_modo(&["archivos", &texto]));
            if self.hay() && !self.es_pdf() {
                let texto = ruta.to_string_lossy().into_owned();
                m.opcion("Anotar…", "", move || crate::abrir_modo(&["anotar", &texto]));
            }
        }
        // Otras aplicaciones que saben abrir este tipo de archivo.
        if let Some(archivo) = &archivo
            && let Ok(info) = archivo.query_info("standard::content-type", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
            && let Some(tipo) = info.content_type()
        {
            let otras: Vec<gio::AppInfo> = gio::AppInfo::all_for_type(&tipo)
                .into_iter()
                .filter(|a| !a.id().is_some_and(|id| id == "dev.lumen.Visor.desktop" || id == "dev.lumen.Anotar.desktop"))
                .take(5)
                .collect();
            if !otras.is_empty() {
                m.separador();
                m.titulo("Abrir con");
                for app in otras {
                    let archivo = archivo.clone();
                    m.opcion(&app.display_name(), "", move || {
                        let ctx = gdk::Display::default().map(|d| d.app_launch_context());
                        if let Err(e) = app.launch(std::slice::from_ref(&archivo), ctx.as_ref()) {
                            eprintln!("lumen visor: {e}");
                        }
                    });
                }
            }
        }
        m.separador();
        opcion!("Girar", "R", v => v.girar());
        let completa = if self.win.is_fullscreen() { "Salir de pantalla completa" } else { "Pantalla completa" };
        opcion!(completa, "F11", v => v.pantalla_completa(!v.win.is_fullscreen()));
    }

    fn menu_opciones(self: &Rc<Self>, boton: &gtk::Button) {
        let m = Menu::nuevo(boton);
        self.llenar_menu(&m);
        m.abrir(boton.width() as f64 / 2.0, boton.height() as f64);
    }

    fn menu_contexto(self: &Rc<Self>, x: f64, y: f64) {
        let m = Menu::nuevo(&self.lienzo);
        self.llenar_menu(&m);
        m.abrir(x, y);
    }
}
