//! Monitor del sistema (`lumen pulso [resumen|procesos|red]`): CPU, memoria,
//! GPU, batería, disco y red de un vistazo; lista de procesos con cerrar y
//! forzar; tráfico por aplicación.

use crate::barra::clase;
use crate::pulso_datos::{self as datos, AppRed, Proceso, Sistema};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::time::{Duration, Instant};

const TIC: Duration = Duration::from_millis(1500);
/// Muestras que caben en una curva.
const HISTORIA: usize = 80;
const MAX_FILAS: usize = 100;
const PESTANAS: [(&str, &str); 3] = [("resumen", "Resumen"), ("procesos", "Procesos"), ("red", "Red")];

pub fn ejecutar(args: &[String]) -> glib::ExitCode {
    let inicial = args
        .first()
        .and_then(|a| PESTANAS.iter().position(|(id, _)| id == a))
        .unwrap_or(0);
    // Sin NON_UNIQUE: abrirlo dos veces trae al frente el que ya hay.
    let app = gtk::Application::builder()
        .application_id("dev.lumen.Pulso")
        .flags(gio::ApplicationFlags::empty())
        .build();
    app.connect_activate(move |app| {
        if let Some(abierta) = app.active_window() {
            abierta.present();
            return;
        }
        crate::estilo();
        Pulso::nuevo(app, inicial);
    });
    app.run_with_args::<&str>(&[])
}

// ── Piezas ──────────────────────────────────────────────────────────────

/// Historial en línea, del color de acento.
#[derive(Clone)]
struct Curva {
    area: gtk::DrawingArea,
    datos: Rc<RefCell<VecDeque<f64>>>,
}

impl Curva {
    /// `tope` 0 = la escala se ajusta al mayor valor a la vista.
    fn nueva(tope: f64) -> Self {
        let area = gtk::DrawingArea::new();
        area.set_content_height(48);
        area.set_hexpand(true);
        area.set_vexpand(true);
        area.add_css_class("pulso-curva");
        let datos: Rc<RefCell<VecDeque<f64>>> = Rc::default();
        area.set_draw_func({
            let datos = datos.clone();
            move |area, cr, w, h| {
                let datos = datos.borrow();
                if datos.len() < 2 {
                    return;
                }
                let (w, h) = (w as f64, h as f64);
                let c = area.color();
                let (r, g, b) = (c.red() as f64, c.green() as f64, c.blue() as f64);
                let tope = if tope > 0.0 {
                    tope
                } else {
                    datos.iter().cloned().fold(1024.0, f64::max)
                };
                let paso = w / (HISTORIA - 1) as f64;
                let inicio = (HISTORIA - datos.len()) as f64;
                let punto = |i: usize, x: f64| {
                    ((inicio + i as f64) * paso, h - 1.0 - (x / tope).clamp(0.0, 1.0) * (h - 3.0))
                };
                let (x0, y0) = punto(0, datos[0]);
                cr.move_to(x0, y0);
                for (i, x) in datos.iter().enumerate().skip(1) {
                    let (px, py) = punto(i, *x);
                    cr.line_to(px, py);
                }
                cr.set_line_width(1.6);
                cr.set_line_join(gtk::cairo::LineJoin::Round);
                cr.set_source_rgba(r, g, b, 1.0);
                let _ = cr.stroke_preserve();
                cr.line_to(w, h);
                cr.line_to(x0, h);
                cr.close_path();
                cr.set_source_rgba(r, g, b, 0.16);
                let _ = cr.fill();
            }
        });
        Self { area, datos }
    }

    fn poner(&self, x: f64) {
        let mut d = self.datos.borrow_mut();
        if d.len() == HISTORIA {
            d.pop_front();
        }
        d.push_back(x);
        drop(d);
        self.area.queue_draw();
    }
}

/// Una barra por núcleo.
#[derive(Clone)]
struct Nucleos {
    area: gtk::DrawingArea,
    valores: Rc<RefCell<Vec<f64>>>,
}

impl Nucleos {
    fn nuevo() -> Self {
        let area = gtk::DrawingArea::new();
        area.set_content_height(24);
        area.set_hexpand(true);
        area.add_css_class("pulso-curva");
        area.set_tooltip_text(Some("Uso de cada núcleo"));
        let valores: Rc<RefCell<Vec<f64>>> = Rc::default();
        area.set_draw_func({
            let valores = valores.clone();
            move |area, cr, w, h| {
                let v = valores.borrow();
                if v.is_empty() {
                    return;
                }
                let (w, h) = (w as f64, h as f64);
                let c = area.color();
                let (r, g, b) = (c.red() as f64, c.green() as f64, c.blue() as f64);
                let ancho = w / v.len() as f64;
                for (i, x) in v.iter().enumerate() {
                    let izq = i as f64 * ancho + 1.0;
                    cr.set_source_rgba(r, g, b, 0.14);
                    cr.rectangle(izq, 0.0, ancho - 2.0, h);
                    let _ = cr.fill();
                    cr.set_source_rgba(r, g, b, 1.0);
                    let alto = h * (x / 100.0).clamp(0.0, 1.0);
                    cr.rectangle(izq, h - alto, ancho - 2.0, alto);
                    let _ = cr.fill();
                }
            }
        });
        Self { area, valores }
    }

    fn poner(&self, v: &[f64]) {
        *self.valores.borrow_mut() = v.to_vec();
        self.area.queue_draw();
    }
}

/// Tarjeta del resumen: título, cifra grande, detalle y (si la hay) curva.
struct Tarjeta {
    caja: gtk::Box,
    cifra: gtk::Label,
    detalle: gtk::Label,
    curva: Option<Curva>,
}

impl Tarjeta {
    fn nueva(titulo: &str, curva: Option<Curva>) -> Self {
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 4);
        caja.add_css_class("pulso-tarjeta");
        caja.set_hexpand(true);
        caja.set_vexpand(true);
        let t = gtk::Label::new(Some(titulo));
        t.add_css_class("pulso-titulo");
        t.set_xalign(0.0);
        caja.append(&t);
        let cifra = gtk::Label::new(Some("—"));
        cifra.add_css_class("pulso-cifra");
        cifra.set_xalign(0.0);
        cifra.set_ellipsize(pango::EllipsizeMode::End);
        caja.append(&cifra);
        let detalle = gtk::Label::new(None);
        detalle.add_css_class("tenue");
        detalle.add_css_class("cifra");
        detalle.set_xalign(0.0);
        detalle.set_wrap(true);
        // Dos renglones siempre: que la tarjeta no baile al cambiar el texto.
        detalle.set_lines(2);
        detalle.set_ellipsize(pango::EllipsizeMode::End);
        detalle.set_height_request(36);
        detalle.set_yalign(0.0);
        caja.append(&detalle);
        if let Some(c) = &curva {
            caja.append(&c.area);
        }
        Self {
            caja,
            cifra,
            detalle,
            curva,
        }
    }

    fn poner(&self, cifra: &str, detalle: &str, valor: f64) {
        self.cifra.set_text(cifra);
        self.detalle.set_text(detalle);
        if let Some(c) = &self.curva {
            c.poner(valor);
        }
    }
}

struct FilaProceso {
    caja: gtk::Box,
    nombre: gtk::Label,
    usuario: gtk::Label,
    pid: gtk::Label,
    cpu: gtk::Label,
    mem: gtk::Label,
    de: Rc<Cell<i32>>,
}

/// Etiqueta de una columna de la tabla de procesos.
pub fn columna(ancho: i32, derecha: bool) -> gtk::Label {
    let l = gtk::Label::new(None);
    l.set_xalign(if derecha { 1.0 } else { 0.0 });
    l.set_ellipsize(pango::EllipsizeMode::End);
    if ancho > 0 {
        l.set_width_chars(ancho);
        l.set_max_width_chars(ancho);
        l.add_css_class("cifra");
    } else {
        l.set_hexpand(true);
    }
    l
}

/// Una fila de piezas (botones o grupos) que, si no caben, bajan a la línea
/// siguiente: así la ventana cabe en media pantalla. Esconder una pieza
/// esconde también su hueco.
pub fn fila_que_baja(piezas: &[&gtk::Widget]) -> gtk::FlowBox {
    let f = gtk::FlowBox::new();
    f.add_css_class("fila-que-baja");
    f.set_selection_mode(gtk::SelectionMode::None);
    f.set_homogeneous(false);
    f.set_column_spacing(8);
    f.set_row_spacing(8);
    f.set_max_children_per_line(32);
    f.set_valign(gtk::Align::Start);
    // Sin esto, el espacio que sobra en una línea ensancha las piezas.
    f.set_halign(gtk::Align::Start);
    for p in piezas {
        f.append(*p);
        let Some(hueco) = p.parent() else { continue };
        hueco.set_focusable(false);
        hueco.set_visible(p.is_visible());
        let hueco = hueco.downgrade();
        p.connect_visible_notify(move |p| {
            if let Some(h) = hueco.upgrade() {
                h.set_visible(p.is_visible());
            }
        });
    }
    f
}

pub fn segmentos(nombres: &[(&'static str, &str)]) -> (gtk::Box, Vec<(&'static str, gtk::ToggleButton)>) {
    let caja = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    caja.add_css_class("opciones");
    caja.set_valign(gtk::Align::Center);
    let mut botones: Vec<(&'static str, gtk::ToggleButton)> = Vec::new();
    for (id, nombre) in nombres {
        let b = gtk::ToggleButton::with_label(nombre);
        if let Some((_, primero)) = botones.first() {
            b.set_group(Some(primero));
        }
        caja.append(&b);
        botones.push((*id, b));
    }
    (caja, botones)
}

fn grados(t: Option<f64>) -> String {
    t.map_or("—".into(), |g| format!("{g:.0} °C"))
}

fn tam(bytes: u64) -> String {
    glib::format_size(bytes).replace('\u{a0}', " ")
}

fn velocidad(bytes_s: f64) -> String {
    // «0 B/s» en vez de «0 bytes/s»: cabe en la tarjeta a media pantalla.
    format!("{}/s", tam(bytes_s.max(0.0) as u64).replace(" bytes", " B").replace(" byte", " B"))
}

fn duracion(s: u64) -> String {
    format!("{} h {:02} min", s / 3600, s % 3600 / 60)
}

// ── Ventana ─────────────────────────────────────────────────────────────

struct Pulso {
    pila: gtk::Stack,
    pie: gtk::Label,
    cpu: Tarjeta,
    nucleos: Nucleos,
    ram: Tarjeta,
    gpu: Tarjeta,
    bateria: Tarjeta,
    disco: Tarjeta,
    red: Tarjeta,
    buscador: gtk::SearchEntry,
    caja_filas: gtk::Box,
    filas: RefCell<Vec<FilaProceso>>,
    procesos: RefCell<Vec<Proceso>>,
    orden: Cell<&'static str>,
    elegido: Cell<Option<i32>>,
    /// PID de las filas a la vista, en orden.
    visibles: RefCell<Vec<i32>>,
    l_elegido: gtk::Label,
    b_cerrar: gtk::Button,
    b_forzar: gtk::Button,
    forzar_pedido: Cell<Option<Instant>>,
    caja_red: gtk::Box,
    /// Hasta cuándo el pie enseña un aviso en vez del estado.
    aviso_hasta: Cell<Option<Instant>>,
    /// Pestaña a la vista: el hilo de lectura solo lee lo que se enseña.
    pestana: Arc<AtomicU8>,
}

impl Pulso {
    fn nuevo(app: &gtk::Application, inicial: usize) {
        let ventana = gtk::ApplicationWindow::new(app);
        ventana.set_title(Some("Pulso"));
        ventana.set_default_size(1040, 700);
        ventana.add_css_class("pulso");

        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 14);
        raiz.add_css_class("pulso-raiz");
        let (tira, pestanas) = segmentos(&PESTANAS);
        tira.set_halign(gtk::Align::Center);
        raiz.append(&tira);
        let pila = gtk::Stack::new();
        pila.set_transition_type(gtk::StackTransitionType::Crossfade);
        pila.set_transition_duration(140);
        pila.set_vexpand(true);
        raiz.append(&pila);
        let pie = gtk::Label::new(None);
        pie.add_css_class("tenue");
        pie.add_css_class("cifra");
        pie.set_xalign(0.0);
        pie.set_ellipsize(pango::EllipsizeMode::End);
        raiz.append(&pie);
        ventana.set_child(Some(&raiz));

        // ── Resumen ──
        let rejilla = gtk::Grid::new();
        rejilla.set_row_spacing(12);
        rejilla.set_column_spacing(12);
        rejilla.set_column_homogeneous(true);
        rejilla.set_row_homogeneous(true);
        let cpu = Tarjeta::nueva("Procesador", Some(Curva::nueva(100.0)));
        let nucleos = Nucleos::nuevo();
        cpu.caja.append(&nucleos.area);
        let ram = Tarjeta::nueva("Memoria", Some(Curva::nueva(100.0)));
        let gpu = Tarjeta::nueva("Gráfica", Some(Curva::nueva(100.0)));
        let bateria = Tarjeta::nueva("Batería", Some(Curva::nueva(100.0)));
        let disco = Tarjeta::nueva("Disco", Some(Curva::nueva(0.0)));
        let red = Tarjeta::nueva("Red", Some(Curva::nueva(0.0)));
        for (i, t) in [&cpu, &ram, &gpu, &bateria, &disco, &red].iter().enumerate() {
            rejilla.attach(&t.caja, (i % 3) as i32, (i / 3) as i32, 1, 1);
        }
        pila.add_named(&rejilla, Some("resumen"));

        // ── Procesos ──
        let pag = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let arriba = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let buscador = gtk::SearchEntry::new();
        buscador.set_placeholder_text(Some("Buscar por nombre, orden o PID…"));
        buscador.set_search_delay(0);
        buscador.set_hexpand(true);
        arriba.append(&buscador);
        let (caja_orden, ordenes) =
            segmentos(&[("cpu", "Procesador"), ("mem", "Memoria"), ("nombre", "Nombre")]);
        caja_orden.set_tooltip_text(Some("Ordenar por"));
        arriba.append(&caja_orden);
        pag.append(&arriba);

        let cabecera = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        cabecera.add_css_class("pulso-cabecera");
        for (texto, ancho, derecha) in [
            ("Proceso", 0, false),
            ("Usuario", 10, false),
            ("PID", 8, true),
            ("Procesador", 10, true),
            ("Memoria", 10, true),
        ] {
            let l = columna(ancho, derecha);
            l.set_text(texto);
            cabecera.append(&l);
        }
        pag.append(&cabecera);
        let caja_filas = gtk::Box::new(gtk::Orientation::Vertical, 1);
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&caja_filas)
            .build();
        pag.append(&rollo);
        let abajo = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let l_elegido = gtk::Label::new(None);
        l_elegido.add_css_class("tenue");
        l_elegido.set_xalign(0.0);
        l_elegido.set_hexpand(true);
        l_elegido.set_ellipsize(pango::EllipsizeMode::Middle);
        abajo.append(&l_elegido);
        let b_cerrar = gtk::Button::with_label("Cerrar");
        b_cerrar.add_css_class("ajustes-boton");
        b_cerrar.set_tooltip_text(Some("Pedirle que se cierre"));
        let b_forzar = gtk::Button::with_label("Forzar");
        b_forzar.add_css_class("ajustes-boton");
        b_forzar.add_css_class("peligroso");
        b_forzar.set_tooltip_text(Some("Matarlo sin que guarde nada"));
        abajo.append(&b_cerrar);
        abajo.append(&b_forzar);
        pag.append(&abajo);
        pila.add_named(&pag, Some("procesos"));

        // ── Red ──
        let pag_red = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let nota = gtk::Label::new(Some(
            "Tráfico por aplicación: conexiones TCP abiertas de tus programas (las del sistema no se ven sin ser administrador).",
        ));
        nota.add_css_class("tenue");
        nota.set_xalign(0.0);
        nota.set_wrap(true);
        pag_red.append(&nota);
        let caja_red = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let rollo_red = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&caja_red)
            .build();
        pag_red.append(&rollo_red);
        pila.add_named(&pag_red, Some("red"));

        let yo = Rc::new(Self {
            pila,
            pie,
            cpu,
            nucleos,
            ram,
            gpu,
            bateria,
            disco,
            red,
            buscador,
            caja_filas,
            filas: RefCell::default(),
            procesos: RefCell::default(),
            orden: Cell::new("cpu"),
            elegido: Cell::new(None),
            visibles: RefCell::default(),
            l_elegido,
            b_cerrar,
            b_forzar,
            forzar_pedido: Cell::new(None),
            caja_red,
            aviso_hasta: Cell::new(None),
            pestana: Arc::new(AtomicU8::new(inicial as u8)),
        });

        for (i, (id, boton)) in pestanas.iter().enumerate() {
            let (id, debil) = (*id, Rc::downgrade(&yo));
            boton.connect_toggled(move |b| {
                if let Some(yo) = debil.upgrade().filter(|_| b.is_active()) {
                    yo.pila.set_visible_child_name(id);
                    yo.pestana.store(i as u8, Ordering::Relaxed);
                    if id == "procesos" {
                        yo.buscador.grab_focus();
                    }
                }
            });
        }
        pestanas[inicial].1.set_active(true);
        yo.pila.set_visible_child_name(PESTANAS[inicial].0);
        for (id, boton) in &ordenes {
            let (id, debil) = (*id, Rc::downgrade(&yo));
            boton.connect_toggled(move |b| {
                if let Some(yo) = debil.upgrade().filter(|_| b.is_active()) {
                    yo.orden.set(id);
                    yo.pintar_procesos();
                }
            });
        }
        ordenes[0].1.set_active(true);
        yo.buscador.connect_search_changed({
            let debil = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = debil.upgrade() {
                    yo.pintar_procesos();
                }
            }
        });
        // Intro elige el primero; las flechas recorren la lista sin soltar el buscador.
        yo.buscador.connect_activate({
            let debil = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = debil.upgrade() {
                    yo.mover(0);
                }
            }
        });
        let teclas = gtk::EventControllerKey::new();
        teclas.set_propagation_phase(gtk::PropagationPhase::Capture);
        teclas.connect_key_pressed({
            let debil = Rc::downgrade(&yo);
            move |_, tecla, _, _| {
                let Some(yo) = debil.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                match tecla {
                    gdk::Key::Down => yo.mover(1),
                    gdk::Key::Up => yo.mover(-1),
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        });
        yo.buscador.add_controller(teclas);
        yo.b_cerrar.connect_clicked({
            let debil = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = debil.upgrade() {
                    yo.senal(false);
                }
            }
        });
        yo.b_forzar.connect_clicked({
            let debil = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = debil.upgrade() {
                    yo.senal(true);
                }
            }
        });
        yo.pintar_procesos();

        // Las lecturas van en un hilo: recorrer /proc no debe frenar la ventana.
        let vivo = Arc::new(AtomicBool::new(true));
        let (tx, rx) = async_channel::bounded::<(Sistema, Option<Vec<Proceso>>, Option<Vec<AppRed>>)>(2);
        std::thread::spawn({
            let (vivo, pestana) = (vivo.clone(), yo.pestana.clone());
            move || {
                let mut m = datos::Muestreo::nuevo();
                // Primera lectura: fija la base del uso de CPU de cada proceso.
                m.procesos();
                std::thread::sleep(Duration::from_millis(400));
                while vivo.load(Ordering::Relaxed) {
                    let t0 = Instant::now();
                    let s = m.sistema();
                    let cual = pestana.load(Ordering::Relaxed);
                    let p = (cual == 1).then(|| m.procesos());
                    let r = (cual == 2).then(|| m.apps_red());
                    if tx.send_blocking((s, p, r)).is_err() {
                        return;
                    }
                    // Al cambiar de pestaña no se espera el tic entero.
                    let hasta = t0 + TIC;
                    while Instant::now() < hasta
                        && vivo.load(Ordering::Relaxed)
                        && (pestana.load(Ordering::Relaxed) == cual || t0.elapsed() < Duration::from_millis(300))
                    {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        });
        // Este bucle es quien mantiene viva la ventana (`yo`); acaba al cerrarla.
        glib::spawn_future_local(async move {
            while let Ok((s, p, r)) = rx.recv().await {
                yo.aplicar(&s);
                if let Some(p) = p {
                    *yo.procesos.borrow_mut() = p;
                    yo.pintar_procesos();
                }
                if let Some(r) = r {
                    yo.pintar_red(&r);
                }
            }
        });
        ventana.connect_close_request(move |_| {
            vivo.store(false, Ordering::Relaxed);
            glib::Propagation::Proceed
        });
        ventana.present();
    }

    fn aviso(&self, texto: &str) {
        self.pie.set_text(texto);
        self.aviso_hasta.set(Some(Instant::now() + Duration::from_secs(4)));
    }

    // ── Resumen ──

    fn aplicar(&self, s: &Sistema) {
        let t = &s.temp;
        // Lo que el equipo no informa (en una VM, la velocidad y la
        // temperatura) no sale, en vez de «0.0 GHz · —».
        let mut partes = Vec::new();
        if s.ghz > 0.0 {
            partes.push(format!("{:.1} GHz", s.ghz));
        }
        if t.cpu.is_some() {
            partes.push(grados(t.cpu));
        }
        partes.push(format!("carga {:.2}", s.carga));
        let mut d = partes.join(" · ");
        if let Some(rpm) = t.ventilador {
            d += &format!(" · ventilador {rpm} rpm");
        }
        self.cpu.poner(&format!("{:.0} %", s.cpu), &d, s.cpu);
        self.nucleos.poner(&s.nucleos);

        let pct = if s.ram_total > 0 {
            100.0 * s.ram as f64 / s.ram_total as f64
        } else {
            0.0
        };
        let mut d = format!("{} de {}", tam(s.ram), tam(s.ram_total));
        if s.swap_total > 0 {
            d += &format!(" · intercambio {} de {}", tam(s.swap), tam(s.swap_total));
        }
        self.ram.poner(&format!("{pct:.0} %"), &d, pct);

        match &s.gpu {
            Some(g) => self.gpu.poner(
                &format!("{:.0} %", g.uso),
                &format!(
                    "Memoria de vídeo {} de {} · compartida {} · {}",
                    tam(g.vram),
                    tam(g.vram_total),
                    tam(g.gtt),
                    grados(t.gpu)
                ),
                g.uso,
            ),
            None => self.gpu.poner("—", "Esta gráfica no informa de su uso", 0.0),
        }

        match &s.bateria {
            Some(b) => {
                let mut p = vec![if b.enchufada { "Enchufada" } else { "Con batería" }.to_string()];
                if b.vatios > 0.05 {
                    p.push(format!("{:.1} W", b.vatios));
                }
                if let Some(seg) = b.segundos {
                    p.push(format!(
                        "{} {}",
                        duracion(seg),
                        if b.enchufada { "para llenarse" } else { "restantes" }
                    ));
                }
                if let Some(salud) = b.salud {
                    p.push(format!("salud {salud:.0} %"));
                }
                if let Some(c) = b.ciclos {
                    p.push(format!("{c} ciclos"));
                }
                self.bateria.poner(&format!("{:.0} %", b.pct), &p.join(" · "), b.pct);
            }
            None => self.bateria.poner("—", "Este equipo no tiene batería", 0.0),
        }

        self.disco.poner(
            &velocidad(s.lee + s.escribe),
            &format!(
                "Lee {} · escribe {} · {}",
                velocidad(s.lee),
                velocidad(s.escribe),
                grados(t.disco)
            ),
            s.lee + s.escribe,
        );

        let baja: f64 = s.interfaces.iter().map(|i| i.baja).sum();
        let sube: f64 = s.interfaces.iter().map(|i| i.sube).sum();
        let nombres: Vec<&str> = s.interfaces.iter().map(|i| i.nombre.as_str()).collect();
        self.red.poner(
            &format!("↓ {}", velocidad(baja)),
            &format!(
                "↑ {} · {}",
                velocidad(sube),
                if nombres.is_empty() { "sin conexión".into() } else { nombres.join(" ") }
            ),
            baja + sube,
        );

        if self.aviso_hasta.get().is_none_or(|h| Instant::now() >= h) {
            self.aviso_hasta.set(None);
            self.pie.set_text(&format!(
                "{} procesos · se renueva cada {:.1} s",
                s.procesos,
                TIC.as_secs_f64()
            ));
        }
    }

    // ── Procesos ──

    fn fila_nueva(self: &Rc<Self>) -> FilaProceso {
        let caja = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        caja.add_css_class("pulso-fila");
        let f = FilaProceso {
            nombre: columna(0, false),
            usuario: columna(10, false),
            pid: columna(8, true),
            cpu: columna(10, true),
            mem: columna(10, true),
            de: Rc::new(Cell::new(0)),
            caja,
        };
        f.usuario.add_css_class("tenue");
        f.pid.add_css_class("tenue");
        for l in [&f.nombre, &f.usuario, &f.pid, &f.cpu, &f.mem] {
            f.caja.append(l);
        }
        let clic = gtk::GestureClick::new();
        clic.connect_pressed({
            let (debil, de) = (Rc::downgrade(self), f.de.clone());
            move |_, _, _, _| {
                if let Some(yo) = debil.upgrade() {
                    yo.elegido.set(Some(de.get()));
                    yo.forzar_pedido.set(None);
                    yo.pintar_procesos();
                }
            }
        });
        f.caja.add_controller(clic);
        f
    }

    /// Elige el proceso que está `paso` filas más allá del elegido (0 = el primero).
    fn mover(self: &Rc<Self>, paso: i32) {
        let destino = {
            let v = self.visibles.borrow();
            let actual = self.elegido.get().and_then(|pid| v.iter().position(|p| *p == pid));
            let i = match actual {
                Some(i) if paso != 0 => (i as i32 + paso).clamp(0, v.len() as i32 - 1) as usize,
                _ => 0,
            };
            v.get(i).copied()
        };
        if destino.is_some() {
            self.elegido.set(destino);
            self.forzar_pedido.set(None);
            self.pintar_procesos();
        }
    }

    fn pintar_procesos(self: &Rc<Self>) {
        let procesos = self.procesos.borrow();
        let visibles = datos::filtrar(&procesos, &self.buscador.text(), self.orden.get(), MAX_FILAS);
        *self.visibles.borrow_mut() = visibles.iter().map(|p| p.pid).collect();
        let mut filas = self.filas.borrow_mut();
        // Las filas se reaprovechan: solo cambia su texto.
        while filas.len() < visibles.len() {
            let f = self.fila_nueva();
            self.caja_filas.append(&f.caja);
            filas.push(f);
        }
        for (i, f) in filas.iter().enumerate() {
            let Some(p) = visibles.get(i) else {
                f.caja.set_visible(false);
                continue;
            };
            f.de.set(p.pid);
            f.nombre.set_text(&p.nombre);
            f.nombre.set_tooltip_text(Some(&p.orden).filter(|o| !o.is_empty()).map(String::as_str));
            f.usuario.set_text(&p.usuario);
            f.pid.set_text(&p.pid.to_string());
            f.cpu.set_text(&format!("{:.1} %", p.cpu));
            f.mem.set_text(&tam(p.mem));
            clase(&f.caja, "elegida", self.elegido.get() == Some(p.pid));
            clase(&f.cpu, "acento", p.cpu >= 25.0);
            f.caja.set_visible(true);
        }
        let elegido = self.elegido.get().and_then(|pid| procesos.iter().find(|p| p.pid == pid));
        match elegido {
            Some(p) => self.l_elegido.set_text(&format!(
                "{} · PID {}{}",
                p.nombre,
                p.pid,
                if p.orden.is_empty() { String::new() } else { format!(" · {}", p.orden) }
            )),
            None => {
                self.elegido.set(None);
                self.l_elegido.set_text(if procesos.is_empty() {
                    "Leyendo los procesos…"
                } else {
                    "Elige un proceso para cerrarlo"
                });
            }
        }
        self.b_cerrar.set_sensitive(elegido.is_some());
        self.b_forzar.set_sensitive(elegido.is_some());
        if self.forzar_pedido.get().is_none_or(|t| t.elapsed() >= Duration::from_secs(3)) {
            self.forzar_pedido.set(None);
            self.b_forzar.set_label("Forzar");
        }
    }

    fn senal(self: &Rc<Self>, forzar: bool) {
        let Some(p) = self
            .elegido
            .get()
            .and_then(|pid| self.procesos.borrow().iter().find(|p| p.pid == pid).cloned())
        else {
            return;
        };
        // Forzar hay que pulsarlo dos veces en tres segundos.
        if forzar
            && !self
                .forzar_pedido
                .take()
                .is_some_and(|t| t.elapsed() < Duration::from_secs(3))
        {
            self.forzar_pedido.set(Some(Instant::now()));
            self.b_forzar.set_label("¿Seguro?");
            self.aviso(&format!(
                "Pulsa otra vez para forzar el cierre de {}: perderá lo que no haya guardado",
                p.nombre
            ));
            return;
        }
        self.b_forzar.set_label("Forzar");
        match datos::senal(&p, forzar) {
            Ok(()) if forzar => self.aviso(&format!("{} cerrado a la fuerza", p.nombre)),
            Ok(()) => self.aviso(&format!("Se le pidió a {} que se cierre", p.nombre)),
            Err(e) => self.aviso(&e),
        }
    }

    // ── Red ──

    fn pintar_red(&self, apps: &[AppRed]) {
        while let Some(h) = self.caja_red.first_child() {
            self.caja_red.remove(&h);
        }
        if apps.is_empty() {
            let l = gtk::Label::new(Some("Ninguna aplicación tiene conexiones abiertas"));
            l.add_css_class("tenue");
            l.add_css_class("vacio");
            self.caja_red.append(&l);
        }
        for a in apps {
            let fila = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            fila.add_css_class("pulso-tarjeta");
            fila.add_css_class("pulso-app");
            let izq = gtk::Box::new(gtk::Orientation::Vertical, 2);
            izq.set_hexpand(true);
            let nombre = gtk::Label::new(Some(&a.app));
            nombre.add_css_class("fuerte");
            nombre.set_xalign(0.0);
            izq.append(&nombre);
            let detalle = gtk::Label::new(Some(&format!(
                "{} · {}",
                if a.conexiones == 1 { "1 conexión".to_string() } else { format!("{} conexiones", a.conexiones) },
                a.destinos.join("  ")
            )));
            detalle.add_css_class("tenue");
            detalle.add_css_class("cifra");
            detalle.set_xalign(0.0);
            detalle.set_ellipsize(pango::EllipsizeMode::End);
            izq.append(&detalle);
            fila.append(&izq);
            for (texto, ancho, activo) in [
                (format!("↓ {}", velocidad(a.baja)), 13, a.baja >= 1.0),
                (format!("↑ {}", velocidad(a.sube)), 13, a.sube >= 1.0),
                (tam(a.total), 10, false),
            ] {
                let l = columna(ancho, true);
                l.set_text(&texto);
                clase(&l, "acento", activo);
                clase(&l, "tenue", !activo);
                fila.append(&l);
            }
            self.caja_red.append(&fila);
        }
    }
}
