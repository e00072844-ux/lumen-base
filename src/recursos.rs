//! Recursos en la barra: un medidor pequeño (CPU, memoria y disco del sistema)
//! que abre un globo con el uso del equipo. Qué sale en el globo y qué cifra
//! acompaña al medidor lo elige el usuario desde el propio globo.
//!
//! Las lecturas son las de Pulso (`pulso_datos`), una sola vez para todas las
//! barras, cada 2 s.

use crate::ajustes;
use crate::barra::{boton_icono, clase};
use crate::pulso_datos::Muestreo;
use gtk::prelude::*;
use gtk::{cairo, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::rc::Rc;

/// (clave, nombre) de lo que se puede enseñar en el globo, en su orden.
pub const PIEZAS: [(&str, &str); 9] = [
    ("cpu", "Procesador"),
    ("ram", "Memoria"),
    ("gpu", "Gráfica"),
    ("red", "Red"),
    ("almacenamiento", "Almacenamiento"),
    ("discos", "Lectura y escritura"),
    ("temp", "Temperaturas"),
    ("swap", "Intercambio"),
    ("bateria", "Batería"),
];

/// (clave, nombre) de la cifra que acompaña al medidor en la barra.
pub const EN_BARRA: [(&str, &str); 4] = [
    ("icono", "Nada"),
    ("cpu", "CPU"),
    ("cpu_ram", "CPU y RAM"),
    ("red", "Red"),
];

/// Muestras que guarda cada gráfica (2 s cada una: 80 s).
const HISTORIA: usize = 40;
const CADA_S: u32 = 2;

// ── Lecturas compartidas ────────────────────────────────────────────────

#[derive(Default, Clone)]
pub struct Volumen {
    pub nombre: String,
    pub punto: String,
    pub usado: u64,
    pub total: u64,
}

#[derive(Default, Clone)]
pub struct Muestra {
    pub cpu: f64,
    pub ghz: f64,
    pub ram: u64,
    pub ram_total: u64,
    pub swap: u64,
    pub swap_total: u64,
    /// (uso %, VRAM usada, VRAM total)
    pub gpu: Option<(f64, u64, u64)>,
    pub baja: f64,
    pub sube: f64,
    pub lee: f64,
    pub escribe: f64,
    pub t_cpu: Option<f64>,
    pub t_gpu: Option<f64>,
    pub t_disco: Option<f64>,
    pub ventilador: Option<u64>,
    /// (porcentaje, enchufada, segundos que faltan)
    pub bateria: Option<(f64, bool, Option<u64>)>,
    pub volumenes: Vec<Volumen>,
}

impl Muestra {
    fn ram_pct(&self) -> f64 {
        pct(self.ram, self.ram_total)
    }
}

struct Datos {
    muestreo: Muestreo,
    ultima: Muestra,
    series: [VecDeque<f64>; 5],
    /// Devuelven `false` cuando su widget ya no existe.
    oyentes: Vec<Box<dyn Fn(&Muestra) -> bool>>,
}

/// Índices de `Datos::series`.
#[derive(Clone, Copy)]
enum Serie {
    Cpu = 0,
    Ram = 1,
    Gpu = 2,
    Baja = 3,
    Sube = 4,
}

thread_local! {
    static DATOS: RefCell<Option<Datos>> = const { RefCell::new(None) };
}

fn arrancar() {
    let nuevo = DATOS.with(|d| {
        let mut d = d.borrow_mut();
        if d.is_some() {
            return false;
        }
        let mut muestreo = Muestreo::nuevo();
        let ultima = leer(&mut muestreo);
        *d = Some(Datos {
            muestreo,
            ultima,
            series: Default::default(),
            oyentes: Vec::new(),
        });
        true
    });
    if nuevo {
        glib::timeout_add_seconds_local(CADA_S, || {
            tic();
            glib::ControlFlow::Continue
        });
    }
}

fn tic() {
    // Los oyentes se llaman fuera del préstamo: pueden pedir la historia.
    let (muestra, oyentes) = DATOS.with(|d| {
        let mut d = d.borrow_mut();
        let d = d.as_mut().unwrap();
        let m = leer(&mut d.muestreo);
        let valores = [
            m.cpu,
            m.ram_pct(),
            m.gpu.map_or(0.0, |g| g.0),
            m.baja,
            m.sube,
        ];
        for (serie, v) in d.series.iter_mut().zip(valores) {
            if serie.len() == HISTORIA {
                serie.pop_front();
            }
            serie.push_back(v);
        }
        d.ultima = m.clone();
        (m, std::mem::take(&mut d.oyentes))
    });
    let vivos: Vec<_> = oyentes.into_iter().filter(|f| f(&muestra)).collect();
    DATOS.with(|d| {
        let mut d = d.borrow_mut();
        let d = d.as_mut().unwrap();
        // Alguno pudo registrarse mientras tanto.
        let nuevos = std::mem::replace(&mut d.oyentes, vivos);
        d.oyentes.extend(nuevos);
    });
}

fn oir(f: impl Fn(&Muestra) -> bool + 'static) {
    let m = ultima();
    if f(&m) {
        DATOS.with(|d| d.borrow_mut().as_mut().unwrap().oyentes.push(Box::new(f)));
    }
}

fn ultima() -> Muestra {
    DATOS.with(|d| d.borrow().as_ref().map(|d| d.ultima.clone()).unwrap_or_default())
}

fn serie(s: Serie) -> Vec<f64> {
    DATOS.with(|d| {
        d.borrow()
            .as_ref()
            .map(|d| d.series[s as usize].iter().copied().collect())
            .unwrap_or_default()
    })
}

fn leer(m: &mut Muestreo) -> Muestra {
    let s = m.sistema();
    let (baja, sube) = s
        .interfaces
        .iter()
        .fold((0.0, 0.0), |(b, u), i| (b + i.baja, u + i.sube));
    Muestra {
        cpu: s.cpu,
        ghz: s.ghz,
        ram: s.ram,
        ram_total: s.ram_total,
        swap: s.swap,
        swap_total: s.swap_total,
        gpu: s.gpu.map(|g| (g.uso, g.vram, g.vram_total)),
        baja,
        sube,
        lee: s.lee,
        escribe: s.escribe,
        t_cpu: s.temp.cpu,
        t_gpu: s.temp.gpu,
        t_disco: s.temp.disco,
        ventilador: s.temp.ventilador,
        bateria: s.bateria.map(|b| (b.pct, b.enchufada, b.segundos)),
        volumenes: volumenes_al_dia(),
    }
}

/// Lo último medido de los discos. `statvfs` va en otro hilo: un USB
/// moribundo (o un montaje de red colgado) daría tirones a la interfaz.
/// Solo la primera vez se mide aquí mismo, para no enseñar la lista vacía.
fn volumenes_al_dia() -> Vec<Volumen> {
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicBool, Ordering};
    static ULTIMOS: Mutex<Option<Vec<Volumen>>> = Mutex::new(None);
    static MIDIENDO: AtomicBool = AtomicBool::new(false);
    let actual = ULTIMOS.lock().map(|g| g.clone()).unwrap_or_default();
    let Some(actual) = actual else {
        let v = volumenes();
        if let Ok(mut g) = ULTIMOS.lock() {
            *g = Some(v.clone());
        }
        return v;
    };
    if !MIDIENDO.swap(true, Ordering::AcqRel) {
        std::thread::spawn(|| {
            let v = volumenes();
            if let Ok(mut g) = ULTIMOS.lock() {
                *g = Some(v);
            }
            MIDIENDO.store(false, Ordering::Release);
        });
    }
    actual
}

/// Sistemas de archivos de discos reales (uno por dispositivo).
fn volumenes() -> Vec<Volumen> {
    let montajes = std::fs::read_to_string("/proc/self/mounts").unwrap_or_default();
    let mut vistos: Vec<String> = Vec::new();
    let mut lista = Vec::new();
    for l in montajes.lines() {
        let mut c = l.split_whitespace();
        let (Some(disp), Some(punto), Some(tipo)) = (c.next(), c.next(), c.next()) else {
            continue;
        };
        // /proc/mounts escapa los espacios como \040.
        let punto = punto.replace("\\040", " ");
        if !disp.starts_with("/dev/")
            || disp.starts_with("/dev/loop")
            || matches!(tipo, "vfat" | "squashfs" | "iso9660" | "swap")
            || punto.starts_with("/boot")
            || punto.starts_with("/efi")
            || vistos.iter().any(|v| v == disp)
        {
            continue;
        }
        let Some((usado, total)) = uso(&punto) else { continue };
        vistos.push(disp.to_string());
        let nombre = match punto.as_str() {
            "/" => "Sistema".to_string(),
            "/home" => "Personal".to_string(),
            p => p.rsplit('/').next().filter(|n| !n.is_empty()).unwrap_or(p).to_string(),
        };
        lista.push(Volumen { nombre, punto, usado, total });
    }
    lista
}

fn uso(punto: &str) -> Option<(u64, u64)> {
    let ruta = std::ffi::CString::new(punto).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(ruta.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let total = st.f_blocks as u64 * st.f_frsize as u64;
    let libre = st.f_bavail as u64 * st.f_frsize as u64;
    (total > 0).then(|| (total.saturating_sub(libre), total))
}

// ── Formato ─────────────────────────────────────────────────────────────

fn pct(a: u64, b: u64) -> f64 {
    if b == 0 { 0.0 } else { 100.0 * a as f64 / b as f64 }
}

fn tam(bytes: u64) -> String {
    glib::format_size(bytes).replace('\u{a0}', " ")
}

fn velocidad(b: f64) -> String {
    // «0 B/s» como en Pulso, no «0 bytes/s».
    format!("{}/s", tam(b.max(0.0) as u64).replace(" bytes", " B").replace(" byte", " B"))
}

fn grados(t: Option<f64>) -> String {
    t.map_or("—".into(), |g| format!("{g:.0} °C"))
}

/// Color de las gráficas: el tono claro del acento, como en la hoja de estilos.
fn color_acento() -> (f64, f64, f64) {
    let a = ajustes::actual();
    let base = ajustes::color_acento(&a.acento);
    let hex = if a.modo == "claro" { ajustes::mezclar(base, -0.12) } else { ajustes::mezclar(base, 0.38) };
    let (r, g, b) = ajustes::rgb(&hex);
    (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0)
}

// ── Botón de la barra ───────────────────────────────────────────────────

pub fn boton() -> gtk::MenuButton {
    arrancar();
    let boton = gtk::MenuButton::new();
    boton.add_css_class("recursos");
    boton.add_css_class("plano");
    boton.set_valign(gtk::Align::Center);

    let fila = gtk::Box::new(gtk::Orientation::Horizontal, 7);
    let medidor = gtk::DrawingArea::new();
    medidor.set_content_width(16);
    medidor.set_content_height(16);
    medidor.set_valign(gtk::Align::Center);
    let valores: Rc<Cell<[f64; 3]>> = Rc::default();
    medidor.set_draw_func({
        let valores = valores.clone();
        move |w, cr, ancho, alto| dibujar_medidor(w, cr, ancho, alto, valores.get())
    });
    let cifra = gtk::Label::new(None);
    cifra.add_css_class("cifra");
    fila.append(&medidor);
    fila.append(&cifra);
    boton.set_child(Some(&fila));

    let globo = gtk::Popover::new();
    globo.add_css_class("globo");
    globo.set_has_arrow(false);
    globo.set_offset(0, 8);
    let contenido = Globo::nuevo(&globo);
    globo.set_child(Some(&contenido.raiz));
    boton.set_popover(Some(&globo));
    // La ayuda emergente taparía la cabecera del globo.
    globo.connect_show({
        let boton = boton.downgrade();
        move |_| {
            if let Some(b) = boton.upgrade() {
                b.set_tooltip_text(None);
            }
        }
    });

    let debil = boton.downgrade();
    oir(move |m| {
        let Some(boton) = debil.upgrade() else { return false };
        let raiz = m.volumenes.iter().find(|v| v.punto == "/").or(m.volumenes.first());
        let disco = raiz.map_or(0.0, |v| pct(v.usado, v.total));
        valores.set([m.cpu, m.ram_pct(), disco]);
        medidor.queue_draw();
        let a = ajustes::actual();
        let texto = match a.recursos_barra.as_str() {
            "cpu" => format!("{:.0} %", m.cpu),
            "cpu_ram" => format!("{:.0} % · {:.0} %", m.cpu, m.ram_pct()),
            "red" => format!("↓ {}", velocidad(m.baja)),
            _ => String::new(),
        };
        cifra.set_visible(!texto.is_empty());
        cifra.set_text(&texto);
        let abierto = contenido.globo.is_visible();
        boton.set_tooltip_text((!abierto).then(|| format!(
            "CPU {:.0} % · Memoria {} de {}\nDisco del sistema {:.0} % · ↓ {} ↑ {}",
            m.cpu,
            tam(m.ram),
            tam(m.ram_total),
            disco,
            velocidad(m.baja),
            velocidad(m.sube),
        )).as_deref());
        if abierto {
            contenido.refrescar(m);
        }
        true
    });

    ajustes::oir({
        let (boton, globo) = (boton.downgrade(), globo.downgrade());
        move |a| {
            if let Some(b) = boton.upgrade() {
                b.set_visible(a.barra_recursos);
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

/// Tres barritas: CPU, memoria y disco del sistema.
fn dibujar_medidor(w: &gtk::DrawingArea, cr: &cairo::Context, ancho: i32, alto: i32, v: [f64; 3]) {
    let tinta = w.color();
    let (r, g, b) = (tinta.red() as f64, tinta.green() as f64, tinta.blue() as f64);
    let grueso = 3.6;
    let hueco = (ancho as f64 - 3.0 * grueso) / 2.0;
    let alto = alto as f64;
    for (i, valor) in v.iter().enumerate() {
        let x = i as f64 * (grueso + hueco);
        barra_redonda(cr, x, 1.0, grueso, alto - 2.0);
        cr.set_source_rgba(r, g, b, 0.22);
        let _ = cr.fill();
        let lleno = ((alto - 2.0) * (valor / 100.0).clamp(0.0, 1.0)).max(grueso);
        barra_redonda(cr, x, alto - 1.0 - lleno, grueso, lleno);
        if *valor >= 90.0 {
            cr.set_source_rgb(1.0, 0.48, 0.45);
        } else {
            cr.set_source_rgba(r, g, b, 0.95);
        }
        let _ = cr.fill();
    }
}

fn barra_redonda(cr: &cairo::Context, x: f64, y: f64, w: f64, h: f64) {
    let r = w / 2.0;
    cr.new_sub_path();
    cr.arc(x + r, y + r, r, std::f64::consts::PI, 0.0);
    cr.arc(x + r, y + h - r, r, 0.0, std::f64::consts::PI);
    cr.close_path();
}

// ── Globo ───────────────────────────────────────────────────────────────

/// Una tarjeta del globo.
struct Pieza {
    clave: &'static str,
    caja: gtk::Box,
    valor: gtk::Label,
    detalle: gtk::Label,
    barra: Option<gtk::LevelBar>,
    grafica: Option<gtk::DrawingArea>,
    /// Solo «almacenamiento»: filas por volumen, rehechas si cambia la lista.
    volumenes: Option<(gtk::Box, RefCell<Vec<String>>)>,
}

struct Globo {
    globo: gtk::Popover,
    raiz: gtk::Box,
    pila: gtk::Stack,
    lista: gtk::Box,
    piezas: RefCell<Vec<Pieza>>,
    vacio: gtk::Label,
}

impl Globo {
    fn nuevo(globo: &gtk::Popover) -> Rc<Self> {
        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 10);
        raiz.add_css_class("recursos-globo");
        raiz.set_size_request(330, -1);

        let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let titulo = gtk::Label::new(Some("Recursos"));
        titulo.add_css_class("hoy");
        titulo.set_halign(gtk::Align::Start);
        titulo.set_hexpand(true);
        let pulso = boton_icono("view-list-bullet-symbolic", "Abrir Pulso");
        let elegir = gtk::ToggleButton::new();
        elegir.set_icon_name("emblem-system-symbolic");
        elegir.add_css_class("plano");
        elegir.add_css_class("redondo");
        elegir.set_valign(gtk::Align::Center);
        elegir.set_tooltip_text(Some("Elegir qué se ve"));
        cabeza.append(&titulo);
        cabeza.append(&pulso);
        cabeza.append(&elegir);
        raiz.append(&cabeza);

        let pila = gtk::Stack::new();
        pila.set_transition_type(gtk::StackTransitionType::Crossfade);
        pila.set_vhomogeneous(false);
        pila.set_interpolate_size(true);
        let lista = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let vacio = gtk::Label::new(Some("No hay nada elegido. Pulsa ⚙ para escoger qué ver."));
        vacio.add_css_class("tenue");
        vacio.set_wrap(true);
        vacio.set_margin_top(12);
        vacio.set_margin_bottom(12);
        lista.append(&vacio);
        pila.add_named(&lista, Some("vista"));
        pila.add_named(&pagina_elegir(), Some("elegir"));
        raiz.append(&pila);

        let g = Rc::new(Self {
            globo: globo.clone(),
            raiz,
            pila,
            lista,
            piezas: RefCell::default(),
            vacio,
        });

        pulso.connect_clicked({
            let globo = globo.downgrade();
            move |_| {
                if let Some(g) = globo.upgrade() {
                    g.popdown();
                }
                crate::abrir_modo(&["pulso"]);
            }
        });
        elegir.connect_toggled({
            let g = Rc::downgrade(&g);
            move |b| {
                if let Some(g) = g.upgrade() {
                    // Se rehace al abrirla: otra barra pudo cambiar la selección.
                    if b.is_active() {
                        if let Some(vieja) = g.pila.child_by_name("elegir") {
                            g.pila.remove(&vieja);
                        }
                        g.pila.add_named(&pagina_elegir(), Some("elegir"));
                    }
                    g.pila.set_visible_child_name(if b.is_active() { "elegir" } else { "vista" });
                    if !b.is_active() {
                        g.refrescar(&ultima());
                    }
                }
            }
        });
        globo.connect_show({
            let g = Rc::downgrade(&g);
            let elegir = elegir.downgrade();
            move |_| {
                if let Some(e) = elegir.upgrade() {
                    e.set_active(false);
                }
                if let Some(g) = g.upgrade() {
                    g.pila.set_visible_child_name("vista");
                    g.refrescar(&ultima());
                }
            }
        });
        // Cuando cambia la selección, se rehacen las tarjetas.
        let ultima_lista: RefCell<Option<String>> = RefCell::default();
        let debil = Rc::downgrade(&g);
        ajustes::oir(move |a| {
            if ultima_lista.borrow().as_deref() == Some(a.recursos.as_str()) {
                return;
            }
            *ultima_lista.borrow_mut() = Some(a.recursos.clone());
            if let Some(g) = debil.upgrade() {
                g.rehacer(&a.recursos);
            }
        });
        g
    }

    fn rehacer(&self, elegidas: &str) {
        for p in self.piezas.borrow_mut().drain(..) {
            self.lista.remove(&p.caja);
        }
        let elegidas: Vec<&str> = elegidas.split(',').collect();
        let mut piezas = self.piezas.borrow_mut();
        for (clave, nombre) in PIEZAS {
            if elegidas.contains(&clave) {
                let p = Pieza::nueva(clave, nombre);
                self.lista.append(&p.caja);
                piezas.push(p);
            }
        }
        self.vacio.set_visible(piezas.is_empty());
        drop(piezas);
        self.refrescar(&ultima());
    }

    fn refrescar(&self, m: &Muestra) {
        for p in self.piezas.borrow().iter() {
            p.poner(m);
        }
    }
}

impl Pieza {
    fn nueva(clave: &'static str, nombre: &str) -> Self {
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 6);
        caja.add_css_class("recursos-pieza");
        let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let titulo = gtk::Label::new(Some(nombre));
        titulo.add_css_class("fuerte");
        titulo.set_halign(gtk::Align::Start);
        titulo.set_hexpand(true);
        let valor = gtk::Label::new(None);
        valor.add_css_class("cifra");
        valor.add_css_class("recursos-valor");
        cabeza.append(&titulo);
        cabeza.append(&valor);
        caja.append(&cabeza);

        let grafica = match clave {
            "cpu" => Some(grafica(&[Serie::Cpu], true)),
            "ram" => Some(grafica(&[Serie::Ram], true)),
            "gpu" => Some(grafica(&[Serie::Gpu], true)),
            "red" => Some(grafica(&[Serie::Baja, Serie::Sube], false)),
            _ => None,
        };
        if let Some(g) = &grafica {
            caja.append(g);
        }
        let barra = matches!(clave, "swap" | "bateria").then(|| {
            let b = gtk::LevelBar::new();
            b.add_css_class("recursos-barra");
            caja.append(&b);
            b
        });
        let volumenes = (clave == "almacenamiento").then(|| {
            let c = gtk::Box::new(gtk::Orientation::Vertical, 8);
            caja.append(&c);
            (c, RefCell::default())
        });
        let detalle = gtk::Label::new(None);
        detalle.add_css_class("tenue");
        detalle.add_css_class("cifra");
        detalle.set_halign(gtk::Align::Start);
        detalle.set_ellipsize(pango::EllipsizeMode::End);
        caja.append(&detalle);
        Self { clave, caja, valor, detalle, barra, grafica, volumenes }
    }

    fn poner(&self, m: &Muestra) {
        let (valor, detalle, nivel): (String, String, Option<f64>) = match self.clave {
            "cpu" => {
                // Sin «0.00 GHz · —» cuando el equipo no lo informa (una VM).
                let mut partes = Vec::new();
                if m.ghz > 0.0 {
                    partes.push(format!("{:.2} GHz", m.ghz));
                }
                if m.t_cpu.is_some() {
                    partes.push(grados(m.t_cpu));
                }
                (format!("{:.0} %", m.cpu), partes.join(" · "), None)
            }
            "ram" => (
                format!("{:.0} %", m.ram_pct()),
                format!("{} de {}", tam(m.ram), tam(m.ram_total)),
                None,
            ),
            "gpu" => match m.gpu {
                Some((uso, vram, total)) => (
                    format!("{uso:.0} %"),
                    format!("VRAM {} de {} · {}", tam(vram), tam(total), grados(m.t_gpu)),
                    None,
                ),
                None => ("—".into(), "No hay datos de la gráfica".into(), None),
            },
            "red" => (
                format!("↓ {}", velocidad(m.baja)),
                format!("↑ {}", velocidad(m.sube)),
                None,
            ),
            "almacenamiento" => {
                self.poner_volumenes(&m.volumenes);
                let (u, t) = m.volumenes.iter().fold((0, 0), |(u, t), v| (u + v.usado, t + v.total));
                (format!("{:.0} %", pct(u, t)), format!("{} libres en total", tam(t.saturating_sub(u))), None)
            }
            "discos" => (
                format!("↓ {}", velocidad(m.lee)),
                format!("Lee {} · escribe {}", velocidad(m.lee), velocidad(m.escribe)),
                None,
            ),
            "temp" => {
                let mut partes = vec![format!("GPU {}", grados(m.t_gpu)), format!("Disco {}", grados(m.t_disco))];
                if let Some(v) = m.ventilador.filter(|v| *v > 0) {
                    partes.push(format!("Ventilador {v} rpm"));
                }
                (format!("CPU {}", grados(m.t_cpu)), partes.join(" · "), None)
            }
            "swap" => (
                format!("{:.0} %", pct(m.swap, m.swap_total)),
                format!("{} de {}", tam(m.swap), tam(m.swap_total)),
                Some(pct(m.swap, m.swap_total)),
            ),
            "bateria" => match m.bateria {
                Some((p, enchufada, seg)) => {
                    let estado = match (enchufada, seg) {
                        (true, Some(s)) => format!("Cargando · llena en {}", duracion(s)),
                        (true, None) => "Enchufada".into(),
                        (false, Some(s)) => format!("Quedan {}", duracion(s)),
                        (false, None) => "Con batería".into(),
                    };
                    (format!("{p:.0} %"), estado, Some(p))
                }
                None => ("—".into(), "Este equipo no tiene batería".into(), None),
            },
            _ => Default::default(),
        };
        self.valor.set_text(&valor);
        self.detalle.set_text(&detalle);
        if let (Some(b), Some(n)) = (&self.barra, nivel) {
            b.set_value(n / 100.0);
            clase(b, "alto", n >= 90.0 && self.clave != "bateria");
        }
        if let Some(g) = &self.grafica {
            g.queue_draw();
        }
    }

    fn poner_volumenes(&self, lista: &[Volumen]) {
        let Some((caja, puestos)) = &self.volumenes else { return };
        let claves: Vec<String> = lista.iter().map(|v| v.punto.clone()).collect();
        if *puestos.borrow() != claves {
            while let Some(h) = caja.first_child() {
                caja.remove(&h);
            }
            for v in lista {
                let fila = gtk::Box::new(gtk::Orientation::Vertical, 4);
                let cab = gtk::Box::new(gtk::Orientation::Horizontal, 8);
                let nombre = gtk::Label::new(Some(&v.nombre));
                nombre.set_halign(gtk::Align::Start);
                nombre.set_hexpand(true);
                nombre.set_tooltip_text(Some(&v.punto));
                let cifras = gtk::Label::new(None);
                cifras.add_css_class("cifra");
                cifras.add_css_class("tenue");
                cab.append(&nombre);
                cab.append(&cifras);
                let barra = gtk::LevelBar::new();
                barra.add_css_class("recursos-barra");
                fila.append(&cab);
                fila.append(&barra);
                caja.append(&fila);
            }
            *puestos.borrow_mut() = claves;
        }
        // Rellena las filas en orden.
        let mut fila = caja.first_child();
        for v in lista {
            let Some(f) = fila else { break };
            let cifras = f.first_child().and_then(|c| c.last_child()).and_downcast::<gtk::Label>();
            let barra = f.last_child().and_downcast::<gtk::LevelBar>();
            if let (Some(c), Some(b)) = (cifras, barra) {
                let p = pct(v.usado, v.total);
                c.set_text(&format!("{} de {}", tam(v.usado), tam(v.total)));
                b.set_value(p / 100.0);
                clase(&b, "alto", p >= 90.0);
            }
            fila = f.next_sibling();
        }
    }
}

fn duracion(s: u64) -> String {
    if s >= 3600 { format!("{} h {:02} min", s / 3600, s % 3600 / 60) } else { format!("{} min", s / 60) }
}

/// Gráfica de área con la historia. `porcentaje`: escala fija 0–100; si no,
/// se ajusta al máximo visto (red). La segunda serie va en línea fina.
fn grafica(series: &[Serie], porcentaje: bool) -> gtk::DrawingArea {
    let area = gtk::DrawingArea::new();
    area.set_content_height(38);
    area.add_css_class("recursos-grafica");
    let series = series.to_vec();
    area.set_draw_func(move |w, cr, ancho, alto| {
        let (ancho, alto) = (ancho as f64, alto as f64);
        let datos: Vec<Vec<f64>> = series.iter().map(|s| serie(*s)).collect();
        let tope = if porcentaje {
            100.0
        } else {
            datos.iter().flatten().copied().fold(64.0 * 1024.0, f64::max) * 1.15
        };
        let tinta = w.color();
        // Rejilla tenue.
        cr.set_source_rgba(tinta.red() as f64, tinta.green() as f64, tinta.blue() as f64, 0.07);
        cr.set_line_width(1.0);
        for i in 1..4 {
            let y = (alto * i as f64 / 4.0).round() + 0.5;
            cr.move_to(0.0, y);
            cr.line_to(ancho, y);
        }
        let _ = cr.stroke();

        let (r, g, b) = color_acento();
        let paso = ancho / (HISTORIA - 1) as f64;
        for (n, d) in datos.iter().enumerate() {
            if d.len() < 2 {
                continue;
            }
            let x0 = ancho - (d.len() - 1) as f64 * paso;
            let punto = |i: usize| (x0 + i as f64 * paso, alto - 1.0 - (alto - 2.0) * (d[i] / tope).clamp(0.0, 1.0));
            let (x, y) = punto(0);
            cr.move_to(x, y);
            for i in 1..d.len() {
                let (x, y) = punto(i);
                cr.line_to(x, y);
            }
            if n == 0 {
                cr.set_source_rgba(r, g, b, 1.0);
                cr.set_line_width(1.8);
                let _ = cr.stroke_preserve();
                cr.line_to(ancho, alto);
                cr.line_to(x0, alto);
                cr.close_path();
                cr.set_source_rgba(r, g, b, 0.22);
                let _ = cr.fill();
            } else {
                cr.set_source_rgba(tinta.red() as f64, tinta.green() as f64, tinta.blue() as f64, 0.55);
                cr.set_line_width(1.2);
                cr.set_dash(&[3.0, 3.0], 0.0);
                let _ = cr.stroke();
                cr.set_dash(&[], 0.0);
            }
        }
    });
    area
}

/// Casillas para escoger las tarjetas y la cifra de la barra.
fn pagina_elegir() -> gtk::Box {
    let caja = gtk::Box::new(gtk::Orientation::Vertical, 4);
    let a = ajustes::actual();
    let elegidas: Vec<String> = a.recursos.split(',').map(str::to_string).collect();

    let rotulo = |t: &str| {
        let l = gtk::Label::new(Some(t));
        l.add_css_class("tenue");
        l.set_halign(gtk::Align::Start);
        l.set_margin_top(6);
        l
    };
    caja.append(&rotulo("En el globo"));
    for (clave, nombre) in PIEZAS {
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        fila.add_css_class("recursos-opcion");
        let l = gtk::Label::new(Some(nombre));
        l.set_halign(gtk::Align::Start);
        l.set_hexpand(true);
        let s = gtk::Switch::new();
        s.set_valign(gtk::Align::Center);
        s.set_active(elegidas.iter().any(|e| e == clave));
        s.connect_active_notify(move |s| {
            let activo = s.is_active();
            ajustes::modificar(|a| {
                let mut lista: Vec<&str> = a.recursos.split(',').filter(|e| !e.is_empty() && *e != clave).collect();
                if activo {
                    lista.push(clave);
                }
                // Se guarda en el orden de PIEZAS.
                let orden: Vec<&str> = PIEZAS.iter().map(|p| p.0).filter(|p| lista.contains(p)).collect();
                a.recursos = orden.join(",");
            });
        });
        fila.append(&l);
        fila.append(&s);
        caja.append(&fila);
    }

    caja.append(&rotulo("Junto al medidor de la barra"));
    let opciones = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    opciones.add_css_class("recursos-segmentos");
    opciones.set_homogeneous(true);
    let mut primero: Option<gtk::ToggleButton> = None;
    for (clave, nombre) in EN_BARRA {
        let b = gtk::ToggleButton::with_label(nombre);
        if let Some(p) = &primero {
            b.set_group(Some(p));
        } else {
            primero = Some(b.clone());
        }
        b.set_active(a.recursos_barra == clave);
        b.connect_toggled(move |b| {
            if b.is_active() {
                ajustes::modificar(|a| a.recursos_barra = clave.into());
            }
        });
        opciones.append(&b);
    }
    caja.append(&opciones);
    caja
}
