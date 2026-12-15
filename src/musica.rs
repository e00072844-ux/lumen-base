//! Música en la barra: un botón pequeño (como el de Pulso) que
//! sale solo mientras algún reproductor tiene algo puesto. Al pulsarlo se abre
//! un globo con lo que suena y en qué aplicación: carátula, avance y controles.
//! Se habla con los reproductores por MPRIS (D-Bus), sin abrirlos.

use crate::{Difusor, ajustes};
use gtk::prelude::*;
use gtk::{cairo, gdk, gdk_pixbuf, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

const RUTA: &str = "/org/mpris/MediaPlayer2";
const RAIZ: &str = "org.mpris.MediaPlayer2";
const JUGADOR: &str = "org.mpris.MediaPlayer2.Player";
const PROPIEDADES: &str = "org.freedesktop.DBus.Properties";

/// Lo que dice un reproductor.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Reproductor {
    /// Nombre en el bus (org.mpris.MediaPlayer2.…): a quién mandar las órdenes.
    bus: String,
    /// Nombre de la aplicación, p. ej. «Mozilla Firefox».
    app: String,
    /// Id de su .desktop, para el icono.
    escritorio: String,
    sonando: bool,
    titulo: String,
    artista: String,
    album: String,
    caratula: String,
    /// Id de la pista (para saltar a un punto con SetPosition).
    pista: String,
    /// Microsegundos.
    posicion: i64,
    duracion: i64,
    buscar: bool,
    siguiente: bool,
    anterior: bool,
}

// ── Lectura (fuera del hilo de la interfaz) ────────────────────────────────

fn leer() -> Vec<Reproductor> {
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return Vec::new();
    };
    let llamar = |destino: &str, ruta: &str, interfaz: &str, metodo: &str, args: Option<&glib::Variant>| {
        bus.call_sync(
            Some(destino),
            ruta,
            interfaz,
            metodo,
            args,
            None,
            gio::DBusCallFlags::NONE,
            800,
            gio::Cancellable::NONE,
        )
        .ok()
    };
    let Some(nombres) = llamar("org.freedesktop.DBus", "/org/freedesktop/DBus", "org.freedesktop.DBus", "ListNames", None)
    else {
        return Vec::new();
    };
    let nombres: Vec<String> = nombres.child_value(0).get().unwrap_or_default();
    let mut lista: Vec<Reproductor> = nombres
        .iter()
        .filter(|n| n.starts_with("org.mpris.MediaPlayer2."))
        .filter_map(|n| {
            let todas = |interfaz: &str| {
                llamar(n, RUTA, PROPIEDADES, "GetAll", Some(&(interfaz,).to_variant()))
                    .map(|v| glib::VariantDict::new(Some(&v.child_value(0))))
            };
            let (raiz, j) = (todas(RAIZ)?, todas(JUGADOR)?);
            let meta = glib::VariantDict::new(j.lookup_value("Metadata", None).as_ref());
            let titulo = texto(&meta, "xesam:title");
            if titulo.is_empty() {
                return None;
            }
            Some(Reproductor {
                bus: n.clone(),
                app: texto(&raiz, "Identity"),
                escritorio: texto(&raiz, "DesktopEntry"),
                sonando: texto(&j, "PlaybackStatus") == "Playing",
                titulo,
                artista: texto(&meta, "xesam:artist"),
                album: texto(&meta, "xesam:album"),
                caratula: texto(&meta, "mpris:artUrl"),
                pista: texto(&meta, "mpris:trackid"),
                posicion: numero(&j, "Position"),
                duracion: numero(&meta, "mpris:length"),
                buscar: si(&j, "CanSeek"),
                siguiente: si(&j, "CanGoNext"),
                anterior: si(&j, "CanGoPrevious"),
            })
        })
        .collect();
    // Lo que suena, primero.
    lista.sort_by_key(|r| !r.sonando);
    lista
}

/// Texto de una clave: cadena, ruta de objeto o lista de cadenas (artistas).
fn texto(d: &glib::VariantDict, clave: &str) -> String {
    let Some(v) = d.lookup_value(clave, None) else {
        return String::new();
    };
    if let Some(s) = v.str() {
        return s.trim().to_string();
    }
    v.get::<Vec<String>>().map(|l| l.join(", ")).unwrap_or_default()
}

fn numero(d: &glib::VariantDict, clave: &str) -> i64 {
    let Some(v) = d.lookup_value(clave, None) else { return 0 };
    v.get::<i64>()
        .or_else(|| v.get::<u64>().map(|n| n as i64))
        .or_else(|| v.get::<i32>().map(i64::from))
        .or_else(|| v.get::<f64>().map(|n| n as i64))
        .unwrap_or(0)
}

fn si(d: &glib::VariantDict, clave: &str) -> bool {
    d.lookup_value(clave, None).and_then(|v| v.get::<bool>()).unwrap_or(false)
}

// ── Estado compartido por las barras ───────────────────────────────────────

struct Estado {
    difusor: Rc<Difusor<Vec<Reproductor>>>,
    ultimo: RefCell<Vec<Reproductor>>,
    /// Cuándo se leyó lo último (para avanzar la posición entre lecturas).
    leido: Cell<Instant>,
    leyendo: Cell<bool>,
    pendiente: Cell<bool>,
    /// Globos abiertos: mientras haya alguno, se lee cada segundo.
    abiertos: Cell<u32>,
    _senales: Vec<(gio::DBusConnection, gio::SignalSubscription)>,
}

thread_local! {
    static ESTADO: RefCell<Option<Rc<Estado>>> = const { RefCell::new(None) };
}

fn estado() -> Rc<Estado> {
    if let Some(e) = ESTADO.with(|e| e.borrow().clone()) {
        return e;
    }
    let mut senales = Vec::new();
    if let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) {
        // Cambio de canción, pausa…: los reproductores lo avisan.
        let s1 = bus.subscribe_to_signal(
            None,
            Some(PROPIEDADES),
            Some("PropertiesChanged"),
            Some(RUTA),
            None,
            gio::DBusSignalFlags::NONE,
            |_| pedir(),
        );
        // Un reproductor que se abre o se cierra.
        let s2 = bus.subscribe_to_signal(
            Some("org.freedesktop.DBus"),
            Some("org.freedesktop.DBus"),
            Some("NameOwnerChanged"),
            Some("/org/freedesktop/DBus"),
            Some("org.mpris.MediaPlayer2"),
            gio::DBusSignalFlags::MATCH_ARG0_NAMESPACE,
            |_| pedir(),
        );
        senales.push((bus.clone(), s1));
        senales.push((bus, s2));
    }
    let e = Rc::new(Estado {
        difusor: Difusor::nuevo(),
        ultimo: RefCell::default(),
        leido: Cell::new(Instant::now()),
        leyendo: Cell::new(false),
        pendiente: Cell::new(false),
        abiertos: Cell::new(0),
        _senales: senales,
    });
    ESTADO.with(|x| *x.borrow_mut() = Some(e.clone()));
    // Cada segundo con un globo abierto (para el avance); si no, cada 5 s por
    // si algún reproductor no avisa.
    let vuelta = Cell::new(0u32);
    glib::timeout_add_seconds_local(1, move || {
        let n = vuelta.get().wrapping_add(1);
        vuelta.set(n);
        let abierto = ESTADO.with(|e| e.borrow().as_ref().is_some_and(|e| e.abiertos.get() > 0));
        if abierto || n % 5 == 0 {
            pedir();
        }
        glib::ControlFlow::Continue
    });
    // Las carátulas bajadas de internet no se guardan para siempre.
    std::thread::spawn(limpiar_caratulas);
    pedir();
    e
}

/// Lee los reproductores (en otro hilo) y avisa si algo cambió.
fn pedir() {
    let Some(e) = ESTADO.with(|e| e.borrow().clone()) else { return };
    if e.leyendo.replace(true) {
        e.pendiente.set(true);
        return;
    }
    crate::sistema::en_hilo(leer, move |lista| {
        e.leyendo.set(false);
        e.leido.set(Instant::now());
        let cambio = *e.ultimo.borrow() != lista;
        if cambio || e.abiertos.get() > 0 {
            *e.ultimo.borrow_mut() = lista.clone();
            e.difusor.emitir(&lista);
        }
        if e.pendiente.replace(false) {
            pedir();
        }
    });
}

/// Manda una orden a un reproductor (PlayPause, Next…).
fn mandar(bus: &str, metodo: &str, args: Option<glib::Variant>) {
    let Ok(conexion) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return;
    };
    conexion.call(
        Some(bus),
        RUTA,
        JUGADOR,
        metodo,
        args.as_ref(),
        None,
        gio::DBusCallFlags::NONE,
        2000,
        gio::Cancellable::NONE,
        |r| {
            if r.is_ok() {
                pedir();
            }
        },
    );
}

/// Saltar a un punto (microsegundos) de la pista que suena.
fn ir_a(r: &Reproductor, destino: i64) {
    match glib::variant::ObjectPath::try_from(r.pista.as_str()) {
        // Algunos (Nuclear) mandan «/» como pista: con ellos, mejor Seek.
        Ok(pista) if !r.pista.ends_with("/NoTrack") && r.pista != "/" => {
            mandar(&r.bus, "SetPosition", Some((pista, destino).to_variant()));
        }
        _ => mandar(&r.bus, "Seek", Some((destino - r.posicion,).to_variant())),
    }
}

// ── Carátulas ──────────────────────────────────────────────────────────────

fn dir_caratulas() -> PathBuf {
    glib::user_cache_dir().join("lumen/caratulas")
}

/// Bytes de la carátula: un archivo local, o una imagen de internet que se baja
/// una vez y se guarda unos días en ~/.cache/lumen/caratulas.
fn bajar_caratula(url: &str) -> Option<Vec<u8>> {
    if url.starts_with("file://") {
        let ruta = gio::File::for_uri(url).path()?;
        return std::fs::read(ruta).ok();
    }
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return None;
    }
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    url.hash(&mut h);
    let dir = dir_caratulas();
    let archivo = dir.join(format!("{:016x}", h.finish()));
    if let Ok(b) = std::fs::read(&archivo) {
        return Some(b);
    }
    std::fs::create_dir_all(&dir).ok()?;
    let parcial = archivo.with_extension("parcial");
    let ok = std::process::Command::new("curl")
        .args(["-fsSL", "--max-time", "8", "--max-filesize", "5000000", "-o"])
        .arg(&parcial)
        .arg(url)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .is_ok_and(|s| s.success());
    if !ok {
        let _ = std::fs::remove_file(&parcial);
        return None;
    }
    std::fs::rename(&parcial, &archivo).ok()?;
    std::fs::read(&archivo).ok()
}

/// La carátula recortada en cuadrado y a 128 px (se ve a 64; el doble, para
/// pantallas con escala). Las de YouTube son anchas: se queda el centro.
fn cuadrada(datos: &[u8]) -> Option<Vec<u8>> {
    let carga = gdk_pixbuf::PixbufLoader::new();
    let escrito = carga.write(datos);
    // Hay que cerrarlo siempre, aunque la escritura haya fallado.
    let cerrado = carga.close();
    escrito.ok()?;
    cerrado.ok()?;
    let p = carga.pixbuf()?;
    let lado = p.width().min(p.height());
    if lado <= 0 {
        return None;
    }
    let centro = p.new_subpixbuf((p.width() - lado) / 2, (p.height() - lado) / 2, lado, lado);
    centro
        .scale_simple(128, 128, gdk_pixbuf::InterpType::Bilinear)?
        .save_to_bufferv("png", &[])
        .ok()
}

fn limpiar_caratulas() {
    let Ok(dir) = std::fs::read_dir(dir_caratulas()) else { return };
    let limite = Duration::from_secs(3 * 24 * 3600);
    for e in dir.flatten() {
        let viejo = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok());
        if viejo.is_some_and(|v| v > limite) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

// ── Botón de la barra ──────────────────────────────────────────────────────

pub fn boton() -> gtk::MenuButton {
    let e = estado();
    let boton = gtk::MenuButton::new();
    boton.add_css_class("musica");
    boton.add_css_class("plano");
    boton.set_valign(gtk::Align::Center);
    boton.set_visible(false);

    // Tres barritas que bailan mientras suena; quietas en pausa.
    let barras = gtk::DrawingArea::new();
    barras.set_content_width(16);
    barras.set_content_height(16);
    barras.set_valign(gtk::Align::Center);
    let sonando = Rc::new(Cell::new(false));
    let inicio = Instant::now();
    barras.set_draw_func({
        let sonando = sonando.clone();
        move |w, cr, ancho, alto| dibujar_barras(w, cr, ancho, alto, sonando.get(), inicio.elapsed().as_secs_f64())
    });
    boton.set_child(Some(&barras));
    let baile: Rc<RefCell<Option<glib::SourceId>>> = Rc::default();

    let globo = gtk::Popover::new();
    globo.add_css_class("globo");
    globo.set_has_arrow(false);
    globo.set_offset(0, 8);
    let lista = gtk::Box::new(gtk::Orientation::Vertical, 10);
    lista.add_css_class("musica-globo");
    globo.set_child(Some(&lista));
    boton.set_popover(Some(&globo));
    let tarjetas: Rc<RefCell<HashMap<String, Rc<Tarjeta>>>> = Rc::default();

    let pintar = {
        let (lista, tarjetas) = (lista.clone(), tarjetas.clone());
        move |reproductores: &[Reproductor], desde: Duration| {
            let mut t = tarjetas.borrow_mut();
            // Fuera las de reproductores que ya no están.
            t.retain(|bus, tarjeta| {
                let sigue = reproductores.iter().any(|r| &r.bus == bus);
                if !sigue {
                    lista.remove(&tarjeta.caja);
                }
                sigue
            });
            // En el orden de la lista (lo que suena arriba).
            let mut anterior: Option<gtk::Widget> = None;
            for r in reproductores {
                let tarjeta = t.entry(r.bus.clone()).or_insert_with(|| Tarjeta::nueva()).clone();
                if tarjeta.caja.parent().is_none() {
                    lista.append(&tarjeta.caja);
                }
                lista.reorder_child_after(&tarjeta.caja, anterior.as_ref());
                anterior = Some(tarjeta.caja.clone().upcast());
                tarjeta.poner(r, desde);
            }
        }
    };

    globo.connect_show({
        let (boton, pintar, e) = (boton.downgrade(), pintar.clone(), e.clone());
        move |_| {
            if let Some(b) = boton.upgrade() {
                b.set_tooltip_text(None);
            }
            e.abiertos.set(e.abiertos.get() + 1);
            pintar(&e.ultimo.borrow(), e.leido.get().elapsed());
            pedir();
        }
    });
    globo.connect_hide({
        let e = e.clone();
        move |_| e.abiertos.set(e.abiertos.get().saturating_sub(1))
    });

    let debil = boton.downgrade();
    let globo_debil = globo.downgrade();
    e.difusor.oir(move |reproductores| {
        let Some(boton) = debil.upgrade() else { return };
        let hay = !reproductores.is_empty();
        boton.set_visible(hay && ajustes::actual().barra_musica);
        if !hay {
            boton.set_active(false);
        }
        let suena = reproductores.iter().any(|r| r.sonando);
        if sonando.replace(suena) != suena {
            barras.queue_draw();
        }
        // El baile: un repintado cada poco, solo mientras suena.
        let mut b = baile.borrow_mut();
        match (suena, b.is_some()) {
            (true, false) => {
                let area = barras.downgrade();
                *b = Some(glib::timeout_add_local(Duration::from_millis(180), move || {
                    let Some(a) = area.upgrade() else { return glib::ControlFlow::Break };
                    a.queue_draw();
                    glib::ControlFlow::Continue
                }));
            }
            (false, true) => {
                if let Some(id) = b.take() {
                    id.remove();
                }
            }
            _ => {}
        }
        let abierto = globo_debil.upgrade().is_some_and(|g| g.is_visible());
        if abierto {
            pintar(reproductores, Duration::ZERO);
        } else if let Some(r) = reproductores.first() {
            let quien = if r.artista.is_empty() { r.titulo.clone() } else { format!("{} — {}", r.titulo, r.artista) };
            let donde = if r.app.is_empty() { String::new() } else { format!("\n{}", r.app) };
            let pausa = if r.sonando { "" } else { " (en pausa)" };
            boton.set_tooltip_text(Some(&format!("{quien}{pausa}{donde}")));
        }
    });

    ajustes::oir({
        let (boton, globo, e) = (boton.downgrade(), globo.downgrade(), e.clone());
        move |a| {
            if let Some(b) = boton.upgrade() {
                b.set_visible(a.barra_musica && !e.ultimo.borrow().is_empty());
            }
            if let Some(g) = globo.upgrade() {
                let (pos, dx, dy) = crate::barra::globo_junto_a_barra(&a.barra_posicion);
                g.set_position(pos);
                g.set_offset(dx, dy);
            }
        }
    });
    boton
}

fn dibujar_barras(w: &gtk::DrawingArea, cr: &cairo::Context, ancho: i32, alto: i32, sonando: bool, t: f64) {
    let tinta = w.color();
    cr.set_source_rgba(tinta.red() as f64, tinta.green() as f64, tinta.blue() as f64, tinta.alpha() as f64);
    let (ancho, alto) = (ancho as f64, alto as f64);
    let grosor = 3.0;
    let hueco = (ancho - 3.0 * grosor) / 2.0;
    for i in 0..3 {
        let f = i as f64;
        let nivel = if sonando {
            // Cada barra a su ritmo, entre un cuarto y todo el alto.
            0.25 + 0.75 * (0.5 + 0.5 * (t * (5.0 + 1.7 * f) + f * 1.9).sin())
        } else {
            [0.45, 0.75, 0.3][i]
        };
        let h = (alto * nivel).max(grosor);
        let x = f * (grosor + hueco);
        let y = alto - h;
        let r = grosor / 2.0;
        cr.new_sub_path();
        cr.arc(x + r, y + r, r, std::f64::consts::PI, 0.0);
        cr.arc(x + r, alto - r, r, 0.0, std::f64::consts::PI);
        cr.close_path();
    }
    let _ = cr.fill();
}

// ── Tarjeta de un reproductor en el globo ──────────────────────────────────

struct Tarjeta {
    caja: gtk::Box,
    icono_app: gtk::Image,
    app: gtk::Label,
    caratula: gtk::Image,
    sin_caratula: gtk::Image,
    titulo: gtk::Label,
    artista: gtk::Label,
    avance: gtk::Box,
    escala: gtk::Scale,
    t_pos: gtk::Label,
    t_dur: gtk::Label,
    anterior: gtk::Button,
    pausa: gtk::Button,
    siguiente: gtk::Button,
    /// Lo último pintado: a quién van los botones.
    r: RefCell<Reproductor>,
    url_caratula: RefCell<String>,
    escritorio: RefCell<Option<String>>,
    /// Evita que pintar el avance vuelva a mandarlo como salto.
    pintando: Cell<bool>,
    /// Mientras se arrastra la barra, las lecturas no la mueven.
    tocado: Cell<Option<Instant>>,
}

impl Tarjeta {
    fn nueva() -> Rc<Self> {
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 10);
        caja.add_css_class("musica-tarjeta");

        // De dónde: icono y nombre de la aplicación.
        let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let icono_app = gtk::Image::new();
        icono_app.set_pixel_size(16);
        let app = gtk::Label::new(None);
        app.add_css_class("tenue");
        app.add_css_class("musica-app");
        app.set_halign(gtk::Align::Start);
        app.set_ellipsize(pango::EllipsizeMode::End);
        cabeza.append(&icono_app);
        cabeza.append(&app);
        caja.append(&cabeza);

        // Carátula y textos.
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let marco = gtk::Box::new(gtk::Orientation::Vertical, 0);
        marco.add_css_class("musica-caratula");
        marco.set_overflow(gtk::Overflow::Hidden);
        marco.set_size_request(64, 64);
        marco.set_valign(gtk::Align::Center);
        let caratula = gtk::Image::new();
        caratula.set_pixel_size(64);
        caratula.set_visible(false);
        let sin_caratula = gtk::Image::from_icon_name("folder-music-symbolic");
        sin_caratula.set_pixel_size(28);
        sin_caratula.set_vexpand(true);
        marco.append(&caratula);
        marco.append(&sin_caratula);
        fila.append(&marco);
        let textos = gtk::Box::new(gtk::Orientation::Vertical, 3);
        textos.set_valign(gtk::Align::Center);
        textos.set_hexpand(true);
        let titulo = gtk::Label::new(None);
        titulo.add_css_class("fuerte");
        titulo.set_wrap(true);
        titulo.set_wrap_mode(pango::WrapMode::WordChar);
        titulo.set_lines(2);
        titulo.set_ellipsize(pango::EllipsizeMode::End);
        let artista = gtk::Label::new(None);
        artista.add_css_class("tenue");
        artista.set_ellipsize(pango::EllipsizeMode::End);
        for l in [&titulo, &artista] {
            l.set_xalign(0.0);
            l.set_halign(gtk::Align::Start);
            l.set_max_width_chars(26);
            textos.append(l);
        }
        fila.append(&textos);
        caja.append(&fila);

        // Avance: barra para saltar y tiempos.
        let avance = gtk::Box::new(gtk::Orientation::Vertical, 0);
        let escala = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 1.0, 1.0);
        escala.add_css_class("musica-escala");
        let tiempos = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let t_pos = gtk::Label::new(None);
        let t_dur = gtk::Label::new(None);
        t_pos.set_hexpand(true);
        t_pos.set_halign(gtk::Align::Start);
        for t in [&t_pos, &t_dur] {
            t.add_css_class("tenue");
            t.add_css_class("musica-tiempo");
            tiempos.append(t);
        }
        avance.append(&escala);
        avance.append(&tiempos);
        caja.append(&avance);

        // Controles.
        let controles = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        controles.set_halign(gtk::Align::Center);
        let anterior = crate::barra::boton_icono("media-skip-backward-symbolic", "Anterior");
        let pausa = crate::barra::boton_icono("media-playback-start-symbolic", "Reproducir o pausar");
        pausa.add_css_class("musica-pausa");
        let siguiente = crate::barra::boton_icono("media-skip-forward-symbolic", "Siguiente");
        controles.append(&anterior);
        controles.append(&pausa);
        controles.append(&siguiente);
        caja.append(&controles);

        let t = Rc::new(Self {
            caja,
            icono_app,
            app,
            caratula,
            sin_caratula,
            titulo,
            artista,
            avance,
            escala,
            t_pos,
            t_dur,
            anterior,
            pausa,
            siguiente,
            r: RefCell::default(),
            url_caratula: RefCell::default(),
            escritorio: RefCell::default(),
            pintando: Cell::new(false),
            tocado: Cell::new(None),
        });
        for (b, metodo) in [(&t.anterior, "Previous"), (&t.pausa, "PlayPause"), (&t.siguiente, "Next")] {
            let yo = Rc::downgrade(&t);
            b.connect_clicked(move |_| {
                if let Some(yo) = yo.upgrade() {
                    mandar(&yo.r.borrow().bus, metodo, None);
                }
            });
        }
        let yo = Rc::downgrade(&t);
        t.escala.connect_value_changed(move |e| {
            let Some(yo) = yo.upgrade() else { return };
            if yo.pintando.get() {
                return;
            }
            yo.tocado.set(Some(Instant::now()));
            let destino = (e.value() * 1e6) as i64;
            yo.t_pos.set_text(&tiempo(destino));
            ir_a(&yo.r.borrow(), destino);
        });
        t
    }

    /// Pinta lo leído; `desde` es lo que pasó desde la lectura (avanza la posición).
    fn poner(self: &Rc<Self>, r: &Reproductor, desde: Duration) {
        *self.r.borrow_mut() = r.clone();
        self.app.set_text(if r.app.is_empty() { "Reproductor" } else { &r.app });
        if self.escritorio.borrow().as_deref() != Some(r.escritorio.as_str()) {
            *self.escritorio.borrow_mut() = Some(r.escritorio.clone());
            let buscado = format!("{}.desktop", r.escritorio.to_lowercase());
            let icono = (!r.escritorio.is_empty())
                .then(gio::AppInfo::all)
                .unwrap_or_default()
                .into_iter()
                .find(|a| a.id().is_some_and(|id| id.to_lowercase() == buscado))
                .and_then(|a| a.icon());
            match icono {
                Some(i) => self.icono_app.set_from_gicon(&i),
                None => self.icono_app.set_icon_name(Some("audio-x-generic-symbolic")),
            }
        }
        self.titulo.set_text(&r.titulo);
        let quien = [r.artista.as_str(), r.album.as_str()]
            .into_iter()
            .filter(|s| !s.is_empty())
            .collect::<Vec<_>>()
            .join(" · ");
        self.artista.set_text(&quien);
        self.artista.set_visible(!quien.is_empty());
        self.pausa.set_icon_name(if r.sonando { "media-playback-pause-symbolic" } else { "media-playback-start-symbolic" });
        self.anterior.set_sensitive(r.anterior);
        self.siguiente.set_sensitive(r.siguiente);

        // Avance: solo si se sabe cuánto dura (una radio en directo, no).
        let hay = r.duracion > 0;
        self.avance.set_visible(hay);
        if hay && !self.tocado.get().is_some_and(|t| t.elapsed() < Duration::from_millis(1500)) {
            let extra = if r.sonando { desde.as_micros() as i64 } else { 0 };
            let pos = (r.posicion + extra).clamp(0, r.duracion);
            self.pintando.set(true);
            self.escala.set_range(0.0, r.duracion as f64 / 1e6);
            self.escala.set_value(pos as f64 / 1e6);
            self.escala.set_sensitive(r.buscar);
            self.pintando.set(false);
            self.t_pos.set_text(&tiempo(pos));
            self.t_dur.set_text(&tiempo(r.duracion));
        }

        // Carátula: se carga solo si cambió.
        if *self.url_caratula.borrow() != r.caratula {
            *self.url_caratula.borrow_mut() = r.caratula.clone();
            self.caratula.set_visible(false);
            self.sin_caratula.set_visible(true);
            if !r.caratula.is_empty() {
                let (url, yo) = (r.caratula.clone(), Rc::downgrade(self));
                crate::sistema::en_hilo(
                    move || bajar_caratula(&url).and_then(|b| cuadrada(&b)).map(|b| (url, b)),
                    move |hecho| {
                        let (Some(yo), Some((url, bytes))) = (yo.upgrade(), hecho) else { return };
                        // Si mientras tanto cambió la canción, esta ya no vale.
                        if *yo.url_caratula.borrow() != url {
                            return;
                        }
                        if let Ok(t) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)) {
                            yo.caratula.set_paintable(Some(&t));
                            yo.caratula.set_visible(true);
                            yo.sin_caratula.set_visible(false);
                        }
                    },
                );
            }
        }
    }
}

/// «3:07» o «1:02:45».
fn tiempo(us: i64) -> String {
    let s = (us.max(0) / 1_000_000) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn tiempos() {
        assert_eq!(tiempo(0), "0:00");
        assert_eq!(tiempo(187_000_000), "3:07");
        assert_eq!(tiempo(3_838_000_000), "1:03:58");
    }

    #[test]
    fn lee_metadatos() {
        let d = glib::VariantDict::new(None);
        d.insert_value("xesam:title", &" Canción ".to_variant());
        d.insert_value("xesam:artist", &vec!["Ana".to_string(), "Luis".to_string()].to_variant());
        d.insert_value("mpris:length", &187_000_000u64.to_variant());
        d.insert_value(
            "mpris:trackid",
            &glib::variant::ObjectPath::try_from("/org/x/1").unwrap().to_variant(),
        );
        assert_eq!(texto(&d, "xesam:title"), "Canción");
        assert_eq!(texto(&d, "xesam:artist"), "Ana, Luis");
        assert_eq!(texto(&d, "mpris:trackid"), "/org/x/1");
        assert_eq!(numero(&d, "mpris:length"), 187_000_000);
        assert_eq!(texto(&d, "nada"), "");
    }
}
