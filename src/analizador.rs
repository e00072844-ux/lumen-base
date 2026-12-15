//! Analizador de espacio (pestaña «Espacio» de `lumen disco`).
//!
//! Recorre una carpeta en un hilo (sin seguir enlaces y sin entrar en otros
//! discos montados dentro) y dibuja un mapa por bloques: cada rectángulo es
//! una carpeta o un archivo, con área proporcional a lo que ocupa de verdad
//! en el disco. Un clic en una carpeta entra en ella.

use crate::disco_motor::tam_txt;
use gtk::prelude::*;
use gtk::{gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;

/// Lo que ocupe menos del 0,4 % de la carpeta se agrupa en «más pequeños».
const CHICO: f64 = 0.004;
const MAX_BLOQUES: usize = 150;
const MAX_LISTA: usize = 200;

#[derive(Clone, Copy, PartialEq)]
enum Clase {
    Carpeta,
    Video,
    Imagen,
    Audio,
    Paquete,
    Otro,
}

fn clase(nombre: &str) -> Clase {
    let ext = match nombre.rsplit_once('.') {
        Some((_, e)) => e.to_lowercase(),
        None => return Clase::Otro,
    };
    match ext.as_str() {
        "mp4" | "mkv" | "avi" | "mov" | "webm" | "m4v" | "wmv" | "flv" => Clase::Video,
        "jpg" | "jpeg" | "png" | "gif" | "webp" | "heic" | "svg" | "bmp" | "tif" | "tiff" | "raw" | "cr2"
        | "nef" => Clase::Imagen,
        "mp3" | "flac" | "ogg" | "opus" | "wav" | "m4a" | "aac" => Clase::Audio,
        "zip" | "tar" | "gz" | "xz" | "zst" | "bz2" | "7z" | "rar" | "iso" | "img" | "qcow2" | "apk" | "deb"
        | "rpm" => Clase::Paquete,
        _ => Clase::Otro,
    }
}

struct Nodo {
    nombre: Box<str>,
    tam: u64,
    /// `None` = archivo.
    hijos: Option<Vec<u32>>,
    padre: Option<u32>,
    archivos: u64,
    clase: Clase,
}

/// El árbol entero en una sola lista: el nodo 0 es la carpeta analizada y
/// todo hijo va después de su padre.
pub struct Arbol {
    nodos: Vec<Nodo>,
    sin_permiso: u64,
}

impl Arbol {
    fn ruta(&self, mut i: u32) -> String {
        let mut partes = Vec::new();
        loop {
            let n = &self.nodos[i as usize];
            partes.push(&*n.nombre);
            match n.padre {
                Some(p) => i = p,
                None => break,
            }
        }
        partes.reverse();
        let mut ruta = std::path::PathBuf::new();
        for p in partes {
            ruta.push(p);
        }
        ruta.to_string_lossy().into_owned()
    }
}

#[derive(Default)]
struct Avance {
    archivos: AtomicU64,
    bytes: AtomicU64,
    cancelado: AtomicBool,
}

fn recorrer(raiz: &str, avance: &Avance) -> Result<Arbol, String> {
    use std::os::unix::fs::MetadataExt;
    let disco = std::fs::metadata(raiz).map_err(|e| e.to_string())?.dev();
    let mut nodos = vec![Nodo {
        nombre: raiz.into(),
        tam: 0,
        hijos: Some(Vec::new()),
        padre: None,
        archivos: 0,
        clase: Clase::Carpeta,
    }];
    let mut pila: Vec<(u32, std::path::PathBuf)> = vec![(0, raiz.into())];
    // Los enlaces duros se cuentan una sola vez.
    let mut vistos: HashSet<(u64, u64)> = HashSet::new();
    let mut sin_permiso = 0;
    while let Some((carpeta, ruta)) = pila.pop() {
        if avance.cancelado.load(Ordering::Relaxed) {
            return Err(String::new());
        }
        let Ok(entradas) = std::fs::read_dir(&ruta) else {
            sin_permiso += 1;
            continue;
        };
        for e in entradas.flatten() {
            let Ok(m) = e.metadata() else { continue };
            let i = nodos.len() as u32;
            let nombre: Box<str> = e.file_name().to_string_lossy().into();
            if m.is_dir() {
                nodos.push(Nodo {
                    nombre,
                    tam: 0,
                    hijos: Some(Vec::new()),
                    padre: Some(carpeta),
                    archivos: 0,
                    clase: Clase::Carpeta,
                });
                // No meterse en otro disco montado aquí.
                if m.dev() == disco {
                    pila.push((i, e.path()));
                }
            } else {
                if m.nlink() > 1 && !vistos.insert((m.dev(), m.ino())) {
                    continue;
                }
                // Lo que ocupa de verdad (archivos dispersos, compresión…).
                let tam = m.blocks() * 512;
                avance.archivos.fetch_add(1, Ordering::Relaxed);
                avance.bytes.fetch_add(tam, Ordering::Relaxed);
                nodos.push(Nodo {
                    clase: clase(&nombre),
                    nombre,
                    tam,
                    hijos: None,
                    padre: Some(carpeta),
                    archivos: 0,
                });
            }
            if let Some(h) = nodos[carpeta as usize].hijos.as_mut() {
                h.push(i);
            }
        }
    }
    // Tamaños de las carpetas de abajo arriba: todo hijo va después de su padre.
    for i in (0..nodos.len()).rev() {
        let Some(mut hijos) = nodos[i].hijos.take() else { continue };
        nodos[i].tam = hijos.iter().map(|h| nodos[*h as usize].tam).sum();
        nodos[i].archivos = hijos
            .iter()
            .map(|h| {
                let n = &nodos[*h as usize];
                if n.hijos.is_some() { n.archivos } else { 1 }
            })
            .sum();
        hijos.sort_by_key(|h| std::cmp::Reverse(nodos[*h as usize].tam));
        nodos[i].hijos = Some(hijos);
    }
    Ok(Arbol { nodos, sin_permiso })
}

// ── Mapa por bloques «cuadriculado» (Bruls, Huizing y van Wijk) ─────────

type Rect = (f64, f64, f64, f64);

fn peor(fila: &[f64], lado: f64) -> f64 {
    let s: f64 = fila.iter().sum();
    if s <= 0.0 || lado <= 0.0 {
        return f64::INFINITY;
    }
    let mayor = fila.iter().cloned().fold(0.0, f64::max);
    let menor = fila.iter().cloned().fold(f64::INFINITY, f64::min);
    (mayor * lado * lado / (s * s)).max(s * s / (lado * lado * menor))
}

/// Rectángulos casi cuadrados con áreas proporcionales a `valores` (que
/// vienen ordenados de mayor a menor).
fn cuadricular(valores: &[f64], (mut x, mut y, mut w, mut h): Rect) -> Vec<Rect> {
    let total: f64 = valores.iter().sum();
    if total <= 0.0 || w <= 0.0 || h <= 0.0 {
        return vec![(x, y, 0.0, 0.0); valores.len()];
    }
    let areas: Vec<f64> = valores.iter().map(|v| v * w * h / total).collect();
    let mut salida = Vec::with_capacity(areas.len());
    let mut i = 0;
    while i < areas.len() {
        let lado = w.min(h);
        let mut j = i + 1;
        while j < areas.len() && peor(&areas[i..=j], lado) <= peor(&areas[i..j], lado) {
            j += 1;
        }
        let fila = &areas[i..j];
        let s: f64 = fila.iter().sum();
        if w >= h {
            // Columna a la izquierda.
            let ancho = s / h;
            let mut yy = y;
            for a in fila {
                salida.push((x, yy, ancho, a / ancho));
                yy += a / ancho;
            }
            x += ancho;
            w -= ancho;
        } else {
            // Fila arriba.
            let alto = s / w;
            let mut xx = x;
            for a in fila {
                salida.push((xx, y, a / alto, alto));
                xx += a / alto;
            }
            y += alto;
            h -= alto;
        }
        i = j;
    }
    salida
}

/// Un bloque dibujado: su sitio, el nodo (o `None` si es el resto agrupado)
/// y su rótulo.
struct Bloque {
    rect: Rect,
    nodo: Option<u32>,
    texto: String,
    tam: u64,
}

// ── Interfaz ────────────────────────────────────────────────────────────

pub struct Analizador {
    pub caja: gtk::Box,
    ruta: gtk::Label,
    b_subir: gtk::Button,
    b_abrir: gtk::Button,
    estado: gtk::Label,
    barra: gtk::ProgressBar,
    b_cancelar: gtk::Button,
    mapa: gtk::DrawingArea,
    rotulos: crate::rotulos::Rotulos,
    lista: gtk::Box,
    arbol: RefCell<Option<Rc<Arbol>>>,
    actual: Cell<u32>,
    encima: Cell<Option<u32>>,
    bloques: RefCell<Vec<Bloque>>,
    /// El recorrido en marcha, para poder cancelarlo.
    avance: RefCell<Option<Arc<Avance>>>,
}

impl Analizador {
    pub fn nuevo(ventana: &gtk::ApplicationWindow) -> Rc<Self> {
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 8);
        caja.set_vexpand(true);

        let boton = |texto: &str, ayuda: &str| {
            let b = gtk::Button::with_label(texto);
            b.add_css_class("ajustes-boton");
            if !ayuda.is_empty() {
                b.set_tooltip_text(Some(ayuda));
            }
            b
        };
        let arriba = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let b_subir = boton("↑ Subir", "A la carpeta que contiene esta");
        arriba.append(&b_subir);
        let ruta = gtk::Label::new(Some("Elige qué analizar"));
        ruta.add_css_class("fuerte");
        ruta.set_xalign(0.0);
        ruta.set_hexpand(true);
        ruta.set_ellipsize(pango::EllipsizeMode::Start);
        arriba.append(&ruta);
        let b_casa = boton("Carpeta personal", "");
        let b_todo = boton(
            "Todo el sistema",
            "Solo la partición raíz: no entra en /boot ni en los USB montados",
        );
        let b_elegir = boton("Elegir…", "");
        let b_abrir = boton("Abrir en Archivos", "");
        caja.append(&arriba);
        // En su propia fila, y bajan de línea si no caben (media pantalla).
        caja.append(&crate::pulso::fila_que_baja(&[
            b_casa.upcast_ref(),
            b_todo.upcast_ref(),
            b_elegir.upcast_ref(),
            b_abrir.upcast_ref(),
        ]));

        let fila_estado = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let estado = gtk::Label::new(None);
        estado.add_css_class("tenue");
        estado.add_css_class("cifra");
        estado.set_xalign(0.0);
        estado.set_hexpand(true);
        fila_estado.append(&estado);
        let b_cancelar = boton("Cancelar", "");
        b_cancelar.set_visible(false);
        fila_estado.append(&b_cancelar);
        caja.append(&fila_estado);
        let barra = gtk::ProgressBar::new();
        barra.set_visible(false);
        caja.append(&barra);

        let cuerpo = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        cuerpo.set_vexpand(true);
        let mapa = gtk::DrawingArea::new();
        mapa.set_hexpand(true);
        mapa.set_vexpand(true);
        mapa.set_has_tooltip(true);
        mapa.add_css_class("dibujo-acento");
        let rotulos = crate::rotulos::Rotulos::nuevo();
        let capas = gtk::Overlay::new();
        capas.set_child(Some(&mapa));
        capas.add_overlay(&rotulos.capa);
        capas.set_hexpand(true);
        cuerpo.append(&capas);

        let lado = gtk::Box::new(gtk::Orientation::Vertical, 6);
        lado.add_css_class("pulso-tarjeta");
        lado.set_size_request(260, -1);
        // Fijo: sin esto sus hijos lo hacen crecer a costa del mapa.
        lado.set_hexpand(false);
        let t = gtk::Label::new(Some("Lo que más ocupa"));
        t.add_css_class("pulso-titulo");
        t.set_xalign(0.0);
        lado.append(&t);
        let lista = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&lista)
            .build();
        lado.append(&rollo);
        cuerpo.append(&lado);
        caja.append(&cuerpo);

        let yo = Rc::new(Self {
            caja,
            ruta,
            b_subir,
            b_abrir,
            estado,
            barra,
            b_cancelar,
            mapa,
            rotulos,
            lista,
            arbol: RefCell::new(None),
            actual: Cell::new(0),
            encima: Cell::new(None),
            bloques: RefCell::default(),
            avance: RefCell::new(None),
        });

        let con = |f: fn(&Rc<Self>)| {
            let debil = Rc::downgrade(&yo);
            move |_: &gtk::Button| {
                if let Some(yo) = debil.upgrade() {
                    f(&yo);
                }
            }
        };
        yo.b_subir.connect_clicked(con(|yo| {
            let padre = yo.arbol.borrow().as_ref().and_then(|a| a.nodos[yo.actual.get() as usize].padre);
            if let Some(p) = padre {
                yo.entrar(p);
            }
        }));
        b_casa.connect_clicked(con(|yo| yo.analizar(&glib::home_dir().to_string_lossy())));
        b_todo.connect_clicked(con(|yo| yo.analizar("/")));
        yo.b_abrir.connect_clicked(con(|yo| {
            if let Some(a) = yo.arbol.borrow().as_ref() {
                crate::abrir_modo(&["archivos", &a.ruta(yo.actual.get())]);
            }
        }));
        yo.b_cancelar.connect_clicked(con(|yo| {
            if let Some(a) = yo.avance.borrow_mut().take() {
                a.cancelado.store(true, Ordering::Relaxed);
            }
            yo.barra.set_visible(false);
            yo.b_cancelar.set_visible(false);
            yo.estado.set_text("Cancelado");
        }));
        b_elegir.connect_clicked({
            let (debil, ventana) = (Rc::downgrade(&yo), ventana.clone());
            move |_| {
                let debil = debil.clone();
                let dialogo = gtk::FileDialog::builder().title("Carpeta a analizar").build();
                dialogo.select_folder(Some(&ventana), gio::Cancellable::NONE, move |r| {
                    if let (Some(yo), Some(ruta)) = (debil.upgrade(), r.ok().and_then(|f| f.path())) {
                        yo.analizar(&ruta.to_string_lossy());
                    }
                });
            }
        });

        yo.mapa.set_draw_func({
            let debil = Rc::downgrade(&yo);
            move |area, cr, _, _| {
                if let Some(yo) = debil.upgrade() {
                    yo.dibujar(area, cr);
                }
            }
        });
        yo.mapa.connect_resize({
            let debil = Rc::downgrade(&yo);
            move |_, _, _| {
                // Recolocar los rótulos cambia el árbol de elementos: mejor
                // fuera del reparto de tamaños.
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
            move |_, _, x, y| {
                let Some(yo) = debil.upgrade() else { return };
                if let Some(n) = yo.bloque_en(x, y).and_then(|(n, _)| n) {
                    yo.tocar(n);
                }
            }
        });
        yo.mapa.add_controller(clic);
        let puntero = gtk::EventControllerMotion::new();
        puntero.connect_motion({
            let debil = Rc::downgrade(&yo);
            move |_, x, y| {
                if let Some(yo) = debil.upgrade() {
                    yo.marcar(yo.bloque_en(x, y).and_then(|(n, _)| n));
                }
            }
        });
        puntero.connect_leave({
            let debil = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = debil.upgrade() {
                    yo.marcar(None);
                }
            }
        });
        yo.mapa.add_controller(puntero);
        yo.mapa.connect_query_tooltip({
            let debil = Rc::downgrade(&yo);
            move |_, x, y, _, globo| {
                let Some(yo) = debil.upgrade() else { return false };
                let Some((nodo, texto)) = yo.bloque_en(x as f64, y as f64) else {
                    return false;
                };
                let arbol = yo.arbol.borrow();
                match (nodo, arbol.as_ref()) {
                    (Some(n), Some(a)) => {
                        let nodo = &a.nodos[n as usize];
                        let extra = if nodo.hijos.is_some() {
                            format!(" · {} archivos", nodo.archivos)
                        } else {
                            String::new()
                        };
                        globo.set_text(Some(&format!("{}\n{}{extra}", a.ruta(n), tam_txt(nodo.tam))));
                    }
                    _ => globo.set_text(Some(&texto)),
                }
                true
            }
        });
        yo.pintar();
        yo
    }

    /// Empieza a analizar una carpeta (y abandona el análisis anterior).
    pub fn analizar(self: &Rc<Self>, ruta: &str) {
        if let Some(anterior) = self.avance.borrow_mut().take() {
            anterior.cancelado.store(true, Ordering::Relaxed);
        }
        *self.arbol.borrow_mut() = None;
        self.actual.set(0);
        self.encima.set(None);
        self.ruta.set_text(ruta);
        self.estado.set_text("Analizando…");
        self.barra.set_visible(true);
        self.b_cancelar.set_visible(true);
        self.pintar();

        let avance = Arc::new(Avance::default());
        *self.avance.borrow_mut() = Some(avance.clone());
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn({
            let (avance, ruta) = (avance.clone(), ruta.to_string());
            move || {
                let _ = tx.send_blocking(recorrer(&ruta, &avance));
            }
        });
        let debil = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            // Mientras recorre, se enseña por dónde va.
            let resultado = loop {
                let espera = glib::timeout_future(Duration::from_millis(150));
                match futures_lite(rx.recv(), espera).await {
                    Some(r) => break r,
                    None => {
                        let Some(yo) = debil.upgrade() else { return };
                        if avance.cancelado.load(Ordering::Relaxed) {
                            return;
                        }
                        yo.barra.pulse();
                        yo.estado.set_text(&format!(
                            "Analizando… {} archivos · {}",
                            miles(avance.archivos.load(Ordering::Relaxed)),
                            tam_txt(avance.bytes.load(Ordering::Relaxed))
                        ));
                    }
                }
            };
            let Some(yo) = debil.upgrade() else { return };
            // ¿Sigue siendo este el análisis vigente?
            let vigente = yo.avance.borrow().as_ref().is_some_and(|a| Arc::ptr_eq(a, &avance));
            if !vigente {
                return;
            }
            *yo.avance.borrow_mut() = None;
            yo.barra.set_visible(false);
            yo.b_cancelar.set_visible(false);
            match resultado {
                Ok(Ok(arbol)) => {
                    let raiz = &arbol.nodos[0];
                    let mut texto = format!("{} archivos · {}", miles(raiz.archivos), tam_txt(raiz.tam));
                    if arbol.sin_permiso > 0 {
                        texto += &format!(" · {} carpetas sin permiso (no contadas)", arbol.sin_permiso);
                    }
                    yo.estado.set_text(&texto);
                    *yo.arbol.borrow_mut() = Some(Rc::new(arbol));
                    yo.pintar();
                }
                Ok(Err(e)) if !e.is_empty() => yo.estado.set_text(&format!("No pude analizarla: {e}")),
                _ => {}
            }
        });
    }

    fn tocar(self: &Rc<Self>, nodo: u32) {
        let es_carpeta = self
            .arbol
            .borrow()
            .as_ref()
            .is_some_and(|a| a.nodos[nodo as usize].hijos.as_ref().is_some_and(|h| !h.is_empty()));
        if es_carpeta {
            self.entrar(nodo);
        }
    }

    fn entrar(self: &Rc<Self>, nodo: u32) {
        self.actual.set(nodo);
        self.encima.set(None);
        self.pintar();
    }

    fn marcar(&self, nodo: Option<u32>) {
        if self.encima.replace(nodo) != nodo {
            self.mapa.queue_draw();
        }
    }

    fn bloque_en(&self, px: f64, py: f64) -> Option<(Option<u32>, String)> {
        self.bloques
            .borrow()
            .iter()
            .find(|b| {
                let (x, y, w, h) = b.rect;
                x <= px && px < x + w && y <= py && py < y + h
            })
            .map(|b| (b.nodo, b.texto.clone()))
    }

    /// Calcula los bloques de la carpeta actual para el tamaño del mapa y
    /// coloca sus rótulos.
    fn repartir(&self) {
        let (w, h) = (self.mapa.width() as f64, self.mapa.height() as f64);
        let mut bloques = Vec::new();
        if let Some(a) = self.arbol.borrow().as_ref() {
            let carpeta = &a.nodos[self.actual.get() as usize];
            let (mut visibles, mut resto, mut n_resto) = (Vec::new(), 0u64, 0u32);
            for h in carpeta.hijos.iter().flatten() {
                let n = &a.nodos[*h as usize];
                if n.tam == 0 {
                    continue;
                }
                if (n.tam as f64 / carpeta.tam.max(1) as f64) < CHICO || visibles.len() >= MAX_BLOQUES {
                    resto += n.tam;
                    n_resto += 1;
                } else {
                    visibles.push(*h);
                }
            }
            let mut valores: Vec<f64> = visibles.iter().map(|h| a.nodos[*h as usize].tam as f64).collect();
            if resto > 0 {
                valores.push(resto as f64);
            }
            for (k, rect) in cuadricular(&valores, (0.0, 0.0, w, h)).into_iter().enumerate() {
                bloques.push(match visibles.get(k) {
                    Some(h) => {
                        let n = &a.nodos[*h as usize];
                        Bloque {
                            rect,
                            nodo: Some(*h),
                            texto: format!("{}{}", n.nombre, if n.hijos.is_some() { "/" } else { "" }),
                            tam: n.tam,
                        }
                    }
                    None => Bloque {
                        rect,
                        nodo: None,
                        texto: format!("({n_resto} más pequeños)"),
                        tam: resto,
                    },
                });
            }
        }
        let rotulos: Vec<(f64, f64, f64, String)> = bloques
            .iter()
            .filter(|b| b.rect.2 > 46.0 && b.rect.3 > 22.0)
            .map(|b| {
                let (x, y, w, _) = b.rect;
                (x + 6.0, y + 4.0, w - 12.0, format!("{} · {}", b.texto, tam_txt(b.tam)))
            })
            .collect();
        self.rotulos.poner(&rotulos);
        *self.bloques.borrow_mut() = bloques;
        self.mapa.queue_draw();
    }

    fn dibujar(&self, area: &gtk::DrawingArea, cr: &gtk::cairo::Context) {
        let arbol = self.arbol.borrow();
        let Some(a) = arbol.as_ref() else { return };
        let acento = area.color();
        let acento = (acento.red() as f64, acento.green() as f64, acento.blue() as f64);
        for b in self.bloques.borrow().iter() {
            let (x, y, w, h) = b.rect;
            if w < 2.0 || h < 2.0 {
                continue;
            }
            let nodo = b.nodo.map(|n| &a.nodos[n as usize]);
            let carpeta = nodo.is_some_and(|n| n.hijos.is_some());
            let (r, g, bl) = match nodo.map(|n| n.clase) {
                Some(Clase::Carpeta) => acento,
                Some(Clase::Video | Clase::Paquete) => (0.96, 0.66, 0.25),
                Some(Clase::Imagen | Clase::Audio) => (0.34, 0.80, 0.72),
                _ => (0.62, 0.62, 0.68),
            };
            let encima = b.nodo.is_some() && b.nodo == self.encima.get();
            cr.set_source_rgba(r, g, bl, if encima { 0.36 } else if carpeta { 0.20 } else { 0.13 });
            cr.rectangle(x + 1.0, y + 1.0, w - 2.0, h - 2.0);
            let _ = cr.fill();
            // Anticipo de lo que hay dentro de la carpeta.
            if let Some(hijos) = nodo.and_then(|n| n.hijos.as_ref()).filter(|_| w > 40.0 && h > 44.0) {
                let dentro: Vec<f64> = hijos
                    .iter()
                    .take(30)
                    .map(|i| a.nodos[*i as usize].tam as f64)
                    .filter(|t| *t > 0.0)
                    .collect();
                cr.set_source_rgba(r, g, bl, 0.24);
                cr.set_line_width(0.6);
                for (sx, sy, sw, sh) in cuadricular(&dentro, (x + 4.0, y + 24.0, w - 8.0, h - 28.0)) {
                    cr.rectangle(sx + 0.5, sy + 0.5, (sw - 1.0).max(0.0), (sh - 1.0).max(0.0));
                }
                let _ = cr.stroke();
            }
            cr.set_source_rgba(r, g, bl, if encima { 1.0 } else { 0.6 });
            cr.set_line_width(if encima { 2.0 } else { 1.0 });
            cr.rectangle(x + 1.5, y + 1.5, w - 3.0, h - 3.0);
            let _ = cr.stroke();
        }
    }

    fn pintar(self: &Rc<Self>) {
        let arbol = self.arbol.borrow().clone();
        while let Some(h) = self.lista.first_child() {
            self.lista.remove(&h);
        }
        self.b_subir.set_sensitive(false);
        self.b_abrir.set_sensitive(arbol.is_some());
        match &arbol {
            None => {
                if self.avance.borrow().is_none() {
                    let l = gtk::Label::new(Some(
                        "Elige arriba qué carpeta analizar, o pulsa «Analizar espacio» en una partición montada (pestaña Discos).",
                    ));
                    l.add_css_class("tenue");
                    l.set_wrap(true);
                    l.set_xalign(0.0);
                    self.lista.append(&l);
                }
            }
            Some(a) => {
                let actual = self.actual.get();
                let carpeta = &a.nodos[actual as usize];
                self.b_subir.set_sensitive(carpeta.padre.is_some());
                self.ruta
                    .set_text(&format!("{}  ·  {}", a.ruta(actual), tam_txt(carpeta.tam)));
                for h in carpeta.hijos.iter().flatten().take(MAX_LISTA) {
                    let n = &a.nodos[*h as usize];
                    if n.tam == 0 {
                        continue;
                    }
                    let es_carpeta = n.hijos.is_some();
                    let b = gtk::Button::new();
                    b.add_css_class("plano");
                    b.add_css_class("analizador-fila");
                    let col = gtk::Box::new(gtk::Orientation::Vertical, 3);
                    let arriba = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                    let icono = gtk::Image::from_icon_name(if es_carpeta {
                        "folder-symbolic"
                    } else {
                        "text-x-generic-symbolic"
                    });
                    arriba.append(&icono);
                    let nombre = gtk::Label::new(Some(&n.nombre));
                    nombre.set_xalign(0.0);
                    nombre.set_hexpand(true);
                    nombre.set_ellipsize(pango::EllipsizeMode::Middle);
                    arriba.append(&nombre);
                    let tam = gtk::Label::new(Some(&tam_txt(n.tam)));
                    tam.add_css_class("tenue");
                    tam.add_css_class("cifra");
                    arriba.append(&tam);
                    col.append(&arriba);
                    let barra = gtk::ProgressBar::new();
                    barra.set_fraction(n.tam as f64 / carpeta.tam.max(1) as f64);
                    col.append(&barra);
                    b.set_child(Some(&col));
                    b.connect_clicked({
                        let (debil, h) = (Rc::downgrade(self), *h);
                        move |_| {
                            if let Some(yo) = debil.upgrade() {
                                yo.tocar(h);
                            }
                        }
                    });
                    self.lista.append(&b);
                }
            }
        }
        self.repartir();
    }
}

/// Espera a lo primero que ocurra: `Some` si llegó el resultado, `None` si
/// antes pasó el plazo.
async fn futures_lite<T>(
    resultado: impl std::future::Future<Output = T>,
    plazo: impl std::future::Future<Output = ()>,
) -> Option<T> {
    let mut resultado = std::pin::pin!(resultado);
    let mut plazo = std::pin::pin!(plazo);
    std::future::poll_fn(|cx| {
        use std::task::Poll;
        if let Poll::Ready(r) = resultado.as_mut().poll(cx) {
            return Poll::Ready(Some(r));
        }
        match plazo.as_mut().poll(cx) {
            Poll::Ready(()) => Poll::Ready(None),
            Poll::Pending => Poll::Pending,
        }
    })
    .await
}

/// 1234567 → «1.234.567».
fn miles(n: u64) -> String {
    let s = n.to_string();
    let mut salida = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            salida.push('.');
        }
        salida.push(c);
    }
    salida
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn el_mapa_reparte_el_area() {
        let valores = [50.0, 25.0, 15.0, 10.0];
        let r = cuadricular(&valores, (0.0, 0.0, 200.0, 100.0));
        assert_eq!(r.len(), 4);
        let total: f64 = r.iter().map(|(_, _, w, h)| w * h).sum();
        assert!((total - 20000.0).abs() < 1e-6);
        // Cada área es proporcional a su valor y nada se sale del marco.
        for (v, (x, y, w, h)) in valores.iter().zip(&r) {
            assert!((w * h - v * 200.0).abs() < 1e-6);
            assert!(*x >= -1e-9 && *y >= -1e-9 && x + w <= 200.0 + 1e-6 && y + h <= 100.0 + 1e-6);
        }
        assert!(cuadricular(&[], (0.0, 0.0, 10.0, 10.0)).is_empty());
        assert_eq!(cuadricular(&[1.0], (0.0, 0.0, 0.0, 10.0)), vec![(0.0, 0.0, 0.0, 0.0)]);
    }

    #[test]
    fn recorre_y_suma() {
        let dir = std::env::temp_dir().join(format!("lumen-analizador-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("a/b/grande.mkv"), vec![1u8; 300_000]).unwrap();
        std::fs::write(dir.join("a/chico.txt"), vec![1u8; 5_000]).unwrap();
        std::fs::write(dir.join("suelto.zip"), vec![1u8; 50_000]).unwrap();
        let arbol = recorrer(&dir.to_string_lossy(), &Avance::default()).unwrap();
        let raiz = &arbol.nodos[0];
        assert_eq!(raiz.archivos, 3);
        assert!(raiz.tam >= 355_000);
        // Los hijos van de mayor a menor: primero la carpeta «a».
        let primero = raiz.hijos.as_ref().unwrap()[0];
        assert_eq!(&*arbol.nodos[primero as usize].nombre, "a");
        assert_eq!(arbol.nodos[primero as usize].archivos, 2);
        let video = arbol.nodos.iter().position(|n| &*n.nombre == "grande.mkv").unwrap();
        assert!(arbol.nodos[video].clase == Clase::Video);
        assert!(arbol.ruta(video as u32).ends_with("a/b/grande.mkv"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn separa_los_miles() {
        assert_eq!(miles(0), "0");
        assert_eq!(miles(999), "999");
        assert_eq!(miles(1234567), "1.234.567");
    }
}
