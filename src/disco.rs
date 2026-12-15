//! Discos y particiones (`lumen disco`), a través de UDisks2 y sin root.
//!
//! A la izquierda, los discos (internos primero, luego USB). A la derecha, el
//! elegido: una barra con sus particiones a escala (clic para elegir una) y
//! el detalle de la elegida. Montar, formatear y particionar pasan por
//! polkit. El disco del sistema sale bloqueado: solo se mira.
//! La pestaña «Espacio» enseña qué carpetas ocupan más (analizador.rs).

use crate::analizador::Analizador;
use crate::barra::clase;
use crate::disco_motor::{self as motor, Formato, Segmento, Trozo, Volumen, tam_txt};
use crate::pulso::segmentos as botones_segmento;
use crate::rotulos::Rotulos;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Ancho mínimo de cada trozo de la barra (si no, /boot ni se ve).
const MIN_PX: f64 = 78.0;

pub fn ejecutar(args: &[String]) -> glib::ExitCode {
    if args.first().map(String::as_str) == Some("--lista") {
        return listar();
    }
    // Sin NON_UNIQUE: abrirlo dos veces trae al frente el que ya hay.
    let app = gtk::Application::builder()
        .application_id("dev.lumen.Disco")
        .flags(gio::ApplicationFlags::empty())
        .build();
    app.connect_activate(|app| {
        if let Some(abierta) = app.active_window() {
            abierta.present();
            return;
        }
        crate::estilo();
        Ventana::nueva(app);
    });
    app.run_with_args::<&str>(&[])
}

/// Lista los discos en el terminal (para diagnóstico).
fn listar() -> glib::ExitCode {
    let (discos, _avisos) = match motor::Discos::nuevo() {
        Ok(d) => d,
        Err(e) => {
            eprintln!("{e}");
            return glib::ExitCode::FAILURE;
        }
    };
    println!("formatos: {}", discos.formatos().join(" "));
    for d in discos.discos() {
        println!(
            "{}  {}  {}  bus={}  tabla={}  {}",
            d.dev,
            tam_txt(d.tam),
            d.modelo,
            d.bus,
            if d.tabla.is_empty() { "ninguna" } else { &d.tabla },
            if d.protegido { format!("PROTEGIDO: {}", d.motivo) } else { "editable".into() },
        );
        for s in motor::segmentos(&d) {
            match &s.trozo {
                Trozo::Volumen(v) => {
                    let a = v.activo();
                    println!(
                        "   {}  {}  {}  «{}»  {}",
                        v.nombre_corto(),
                        tam_txt(s.tam),
                        fs_txt(v),
                        a.etiqueta,
                        a.puntos.join(","),
                    );
                }
                Trozo::Libre => println!("   (libre: {} en {} MiB)", tam_txt(s.tam), s.inicio / motor::MIB),
                Trozo::SinTabla => println!("   (sin tabla: {})", tam_txt(s.tam)),
            }
        }
    }
    glib::ExitCode::SUCCESS
}

fn bus_txt(bus: &str) -> String {
    match bus {
        "usb" => "USB".into(),
        "nvme" => "NVMe".into(),
        "ata" => "SATA".into(),
        "sdio" => "SD".into(),
        "loop" => "Imagen".into(),
        "" => "?".into(),
        otro => otro.to_uppercase(),
    }
}

fn tabla_txt(tabla: &str) -> String {
    match tabla {
        "gpt" => "GPT".into(),
        "dos" => "MBR".into(),
        "" => "Sin tabla".into(),
        otra => otra.to_uppercase(),
    }
}

fn fs_txt(v: &Volumen) -> String {
    match v.tipo.as_str() {
        "vfat" if v.version.starts_with("FAT1") => v.version.replace(' ', ""),
        "vfat" => "FAT32".into(),
        "crypto_LUKS" => "LUKS".into(),
        "swap" => "Intercambio".into(),
        "exfat" => "exFAT".into(),
        "ntfs" => "NTFS".into(),
        "" => "sin formato".into(),
        otro => otro.to_string(),
    }
}

/// La etiqueta de FAT no admite ciertos signos.
fn etiqueta_mala(tipo: &str, etiqueta: &str) -> Option<&'static str> {
    (tipo == "vfat" && etiqueta.chars().any(|c| "*?.,;:/\\|+=<>[]\"".contains(c)))
        .then_some("La etiqueta de FAT no admite * ? . , ; : / \\ | + = < > [ ] \"")
}

fn etiqueta(texto: &str, clase_css: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(texto));
    l.add_css_class("etiqueta");
    if !clase_css.is_empty() {
        l.add_css_class(clase_css);
    }
    l.set_valign(gtk::Align::Center);
    l
}

fn boton(texto: &str, clase_css: &str, ayuda: &str) -> gtk::Button {
    let b = gtk::Button::with_label(texto);
    b.add_css_class("ajustes-boton");
    if !clase_css.is_empty() {
        b.add_css_class(clase_css);
    }
    if !ayuda.is_empty() {
        b.set_tooltip_text(Some(ayuda));
    }
    b
}

fn titulo(texto: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(texto));
    l.add_css_class("pulso-titulo");
    l.set_xalign(0.0);
    l
}

fn vaciar(caja: &impl IsA<gtk::Widget>) {
    while let Some(h) = caja.first_child() {
        h.unparent();
    }
}

// ── Barra de particiones ────────────────────────────────────────────────

/// Las particiones del disco a escala; un clic elige el trozo.
struct Barra {
    capas: gtk::Overlay,
    area: gtk::DrawingArea,
    rotulos: Rotulos,
    segs: RefCell<Vec<Segmento>>,
    elegido: Cell<usize>,
    /// Borde izquierdo y derecho de cada trozo, del último reparto.
    cajas: RefCell<Vec<(f64, f64)>>,
}

impl Barra {
    fn nueva(al_elegir: impl Fn(usize) + 'static) -> Rc<Self> {
        let area = gtk::DrawingArea::new();
        area.set_content_height(66);
        area.set_hexpand(true);
        area.add_css_class("dibujo-acento");
        area.set_cursor_from_name(Some("pointer"));
        let rotulos = Rotulos::nuevo();
        let capas = gtk::Overlay::new();
        capas.set_child(Some(&area));
        capas.add_overlay(&rotulos.capa);
        let yo = Rc::new(Self {
            capas,
            area,
            rotulos,
            segs: RefCell::default(),
            elegido: Cell::new(0),
            cajas: RefCell::default(),
        });
        yo.area.set_draw_func({
            let debil = Rc::downgrade(&yo);
            move |area, cr, _, h| {
                if let Some(yo) = debil.upgrade() {
                    yo.dibujar(area, cr, h as f64);
                }
            }
        });
        yo.area.connect_resize({
            let debil = Rc::downgrade(&yo);
            move |_, _, _| {
                let debil = debil.clone();
                glib::idle_add_local_once(move || {
                    if let Some(yo) = debil.upgrade() {
                        yo.repartir();
                    }
                });
            }
        });
        let clic = gtk::GestureClick::new();
        clic.connect_pressed({
            let debil = Rc::downgrade(&yo);
            move |_, _, x, _| {
                let Some(yo) = debil.upgrade() else { return };
                let i = yo.cajas.borrow().iter().position(|(a, b)| *a <= x && x < *b);
                if let Some(i) = i {
                    al_elegir(i);
                }
            }
        });
        yo.area.add_controller(clic);
        yo
    }

    fn poner(&self, segs: &[Segmento], elegido: usize) {
        *self.segs.borrow_mut() = segs.to_vec();
        self.elegido.set(elegido);
        self.repartir();
    }

    /// Anchos proporcionales al tamaño, pero ninguno por debajo de `MIN_PX`.
    fn anchos(tams: &[u64], w: f64) -> Vec<f64> {
        let n = tams.len();
        let minimo = MIN_PX.min(w / n.max(1) as f64);
        let mut anchos = vec![0.0; n];
        let mut libres: Vec<usize> = (0..n).collect();
        let mut resto = w;
        // Se fijan los pequeños al mínimo y el resto se reparte entre los grandes.
        loop {
            let total: f64 = libres.iter().map(|i| tams[*i] as f64).sum::<f64>().max(1.0);
            let chicos: Vec<usize> = libres
                .iter()
                .copied()
                .filter(|i| tams[*i] as f64 / total * resto < minimo)
                .collect();
            if chicos.is_empty() {
                for i in &libres {
                    anchos[*i] = tams[*i] as f64 / total * resto;
                }
                return anchos;
            }
            for i in chicos {
                anchos[i] = minimo;
                resto -= minimo;
                libres.retain(|x| *x != i);
            }
        }
    }

    fn repartir(&self) {
        let segs = self.segs.borrow();
        let w = self.area.width() as f64;
        let tams: Vec<u64> = segs.iter().map(|s| s.tam).collect();
        let mut cajas = Vec::new();
        let mut rotulos = Vec::new();
        let mut x = 0.0;
        for (s, ancho) in segs.iter().zip(Self::anchos(&tams, w)) {
            cajas.push((x, x + ancho));
            if ancho > 44.0 {
                let (arriba, abajo) = match &s.trozo {
                    Trozo::Volumen(v) => (
                        if v.etiqueta.is_empty() { v.nombre_corto().to_string() } else { v.etiqueta.clone() },
                        format!("{} · {}", fs_txt(v), tam_txt(s.tam)),
                    ),
                    Trozo::Libre => ("Libre".into(), tam_txt(s.tam)),
                    Trozo::SinTabla => ("Sin tabla".into(), tam_txt(s.tam)),
                };
                rotulos.push((x + 10.0, 11.0, ancho - 18.0, arriba));
                rotulos.push((x + 10.0, 31.0, ancho - 18.0, abajo));
            }
            x += ancho;
        }
        *self.cajas.borrow_mut() = cajas;
        self.rotulos.poner(&rotulos);
        self.area.queue_draw();
    }

    fn dibujar(&self, area: &gtk::DrawingArea, cr: &gtk::cairo::Context, h: f64) {
        let acento = area.color();
        let acento = (acento.red() as f64, acento.green() as f64, acento.blue() as f64);
        let gris = (0.62, 0.62, 0.68);
        for (i, (s, (x0, x1))) in self.segs.borrow().iter().zip(self.cajas.borrow().iter()).enumerate() {
            let (x0, x1) = (x0 + 1.0, x1 - 1.0);
            let vol = match &s.trozo {
                Trozo::Volumen(v) => Some(v),
                _ => None,
            };
            let (r, g, b) = match vol.map(|v| v.tipo.as_str()) {
                Some("crypto_LUKS") => (0.96, 0.66, 0.25),
                Some("vfat" | "exfat" | "ntfs") => (0.34, 0.80, 0.72),
                Some("swap" | "") | None => gris,
                Some(_) => acento,
            };
            let camino = |cr: &gtk::cairo::Context| {
                let (w, radio) = (x1 - x0, 9.0f64);
                let radio = radio.min(w / 2.0);
                cr.new_sub_path();
                cr.arc(x1 - radio, radio + 0.5, radio, -std::f64::consts::FRAC_PI_2, 0.0);
                cr.arc(x1 - radio, h - radio - 0.5, radio, 0.0, std::f64::consts::FRAC_PI_2);
                cr.arc(x0 + radio, h - radio - 0.5, radio, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
                cr.arc(x0 + radio, radio + 0.5, radio, std::f64::consts::PI, 1.5 * std::f64::consts::PI);
                cr.close_path();
            };
            camino(cr);
            cr.set_source_rgba(r, g, b, if vol.is_some() { 0.24 } else { 0.10 });
            let _ = cr.fill_preserve();
            let _ = cr.save();
            cr.clip();
            match vol {
                // Libre o sin tabla: rayado.
                None => {
                    cr.set_source_rgba(r, g, b, 0.22);
                    cr.set_line_width(1.0);
                    let mut k = x0 - h;
                    while k < x1 {
                        cr.move_to(k, h);
                        cr.line_to(k + h, 0.0);
                        k += 8.0;
                    }
                    let _ = cr.stroke();
                }
                // Parte usada del sistema de archivos.
                Some(v) => {
                    if let Some((usado, total)) = v.activo().uso {
                        cr.set_source_rgba(r, g, b, 0.55);
                        cr.rectangle(x0, h - 6.0, (x1 - x0) * usado as f64 / total.max(1) as f64, 6.0);
                        let _ = cr.fill();
                    }
                }
            }
            let _ = cr.restore();
            let elegido = i == self.elegido.get();
            camino(cr);
            if elegido {
                cr.set_source_rgba(1.0, 1.0, 1.0, 0.9);
                cr.set_line_width(2.0);
            } else {
                cr.set_source_rgba(r, g, b, 0.6);
                cr.set_line_width(1.0);
            }
            let _ = cr.stroke();
        }
    }
}

// ── Diálogos ────────────────────────────────────────────────────────────

/// Ventana de formulario: campos, un renglón de error y Cancelar / Aceptar.
pub struct Dialogo {
    pub ventana: gtk::Window,
    pub caja: gtk::Box,
    pub error: gtk::Label,
    pub aceptar: gtk::Button,
    rx: async_channel::Receiver<bool>,
}

impl Dialogo {
    pub fn nuevo(padre: &gtk::ApplicationWindow, titulo_txt: &str, explicacion: &str, aceptar: &str, peligro: bool) -> Self {
        let ventana = gtk::Window::builder()
            .transient_for(padre)
            .modal(true)
            .resizable(false)
            .title(titulo_txt)
            .build();
        ventana.add_css_class("dialogo");
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 10);
        caja.add_css_class("dialogo-caja");
        caja.set_size_request(460, -1);
        let t = gtk::Label::new(Some(titulo_txt));
        t.add_css_class("subtitulo");
        t.set_xalign(0.0);
        caja.append(&t);
        if !explicacion.is_empty() {
            caja.append(&Self::texto(explicacion, ""));
        }
        ventana.set_child(Some(&caja));
        let error = Self::texto("", "aviso-texto");
        let aceptar = boton(aceptar, if peligro { "peligroso" } else { "destacado" }, "");
        let (tx, rx) = async_channel::bounded(1);
        aceptar.connect_clicked({
            let tx = tx.clone();
            move |_| {
                let _ = tx.try_send(true);
            }
        });
        ventana.connect_close_request({
            let tx = tx.clone();
            move |_| {
                let _ = tx.try_send(false);
                glib::Propagation::Proceed
            }
        });
        let teclas = gtk::EventControllerKey::new();
        teclas.connect_key_pressed({
            let tx = tx.clone();
            move |_, tecla, _, _| {
                if tecla == gdk::Key::Escape {
                    let _ = tx.try_send(false);
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        ventana.add_controller(teclas);
        ventana.set_default_widget(Some(&aceptar));
        // El botón «Cancelar» se crea en `esperar`, al cerrar el formulario.
        std::mem::forget(tx);
        Self {
            ventana,
            caja,
            error,
            aceptar,
            rx,
        }
    }

    pub fn texto(texto: &str, clase_css: &str) -> gtk::Label {
        let l = gtk::Label::new(Some(texto));
        l.add_css_class(if clase_css.is_empty() { "tenue" } else { clase_css });
        l.set_xalign(0.0);
        l.set_wrap(true);
        l.set_max_width_chars(52);
        l
    }

    pub fn entrada(sugerencia: &str) -> gtk::Entry {
        let e = gtk::Entry::new();
        e.add_css_class("dialogo-entrada");
        e.set_placeholder_text(Some(sugerencia));
        e.set_activates_default(true);
        e.set_hexpand(true);
        e
    }

    /// Añade una fila «nombre: control».
    pub fn fila(&self, nombre: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
        let f = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let l = gtk::Label::new(Some(nombre));
        l.set_xalign(0.0);
        l.set_width_chars(11);
        l.set_valign(gtk::Align::Center);
        f.append(&l);
        f.append(control);
        self.caja.append(&f);
        f
    }

    /// El error (vacío = todo bien) decide si se puede aceptar.
    pub fn validar(&self, error: Option<String>, listo: bool) {
        self.error.set_text(error.as_deref().unwrap_or(""));
        self.aceptar.set_sensitive(error.is_none() && listo);
    }

    /// Enseña la ventana y espera. `true` si se aceptó.
    pub async fn esperar(&self) -> bool {
        self.caja.append(&self.error);
        let pie = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        pie.set_halign(gtk::Align::End);
        pie.set_margin_top(4);
        let cancelar = boton("Cancelar", "", "");
        cancelar.connect_clicked({
            let ventana = self.ventana.clone();
            move |_| ventana.close()
        });
        pie.append(&cancelar);
        pie.append(&self.aceptar);
        self.caja.append(&pie);
        self.ventana.present();
        let aceptado = self.rx.recv().await.unwrap_or(false);
        self.ventana.destroy();
        aceptado
    }
}

/// Formato, etiqueta y contraseña: lo comparten «formatear» y «nueva partición».
struct Campos {
    opciones: Vec<(&'static str, gtk::ToggleButton)>,
    nota: gtk::Label,
    fila_etiqueta: gtk::Box,
    etiqueta: gtk::Entry,
    fila_clave: gtk::Box,
    clave1: gtk::Entry,
    clave2: gtk::Entry,
}

impl Campos {
    /// `extra`: una opción más al final (clave, nombre) que no es un formato:
    /// «solo tabla» o «sin formato».
    fn nuevos(d: &Dialogo, disponibles: &[&'static str], tam: u64, extra: (&'static str, &'static str)) -> Rc<Self> {
        let mut nombres: Vec<(&'static str, &str)> = motor::FORMATOS
            .iter()
            .filter(|f| disponibles.contains(&f.clave))
            .map(|f| (f.clave, if f.clave == "luks" { "ext4 cifrado" } else { f.nombre }))
            .collect();
        nombres.push(extra);
        let (caja, opciones) = botones_segmento(&nombres);
        d.fila("Formato", &caja);
        // USB pequeño → FAT32; grande → exFAT.
        let preferido = if tam > 32_000_000_000 && disponibles.contains(&"exfat") { "exfat" } else { "vfat" };
        let inicial = opciones.iter().position(|(c, _)| *c == preferido).unwrap_or(0);
        opciones[inicial].1.set_active(true);
        let nota = Dialogo::texto("", "");
        d.caja.append(&nota);
        let etiqueta = Dialogo::entrada("opcional (por ejemplo DATOS)");
        let fila_etiqueta = d.fila("Etiqueta", &etiqueta);
        let claves = gtk::Box::new(gtk::Orientation::Vertical, 6);
        claves.set_hexpand(true);
        let clave1 = Dialogo::entrada("contraseña");
        let clave2 = Dialogo::entrada("repítela");
        for c in [&clave1, &clave2] {
            c.set_visibility(false);
            c.set_input_purpose(gtk::InputPurpose::Password);
            claves.append(c);
        }
        claves.append(&Dialogo::texto(
            "Si la olvidas, los datos se pierden para siempre.",
            "aviso-texto",
        ));
        let fila_clave = d.fila("Contraseña", &claves);
        Rc::new(Self {
            opciones,
            nota,
            fila_etiqueta,
            etiqueta,
            fila_clave,
            clave1,
            clave2,
        })
    }

    fn clave(&self) -> &'static str {
        self.opciones.iter().find(|(_, b)| b.is_active()).map_or("", |(c, _)| *c)
    }

    fn formato(&self) -> Option<&'static Formato> {
        motor::formato(self.clave())
    }

    fn etiqueta(&self) -> String {
        self.etiqueta.text().trim().to_string()
    }

    /// Ajusta lo que se ve al formato elegido y devuelve el error, si lo hay.
    fn revisar(&self) -> Option<String> {
        let f = self.formato();
        self.nota.set_text(match (f, self.clave()) {
            (Some(f), _) => f.nota,
            (None, "vacia") => "Deja el disco vacío, solo con la tabla: luego se crean las particiones a mano.",
            _ => "La partición se crea vacía, sin sistema de archivos.",
        });
        self.fila_etiqueta.set_visible(f.is_some());
        self.fila_clave.set_visible(f.is_some_and(|f| f.clave == "luks"));
        let f = f?;
        self.etiqueta.set_max_length(f.max_etiqueta);
        if let Some(e) = etiqueta_mala(f.tipo, &self.etiqueta()) {
            return Some(e.into());
        }
        if f.clave == "luks" {
            if self.clave1.text().chars().count() < 8 {
                return Some("La contraseña necesita al menos 8 caracteres".into());
            }
            if self.clave1.text() != self.clave2.text() {
                return Some("Las contraseñas no coinciden".into());
            }
        }
        None
    }

    fn al_cambiar(&self, f: Rc<dyn Fn()>) {
        for (_, b) in &self.opciones {
            let f = f.clone();
            b.connect_toggled(move |_| f());
        }
        for e in [&self.etiqueta, &self.clave1, &self.clave2] {
            let f = f.clone();
            e.connect_changed(move |_| f());
        }
    }
}

// ── Ventana ─────────────────────────────────────────────────────────────

struct Ventana {
    /// Referencia a sí misma, para los manejadores que se crean al pintar.
    debil: std::rc::Weak<Self>,
    ventana: gtk::ApplicationWindow,
    motor: motor::Discos,
    formatos: Vec<&'static str>,
    pila: gtk::Stack,
    pestanas: Vec<(&'static str, gtk::ToggleButton)>,
    analizador: Rc<Analizador>,
    pie: gtk::Label,
    aviso_hasta: Cell<Option<Instant>>,
    lista: gtk::ListBox,
    detalle: gtk::Stack,
    discos: RefCell<Vec<motor::Disco>>,
    /// Ruta (en UDisks) del disco elegido.
    elegido: RefCell<Option<String>>,
    trozo: Cell<usize>,
    segs: RefCell<Vec<Segmento>>,
    armando: Cell<bool>,
    /// Disco sobre el que se está formateando o particionando.
    trabajo: RefCell<Option<String>>,
    // Panel del disco.
    d_nombre: gtk::Label,
    d_etiquetas: gtk::Box,
    d_info: gtk::Label,
    d_salud: gtk::Label,
    d_aviso: gtk::Label,
    barra: Rc<Barra>,
    t_barra: gtk::ProgressBar,
    t_texto: gtk::Label,
    p_titulo: gtk::Label,
    p_rejilla: gtk::Grid,
    p_uso: gtk::ProgressBar,
    p_uso_texto: gtk::Label,
    p_nota: gtk::Label,
    partes: gtk::Box,
    b_montar: gtk::Button,
    b_desmontar: gtk::Button,
    b_abrir: gtk::Button,
    b_analizar: gtk::Button,
    b_nueva: gtk::Button,
    b_etiqueta: gtk::Button,
    b_formatear: gtk::Button,
    b_borrar: gtk::Button,
    b_formatear_disco: gtk::Button,
    b_expulsar: gtk::Button,
}

impl Ventana {
    fn nueva(app: &gtk::Application) {
        let ventana = gtk::ApplicationWindow::new(app);
        ventana.set_title(Some("Discos"));
        ventana.set_default_size(1180, 740);
        ventana.add_css_class("pulso");
        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 14);
        raiz.add_css_class("pulso-raiz");
        ventana.set_child(Some(&raiz));

        let (motor, avisos) = match motor::Discos::nuevo() {
            Ok(m) => m,
            Err(e) => {
                let l = gtk::Label::new(Some(&e));
                l.add_css_class("tenue");
                l.set_vexpand(true);
                raiz.append(&l);
                ventana.present();
                return;
            }
        };

        let (tira, pestanas) = botones_segmento(&[("discos", "Discos"), ("espacio", "Espacio")]);
        tira.set_halign(gtk::Align::Center);
        raiz.append(&tira);
        let pila = gtk::Stack::new();
        pila.set_transition_type(gtk::StackTransitionType::Crossfade);
        pila.set_transition_duration(140);
        pila.set_vexpand(true);
        raiz.append(&pila);
        let pie = gtk::Label::new(None);
        pie.add_css_class("tenue");
        pie.set_xalign(0.0);
        pie.set_ellipsize(pango::EllipsizeMode::End);
        raiz.append(&pie);

        // ── Pestaña Discos ──
        let cuerpo = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let lista = gtk::ListBox::new();
        lista.set_selection_mode(gtk::SelectionMode::Single);
        lista.add_css_class("disco-lista");
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&lista)
            .build();
        rollo.set_size_request(220, -1);
        cuerpo.append(&rollo);

        let detalle = gtk::Stack::new();
        detalle.set_hexpand(true);
        let nada = gtk::Label::new(Some("No hay ningún disco"));
        nada.add_css_class("tenue");
        detalle.add_named(&nada, Some("nada"));

        let d_nombre = gtk::Label::new(None);
        d_nombre.add_css_class("pulso-cifra");
        d_nombre.set_xalign(0.0);
        // Sin cortar: es corto (/dev/nvme0n1) y se ve entero.
        d_nombre.set_hexpand(true);
        let d_etiquetas = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let linea = |clase_css: &str| {
            let l = gtk::Label::new(None);
            l.add_css_class(clase_css);
            l.set_xalign(0.0);
            l.set_wrap(true);
            l
        };
        let d_info = linea("tenue");
        let d_salud = linea("tenue");
        let d_aviso = linea("aviso-texto");
        let t_barra = gtk::ProgressBar::new();
        t_barra.set_visible(false);
        let t_texto = linea("aviso-texto");
        t_texto.set_visible(false);
        let p_titulo = linea("fuerte");
        let p_rejilla = gtk::Grid::new();
        p_rejilla.set_column_spacing(16);
        p_rejilla.set_row_spacing(4);
        let p_uso = gtk::ProgressBar::new();
        let p_uso_texto = linea("tenue");
        p_uso_texto.add_css_class("cifra");
        let p_nota = linea("tenue");
        let partes = gtk::Box::new(gtk::Orientation::Vertical, 2);

        let b_montar = boton("Montar", "destacado", "");
        let b_desmontar = boton("Desmontar", "", "");
        let b_abrir = boton("Abrir carpeta", "", "");
        let b_analizar = boton("Analizar espacio", "", "Qué carpetas ocupan más");
        let b_nueva = boton("Nueva partición…", "destacado", "");
        let b_etiqueta = boton("Etiqueta…", "", "Cambiar el nombre que se ve al conectarlo");
        let b_formatear = boton(
            "Formatear partición…",
            "peligroso",
            "Borra solo esta partición; el resto del disco no se toca",
        );
        let b_borrar = boton("Borrar partición…", "peligroso", "");
        let b_formatear_disco = boton(
            "Formatear disco entero…",
            "peligroso",
            "Tabla nueva y una sola partición que lo ocupa todo",
        );
        let b_expulsar = boton(
            "Expulsar disco",
            "",
            "Desmonta todo y apaga el disco: ya se puede desenchufar",
        );

        let yo = Rc::new_cyclic(|debil: &std::rc::Weak<Self>| {
            let barra = Barra::nueva({
                let debil = debil.clone();
                move |i| {
                    if let Some(yo) = debil.upgrade() {
                        yo.elegir_trozo(i);
                    }
                }
            });
            Self {
                debil: debil.clone(),
                analizador: Analizador::nuevo(&ventana),
                formatos: motor.formatos(),
                ventana: ventana.clone(),
                motor,
                pila,
                pestanas,
                pie,
                aviso_hasta: Cell::new(None),
                lista,
                detalle,
                discos: RefCell::default(),
                elegido: RefCell::new(None),
                trozo: Cell::new(0),
                segs: RefCell::default(),
                armando: Cell::new(false),
                trabajo: RefCell::new(None),
                d_nombre,
                d_etiquetas,
                d_info,
                d_salud,
                d_aviso,
                barra,
                t_barra,
                t_texto,
                p_titulo,
                p_rejilla,
                p_uso,
                p_uso_texto,
                p_nota,
                partes,
                b_montar,
                b_desmontar,
                b_abrir,
                b_analizar,
                b_nueva,
                b_etiqueta,
                b_formatear,
                b_borrar,
                b_formatear_disco,
                b_expulsar,
            }
        });

        let panel = gtk::Box::new(gtk::Orientation::Vertical, 10);
        panel.set_margin_end(10);
        // Nombre y etiquetas; si no caben juntos, las etiquetas bajan.
        let cabecera = crate::pulso::fila_que_baja(&[yo.d_nombre.upcast_ref(), yo.d_etiquetas.upcast_ref()]);
        cabecera.set_column_spacing(10);
        cabecera.set_row_spacing(4);
        yo.d_etiquetas.set_valign(gtk::Align::Center);
        panel.append(&cabecera);
        panel.append(&yo.d_info);
        panel.append(&yo.d_salud);
        panel.append(&yo.d_aviso);
        panel.append(&yo.barra.capas);
        panel.append(&yo.t_barra);
        panel.append(&yo.t_texto);

        let elegida = gtk::Box::new(gtk::Orientation::Vertical, 8);
        elegida.add_css_class("pulso-tarjeta");
        elegida.append(&titulo("Elegida"));
        elegida.append(&yo.p_titulo);
        elegida.append(&yo.p_rejilla);
        elegida.append(&yo.p_uso);
        elegida.append(&yo.p_uso_texto);
        // Si no caben en una línea, bajan a la siguiente: Discos tiene que
        // caber en media pantalla.
        let fila_botones = |botones: &[&gtk::Button]| {
            let piezas: Vec<&gtk::Widget> = botones.iter().map(|b| b.upcast_ref()).collect();
            crate::pulso::fila_que_baja(&piezas)
        };
        elegida.append(&fila_botones(&[&yo.b_montar, &yo.b_desmontar, &yo.b_abrir, &yo.b_analizar]));
        elegida.append(&fila_botones(&[&yo.b_nueva, &yo.b_etiqueta, &yo.b_formatear, &yo.b_borrar]));
        elegida.append(&yo.p_nota);
        panel.append(&elegida);

        let todas = gtk::Box::new(gtk::Orientation::Vertical, 6);
        todas.add_css_class("pulso-tarjeta");
        todas.append(&titulo("Todas las partes"));
        todas.append(&yo.partes);
        panel.append(&todas);
        panel.append(&fila_botones(&[&yo.b_formatear_disco, &yo.b_expulsar]));

        let rollo_panel = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&panel)
            .build();
        yo.detalle.add_named(&rollo_panel, Some("disco"));
        cuerpo.append(&yo.detalle);
        yo.pila.add_named(&cuerpo, Some("discos"));
        yo.pila.add_named(&yo.analizador.caja, Some("espacio"));

        for (id, b) in &yo.pestanas {
            let (id, debil) = (*id, Rc::downgrade(&yo));
            b.connect_toggled(move |b| {
                if let Some(yo) = debil.upgrade().filter(|_| b.is_active()) {
                    yo.pila.set_visible_child_name(id);
                }
            });
        }
        yo.pestanas[0].1.set_active(true);

        yo.lista.connect_row_selected({
            let debil = Rc::downgrade(&yo);
            move |_, fila| {
                let Some(yo) = debil.upgrade() else { return };
                if yo.armando.get() {
                    return;
                }
                let ruta = fila.and_then(|f| yo.discos.borrow().get(f.index() as usize).map(|d| d.ruta.clone()));
                if ruta.is_some() && *yo.elegido.borrow() != ruta {
                    *yo.elegido.borrow_mut() = ruta;
                    yo.trozo.set(0);
                    yo.pintar();
                }
            }
        });

        // Cada botón lanza su acción (las que esperan van en un futuro).
        macro_rules! accion {
            ($boton:ident, $metodo:ident) => {{
                let debil = Rc::downgrade(&yo);
                yo.$boton.connect_clicked(move |_| {
                    if let Some(yo) = debil.upgrade() {
                        glib::spawn_future_local(async move { yo.$metodo().await });
                    }
                });
            }};
        }
        accion!(b_montar, montar);
        accion!(b_desmontar, desmontar);
        accion!(b_expulsar, expulsar);
        accion!(b_etiqueta, cambiar_etiqueta);
        accion!(b_borrar, borrar_parte);
        accion!(b_nueva, nueva_parte);
        accion!(b_formatear, formatear_parte);
        accion!(b_formatear_disco, formatear_disco);
        yo.b_abrir.connect_clicked({
            let debil = Rc::downgrade(&yo);
            move |_| {
                let punto = debil.upgrade().and_then(|yo| yo.volumen_activo()?.puntos.first().cloned());
                if let Some(p) = punto {
                    crate::abrir_modo(&["archivos", &p]);
                }
            }
        });
        yo.b_analizar.connect_clicked({
            let debil = Rc::downgrade(&yo);
            move |_| {
                let Some(yo) = debil.upgrade() else { return };
                if let Some(p) = yo.volumen_activo().and_then(|v| v.puntos.first().cloned()) {
                    yo.pestanas[1].1.set_active(true);
                    yo.analizador.analizar(&p);
                }
            }
        });

        // Avisos de UDisks (se conecta un disco, se monta algo…), agrupados.
        // Este bucle es también quien mantiene viva la ventana (`yo`).
        yo.refrescar();
        ventana.present();
        glib::spawn_future_local(async move {
            while avisos.recv().await.is_ok() {
                glib::timeout_future(Duration::from_millis(250)).await;
                while avisos.try_recv().is_ok() {}
                if !yo.ventana.is_visible() {
                    return;
                }
                yo.refrescar();
            }
        });
    }

    fn aviso(&self, texto: &str, segundos: u64) {
        self.pie.set_text(texto);
        self.aviso_hasta
            .set(Some(Instant::now() + Duration::from_secs(segundos)));
    }

    /// Enseña el resultado de una acción: `bien` si salió, o el error.
    fn resultado<T>(&self, r: Result<T, String>, bien: impl FnOnce(T) -> String) {
        match r {
            Ok(v) => self.aviso(&bien(v), 5),
            Err(e) => self.aviso(&format!("No se pudo: {e}"), 12),
        }
        self.refrescar();
    }

    // ── Lista ──

    fn refrescar(&self) {
        let nuevos = self.motor.discos();
        // La lista solo se rehace si cambió algo de lo que enseña.
        let firma = |d: &motor::Disco| {
            (
                d.ruta.clone(),
                d.tam,
                d.protegido,
                d.aviso.clone(),
                d.tabla.clone(),
                d.salud.as_ref().map(|s| s.bien),
            )
        };
        let cambio = nuevos.iter().map(firma).ne(self.discos.borrow().iter().map(firma));
        if cambio {
            self.armando.set(true);
            self.lista.remove_all();
            for d in &nuevos {
                self.lista.append(&Self::tarjeta(d));
            }
            self.armando.set(false);
        }
        let externos = nuevos.iter().filter(|d| d.externo()).count();
        if self.aviso_hasta.get().is_none_or(|h| Instant::now() >= h) {
            self.aviso_hasta.set(None);
            self.pie.set_text(&format!(
                "{} · {}",
                match nuevos.len() {
                    1 => "1 disco".to_string(),
                    n => format!("{n} discos"),
                },
                match externos {
                    0 => "ninguno externo".to_string(),
                    1 => "1 externo".to_string(),
                    n => format!("{n} externos"),
                }
            ));
        }
        let sigue = self
            .elegido
            .borrow()
            .as_ref()
            .is_some_and(|r| nuevos.iter().any(|d| d.ruta == *r));
        if !sigue {
            *self.elegido.borrow_mut() = nuevos.first().map(|d| d.ruta.clone());
            self.trozo.set(0);
        }
        let indice = self
            .elegido
            .borrow()
            .as_ref()
            .and_then(|r| nuevos.iter().position(|d| d.ruta == *r));
        *self.discos.borrow_mut() = nuevos;
        match indice {
            Some(i) => {
                self.armando.set(true);
                self.lista.select_row(self.lista.row_at_index(i as i32).as_ref());
                self.armando.set(false);
                self.detalle.set_visible_child_name("disco");
                self.pintar();
            }
            None => self.detalle.set_visible_child_name("nada"),
        }
    }

    fn tarjeta(d: &motor::Disco) -> gtk::Box {
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 4);
        let arriba = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let icono = gtk::Image::from_icon_name(if d.externo() {
            "drive-removable-media-symbolic"
        } else {
            "drive-harddisk-symbolic"
        });
        arriba.append(&icono);
        let nombre = gtk::Label::new(Some(d.nombre_corto()));
        nombre.add_css_class("fuerte");
        nombre.set_xalign(0.0);
        nombre.set_hexpand(true);
        arriba.append(&nombre);
        let tam = gtk::Label::new(Some(&tam_txt(d.tam)));
        tam.add_css_class("cifra");
        arriba.append(&tam);
        caja.append(&arriba);
        let modelo = gtk::Label::new(Some(if d.modelo.is_empty() { "—" } else { &d.modelo }));
        modelo.add_css_class("tenue");
        modelo.set_xalign(0.0);
        modelo.set_ellipsize(pango::EllipsizeMode::End);
        caja.append(&modelo);
        let marcas = Self::marcas(d);
        let piezas: Vec<&gtk::Widget> = marcas.iter().map(|m| m.upcast_ref()).collect();
        let marcas = crate::pulso::fila_que_baja(&piezas);
        marcas.set_column_spacing(4);
        marcas.set_row_spacing(4);
        marcas.set_margin_top(2);
        caja.append(&marcas);
        caja
    }

    fn marcas(d: &motor::Disco) -> Vec<gtk::Label> {
        // Sin bus conocido (los discos VirtIO de una VM) no sale la marca: era un «?».
        let mut m = Vec::new();
        if !d.bus.is_empty() {
            m.push(etiqueta(&bus_txt(&d.bus), "buena"));
        }
        m.push(etiqueta(&tabla_txt(&d.tabla), ""));
        if d.protegido {
            m.push(etiqueta(
                if d.motivo.contains("sistema") { "Sistema" } else { "Solo lectura" },
                "aviso",
            ));
        } else if !d.aviso.is_empty() {
            m.push(etiqueta("Lleva un sistema", "aviso"));
        }
        if d.salud.as_ref().is_some_and(|s| !s.bien) {
            m.push(etiqueta("Salud mala", "aviso"));
        }
        m
    }

    fn elegir_trozo(&self, i: usize) {
        self.trozo.set(i);
        self.pintar();
    }

    // ── Panel ──

    fn disco(&self) -> Option<motor::Disco> {
        let elegido = self.elegido.borrow();
        let ruta = elegido.as_ref()?;
        self.discos.borrow().iter().find(|d| d.ruta == *ruta).cloned()
    }

    fn segmento(&self) -> Option<Segmento> {
        self.segs.borrow().get(self.trozo.get()).cloned()
    }

    /// El volumen del trozo elegido, si es una partición o un contenido.
    fn volumen(&self) -> Option<Volumen> {
        match self.segmento()?.trozo {
            Trozo::Volumen(v) => Some(v),
            _ => None,
        }
    }

    /// El de dentro, si es LUKS y está abierto.
    fn volumen_activo(&self) -> Option<Volumen> {
        self.volumen().map(|v| v.activo().clone())
    }

    fn ocupado(&self) -> bool {
        self.trabajo.borrow().is_some()
    }

    fn pintar(&self) {
        let Some(d) = self.disco() else { return };
        let segs = motor::segmentos(&d);
        self.trozo.set(self.trozo.get().min(segs.len().saturating_sub(1)));
        *self.segs.borrow_mut() = segs.clone();

        self.d_nombre.set_text(&d.dev);
        vaciar(&self.d_etiquetas);
        for m in Self::marcas(&d) {
            self.d_etiquetas.append(&m);
        }
        let clase_disco = match d.rotacion {
            0 => "SSD",
            r if r > 0 => "disco giratorio",
            _ => "",
        };
        let datos = [
            if d.modelo.is_empty() { "modelo desconocido".to_string() } else { d.modelo.clone() },
            tam_txt(d.tam),
            clase_disco.to_string(),
            if d.serie.is_empty() { String::new() } else { format!("serie {}", d.serie) },
        ];
        let datos: Vec<&str> = datos.iter().filter(|x| !x.is_empty()).map(String::as_str).collect();
        self.d_info.set_text(&datos.join(" · "));
        match &d.salud {
            Some(s) => {
                let mut p = vec![if s.bien { "Salud buena".to_string() } else { "Salud: FALLO".to_string() }];
                if let Some(g) = s.grados {
                    p.push(format!("{g} °C"));
                }
                if let Some(h) = s.horas {
                    p.push(format!("{h} h encendido"));
                }
                if !s.aviso.is_empty() {
                    p.push(s.aviso.clone());
                }
                self.d_salud.set_text(&p.join(" · "));
                clase(&self.d_salud, "aviso-texto", !s.bien);
            }
            None => {
                self.d_salud
                    .set_text("Salud: el disco no la informa (normal en memorias USB y en máquinas virtuales)");
                self.d_salud.remove_css_class("aviso-texto");
            }
        }
        let aviso = if d.protegido {
            format!("{}: solo se puede mirar.", d.motivo)
        } else {
            d.aviso.clone()
        };
        self.d_aviso.set_text(&aviso);
        self.d_aviso.set_visible(!aviso.is_empty());
        self.b_expulsar
            .set_visible(!d.protegido && (d.apagable || d.bus == "usb"));
        self.b_formatear_disco.set_visible(!d.protegido);
        self.barra.poner(&segs, self.trozo.get());
        self.pintar_parte(&d);
        self.pintar_partes(&d, &segs);
        let libre = !self.ocupado();
        for b in [
            &self.b_formatear_disco,
            &self.b_expulsar,
            &self.b_formatear,
            &self.b_etiqueta,
            &self.b_borrar,
            &self.b_montar,
            &self.b_desmontar,
        ] {
            b.set_sensitive(libre);
        }
        self.b_nueva.set_sensitive(libre && !d.tabla_llena());
    }

    fn rejilla(&self, pares: &[(&str, String)]) {
        vaciar(&self.p_rejilla);
        for (i, (clave, valor)) in pares.iter().enumerate() {
            let k = gtk::Label::new(Some(clave));
            k.add_css_class("tenue");
            k.set_xalign(0.0);
            k.set_yalign(0.0);
            let v = gtk::Label::new(Some(valor));
            v.set_xalign(0.0);
            v.set_selectable(true);
            v.set_wrap(true);
            v.set_wrap_mode(pango::WrapMode::WordChar);
            self.p_rejilla.attach(&k, 0, i as i32, 1, 1);
            self.p_rejilla.attach(&v, 1, i as i32, 1, 1);
        }
    }

    fn pintar_parte(&self, d: &motor::Disco) {
        for w in [self.p_uso.upcast_ref::<gtk::Widget>(), self.p_uso_texto.upcast_ref()] {
            w.set_visible(false);
        }
        for b in [
            &self.b_montar,
            &self.b_desmontar,
            &self.b_abrir,
            &self.b_analizar,
            &self.b_formatear,
            &self.b_etiqueta,
            &self.b_borrar,
            &self.b_nueva,
        ] {
            b.set_visible(false);
        }
        self.p_nota.set_text("");
        let Some(seg) = self.segmento() else {
            self.p_titulo.set_text("");
            self.rejilla(&[]);
            return;
        };
        let v = match &seg.trozo {
            Trozo::Libre => {
                self.p_titulo.set_text(&format!("Espacio libre · {}", tam_txt(seg.tam)));
                self.rejilla(&[
                    ("Empieza en", format!("{} MiB", seg.inicio / motor::MIB)),
                    ("Tamaño", tam_txt(seg.tam)),
                ]);
                if !d.protegido {
                    self.b_nueva.set_visible(true);
                    if d.tabla_llena() {
                        self.p_nota
                            .set_text("MBR solo admite 4 particiones: para más, formatea el disco en GPT.");
                    }
                }
                return;
            }
            Trozo::SinTabla => {
                self.p_titulo.set_text("Disco sin tabla de particiones");
                self.rejilla(&[("Tamaño", tam_txt(seg.tam))]);
                self.p_nota
                    .set_text("Para usarlo: «Formatear disco entero» le crea la tabla y una partición.");
                return;
            }
            Trozo::Volumen(v) => v,
        };
        let activo = v.activo();
        let parte = v.parte.as_ref();
        let nombre = if !v.etiqueta.is_empty() {
            v.etiqueta.clone()
        } else {
            parte
                .map(|p| p.nombre.clone())
                .filter(|n| !n.is_empty())
                .unwrap_or_else(|| v.nombre_corto().to_string())
        };
        self.p_titulo
            .set_text(&format!("{nombre} · {} · {}", fs_txt(v), tam_txt(seg.tam)));
        let mut pares: Vec<(&str, String)> = vec![("Dispositivo", v.dev.clone())];
        if let Some(p) = parte {
            let mut t = format!("n.º {}", p.numero);
            if !p.nombre.is_empty() {
                t += &format!(" · nombre GPT «{}»", p.nombre);
            }
            if p.logica {
                t += " · lógica";
            }
            pares.push(("Partición", t));
        }
        pares.push((
            "Formato",
            if v.tipo.is_empty() {
                "sin formato (o desconocido)".into()
            } else if v.version.is_empty() || v.tipo == "vfat" {
                fs_txt(v)
            } else {
                format!("{} {}", fs_txt(v), v.version)
            },
        ));
        if !v.etiqueta.is_empty() {
            pares.push(("Etiqueta", v.etiqueta.clone()));
        }
        if !v.uuid.is_empty() {
            pares.push(("UUID", v.uuid.clone()));
        }
        if v.cifrado {
            pares.push((
                "Cifrado",
                match &v.abierto {
                    Some(dentro) => format!("abierto como {} ({})", dentro.dev, fs_txt(dentro)),
                    None => "cerrado".into(),
                },
            ));
        }
        pares.push((
            "Montada en",
            if activo.puntos.is_empty() { "no montada".into() } else { activo.puntos.join(", ") },
        ));
        if activo.intercambio {
            pares.push(("Intercambio", "en uso".into()));
        }
        self.rejilla(&pares);

        if let Some((usado, total)) = activo.uso {
            self.p_uso.set_fraction(usado as f64 / total.max(1) as f64);
            self.p_uso_texto.set_text(&format!(
                "{} usados de {} · {} libres",
                tam_txt(usado),
                tam_txt(total),
                tam_txt(total.saturating_sub(usado))
            ));
            self.p_uso.set_visible(true);
            self.p_uso_texto.set_visible(true);
        }
        let montada = !activo.puntos.is_empty();
        self.b_analizar.set_visible(montada && !activo.intercambio);
        self.b_abrir.set_visible(montada);
        if d.protegido {
            return;
        }
        self.b_formatear.set_visible(parte.is_some());
        self.b_borrar.set_visible(parte.is_some());
        if parte.is_some() && d.huecos.is_empty() {
            self.p_nota.set_text(
                "Para crear otra partición hace falta espacio libre: borra esta, o formatea el disco entero \
                 eligiendo «solo tabla» y luego pulsa el hueco de la barra.",
            );
        }
        let con_archivos = activo.uso_id == "filesystem"
            || matches!(activo.tipo.as_str(), "vfat" | "exfat" | "ntfs" | "ext4" | "btrfs" | "xfs");
        if v.cifrado && v.abierto.is_none() {
            self.p_nota
                .set_text("Cifrada y cerrada: ábrela desde Archivos (pide la contraseña).");
        } else if con_archivos {
            self.b_etiqueta.set_visible(
                parte.is_some() && matches!(activo.tipo.as_str(), "vfat" | "exfat" | "ext4" | "ntfs" | "btrfs"),
            );
            self.b_montar.set_visible(!montada);
            self.b_desmontar.set_visible(montada);
        }
    }

    fn pintar_partes(&self, d: &motor::Disco, segs: &[Segmento]) {
        vaciar(&self.partes);
        for (i, s) in segs.iter().enumerate() {
            let (nombre, formato, extra) = match &s.trozo {
                Trozo::Volumen(v) => {
                    let a = v.activo();
                    let mut extra = v.etiqueta.clone();
                    if let Some(p) = a.puntos.first() {
                        extra += &format!("{}→ {p}", if extra.is_empty() { "" } else { "  " });
                    }
                    (v.nombre_corto().to_string(), fs_txt(v), extra)
                }
                Trozo::Libre => ("(libre)".into(), String::new(), String::new()),
                Trozo::SinTabla => ("(sin tabla)".into(), String::new(), String::new()),
            };
            let fila = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            for (texto, ancho, derecha) in [(nombre, 9, false), (formato, 9, false), (tam_txt(s.tam), 8, true)] {
                let l = crate::pulso::columna(ancho, derecha);
                l.set_text(&texto);
                fila.append(&l);
            }
            let l = gtk::Label::new(Some(&extra));
            l.add_css_class("tenue");
            l.set_xalign(0.0);
            l.set_hexpand(true);
            l.set_ellipsize(pango::EllipsizeMode::End);
            fila.append(&l);
            let b = gtk::Button::new();
            b.add_css_class("plano");
            b.add_css_class("disco-parte");
            clase(&b, "elegida", i == self.trozo.get());
            b.set_child(Some(&fila));
            b.connect_clicked({
                let debil = self.debil.clone();
                move |_| {
                    if let Some(yo) = debil.upgrade() {
                        yo.elegir_trozo(i);
                    }
                }
            });
            self.partes.append(&b);
        }
        // La extendida (MBR) no sale en la barra: se nombra aparte.
        for v in &d.particiones {
            if let Some(p) = v.parte.as_ref().filter(|p| p.extendida) {
                let l = gtk::Label::new(Some(&format!(
                    "{}: partición extendida ({}) que contiene las lógicas",
                    v.nombre_corto(),
                    tam_txt(p.tam)
                )));
                l.add_css_class("tenue");
                l.set_xalign(0.0);
                self.partes.append(&l);
            }
        }
    }

    // ── Acciones sencillas ──

    async fn montar(self: Rc<Self>) {
        let Some(v) = self.volumen_activo() else { return };
        self.aviso("Montando…", 120);
        let r = self.motor.montar(&v.ruta).await;
        self.resultado(r, |donde| format!("Montada en {donde}"));
    }

    async fn desmontar(self: Rc<Self>) {
        let Some(v) = self.volumen_activo() else { return };
        let r = self.motor.desmontar(&v.ruta).await;
        self.resultado(r, |_| "Desmontada".into());
    }

    async fn expulsar(self: Rc<Self>) {
        let Some(d) = self.disco() else { return };
        self.aviso("Expulsando…", 120);
        let r = self.motor.expulsar(&d.unidad).await;
        self.resultado(r, |_| format!("{} expulsado: ya puedes desenchufarlo", d.nombre_corto()));
    }

    // ── Trabajos largos ──

    /// Marca el disco como ocupado y enseña el avance hasta que `tarea` acaba.
    async fn trabajar(self: &Rc<Self>, ruta_disco: &str, texto: &str, bien: &str, tarea: impl Future<Output = Result<(), String>>) {
        *self.trabajo.borrow_mut() = Some(ruta_disco.to_string());
        self.t_texto.set_text(texto);
        self.t_texto.set_visible(true);
        self.t_barra.set_fraction(0.0);
        self.t_barra.set_visible(true);
        self.pintar();
        let latido = glib::timeout_add_local(Duration::from_millis(400), {
            let debil = Rc::downgrade(self);
            move || {
                let Some(yo) = debil.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let ruta = yo.trabajo.borrow().clone();
                match ruta.and_then(|r| yo.motor.progreso(&r)) {
                    Some(p) => yo.t_barra.set_fraction(p.clamp(0.0, 1.0)),
                    None => yo.t_barra.pulse(),
                }
                glib::ControlFlow::Continue
            }
        });
        let r = tarea.await;
        latido.remove();
        *self.trabajo.borrow_mut() = None;
        self.t_barra.set_visible(false);
        self.t_texto.set_visible(false);
        match r {
            Ok(()) => self.aviso(bien, 6),
            Err(e) => self.aviso(&format!("No se pudo: {e}"), 20),
        }
        self.refrescar();
    }

    /// La partición elegida (con número) y su disco, si se puede tocar.
    fn parte_editable(&self) -> Option<(motor::Disco, Volumen, u64)> {
        let d = self.disco().filter(|d| !d.protegido)?;
        let seg = self.segmento()?;
        let v = self.volumen().filter(|v| v.parte.is_some())?;
        (!self.ocupado()).then_some((d, v, seg.tam))
    }

    async fn cambiar_etiqueta(self: Rc<Self>) {
        let Some((_, v, _)) = self.parte_editable() else { return };
        let activo = v.activo().clone();
        let tipo = activo.tipo.clone();
        let maximo = motor::FORMATOS
            .iter()
            .find(|f| f.tipo == tipo)
            .map_or(16, |f| f.max_etiqueta);
        let explicacion = format!(
            "{} · como mucho {maximo} letras{}",
            fs_txt(&activo),
            if tipo == "vfat" { " · se guarda en MAYÚSCULAS" } else { "" }
        );
        let d = Dialogo::nuevo(&self.ventana, "Cambiar la etiqueta", &explicacion, "Cambiar", false);
        let entrada = Dialogo::entrada("sin etiqueta");
        entrada.set_text(&activo.etiqueta);
        entrada.set_max_length(maximo);
        d.caja.append(&entrada);
        let revisar: Rc<dyn Fn()> = Rc::new({
            let (error, aceptar, entrada, tipo) = (d.error.clone(), d.aceptar.clone(), entrada.clone(), tipo.clone());
            move || {
                let e = etiqueta_mala(&tipo, &entrada.text());
                error.set_text(e.unwrap_or(""));
                aceptar.set_sensitive(e.is_none());
            }
        });
        entrada.connect_changed({
            let revisar = revisar.clone();
            move |_| revisar()
        });
        revisar();
        entrada.grab_focus();
        if !d.esperar().await {
            return;
        }
        let nueva = entrada.text().trim().to_string();
        let r = self.motor.etiquetar(&v.ruta, &nueva).await;
        self.resultado(r, |_| {
            if nueva.is_empty() { "Etiqueta quitada".into() } else { format!("Etiqueta: «{nueva}»") }
        });
    }

    /// Añade al diálogo «Escribe sdb para confirmar» y devuelve la entrada.
    fn confirmacion(d: &Dialogo, objetivo: &str) -> gtk::Entry {
        let sep = gtk::Separator::new(gtk::Orientation::Horizontal);
        sep.set_margin_top(4);
        d.caja.append(&sep);
        d.caja.append(&Dialogo::texto(
            &format!("Para confirmar, escribe el nombre del dispositivo: {objetivo}"),
            "",
        ));
        let e = Dialogo::entrada("escríbelo aquí");
        d.caja.append(&e);
        e
    }

    async fn borrar_parte(self: Rc<Self>) {
        let Some((disco, v, tam)) = self.parte_editable() else { return };
        let objetivo = v.nombre_corto().to_string();
        let explicacion = format!(
            "Se borrará {objetivo} ({} · {}{}) con todo lo que tiene. Su espacio quedará libre.",
            fs_txt(&v),
            tam_txt(tam),
            if v.etiqueta.is_empty() { String::new() } else { format!(" · «{}»", v.etiqueta) }
        );
        let d = Dialogo::nuevo(&self.ventana, "Borrar la partición", &explicacion, "Borrar", true);
        let escrito = Self::confirmacion(&d, &objetivo);
        d.validar(None, false);
        escrito.connect_changed({
            let (aceptar, objetivo) = (d.aceptar.clone(), objetivo.clone());
            move |e| aceptar.set_sensitive(e.text().trim() == objetivo)
        });
        escrito.grab_focus();
        if !d.esperar().await {
            return;
        }
        self.trabajar(
            &disco.ruta,
            &format!("Borrando {objetivo}…"),
            &format!("{objetivo} borrada: queda espacio libre"),
            self.motor.borrar_parte(&v.ruta),
        )
        .await;
    }

    async fn nueva_parte(self: Rc<Self>) {
        let Some(disco) = self.disco().filter(|d| !d.protegido && !self.ocupado()) else {
            return;
        };
        let Some(seg) = self.segmento().filter(|s| s.trozo == Trozo::Libre) else {
            return;
        };
        let max_gb = (seg.tam as f64 / 1e9 * 100.0).floor() / 100.0;
        let d = Dialogo::nuevo(
            &self.ventana,
            "Nueva partición",
            &format!(
                "En el espacio libre de {}: {}. No se borra nada.",
                disco.nombre_corto(),
                tam_txt(seg.tam)
            ),
            "Crear",
            false,
        );
        let fila_tam = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        fila_tam.set_hexpand(true);
        let e_tam = Dialogo::entrada("");
        e_tam.set_text(&format!("{max_gb:.2}"));
        e_tam.set_width_chars(8);
        e_tam.set_hexpand(false);
        fila_tam.append(&e_tam);
        fila_tam.append(&gtk::Label::new(Some("GB")));
        let b_todo = boton("Todo", "", "");
        fila_tam.append(&b_todo);
        d.fila("Tamaño", &fila_tam);
        b_todo.connect_clicked({
            let e = e_tam.clone();
            move |_| e.set_text(&format!("{max_gb:.2}"))
        });
        let campos = Campos::nuevos(&d, &self.formatos, seg.tam, ("ninguno", "Sin formato"));
        let gb = {
            let e = e_tam.clone();
            move || e.text().trim().replace(',', ".").parse::<f64>().ok()
        };
        let revisar: Rc<dyn Fn()> = Rc::new({
            let (campos, error, aceptar, gb) = (campos.clone(), d.error.clone(), d.aceptar.clone(), gb.clone());
            move || {
                let e = campos.revisar().or_else(|| match gb() {
                    Some(x) if x >= 0.01 && x <= max_gb + 0.005 => None,
                    _ => Some(format!("El tamaño va de 0,01 a {max_gb:.2} GB")),
                });
                error.set_text(e.as_deref().unwrap_or(""));
                aceptar.set_sensitive(e.is_none());
            }
        });
        campos.al_cambiar(revisar.clone());
        e_tam.connect_changed({
            let revisar = revisar.clone();
            move |_| revisar()
        });
        revisar();
        if !d.esperar().await {
            return;
        }
        let pedido = gb().unwrap_or(max_gb);
        let tam = if pedido >= max_gb { seg.tam } else { (pedido * 1e9) as u64 };
        self.trabajar(
            &disco.ruta,
            &format!("Creando una partición de {}…", tam_txt(tam)),
            &format!("Partición de {} creada", tam_txt(tam)),
            self.motor.crear_parte(
                &disco.ruta,
                seg.inicio,
                tam,
                campos.formato(),
                &campos.etiqueta(),
                &campos.clave1.text(),
            ),
        )
        .await;
    }

    async fn formatear_parte(self: Rc<Self>) {
        let Some((disco, v, tam)) = self.parte_editable() else { return };
        let objetivo = v.nombre_corto().to_string();
        let explicacion = format!(
            "Se borrará {objetivo} ({} · {}{}). El resto del disco no se toca.",
            fs_txt(&v),
            tam_txt(tam),
            if v.etiqueta.is_empty() { String::new() } else { format!(" · «{}»", v.etiqueta) }
        );
        self.formatear(disco, objetivo, v.ruta.clone(), tam, false, &explicacion).await;
    }

    async fn formatear_disco(self: Rc<Self>) {
        let Some(disco) = self.disco().filter(|d| !d.protegido && !self.ocupado()) else {
            return;
        };
        let objetivo = disco.nombre_corto().to_string();
        let n = disco.particiones.len();
        let explicacion = format!(
            "Se borrará TODO lo que hay en {objetivo} ({} · {}){}",
            if disco.modelo.is_empty() { "?" } else { &disco.modelo },
            tam_txt(disco.tam),
            match n {
                0 => ".".to_string(),
                1 => ": 1 partición.".to_string(),
                n => format!(": {n} particiones."),
            }
        );
        let (ruta, tam) = (disco.ruta.clone(), disco.tam);
        self.formatear(disco, objetivo, ruta, tam, true, &explicacion).await;
    }

    async fn formatear(self: &Rc<Self>, disco: motor::Disco, objetivo: String, ruta: String, tam: u64, entero: bool, explicacion: &str) {
        let d = Dialogo::nuevo(
            &self.ventana,
            if entero { "Formatear el disco entero" } else { "Formatear la partición" },
            explicacion,
            "Formatear",
            true,
        );
        let con_sistema = entero && !disco.aviso.is_empty();
        if con_sistema {
            d.caja.append(&Dialogo::texto(&disco.aviso, "aviso-texto"));
        }
        let extra = if entero { ("vacia", "Solo tabla") } else { ("", "") };
        let campos = if entero {
            Campos::nuevos(&d, &self.formatos, tam, extra)
        } else {
            // Una partición siempre se formatea con algo: sin opción extra.
            let c = Campos::nuevos(&d, &self.formatos, tam, ("ninguno", "—"));
            if let Some((_, b)) = c.opciones.last() {
                b.set_visible(false);
            }
            c
        };
        let (caja_tabla, tablas) = botones_segmento(&[("dos", "MBR · compatible"), ("gpt", "GPT · moderno")]);
        // GPT hace falta por encima de 2 TB.
        tablas[if tam < 2_000_000_000_000 { 0 } else { 1 }].1.set_active(true);
        if entero {
            d.fila("Tabla", &caja_tabla);
        }
        let ceros = gtk::CheckButton::with_label("Borrado seguro: escribir ceros (lento)");
        ceros.add_css_class("dialogo-casilla");
        ceros.set_tooltip_text(Some(
            "Sin esto solo se borra el índice: los datos viejos aún se podrían recuperar",
        ));
        d.caja.append(&ceros);
        let otro_sistema = gtk::CheckButton::with_label("Sé que este disco lleva otro sistema y quiero borrarlo");
        otro_sistema.add_css_class("dialogo-casilla");
        if con_sistema {
            d.caja.append(&otro_sistema);
        }
        let escrito = Self::confirmacion(&d, &objetivo);
        let revisar: Rc<dyn Fn()> = Rc::new({
            let (campos, error, aceptar) = (campos.clone(), d.error.clone(), d.aceptar.clone());
            let (escrito, otro_sistema, objetivo) = (escrito.clone(), otro_sistema.clone(), objetivo.clone());
            move || {
                let mut e = campos.revisar();
                if e.is_none() && con_sistema && !otro_sistema.is_active() {
                    e = Some("Marca la casilla del otro sistema".into());
                }
                error.set_text(e.as_deref().unwrap_or(""));
                aceptar.set_sensitive(e.is_none() && escrito.text().trim() == objetivo);
            }
        });
        campos.al_cambiar(revisar.clone());
        for casilla in [&ceros, &otro_sistema] {
            let revisar = revisar.clone();
            casilla.connect_toggled(move |_| revisar());
        }
        escrito.connect_changed({
            let revisar = revisar.clone();
            move |_| revisar()
        });
        revisar();
        escrito.grab_focus();
        if !d.esperar().await {
            return;
        }
        let formato = campos.formato();
        let tabla = tablas.iter().find(|(_, b)| b.is_active()).map_or("gpt", |(c, _)| *c);
        let nombre = match formato {
            Some(f) => f.nombre.to_string(),
            None => format!("tabla vacía {}", tabla_txt(tabla)),
        };
        let con_ceros = ceros.is_active();
        let texto = format!(
            "Formateando {objetivo} ({nombre}){}… no lo desenchufes",
            if con_ceros { ", escribiendo ceros: tarda" } else { "" }
        );
        let bien = format!("{objetivo} listo: {nombre}");
        let (etq, clave) = (campos.etiqueta(), campos.clave1.text().to_string());
        if entero {
            let tarea = self.motor.formatear_disco(&ruta, tabla, formato, &etq, &clave, con_ceros);
            self.trabajar(&disco.ruta, &texto, &bien, tarea).await;
        } else if let Some(f) = formato {
            let tarea = self.motor.formatear_parte(&ruta, f, &etq, &clave, con_ceros);
            self.trabajar(&disco.ruta, &texto, &bien, tarea).await;
        }
    }
}
