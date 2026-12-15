//! Gestor de archivos (`lumen archivos [carpeta]`).

use crate::archivos_ops::{self as ops, Aviso, Decision, Trabajo};
use crate::barra::{boton_icono, clase};
use crate::dialogo::{self, Tono};
use crate::menu::Menu;
use gtk::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::SeqCst};

const ATRIBUTOS: &str = "standard::name,standard::display-name,standard::icon,standard::content-type,\
standard::type,standard::is-hidden,standard::is-backup,standard::is-symlink,standard::size,time::modified,thumbnail::path,\
trash::orig-path,trash::deletion-date";
const PAPELERA: &str = "trash:///";
const ICONO: i32 = 72;
const MINIATURA: i32 = 104;
/// Dónde está un resultado de la búsqueda en subcarpetas, respecto a la carpeta abierta.
const DONDE: &str = "lumen::donde";
const TOPE_BUSQUEDA: usize = 3000;
const COMPRIMIDOS: [&str; 16] = [
    ".zip", ".7z", ".rar", ".tar", ".tgz", ".txz", ".tbz2", ".tzst", ".tar.gz", ".tar.xz", ".tar.zst", ".tar.bz2",
    ".tar.lz4", ".iso", ".cab", ".jar",
];

#[derive(Clone, Copy, PartialEq)]
enum Orden {
    Nombre,
    Tamano,
    Fecha,
}

thread_local! {
    /// URIs «cortados»: al pegarlos se mueven en vez de copiarse.
    static CORTE: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// Una pestaña que no se está viendo: su carpeta y su historial.
struct Ficha {
    actual: gio::File,
    atras: Vec<gio::File>,
    adelante: Vec<gio::File>,
}

struct Ventana {
    win: gtk::ApplicationWindow,
    tira: gtk::Box,
    fichas: gtk::Box,
    pestanas: RefCell<Vec<Ficha>>,
    activa: Cell<usize>,
    b_hondo: gtk::ToggleButton,
    /// Resultados de la búsqueda en subcarpetas.
    resultados: gio::ListStore,
    /// Cambia con cada búsqueda: la anterior se da por abandonada.
    tanda: Arc<AtomicU64>,
    buscando: Cell<bool>,
    deshacer: RefCell<Option<ops::Deshacer>>,
    /// Al terminar la extracción pedida con doble clic, entrar en la carpeta.
    entrar_tras_extraer: Cell<bool>,
    dir: gtk::DirectoryList,
    filtro: gtk::CustomFilter,
    clasificador: gtk::CustomSorter,
    filtrado: gtk::FilterListModel,
    seleccion: gtk::MultiSelection,
    vistas: gtk::Stack,
    rejilla: gtk::GridView,
    lista: gtk::ListView,
    vacio: gtk::Label,
    migas: gtk::Box,
    ruta_pila: gtk::Stack,
    ruta_entrada: gtk::Entry,
    buscador: gtk::SearchEntry,
    barra_buscar: gtk::Revealer,
    lateral: gtk::Box,
    estado: gtk::Label,
    libre: gtk::Label,
    progreso: gtk::Revealer,
    progreso_texto: gtk::Label,
    progreso_barra: gtk::ProgressBar,
    cancelar: RefCell<Option<gio::Cancellable>>,
    b_atras: gtk::Button,
    b_adelante: gtk::Button,
    b_arriba: gtk::Button,
    b_vista: gtk::Button,
    actual: RefCell<gio::File>,
    atras: RefCell<Vec<gio::File>>,
    adelante: RefCell<Vec<gio::File>>,
    ocultos: Rc<Cell<bool>>,
    orden: Rc<Cell<Orden>>,
    inverso: Rc<Cell<bool>>,
    busqueda: Rc<RefCell<String>>,
    monitor: gio::VolumeMonitor,
}

pub fn ejecutar(args: &[String]) -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("dev.lumen.Archivos")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    app.connect_startup(|_| {
        crate::estilo();
    });
    app.connect_command_line(|app, orden| {
        let pedido = orden
            .arguments()
            .iter()
            .skip(1)
            .find(|a| !a.to_string_lossy().starts_with('-'))
            .map(|a| orden.create_file_for_arg(a));
        let carpeta = match pedido {
            // Si piden un archivo, se abre la carpeta que lo contiene.
            Some(f) if f.query_file_type(gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) != gio::FileType::Directory
                && !f.uri().starts_with("trash:") =>
            {
                f.parent().unwrap_or(f)
            }
            Some(f) => f,
            None => gio::File::for_path(glib::home_dir()),
        };
        Ventana::nueva(app, carpeta);
        0.into()
    });
    let mut todos = vec!["lumen-archivos".to_string()];
    todos.extend_from_slice(args);
    app.run_with_args(&todos)
}

// ── Utilidades ─────────────────────────────────────────────────────────────

fn archivo_de(info: &gio::FileInfo) -> Option<gio::File> {
    info.attribute_object("standard::file").and_downcast::<gio::File>()
}

fn es_carpeta(info: &gio::FileInfo) -> bool {
    info.file_type() == gio::FileType::Directory
}

fn en_papelera(f: &gio::File) -> bool {
    f.uri().starts_with("trash:")
}

fn fecha(info: &gio::FileInfo) -> String {
    info.modification_date_time()
        .and_then(|t| t.to_local().ok())
        .and_then(|t| t.format("%-d %b %Y  %H:%M").ok())
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn nombre_de(f: &gio::File) -> String {
    if en_papelera(f) && f.parent().is_none() {
        return "Papelera".into();
    }
    // La raíz de un sitio remoto (sftp://servidor/…) lleva el nombre de su
    // equipo: «Equipo» haría creer que es este.
    if f.parent().is_none() && !f.is_native() {
        let uri = f.uri();
        if let Some(equipo) = uri.split("://").nth(1).and_then(|r| r.split('/').next()).filter(|h| !h.is_empty()) {
            return equipo.rsplit('@').next().unwrap_or(equipo).to_string();
        }
    }
    f.basename()
        .map(|n| n.to_string_lossy().into_owned())
        .filter(|n| n != "/")
        .unwrap_or_else(|| "Equipo".into())
}

fn es_comprimido(info: &gio::FileInfo) -> bool {
    let nombre = info.display_name().to_lowercase();
    !es_carpeta(info) && COMPRIMIDOS.iter().any(|e| nombre.ends_with(e))
}

fn mismo_disco(a: &gio::File, b: &gio::File) -> bool {
    let id = |f: &gio::File| {
        f.query_info("id::filesystem", gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
            .ok()
            .and_then(|i| i.attribute_string("id::filesystem"))
    };
    matches!((id(a), id(b)), (Some(x), Some(y)) if x == y)
}

// ── Preferencias que se recuerdan (vista, orden, ocultos) ──

fn prefs_ruta() -> PathBuf {
    glib::user_config_dir().join("lumen/archivos.conf")
}

fn prefs_leer() -> HashMap<String, String> {
    std::fs::read_to_string(prefs_ruta())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| l.split_once('=').map(|(c, v)| (c.trim().to_string(), v.trim().to_string())))
        .collect()
}

// ── Marcadores (el archivo que comparten los diálogos de GTK) ──

fn marcadores_ruta() -> PathBuf {
    glib::user_config_dir().join("gtk-3.0/bookmarks")
}

fn marcadores() -> Vec<(String, String)> {
    std::fs::read_to_string(marcadores_ruta())
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (uri, etiqueta) = l.split_once(' ').unwrap_or((l, ""));
            (!uri.trim().is_empty()).then(|| (uri.trim().to_string(), etiqueta.trim().to_string()))
        })
        .collect()
}

fn marcadores_guardar(lista: &[(String, String)]) {
    let texto: String = lista
        .iter()
        .map(|(uri, etiqueta)| if etiqueta.is_empty() { format!("{uri}\n") } else { format!("{uri} {etiqueta}\n") })
        .collect();
    let ruta = marcadores_ruta();
    if let Some(carpeta) = ruta.parent() {
        let _ = std::fs::create_dir_all(carpeta);
    }
    if let Err(e) = std::fs::write(&ruta, texto) {
        eprintln!("lumen archivos: marcadores: {e}");
    }
}

// ── Búsqueda en subcarpetas ──

/// Recorre `raiz` hacia abajo y manda, por lotes, lo que lleve `texto` en el nombre.
fn recorrer(raiz: PathBuf, texto: String, ocultos: bool, tanda: u64, marca: Arc<AtomicU64>, tx: async_channel::Sender<Vec<PathBuf>>) {
    let mut pila = vec![raiz];
    let mut lote: Vec<PathBuf> = Vec::new();
    let mut total = 0;
    let mut ultimo = std::time::Instant::now();
    while let Some(carpeta) = pila.pop() {
        if marca.load(SeqCst) != tanda {
            return;
        }
        let Ok(entradas) = std::fs::read_dir(&carpeta) else { continue };
        for e in entradas.flatten() {
            let nombre = e.file_name().to_string_lossy().into_owned();
            if !ocultos && (nombre.starts_with('.') || nombre.ends_with('~')) {
                continue;
            }
            let ruta = e.path();
            // `file_type` no sigue enlaces: así no se entra en bucles.
            let virtual_ = ["/proc", "/sys", "/dev", "/run"].iter().any(|p| ruta == Path::new(p));
            if e.file_type().is_ok_and(|t| t.is_dir()) && !virtual_ {
                pila.push(ruta.clone());
            }
            if nombre.to_lowercase().contains(&texto) {
                lote.push(ruta);
                total += 1;
            }
        }
        if lote.len() >= 40 || (!lote.is_empty() && ultimo.elapsed().as_millis() > 150) {
            if tx.send_blocking(std::mem::take(&mut lote)).is_err() {
                return;
            }
            ultimo = std::time::Instant::now();
        }
        if total >= TOPE_BUSQUEDA {
            break;
        }
    }
    if !lote.is_empty() {
        let _ = tx.send_blocking(lote);
    }
}

// ── Miniaturas ─────────────────────────────────────────────────────────────

/// Píxeles ya decodificados, listos para cruzar de hilo.
struct Mini {
    id: u64,
    datos: Option<(i32, i32, usize, bool, glib::Bytes)>,
}

struct Miniaturas {
    cache: HashMap<(PathBuf, i64), gdk::Texture>,
    esperan: HashMap<u64, (PathBuf, i64, Box<dyn FnOnce(&gdk::Texture)>)>,
    siguiente: u64,
    pedidos: Option<std::sync::mpsc::Sender<(u64, PathBuf, i64, bool)>>,
}

/// Fotograma de un vídeo, guardado en la caché para no volver a sacarlo.
fn fotograma(ruta: &Path, mtime: i64) -> Option<PathBuf> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (ruta, mtime).hash(&mut h);
    let carpeta = glib::user_cache_dir().join("lumen/miniaturas");
    let salida = carpeta.join(format!("{:016x}.png", h.finish()));
    if !salida.exists() {
        std::fs::create_dir_all(&carpeta).ok()?;
        let hecho = std::process::Command::new("ffmpegthumbnailer")
            .arg("-i")
            .arg(ruta)
            .arg("-o")
            .arg(&salida)
            .args(["-s", "256", "-t", "12%"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !hecho {
            return None;
        }
    }
    salida.exists().then_some(salida)
}

thread_local! {
    static MINIS: RefCell<Miniaturas> = RefCell::new(Miniaturas {
        cache: HashMap::new(),
        esperan: HashMap::new(),
        siguiente: 0,
        pedidos: None,
    });
}

/// Pide la miniatura de una imagen; `listo` se llama cuando esté (enseguida si ya se tenía).
fn miniatura(ruta: PathBuf, mtime: i64, video: bool, listo: impl FnOnce(&gdk::Texture) + 'static) {
    let hecha = MINIS.with(|m| m.borrow().cache.get(&(ruta.clone(), mtime)).cloned());
    if let Some(t) = hecha {
        listo(&t);
        return;
    }
    MINIS.with(|m| {
        let mut m = m.borrow_mut();
        if m.pedidos.is_none() {
            // Un solo hilo decodifica, de una en una y por orden de petición.
            let (tx, rx) = std::sync::mpsc::channel::<(u64, PathBuf, i64, bool)>();
            let (tx_res, rx_res) = async_channel::unbounded::<Mini>();
            std::thread::spawn(move || {
                for (id, ruta, mtime, video) in rx {
                    let origen = if video { fotograma(&ruta, mtime) } else { Some(ruta) };
                    let datos = origen
                        .and_then(|r| gdk_pixbuf::Pixbuf::from_file_at_scale(&r, 256, 256, true).ok())
                        .and_then(|p| p.apply_embedded_orientation())
                        .map(|p| (p.width(), p.height(), p.rowstride() as usize, p.has_alpha(), p.read_pixel_bytes()));
                    if tx_res.send_blocking(Mini { id, datos }).is_err() {
                        return;
                    }
                }
            });
            glib::spawn_future_local(async move {
                while let Ok(mini) = rx_res.recv().await {
                    let espera = MINIS.with(|m| m.borrow_mut().esperan.remove(&mini.id));
                    let (Some((ruta, mtime, listo)), Some((ancho, alto, paso, alfa, bytes))) = (espera, mini.datos)
                    else {
                        continue;
                    };
                    let formato = if alfa { gdk::MemoryFormat::R8g8b8a8 } else { gdk::MemoryFormat::R8g8b8 };
                    let textura: gdk::Texture = gdk::MemoryTexture::new(ancho, alto, formato, &bytes, paso).upcast();
                    MINIS.with(|m| {
                        let mut m = m.borrow_mut();
                        // Tope sencillo de memoria: al pasarse, se empieza de cero.
                        if m.cache.len() > 600 {
                            m.cache.clear();
                        }
                        m.cache.insert((ruta, mtime), textura.clone());
                    });
                    listo(&textura);
                }
            });
            m.pedidos = Some(tx);
        }
        m.siguiente += 1;
        let id = m.siguiente;
        m.esperan.insert(id, (ruta.clone(), mtime, Box::new(listo)));
        if let Some(tx) = &m.pedidos {
            let _ = tx.send((id, ruta, mtime, video));
        }
    });
}

/// Pone en `imagen` el icono del archivo y, si es una imagen, su miniatura.
fn pintar_icono(imagen: &gtk::Image, celda: &gtk::ListItem, info: &gio::FileInfo, con_miniatura: bool) {
    match info.icon() {
        Some(icono) => imagen.set_from_gicon(&icono),
        None => imagen.set_icon_name(Some("text-x-generic")),
    }
    if !con_miniatura {
        return;
    }
    imagen.set_pixel_size(ICONO);
    let tipo = info.content_type().unwrap_or_default();
    let es_video = tipo.starts_with("video/");
    // Una miniatura que ya hizo otro programa vale para cualquier tipo de archivo.
    let hecha = info.attribute_byte_string("thumbnail::path").map(|p| PathBuf::from(p.as_str()));
    let (ruta, video) = match hecha {
        Some(p) => (Some(p), false),
        None if tipo.starts_with("image/") || es_video => (archivo_de(info).and_then(|f| f.path()), es_video),
        None => (None, false),
    };
    let Some(ruta) = ruta else { return };
    let mtime = info.modification_date_time().map_or(0, |t| t.to_unix());
    let (imagen, celda, info) = (imagen.downgrade(), celda.downgrade(), info.clone());
    miniatura(ruta, mtime, video, move |textura| {
        // La celda puede haberse reutilizado para otro archivo mientras tanto.
        if let (Some(imagen), Some(celda)) = (imagen.upgrade(), celda.upgrade())
            && celda.item().is_some_and(|o| o == *info.upcast_ref::<glib::Object>())
        {
            imagen.set_paintable(Some(textura));
            // Una foto se ve mejor algo más grande que un icono.
            imagen.set_pixel_size(MINIATURA);
        }
    });
}

// ── Ventana ────────────────────────────────────────────────────────────────

impl Ventana {
    fn nueva(app: &gtk::Application, carpeta: gio::File) {
        let win = gtk::ApplicationWindow::new(app);
        win.set_title(Some("Archivos"));
        win.set_default_size(1040, 680);
        win.add_css_class("archivos");

        let prefs = prefs_leer();
        let pref = |clave: &str| prefs.get(clave).map(String::as_str).unwrap_or("");
        let ocultos = Rc::new(Cell::new(pref("ocultos") == "si"));
        let orden = Rc::new(Cell::new(match pref("orden") {
            "tamano" => Orden::Tamano,
            "fecha" => Orden::Fecha,
            _ => Orden::Nombre,
        }));
        let inverso = Rc::new(Cell::new(pref("inverso") == "si"));
        let busqueda: Rc<RefCell<String>> = Rc::default();

        // Carpeta → filtro (ocultos y búsqueda) → orden → selección.
        let dir = gtk::DirectoryList::new(Some(ATRIBUTOS), gio::File::NONE);
        dir.set_monitored(true);
        let filtro = gtk::CustomFilter::new({
            let (ocultos, busqueda) = (ocultos.clone(), busqueda.clone());
            move |o| {
                let Some(info) = o.downcast_ref::<gio::FileInfo>() else {
                    return false;
                };
                if !ocultos.get() && (info.is_hidden() || info.is_backup()) {
                    return false;
                }
                let texto = busqueda.borrow();
                texto.is_empty() || info.display_name().to_lowercase().contains(texto.as_str())
            }
        });
        let filtrado = gtk::FilterListModel::new(Some(dir.clone()), Some(filtro.clone()));
        let clasificador = gtk::CustomSorter::new({
            let (orden, inverso) = (orden.clone(), inverso.clone());
            move |a, b| {
                let (Some(a), Some(b)) = (a.downcast_ref::<gio::FileInfo>(), b.downcast_ref::<gio::FileInfo>()) else {
                    return gtk::Ordering::Equal;
                };
                // Las carpetas, siempre antes que los archivos.
                let carpetas = es_carpeta(b).cmp(&es_carpeta(a));
                if carpetas != std::cmp::Ordering::Equal {
                    return carpetas.into();
                }
                let por_nombre = || {
                    glib::FilenameCollationKey::from(a.display_name().to_lowercase())
                        .cmp(&glib::FilenameCollationKey::from(b.display_name().to_lowercase()))
                };
                let resultado = match orden.get() {
                    Orden::Nombre => por_nombre(),
                    Orden::Tamano => a.size().cmp(&b.size()).then_with(por_nombre),
                    Orden::Fecha => {
                        let t = |i: &gio::FileInfo| i.modification_date_time().map_or(0, |t| t.to_unix());
                        t(a).cmp(&t(b)).then_with(por_nombre)
                    }
                };
                if inverso.get() { resultado.reverse() } else { resultado }.into()
            }
        });
        let ordenado = gtk::SortListModel::new(Some(filtrado.clone()), Some(clasificador.clone()));
        let seleccion = gtk::MultiSelection::new(Some(ordenado));

        // ── Barra superior ──
        let b_atras = boton_icono("go-previous-symbolic", "Atrás (Alt+←)");
        let b_adelante = boton_icono("go-next-symbolic", "Adelante (Alt+→)");
        let b_arriba = boton_icono("go-up-symbolic", "Carpeta superior (Alt+↑)");
        let migas = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        migas.add_css_class("migas");
        let migas_rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::External)
            .vscrollbar_policy(gtk::PolicyType::Never)
            .child(&migas)
            .build();
        let ruta_entrada = gtk::Entry::new();
        ruta_entrada.add_css_class("ruta-entrada");
        let ruta_pila = gtk::Stack::new();
        ruta_pila.set_hexpand(true);
        ruta_pila.add_named(&migas_rollo, Some("migas"));
        ruta_pila.add_named(&ruta_entrada, Some("entrada"));
        let b_buscar = boton_icono("system-search-symbolic", "Buscar en esta carpeta (Ctrl+F)");
        let b_vista = boton_icono("view-list-symbolic", "Cambiar entre rejilla y lista");
        let b_menu = boton_icono("open-menu-symbolic", "Opciones");
        let superior = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        superior.add_css_class("archivos-superior");
        for w in [&b_atras, &b_adelante, &b_arriba] {
            superior.append(w);
        }
        superior.append(&ruta_pila);
        for w in [&b_buscar, &b_vista, &b_menu] {
            superior.append(w);
        }

        let buscador = gtk::SearchEntry::new();
        buscador.set_placeholder_text(Some("Filtrar por nombre…"));
        buscador.set_search_delay(80);
        buscador.set_hexpand(true);
        let b_hondo = gtk::ToggleButton::with_label("En subcarpetas");
        b_hondo.add_css_class("archivos-hondo");
        b_hondo.set_tooltip_text(Some("Buscar también dentro de las subcarpetas"));
        let caja_buscar = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        caja_buscar.add_css_class("archivos-buscar");
        caja_buscar.append(&buscador);
        caja_buscar.append(&b_hondo);

        // Tira de pestañas: solo se ve si hay más de una.
        let fichas = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        fichas.set_hexpand(true);
        fichas.set_homogeneous(true);
        let b_mas = boton_icono("list-add-symbolic", "Nueva pestaña (Ctrl+T)");
        let tira = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        tira.add_css_class("terminal-tira");
        tira.add_css_class("archivos-tira");
        tira.append(&fichas);
        tira.append(&b_mas);
        tira.set_visible(false);
        let barra_buscar = gtk::Revealer::builder()
            .transition_duration(140)
            .child(&caja_buscar)
            .build();

        // ── Vistas ──
        let rejilla = gtk::GridView::new(Some(seleccion.clone()), None::<gtk::SignalListItemFactory>);
        rejilla.set_max_columns(24);
        rejilla.set_min_columns(2);
        rejilla.set_enable_rubberband(true);
        rejilla.add_css_class("archivos-rejilla");
        let lista = gtk::ListView::new(Some(seleccion.clone()), None::<gtk::SignalListItemFactory>);
        lista.set_enable_rubberband(true);
        lista.add_css_class("archivos-lista");
        let vistas = gtk::Stack::new();
        for (nombre, vista) in [("rejilla", rejilla.upcast_ref::<gtk::Widget>()), ("lista", lista.upcast_ref())] {
            let rollo = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .child(vista)
                .build();
            vistas.add_named(&rollo, Some(nombre));
        }
        let vacio = gtk::Label::new(None);
        vacio.add_css_class("tenue");
        vacio.add_css_class("archivos-vacio");
        vacio.set_can_target(false);
        let capas = gtk::Overlay::new();
        capas.set_child(Some(&vistas));
        capas.add_overlay(&vacio);
        capas.set_vexpand(true);
        capas.set_hexpand(true);

        // ── Pie: estado y avance de las operaciones ──
        let estado = gtk::Label::new(None);
        estado.set_halign(gtk::Align::Start);
        estado.set_hexpand(true);
        estado.set_ellipsize(pango::EllipsizeMode::End);
        let libre = gtk::Label::new(None);
        let pie = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        pie.add_css_class("archivos-pie");
        pie.append(&estado);
        pie.append(&libre);

        let progreso_texto = gtk::Label::new(None);
        progreso_texto.set_halign(gtk::Align::Start);
        progreso_texto.set_ellipsize(pango::EllipsizeMode::Middle);
        progreso_texto.set_hexpand(true);
        // Anchos mínimos pequeños: Archivos tiene que caber en media pantalla.
        progreso_texto.set_width_chars(8);
        let progreso_barra = gtk::ProgressBar::new();
        progreso_barra.set_valign(gtk::Align::Center);
        progreso_barra.set_size_request(100, -1);
        let b_cancelar = gtk::Button::with_label("Cancelar");
        b_cancelar.add_css_class("ajustes-boton");
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        fila.add_css_class("archivos-progreso");
        fila.append(&progreso_texto);
        fila.append(&progreso_barra);
        fila.append(&b_cancelar);
        let progreso = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .transition_duration(160)
            .child(&fila)
            .build();

        let lateral = gtk::Box::new(gtk::Orientation::Vertical, 1);
        lateral.add_css_class("archivos-lateral");
        let lateral_rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .child(&lateral)
            .build();
        lateral_rollo.set_size_request(210, -1);
        // Ancho fijo: sin esto, los botones de dentro lo hacen crecer con la ventana.
        lateral_rollo.set_hexpand(false);

        let derecha = gtk::Box::new(gtk::Orientation::Vertical, 0);
        derecha.append(&superior);
        derecha.append(&tira);
        derecha.append(&barra_buscar);
        derecha.append(&capas);
        derecha.append(&progreso);
        derecha.append(&pie);
        let cuerpo = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        cuerpo.append(&lateral_rollo);
        cuerpo.append(&derecha);
        win.set_child(Some(&cuerpo));

        let v = Rc::new(Self {
            win,
            tira,
            fichas,
            pestanas: RefCell::new(vec![Ficha {
                actual: carpeta.clone(),
                atras: Vec::new(),
                adelante: Vec::new(),
            }]),
            activa: Cell::new(0),
            b_hondo,
            resultados: gio::ListStore::new::<gio::FileInfo>(),
            tanda: Arc::new(AtomicU64::new(0)),
            buscando: Cell::new(false),
            deshacer: RefCell::default(),
            entrar_tras_extraer: Cell::new(false),
            dir,
            filtro,
            clasificador,
            filtrado,
            seleccion,
            vistas,
            rejilla,
            lista,
            vacio,
            migas,
            ruta_pila,
            ruta_entrada,
            buscador,
            barra_buscar,
            lateral,
            estado,
            libre,
            progreso,
            progreso_texto,
            progreso_barra,
            cancelar: RefCell::default(),
            b_atras,
            b_adelante,
            b_arriba,
            b_vista,
            actual: RefCell::new(carpeta.clone()),
            atras: RefCell::default(),
            adelante: RefCell::default(),
            ocultos,
            orden,
            inverso,
            busqueda,
            monitor: gio::VolumeMonitor::get(),
        });
        // Los manejadores guardan referencias débiles; esta es la fuerte, y se
        // suelta cuando GTK destruye la ventana.
        v.win.connect_destroy({
            let v = v.clone();
            move |_| {
                let _viva = &v;
            }
        });

        v.montar_vistas();
        v.conectar(&b_buscar, &b_menu, &b_cancelar, &capas);
        b_mas.connect_clicked({
            let v = v.debil();
            move |_| {
                if let Some(v) = v.upgrade() {
                    v.pestana_nueva(v.aqui());
                }
            }
        });
        v.pintar_lateral();
        if pref("vista") == "lista" {
            v.poner_vista("lista");
        }
        v.ir(carpeta, false);
        v.win.present();
        v.vista_activa().grab_focus();
    }

    /// La carpeta abierta. Devuelve una copia para no dejar prestado `actual`
    /// mientras se llama a algo que lo cambia.
    fn aqui(&self) -> gio::File {
        self.actual.borrow().clone()
    }

    /// Referencia débil para los manejadores de señales.
    fn debil(self: &Rc<Self>) -> std::rc::Weak<Self> {
        Rc::downgrade(self)
    }

    /// Activa o apaga la selección con recuadro en las dos vistas.
    fn recuadro(&self, activo: bool) {
        if self.rejilla.enables_rubberband() != activo {
            self.rejilla.set_enable_rubberband(activo);
            self.lista.set_enable_rubberband(activo);
        }
    }

    fn vista_activa(&self) -> gtk::Widget {
        if self.vistas.visible_child_name().as_deref() == Some("lista") {
            self.lista.clone().upcast()
        } else {
            self.rejilla.clone().upcast()
        }
    }

    // ── Celdas ──

    fn montar_vistas(self: &Rc<Self>) {
        // Rejilla: icono grande y nombre debajo.
        let f = gtk::SignalListItemFactory::new();
        f.connect_setup({
            let v = self.debil();
            move |_, o| {
                let Some(celda) = o.downcast_ref::<gtk::ListItem>() else { return };
                let caja = gtk::Box::new(gtk::Orientation::Vertical, 6);
                caja.add_css_class("celda");
                let imagen = gtk::Image::new();
                imagen.set_pixel_size(ICONO);
                imagen.set_size_request(MINIATURA, MINIATURA);
                let nombre = gtk::Label::new(None);
                nombre.set_justify(gtk::Justification::Center);
                nombre.set_wrap(true);
                nombre.set_wrap_mode(pango::WrapMode::WordChar);
                nombre.set_lines(2);
                nombre.set_ellipsize(pango::EllipsizeMode::End);
                nombre.set_width_chars(13);
                nombre.set_max_width_chars(13);
                nombre.set_valign(gtk::Align::Start);
                caja.append(&imagen);
                caja.append(&nombre);
                celda.set_child(Some(&caja));
                if let Some(v) = v.upgrade() {
                    v.gestos_de_celda(celda, &caja);
                }
            }
        });
        f.connect_bind(|_, o| {
            let Some(celda) = o.downcast_ref::<gtk::ListItem>() else { return };
            let (Some(info), Some(caja)) = (celda.item().and_downcast::<gio::FileInfo>(), celda.child()) else {
                return;
            };
            if let Some(imagen) = caja.first_child().and_downcast::<gtk::Image>() {
                pintar_icono(&imagen, celda, &info, true);
            }
            if let Some(nombre) = caja.last_child().and_downcast::<gtk::Label>() {
                nombre.set_text(&info.display_name());
            }
            marcar_corte(&caja, &info);
            caja.set_tooltip_text(Some(&con_ubicacion(&info)));
        });
        self.rejilla.set_factory(Some(&f));

        // Lista: icono pequeño, nombre, tamaño y fecha.
        let f = gtk::SignalListItemFactory::new();
        f.connect_setup({
            let v = self.debil();
            move |_, o| {
                let Some(celda) = o.downcast_ref::<gtk::ListItem>() else { return };
                let caja = gtk::Box::new(gtk::Orientation::Horizontal, 12);
                caja.add_css_class("renglon");
                let imagen = gtk::Image::new();
                imagen.set_pixel_size(24);
                let nombre = gtk::Label::new(None);
                nombre.set_halign(gtk::Align::Start);
                nombre.set_hexpand(true);
                nombre.set_ellipsize(pango::EllipsizeMode::Middle);
                nombre.set_width_chars(8);
                nombre.set_xalign(0.0);
                let tam = gtk::Label::new(None);
                tam.add_css_class("tenue");
                tam.add_css_class("cifra");
                tam.set_width_chars(10);
                tam.set_xalign(1.0);
                let cuando = gtk::Label::new(None);
                cuando.add_css_class("tenue");
                cuando.add_css_class("cifra");
                cuando.set_width_chars(16);
                cuando.set_xalign(1.0);
                for w in [imagen.upcast_ref::<gtk::Widget>(), nombre.upcast_ref(), tam.upcast_ref(), cuando.upcast_ref()] {
                    caja.append(w);
                }
                celda.set_child(Some(&caja));
                if let Some(v) = v.upgrade() {
                    v.gestos_de_celda(celda, &caja);
                }
            }
        });
        f.connect_bind(|_, o| {
            let Some(celda) = o.downcast_ref::<gtk::ListItem>() else { return };
            let (Some(info), Some(caja)) = (celda.item().and_downcast::<gio::FileInfo>(), celda.child()) else {
                return;
            };
            let mut hijo = caja.first_child();
            let mut n = 0;
            while let Some(w) = hijo {
                match (n, w.downcast_ref::<gtk::Image>(), w.downcast_ref::<gtk::Label>()) {
                    (0, Some(imagen), _) => pintar_icono(imagen, celda, &info, false),
                    (1, _, Some(l)) => l.set_text(&con_ubicacion(&info)),
                    (2, _, Some(l)) => l.set_text(&if es_carpeta(&info) {
                        "—".to_string()
                    } else {
                        glib::format_size(info.size().max(0) as u64).to_string()
                    }),
                    (3, _, Some(l)) => l.set_text(&fecha(&info)),
                    _ => {}
                }
                n += 1;
                hijo = w.next_sibling();
            }
            marcar_corte(&caja, &info);
        });
        self.lista.set_factory(Some(&f));
    }

    /// Clic derecho (menú) y arrastre de cada celda.
    fn gestos_de_celda(self: &Rc<Self>, celda: &gtk::ListItem, caja: &gtk::Box) {
        let clic = gtk::GestureClick::new();
        clic.set_button(gdk::BUTTON_SECONDARY);
        clic.connect_pressed({
            let (v, celda, caja) = (self.debil(), celda.downgrade(), caja.downgrade());
            move |gesto, _, x, y| {
                let (Some(v), Some(celda), Some(caja)) = (v.upgrade(), celda.upgrade(), caja.upgrade()) else {
                    return;
                };
                gesto.set_state(gtk::EventSequenceState::Claimed);
                // Clic derecho sobre algo no seleccionado: pasa a ser la selección.
                let pos = celda.position();
                if !v.seleccion.is_selected(pos) {
                    v.seleccion.select_item(pos, true);
                }
                let punto = caja
                    .compute_point(&v.vistas, &gtk::graphene::Point::new(x as f32, y as f32))
                    .unwrap_or_else(|| gtk::graphene::Point::new(0.0, 0.0));
                v.menu_contexto(punto.x() as f64, punto.y() as f64, true);
            }
        });
        caja.add_controller(clic);

        // Clic central sobre una carpeta: se abre en otra pestaña.
        let central = gtk::GestureClick::new();
        central.set_button(gdk::BUTTON_MIDDLE);
        central.connect_pressed({
            let (v, celda) = (self.debil(), celda.downgrade());
            move |gesto, _, _, _| {
                let (Some(v), Some(celda)) = (v.upgrade(), celda.upgrade()) else { return };
                if let Some(info) = celda.item().and_downcast::<gio::FileInfo>()
                    && es_carpeta(&info)
                    && let Some(f) = archivo_de(&info).filter(|f| !en_papelera(f))
                {
                    gesto.set_state(gtk::EventSequenceState::Claimed);
                    v.pestana_nueva(f);
                }
            }
        });
        caja.add_controller(central);

        // Soltar sobre una carpeta mete ahí lo arrastrado.
        let soltar = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
        let carpeta_de = |celda: &glib::WeakRef<gtk::ListItem>| -> Option<gio::File> {
            let info = celda.upgrade()?.item().and_downcast::<gio::FileInfo>()?;
            let f = archivo_de(&info)?;
            (es_carpeta(&info) && !en_papelera(&f)).then_some(f)
        };
        soltar.connect_accept({
            let celda = celda.downgrade();
            // Si no es una carpeta se rechaza y lo recoge el fondo de la ventana.
            move |_, drop| drop.formats().contains_type(gdk::FileList::static_type()) && carpeta_de(&celda).is_some()
        });
        soltar.connect_drop({
            let (v, celda) = (self.debil(), celda.downgrade());
            move |objetivo, valor, _, _| match (v.upgrade(), carpeta_de(&celda)) {
                (Some(v), Some(destino)) => v.soltado(objetivo, valor, destino),
                _ => false,
            }
        });
        caja.add_controller(soltar);

        let arrastre = gtk::DragSource::new();
        arrastre.set_actions(gdk::DragAction::COPY | gdk::DragAction::MOVE);
        // En captura: si no, la selección con recuadro de la vista se le adelanta.
        arrastre.set_propagation_phase(gtk::PropagationPhase::Capture);
        arrastre.connect_prepare({
            let (v, celda) = (self.debil(), celda.downgrade());
            move |_, _, _| {
                let (v, celda) = (v.upgrade()?, celda.upgrade()?);
                let pos = celda.position();
                if !v.seleccion.is_selected(pos) {
                    v.seleccion.select_item(pos, true);
                }
                let archivos: Vec<gio::File> = v.seleccionados().into_iter().map(|(f, _)| f).collect();
                (!archivos.is_empty())
                    .then(|| proveedor_archivos(&archivos))
            }
        });
        caja.add_controller(arrastre);

        // La selección con recuadro de la vista se queda con cualquier arrastre,
        // también el que empieza sobre un archivo. Por eso se apaga mientras el
        // puntero está encima de uno: ahí arrastrar es llevárselo.
        let encima = gtk::EventControllerMotion::new();
        let sin_boton = |c: &gtk::EventControllerMotion| {
            !c.current_event_state()
                .intersects(gdk::ModifierType::BUTTON1_MASK | gdk::ModifierType::BUTTON2_MASK | gdk::ModifierType::BUTTON3_MASK)
        };
        encima.connect_motion({
            let v = self.debil();
            move |c, _, _| {
                // Con el botón pulsado puede haber un recuadro en marcha: no se toca.
                if sin_boton(c)
                    && let Some(v) = v.upgrade()
                {
                    v.recuadro(false);
                }
            }
        });
        encima.connect_leave({
            let v = self.debil();
            move |_| {
                if let Some(v) = v.upgrade() {
                    v.recuadro(true);
                }
            }
        });
        caja.add_controller(encima);
    }

    // ── Señales de la ventana ──

    fn conectar(self: &Rc<Self>, b_buscar: &gtk::Button, b_menu: &gtk::Button, b_cancelar: &gtk::Button, capas: &gtk::Overlay) {
        let abrir = {
            let v = self.debil();
            move |pos: u32| {
                if let Some(v) = v.upgrade()
                    && let Some(info) = v.seleccion.item(pos).and_downcast::<gio::FileInfo>()
                {
                    v.abrir(&info);
                }
            }
        };
        self.rejilla.connect_activate({
            let abrir = abrir.clone();
            move |_, pos| abrir(pos)
        });
        self.lista.connect_activate(move |_, pos| abrir(pos));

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
        al_pulsar!(self.b_atras, v => v.historial(false));
        al_pulsar!(self.b_adelante, v => v.historial(true));
        al_pulsar!(self.b_arriba, v => v.subir());
        al_pulsar!(self.b_vista, v => v.cambiar_vista());
        al_pulsar!(b_buscar, v => v.alternar_busqueda());
        al_pulsar!(b_cancelar, v => {
            if let Some(c) = v.cancelar.borrow().as_ref() {
                c.cancel();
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

        // Clic derecho en el fondo: menú de la carpeta.
        let fondo = gtk::GestureClick::new();
        fondo.set_button(gdk::BUTTON_SECONDARY);
        fondo.connect_pressed({
            let v = self.debil();
            move |gesto, _, x, y| {
                if let Some(v) = v.upgrade() {
                    gesto.set_state(gtk::EventSequenceState::Claimed);
                    v.seleccion.unselect_all();
                    v.menu_contexto(x, y, false);
                }
            }
        });
        self.vistas.add_controller(fondo);

        // Soltar archivos (de otra ventana u otra aplicación) los trae aquí.
        let soltar = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
        soltar.connect_drop({
            let v = self.debil();
            move |objetivo, valor, _, _| {
                let Some(v) = v.upgrade() else { return false };
                let destino = v.aqui();
                v.soltado(objetivo, valor, destino)
            }
        });
        capas.add_controller(soltar);

        // Cambiar de pestaña: en fase de captura, antes de que la lista use esas teclas.
        let cambio = gtk::EventControllerKey::new();
        cambio.set_propagation_phase(gtk::PropagationPhase::Capture);
        cambio.connect_key_pressed({
            let v = self.debil();
            move |_, tecla, _, estado| {
                let Some(v) = v.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if !estado.contains(gdk::ModifierType::CONTROL_MASK) || v.pestanas.borrow().len() < 2 {
                    return glib::Propagation::Proceed;
                }
                match tecla {
                    gdk::Key::Tab | gdk::Key::Page_Down => v.pestana_paso(1),
                    gdk::Key::ISO_Left_Tab | gdk::Key::Page_Up => v.pestana_paso(-1),
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        });
        self.win.add_controller(cambio);
        self.b_hondo.connect_toggled({
            let v = self.debil();
            move |_| {
                if let Some(v) = v.upgrade() {
                    v.buscar();
                }
            }
        });

        // Ruta escrita a mano.
        self.ruta_entrada.connect_activate({
            let v = self.debil();
            move |e| {
                let Some(v) = v.upgrade() else { return };
                let texto = e.text();
                let texto = texto.trim();
                let destino = if let Some(resto) = texto.strip_prefix('~') {
                    gio::File::for_path(glib::home_dir().join(resto.trim_start_matches('/')))
                } else {
                    gio::File::for_commandline_arg(texto)
                };
                v.ruta_pila.set_visible_child_name("migas");
                v.ir(destino, true);
                v.vista_activa().grab_focus();
            }
        });

        self.buscador.connect_search_changed({
            let v = self.debil();
            move |e| {
                let _ = e;
                if let Some(v) = v.upgrade() {
                    v.buscar();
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
        // Intro en el buscador pasa a la lista, con el primer resultado elegido.
        self.buscador.connect_activate({
            let v = self.debil();
            move |_| {
                if let Some(v) = v.upgrade() {
                    if v.seleccion.n_items() > 0 {
                        v.seleccion.select_item(0, true);
                    }
                    v.vista_activa().grab_focus();
                }
            }
        });

        // El pie y el rótulo de «vacía» siguen a la lista y a la selección.
        let refrescar = {
            let v = self.debil();
            move || {
                if let Some(v) = v.upgrade() {
                    v.pintar_estado();
                }
            }
        };
        self.seleccion.connect_items_changed({
            let r = refrescar.clone();
            move |_, _, _, _| r()
        });
        self.seleccion.connect_selection_changed({
            let r = refrescar.clone();
            move |_, _, _| r()
        });
        self.dir.connect_loading_notify({
            let r = refrescar.clone();
            move |_| r()
        });
        self.dir.connect_error_notify(move |_| refrescar());

        // Discos que aparecen o se van.
        let relateral = {
            let v = self.debil();
            move || {
                if let Some(v) = v.upgrade() {
                    v.pintar_lateral();
                }
            }
        };
        self.monitor.connect_mount_added({
            let r = relateral.clone();
            move |_, _| r()
        });
        self.monitor.connect_mount_removed({
            let (r, v) = (relateral.clone(), self.debil());
            move |_, montaje| {
                // Si se estaba dentro del disco que se fue, se vuelve a la carpeta personal.
                if let Some(v) = v.upgrade() {
                    let raiz = montaje.root();
                    let dentro = {
                        let actual = v.actual.borrow();
                        actual.equal(&raiz) || actual.has_prefix(&raiz)
                    };
                    if dentro {
                        v.ir(gio::File::for_path(glib::home_dir()), false);
                    }
                }
                r()
            }
        });
        self.monitor.connect_volume_added({
            let r = relateral.clone();
            move |_, _| r()
        });
        self.monitor.connect_volume_removed(move |_, _| relateral());

        // ── Atajos ──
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
        let mayus = estado.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = estado.contains(gdk::ModifierType::ALT_MASK);
        // Mientras se escribe (ruta, búsqueda), las teclas sueltas son texto.
        let escribiendo = gtk::prelude::GtkWindowExt::focus(&self.win).is_some_and(|w| w.is::<gtk::Text>());
        let tecla = if ctrl { tecla.to_lower() } else { tecla };
        match tecla {
            gdk::Key::Escape => {
                if self.ruta_pila.visible_child_name().as_deref() == Some("entrada") {
                    self.ruta_pila.set_visible_child_name("migas");
                    self.vista_activa().grab_focus();
                } else if self.barra_buscar.reveals_child() {
                    self.alternar_busqueda();
                } else {
                    self.seleccion.unselect_all();
                }
            }
            gdk::Key::Left if alt => self.historial(false),
            gdk::Key::Right if alt => self.historial(true),
            gdk::Key::Up if alt => self.subir(),
            gdk::Key::Return | gdk::Key::KP_Enter if alt => self.propiedades(),
            gdk::Key::l if ctrl => self.editar_ruta(),
            gdk::Key::f if ctrl => self.alternar_busqueda(),
            gdk::Key::h if ctrl => self.alternar_ocultos(),
            gdk::Key::t if ctrl => self.pestana_nueva(self.aqui()),
            gdk::Key::d if ctrl => self.marcador(&self.aqui(), true),
            gdk::Key::n if ctrl && mayus => self.nueva_carpeta(),
            gdk::Key::n if ctrl => {
                if let Some(app) = self.win.application() {
                    Ventana::nueva(&app, self.aqui());
                }
            }
            gdk::Key::w if ctrl => self.pestana_cerrar(self.activa.get()),
            gdk::Key::_1 if ctrl => self.poner_vista("rejilla"),
            gdk::Key::_2 if ctrl => self.poner_vista("lista"),
            gdk::Key::F5 => self.recargar(),
            _ if escribiendo => return false,
            gdk::Key::BackSpace => self.subir(),
            gdk::Key::F2 => self.renombrar(),
            gdk::Key::Delete | gdk::Key::KP_Delete if mayus => self.borrar(true),
            gdk::Key::Delete | gdk::Key::KP_Delete => self.borrar(false),
            gdk::Key::c if ctrl => self.copiar(false),
            gdk::Key::x if ctrl => self.copiar(true),
            gdk::Key::v if ctrl => self.pegar(self.aqui()),
            gdk::Key::z if ctrl => self.deshacer(),
            _ => return false,
        }
        true
    }

    // ── Navegación ──

    /// Entra en una carpeta. `anotar` guarda la anterior en el historial.
    fn ir(self: &Rc<Self>, destino: gio::File, anotar: bool) {
        if anotar {
            let anterior = self.aqui();
            if !anterior.equal(&destino) {
                self.atras.borrow_mut().push(anterior);
                self.adelante.borrow_mut().clear();
            }
        }
        *self.actual.borrow_mut() = destino.clone();
        // Al cambiar de carpeta, la búsqueda de la anterior ya no pinta nada.
        if self.barra_buscar.reveals_child() {
            self.barra_buscar.set_reveal_child(false);
        }
        self.buscador.set_text("");
        self.busqueda.borrow_mut().clear();
        // Si había una búsqueda en subcarpetas, se abandona y vuelve la carpeta.
        self.tanda.fetch_add(1, SeqCst);
        self.buscando.set(false);
        self.mostrar_carpeta();
        self.filtro.changed(gtk::FilterChange::Different);
        self.dir.set_file(Some(&destino));
        if let Some(f) = self.pestanas.borrow_mut().get_mut(self.activa.get()) {
            f.actual = destino.clone();
        }
        self.pintar_fichas();

        self.win.set_title(Some(&nombre_de(&destino)));
        self.b_atras.set_sensitive(!self.atras.borrow().is_empty());
        self.b_adelante.set_sensitive(!self.adelante.borrow().is_empty());
        self.b_arriba.set_sensitive(destino.parent().is_some());
        self.pintar_migas();
        self.marcar_lateral();
        self.pintar_estado();
        self.pintar_libre();
    }

    fn historial(self: &Rc<Self>, adelante: bool) {
        let (de, a) = if adelante { (&self.adelante, &self.atras) } else { (&self.atras, &self.adelante) };
        let Some(destino) = de.borrow_mut().pop() else { return };
        a.borrow_mut().push(self.aqui());
        self.ir(destino, false);
    }

    fn subir(self: &Rc<Self>) {
        let padre = self.actual.borrow().parent();
        if let Some(p) = padre {
            let hija = self.aqui();
            self.ir(p, true);
            self.elegir_al_cargar(hija);
        }
    }

    fn recargar(self: &Rc<Self>) {
        let actual = self.aqui();
        self.dir.set_file(gio::File::NONE);
        self.dir.set_file(Some(&actual));
        self.pintar_libre();
    }

    // ── Pestañas ──
    // La lista de archivos es una sola: cada pestaña guarda su carpeta y su
    // historial, y al mostrarla se vuelve a cargar.

    fn guardar_ficha(&self) {
        if let Some(f) = self.pestanas.borrow_mut().get_mut(self.activa.get()) {
            f.actual = self.aqui();
            f.atras = self.atras.borrow().clone();
            f.adelante = self.adelante.borrow().clone();
        }
    }

    fn cargar_ficha(self: &Rc<Self>, i: usize) {
        let Some((actual, atras, adelante)) = self
            .pestanas
            .borrow()
            .get(i)
            .map(|f| (f.actual.clone(), f.atras.clone(), f.adelante.clone()))
        else {
            return;
        };
        self.activa.set(i);
        *self.atras.borrow_mut() = atras;
        *self.adelante.borrow_mut() = adelante;
        self.ir(actual, false);
        self.vista_activa().grab_focus();
    }

    fn pestana_nueva(self: &Rc<Self>, carpeta: gio::File) {
        self.guardar_ficha();
        let i = {
            let mut pestanas = self.pestanas.borrow_mut();
            let i = (self.activa.get() + 1).min(pestanas.len());
            pestanas.insert(
                i,
                Ficha {
                    actual: carpeta,
                    atras: Vec::new(),
                    adelante: Vec::new(),
                },
            );
            i
        };
        self.cargar_ficha(i);
    }

    fn pestana_mostrar(self: &Rc<Self>, i: usize) {
        if i != self.activa.get() {
            self.guardar_ficha();
            self.cargar_ficha(i);
        }
    }

    fn pestana_paso(self: &Rc<Self>, paso: i32) {
        let n = self.pestanas.borrow().len() as i32;
        if n > 1 {
            self.pestana_mostrar((self.activa.get() as i32 + paso).rem_euclid(n) as usize);
        }
    }

    /// Cierra una pestaña; si era la última, la ventana.
    fn pestana_cerrar(self: &Rc<Self>, i: usize) {
        let n = self.pestanas.borrow().len();
        if n <= 1 {
            self.win.close();
            return;
        }
        if i >= n {
            return;
        }
        self.guardar_ficha();
        self.pestanas.borrow_mut().remove(i);
        let activa = self.activa.get();
        if i == activa {
            self.cargar_ficha(activa.min(n - 2));
        } else {
            if i < activa {
                self.activa.set(activa - 1);
            }
            self.pintar_fichas();
        }
    }

    fn pintar_fichas(self: &Rc<Self>) {
        while let Some(h) = self.fichas.first_child() {
            self.fichas.remove(&h);
        }
        let pestanas = self.pestanas.borrow();
        self.tira.set_visible(pestanas.len() > 1);
        if pestanas.len() < 2 {
            return;
        }
        for (i, ficha) in pestanas.iter().enumerate() {
            let titulo = gtk::Label::new(Some(&nombre_de(&ficha.actual)));
            titulo.set_ellipsize(pango::EllipsizeMode::End);
            titulo.set_hexpand(true);
            let boton = gtk::Button::new();
            boton.set_child(Some(&titulo));
            boton.add_css_class("terminal-ficha");
            boton.set_hexpand(true);
            let cierre = boton_icono("window-close-symbolic", "Cerrar pestaña (Ctrl+W)");
            cierre.add_css_class("mini");
            let caja = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            caja.add_css_class("terminal-ficha-caja");
            clase(&caja, "activa", i == self.activa.get());
            caja.set_tooltip_text(ficha.actual.path().as_ref().and_then(|p| p.to_str()));
            caja.append(&boton);
            caja.append(&cierre);
            // La tira se rehace al cambiar: se espera a salir del manejador del
            // propio botón antes de quitarlo.
            boton.connect_clicked({
                let v = self.debil();
                move |_| {
                    let v = v.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(v) = v.upgrade() {
                            v.pestana_mostrar(i);
                        }
                    });
                }
            });
            cierre.connect_clicked({
                let v = self.debil();
                move |_| {
                    let v = v.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(v) = v.upgrade() {
                            v.pestana_cerrar(i);
                        }
                    });
                }
            });
            // Soltar archivos sobre una pestaña los lleva a su carpeta.
            let soltar = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
            soltar.connect_drop({
                let (v, destino) = (self.debil(), ficha.actual.clone());
                move |objetivo, valor, _, _| v.upgrade().is_some_and(|v| v.soltado(objetivo, valor, destino.clone()))
            });
            caja.add_controller(soltar);
            self.fichas.append(&caja);
        }
    }

    // ── Búsqueda ──

    fn en_subcarpetas(&self) -> bool {
        self.b_hondo.is_active() && self.busqueda.borrow().chars().count() >= 2 && self.actual.borrow().path().is_some()
    }

    /// Vuelve a enseñar la carpeta en vez de los resultados de una búsqueda.
    fn mostrar_carpeta(&self) {
        let ya = self
            .filtrado
            .model()
            .is_some_and(|m| m == *self.dir.upcast_ref::<gio::ListModel>());
        if !ya {
            self.filtrado.set_model(Some(&self.dir));
            self.resultados.remove_all();
        }
    }

    /// Aplica lo escrito en el buscador: filtra la carpeta o, con «En
    /// subcarpetas», la recorre entera hacia abajo.
    fn buscar(self: &Rc<Self>) {
        let texto = self.buscador.text().to_lowercase();
        *self.busqueda.borrow_mut() = texto.clone();
        let tanda = self.tanda.fetch_add(1, SeqCst) + 1;
        let raiz = self.actual.borrow().path();
        let (Some(raiz), true) = (raiz, self.en_subcarpetas()) else {
            self.buscando.set(false);
            self.mostrar_carpeta();
            self.filtro.changed(gtk::FilterChange::Different);
            self.pintar_estado();
            return;
        };
        self.resultados.remove_all();
        self.filtrado.set_model(Some(&self.resultados));
        self.filtro.changed(gtk::FilterChange::Different);
        self.buscando.set(true);
        self.pintar_estado();

        let (tx, rx) = async_channel::bounded::<Vec<PathBuf>>(8);
        std::thread::spawn({
            let (raiz, marca, ocultos) = (raiz.clone(), self.tanda.clone(), self.ocultos.get());
            move || recorrer(raiz, texto, ocultos, tanda, marca, tx)
        });
        let v = self.debil();
        glib::spawn_future_local(async move {
            while let Ok(lote) = rx.recv().await {
                let Some(v) = v.upgrade() else { return };
                if v.tanda.load(SeqCst) != tanda {
                    return;
                }
                let nuevos: Vec<gio::FileInfo> = lote
                    .into_iter()
                    .filter_map(|ruta| {
                        let f = gio::File::for_path(&ruta);
                        // Un enlace roto no se puede seguir: se enseña el enlace.
                        let info = f
                            .query_info(ATRIBUTOS, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE)
                            .or_else(|_| {
                                f.query_info(ATRIBUTOS, gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, gio::Cancellable::NONE)
                            })
                            .ok()?;
                        info.set_attribute_object("standard::file", &f);
                        let donde = ruta
                            .parent()
                            .and_then(|p| p.strip_prefix(&raiz).ok())
                            .map(|p| p.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        info.set_attribute_string(DONDE, &donde);
                        Some(info)
                    })
                    .collect();
                v.resultados.extend_from_slice(&nuevos);
            }
            if let Some(v) = v.upgrade()
                && v.tanda.load(SeqCst) == tanda
            {
                v.buscando.set(false);
                v.pintar_estado();
            }
        });
    }

    fn alternar_ocultos(self: &Rc<Self>) {
        self.ocultos.set(!self.ocultos.get());
        self.filtro.changed(gtk::FilterChange::Different);
        self.guardar_prefs();
        if self.en_subcarpetas() {
            self.buscar();
        }
    }

    fn guardar_prefs(&self) {
        let si = |b: bool| if b { "si" } else { "no" };
        let texto = format!(
            "vista={}\nocultos={}\norden={}\ninverso={}\n",
            self.vistas.visible_child_name().unwrap_or_default(),
            si(self.ocultos.get()),
            match self.orden.get() {
                Orden::Nombre => "nombre",
                Orden::Tamano => "tamano",
                Orden::Fecha => "fecha",
            },
            si(self.inverso.get()),
        );
        let ruta = prefs_ruta();
        if let Some(carpeta) = ruta.parent() {
            let _ = std::fs::create_dir_all(carpeta);
        }
        let _ = std::fs::write(ruta, texto);
    }

    // ── Arrastrar y soltar ──

    /// Algo se soltó sobre `destino`. En el mismo disco se mueve y entre discos
    /// se copia; con Ctrl se copia siempre y con Mayús se mueve siempre.
    fn soltado(self: &Rc<Self>, objetivo: &gtk::DropTarget, valor: &glib::Value, destino: gio::File) -> bool {
        let Ok(lista) = valor.get::<gdk::FileList>() else { return false };
        let origenes: Vec<gio::File> = lista
            .files()
            .into_iter()
            // Soltar algo sobre sí mismo o donde ya está no hace nada.
            .filter(|f| !f.equal(&destino) && !f.parent().is_some_and(|p| p.equal(&destino)))
            .collect();
        if origenes.is_empty() {
            return false;
        }
        if en_papelera(&destino) {
            self.trabajar(Trabajo::Papelera(origenes));
            return true;
        }
        let drop = objetivo.current_drop();
        let propio = drop.as_ref().is_some_and(|d| d.drag().is_some());
        let mover = if propio {
            // Arrastre nacido aquí: mandan las teclas y, sin ellas, el disco.
            let teclas = gdk::Display::default()
                .and_then(|d| d.default_seat())
                .and_then(|s| s.keyboard())
                .map_or(gdk::ModifierType::empty(), |t| t.modifier_state());
            if teclas.contains(gdk::ModifierType::CONTROL_MASK) {
                false
            } else if teclas.contains(gdk::ModifierType::SHIFT_MASK) {
                true
            } else {
                mismo_disco(&origenes[0], &destino)
            }
        } else {
            // De otra aplicación: se hace lo que ella haya acordado.
            drop.is_some_and(|d| d.actions() == gdk::DragAction::MOVE)
        };
        self.trabajar(if mover {
            Trabajo::Mover { origenes, destino }
        } else {
            Trabajo::Copiar { origenes, destino }
        });
        true
    }

    // ── Marcadores ──

    fn marcador(self: &Rc<Self>, carpeta: &gio::File, poner: bool) {
        let uri = carpeta.uri().to_string();
        let mut lista = marcadores();
        let estaba = lista.iter().any(|(u, _)| *u == uri);
        if poner && !estaba {
            lista.push((uri, String::new()));
            self.estado.set_text(&format!("«{}» añadida a los marcadores.", nombre_de(carpeta)));
        } else if !poner && estaba {
            lista.retain(|(u, _)| *u != uri);
        } else {
            if poner {
                self.estado.set_text("Esa carpeta ya está en los marcadores.");
            }
            return;
        }
        marcadores_guardar(&lista);
        self.pintar_lateral();
    }

    // ── Deshacer ──

    fn texto_deshacer(&self) -> Option<String> {
        let cuantos = |n: usize| if n == 1 { "1 elemento".to_string() } else { format!("{n} elementos") };
        self.deshacer.borrow().as_ref().map(|d| match d {
            ops::Deshacer::Creados(f) => format!("Deshacer: quitar {}", cuantos(f.len())),
            ops::Deshacer::Movidos(p) => format!("Deshacer: devolver {}", cuantos(p.len())),
            ops::Deshacer::Tirados(r) => format!("Deshacer: sacar {} de la papelera", cuantos(r.len())),
        })
    }

    /// Deshace la última operación (Ctrl+Z).
    fn deshacer(self: &Rc<Self>) {
        if self.cancelar.borrow().is_some() {
            self.estado.set_text("Espera a que termine la operación en curso.");
            return;
        }
        let Some(hecho) = self.deshacer.borrow_mut().take() else {
            self.estado.set_text("No hay nada que deshacer.");
            return;
        };
        self.trabajar(match hecho {
            // Lo creado no se borra: va a la papelera, por si acaso.
            ops::Deshacer::Creados(archivos) => Trabajo::Papelera(archivos),
            ops::Deshacer::Movidos(pares) => Trabajo::Devolver(pares),
            ops::Deshacer::Tirados(rutas) => Trabajo::RestaurarRutas(rutas),
        });
    }

    // ── Comprimir y extraer ──

    fn extraer(self: &Rc<Self>) {
        let archivos: Vec<gio::File> = self
            .seleccionados()
            .into_iter()
            .filter(|(_, info)| es_comprimido(info))
            .map(|(f, _)| f)
            .collect();
        // Cada uno se extrae junto a sí mismo.
        let Some(destino) = archivos.first().and_then(|f| f.parent()) else { return };
        self.trabajar(Trabajo::Extraer { archivos, destino });
    }

    fn comprimir(self: &Rc<Self>) {
        let elegidos = self.seleccionados();
        let Some(carpeta) = elegidos.first().and_then(|(f, _)| f.parent()) else { return };
        if elegidos.iter().any(|(f, _)| !f.parent().is_some_and(|p| p.equal(&carpeta))) {
            self.estado.set_text("Para comprimir, elige cosas de una misma carpeta.");
            return;
        }
        let base = match elegidos.as_slice() {
            [(_, info)] if es_carpeta(info) => info.display_name().to_string(),
            [(_, info)] => ops::raiz_del_nombre(&info.display_name()).to_string(),
            _ => nombre_de(&carpeta),
        };
        let origenes: Vec<gio::File> = elegidos.into_iter().map(|(f, _)| f).collect();
        let v = self.clone();
        glib::spawn_future_local(async move {
            let propuesto = format!("{base}.zip");
            let pedido = dialogo::pedir_texto(
                &v.win,
                "Comprimir en… (.zip, .tar.gz, .tar.zst, .tar.xz, .7z)",
                "Comprimir",
                &propuesto,
                base.chars().count(),
            )
            .await;
            let Some(mut nombre) = pedido else { return };
            // Sin una extensión conocida, se hace un zip.
            if !ops::FORMATOS.iter().any(|e| nombre.to_lowercase().ends_with(e)) {
                nombre.push_str(".zip");
            }
            let mut destino = carpeta.child(&nombre);
            if destino.query_exists(gio::Cancellable::NONE) {
                destino = ops::nombre_libre(&carpeta, &nombre);
            }
            v.elegir_al_cargar(destino.clone());
            v.trabajar(Trabajo::Comprimir { origenes, destino });
        });
    }

    /// Deja seleccionado `archivo` en cuanto aparezca en la lista (recién creado, carpeta de la que se sale…).
    fn elegir_al_cargar(self: &Rc<Self>, archivo: gio::File) {
        let v = self.debil();
        let intentos = Cell::new(0);
        glib::timeout_add_local(std::time::Duration::from_millis(60), move || {
            let Some(v) = v.upgrade() else {
                return glib::ControlFlow::Break;
            };
            for i in 0..v.seleccion.n_items() {
                let es = v
                    .seleccion
                    .item(i)
                    .and_downcast::<gio::FileInfo>()
                    .and_then(|info| archivo_de(&info))
                    .is_some_and(|f| f.equal(&archivo));
                if es {
                    v.seleccion.select_item(i, true);
                    let vista = v.vista_activa();
                    if let Some(r) = vista.downcast_ref::<gtk::GridView>() {
                        r.scroll_to(i, gtk::ListScrollFlags::FOCUS, None);
                    } else if let Some(l) = vista.downcast_ref::<gtk::ListView>() {
                        l.scroll_to(i, gtk::ListScrollFlags::FOCUS, None);
                    }
                    return glib::ControlFlow::Break;
                }
            }
            intentos.set(intentos.get() + 1);
            if intentos.get() > 40 {
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    fn pintar_migas(self: &Rc<Self>) {
        while let Some(h) = self.migas.first_child() {
            self.migas.remove(&h);
        }
        // De la carpeta actual hacia arriba; la personal y la papelera cortan el camino.
        let casa = gio::File::for_path(glib::home_dir());
        let mut cadena: Vec<(String, gio::File)> = Vec::new();
        let mut f = Some(self.aqui());
        while let Some(actual) = f {
            if actual.equal(&casa) {
                cadena.push(("Carpeta personal".into(), actual));
                break;
            }
            cadena.push((nombre_de(&actual), actual.clone()));
            f = actual.parent();
        }
        cadena.reverse();
        let total = cadena.len();
        for (i, (nombre, destino)) in cadena.into_iter().enumerate() {
            if i > 0 {
                let sep = gtk::Label::new(Some("›"));
                sep.add_css_class("tenue");
                self.migas.append(&sep);
            }
            let b = gtk::Button::with_label(&nombre);
            b.add_css_class("plano");
            b.add_css_class("miga");
            clase(&b, "ultima", i + 1 == total);
            b.connect_clicked({
                let v = self.debil();
                move |_| {
                    if let Some(v) = v.upgrade() {
                        v.ir(destino.clone(), true);
                    }
                }
            });
            self.migas.append(&b);
        }
        // Con rutas largas se ve el final (donde se está), no el principio.
        if let Some(rollo) = self.migas.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() {
            glib::idle_add_local_once(move || {
                let adj = rollo.hadjustment();
                adj.set_value(adj.upper() - adj.page_size());
            });
        }
    }

    fn editar_ruta(&self) {
        let actual = self.actual.borrow();
        let texto = actual
            .path()
            .map(|p| p.to_string_lossy().into_owned())
            .unwrap_or_else(|| actual.uri().to_string());
        self.ruta_entrada.set_text(&texto);
        self.ruta_pila.set_visible_child_name("entrada");
        self.ruta_entrada.grab_focus();
    }

    fn alternar_busqueda(&self) {
        let abrir = !self.barra_buscar.reveals_child();
        self.barra_buscar.set_reveal_child(abrir);
        if abrir {
            self.buscador.grab_focus();
        } else {
            self.buscador.set_text("");
            self.vista_activa().grab_focus();
        }
    }

    fn poner_vista(&self, nombre: &str) {
        self.vistas.set_visible_child_name(nombre);
        self.b_vista.set_icon_name(if nombre == "lista" {
            "view-grid-symbolic"
        } else {
            "view-list-symbolic"
        });
        self.vista_activa().grab_focus();
        self.guardar_prefs();
    }

    fn cambiar_vista(&self) {
        let otra = if self.vistas.visible_child_name().as_deref() == Some("lista") {
            "rejilla"
        } else {
            "lista"
        };
        self.poner_vista(otra);
    }

    // ── Barra lateral ──

    fn pintar_lateral(self: &Rc<Self>) {
        while let Some(h) = self.lateral.first_child() {
            self.lateral.remove(&h);
        }
        let titulo = |texto: &str| {
            let t = gtk::Label::new(Some(texto));
            t.add_css_class("ajustes-grupo");
            t.set_halign(gtk::Align::Start);
            self.lateral.append(&t);
        };
        let sitio = |icono: &str, nombre: &str, destino: gio::File| -> gtk::Box {
            let b = gtk::Button::new();
            b.add_css_class("plano");
            b.add_css_class("sitio");
            b.set_hexpand(true);
            let fila = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            fila.append(&gtk::Image::from_icon_name(icono));
            let t = gtk::Label::new(Some(nombre));
            t.set_ellipsize(pango::EllipsizeMode::End);
            t.set_halign(gtk::Align::Start);
            fila.append(&t);
            b.set_child(Some(&fila));
            // La URI va en el nombre del widget: así se sabe cuál resaltar.
            b.set_widget_name(&destino.uri());
            b.connect_clicked({
                let v = self.debil();
                move |_| {
                    if let Some(v) = v.upgrade() {
                        v.ir(destino.clone(), true);
                    }
                }
            });
            // Soltar sobre un sitio lleva ahí lo arrastrado (a la papelera, lo tira).
            let soltar = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY | gdk::DragAction::MOVE);
            soltar.connect_drop({
                let (v, destino) = (self.debil(), gio::File::for_uri(&b.widget_name()));
                move |objetivo, valor, _, _| v.upgrade().is_some_and(|v| v.soltado(objetivo, valor, destino.clone()))
            });
            b.add_controller(soltar);
            let renglon = gtk::Box::new(gtk::Orientation::Horizontal, 0);
            renglon.append(&b);
            self.lateral.append(&renglon);
            renglon
        };

        sitio("user-home-symbolic", "Carpeta personal", gio::File::for_path(glib::home_dir()));
        let especiales = [
            (glib::UserDirectory::Desktop, "user-desktop-symbolic"),
            (glib::UserDirectory::Documents, "folder-documents-symbolic"),
            (glib::UserDirectory::Downloads, "folder-download-symbolic"),
            (glib::UserDirectory::Music, "folder-music-symbolic"),
            (glib::UserDirectory::Pictures, "folder-pictures-symbolic"),
            (glib::UserDirectory::Videos, "folder-videos-symbolic"),
        ];
        for (cual, icono) in especiales {
            if let Some(ruta) = glib::user_special_dir(cual).filter(|r| r.is_dir() && *r != glib::home_dir()) {
                let nombre = ruta.file_name().unwrap_or_default().to_string_lossy().into_owned();
                sitio(icono, &nombre, gio::File::for_path(ruta));
            }
        }
        sitio("user-trash-symbolic", "Papelera", gio::File::for_uri(PAPELERA));

        // Marcadores de GTK (los mismos que usan los diálogos de abrir y guardar).
        let marcadores: Vec<(gio::File, String)> = marcadores()
            .into_iter()
            .map(|(uri, etiqueta)| {
                let f = gio::File::for_uri(&uri);
                let nombre = if etiqueta.is_empty() { nombre_de(&f) } else { etiqueta };
                (f, nombre)
            })
            .collect();
        if !marcadores.is_empty() {
            titulo("Marcadores");
            for (f, nombre) in marcadores {
                let renglon = sitio("folder-symbolic", &nombre, f.clone());
                // Clic derecho: quitarlo de la lista.
                let clic = gtk::GestureClick::new();
                clic.set_button(gdk::BUTTON_SECONDARY);
                clic.connect_pressed({
                    let (v, renglon) = (self.debil(), renglon.downgrade());
                    move |gesto, _, x, y| {
                        let Some(renglon) = renglon.upgrade() else { return };
                        gesto.set_state(gtk::EventSequenceState::Claimed);
                        let m = Menu::nuevo(&renglon);
                        let (v, f, f2) = (v.clone(), f.clone(), f.clone());
                        m.opcion("Abrir en una pestaña nueva", "", {
                            let v = v.clone();
                            move || {
                                if let Some(v) = v.upgrade() {
                                    v.pestana_nueva(f2.clone());
                                }
                            }
                        });
                        m.opcion("Quitar de los marcadores", "", move || {
                            if let Some(v) = v.upgrade() {
                                v.marcador(&f, false);
                            }
                        });
                        m.abrir(x, y);
                    }
                });
                renglon.add_controller(clic);
            }
        }

        titulo("Dispositivos");
        sitio("drive-harddisk-symbolic", "Equipo", gio::File::for_path("/"));
        for montaje in self.monitor.mounts() {
            if montaje.is_shadowed() {
                continue;
            }
            let renglon = sitio("drive-removable-media-symbolic", &montaje.name(), montaje.root());
            if montaje.can_unmount() || montaje.can_eject() {
                let expulsar = boton_icono("media-eject-symbolic", "Expulsar");
                expulsar.add_css_class("mini");
                expulsar.connect_clicked({
                    let (v, montaje) = (self.debil(), montaje.clone());
                    move |_| {
                        let Some(v) = v.upgrade() else { return };
                        let operacion = gtk::MountOperation::new(Some(&v.win));
                        let v2 = Rc::downgrade(&v);
                        let al_terminar = move |r: Result<(), glib::Error>| {
                            if let (Err(e), Some(v)) = (r, v2.upgrade()) {
                                v.estado.set_text(&format!("No se pudo expulsar: {}", e.message()));
                            }
                        };
                        if montaje.can_eject() {
                            montaje.eject_with_operation(
                                gio::MountUnmountFlags::NONE,
                                Some(&operacion),
                                gio::Cancellable::NONE,
                                al_terminar,
                            );
                        } else {
                            montaje.unmount_with_operation(
                                gio::MountUnmountFlags::NONE,
                                Some(&operacion),
                                gio::Cancellable::NONE,
                                al_terminar,
                            );
                        }
                    }
                });
                renglon.append(&expulsar);
            }
        }
        // Discos conectados pero sin montar: al pulsarlos se montan y se abren.
        for volumen in self.monitor.volumes() {
            if volumen.get_mount().is_some() {
                continue;
            }
            let b = gtk::Button::new();
            b.add_css_class("plano");
            b.add_css_class("sitio");
            b.set_hexpand(true);
            let fila = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            fila.append(&gtk::Image::from_icon_name("drive-removable-media-symbolic"));
            let t = gtk::Label::new(Some(&volumen.name()));
            t.set_ellipsize(pango::EllipsizeMode::End);
            t.add_css_class("tenue");
            fila.append(&t);
            b.set_child(Some(&fila));
            b.set_tooltip_text(Some("Sin montar: pulsa para abrirlo"));
            b.connect_clicked({
                let (v, volumen) = (self.debil(), volumen.clone());
                move |_| {
                    let Some(v) = v.upgrade() else { return };
                    let operacion = gtk::MountOperation::new(Some(&v.win));
                    let (v2, vol2) = (Rc::downgrade(&v), volumen.clone());
                    volumen.mount(
                        gio::MountMountFlags::NONE,
                        Some(&operacion),
                        gio::Cancellable::NONE,
                        move |r| {
                            let Some(v) = v2.upgrade() else { return };
                            match (r, vol2.get_mount()) {
                                (Ok(()), Some(m)) => v.ir(m.root(), true),
                                (Err(e), _) => v.estado.set_text(&format!("No se pudo montar: {}", e.message())),
                                _ => {}
                            }
                        },
                    );
                }
            });
            self.lateral.append(&b);
        }
        self.marcar_lateral();
    }

    fn marcar_lateral(&self) {
        let uri = self.actual.borrow().uri();
        let mut renglon = self.lateral.first_child();
        while let Some(r) = renglon {
            if let Some(b) = r.first_child().filter(|b| b.is::<gtk::Button>()) {
                clase(&b, "actual", b.widget_name() == uri);
            }
            renglon = r.next_sibling();
        }
    }

    // ── Pie ──

    fn pintar_estado(&self) {
        let total = self.seleccion.n_items();
        let elegidos = self.seleccionados();
        let hondo = self.en_subcarpetas();
        let cargando = if hondo { self.buscando.get() } else { self.dir.is_loading() };
        let fallo = if hondo { None } else { self.dir.error() };
        self.vacio.set_visible(total == 0 && !cargando);
        self.vacio.set_text(&match (&fallo, self.busqueda.borrow().is_empty()) {
            (Some(e), _) => format!("No se puede abrir esta carpeta\n{}", e.message()),
            (None, false) => "Nada coincide con la búsqueda".into(),
            (None, true) if en_papelera(&self.actual.borrow()) => "La papelera está vacía".into(),
            (None, true) => "Carpeta vacía".into(),
        });
        let texto = if cargando && hondo {
            format!("Buscando en subcarpetas… {total}")
        } else if cargando {
            "Cargando…".to_string()
        } else if elegidos.is_empty() && hondo {
            match total as usize {
                1 => "1 coincidencia".into(),
                n if n >= TOPE_BUSQUEDA => format!("Más de {TOPE_BUSQUEDA} coincidencias: afina la búsqueda"),
                n => format!("{n} coincidencias"),
            }
        } else if elegidos.is_empty() {
            let ocultos = self.dir.n_items().saturating_sub(self.filtrado.n_items());
            match (total, ocultos) {
                (1, 0) => "1 elemento".into(),
                (n, 0) => format!("{n} elementos"),
                (n, 1) if self.busqueda.borrow().is_empty() => format!("{n} elementos · 1 oculto"),
                (n, o) if self.busqueda.borrow().is_empty() => format!("{n} elementos · {o} ocultos"),
                (1, _) => "1 coincidencia".into(),
                (n, _) => format!("{n} coincidencias"),
            }
        } else {
            let bytes: u64 = elegidos
                .iter()
                .filter(|(_, i)| !es_carpeta(i))
                .map(|(_, i)| i.size().max(0) as u64)
                .sum();
            let hay_archivos = elegidos.iter().any(|(_, i)| !es_carpeta(i));
            let cuenta = match elegidos.len() {
                1 => format!("«{}» seleccionado", elegidos[0].1.display_name()),
                n => format!("{n} seleccionados"),
            };
            if hay_archivos {
                format!("{cuenta} · {}", glib::format_size(bytes))
            } else {
                cuenta
            }
        };
        self.estado.set_text(&texto);
    }

    fn pintar_libre(self: &Rc<Self>) {
        let (v, carpeta) = (self.debil(), self.aqui());
        self.libre.set_text("");
        glib::spawn_future_local(async move {
            let Ok(info) = carpeta
                .query_filesystem_info_future("filesystem::free", glib::Priority::DEFAULT)
                .await
            else {
                return;
            };
            if let Some(v) = v.upgrade()
                && v.actual.borrow().equal(&carpeta)
                && info.has_attribute("filesystem::free")
            {
                let libres = info.attribute_uint64("filesystem::free");
                v.libre.set_text(&format!("{} libres", glib::format_size(libres)));
            }
        });
    }

    // ── Selección y acciones ──

    fn seleccionados(&self) -> Vec<(gio::File, gio::FileInfo)> {
        let marcas = self.seleccion.selection();
        (0..marcas.size())
            .filter_map(|i| {
                let info = self.seleccion.item(marcas.nth(i as u32)).and_downcast::<gio::FileInfo>()?;
                Some((archivo_de(&info)?, info))
            })
            .collect()
    }

    fn abrir(self: &Rc<Self>, info: &gio::FileInfo) {
        let Some(f) = archivo_de(info) else { return };
        if en_papelera(&f) {
            // Lo de la papelera no se abre: primero hay que restaurarlo.
            self.estado.set_text("Restaura el elemento para poder abrirlo.");
            return;
        }
        if es_carpeta(info) {
            self.ir(f, true);
            return;
        }
        // Doble clic en un comprimido: se extrae al lado y se entra. Las ISO
        // (instaladores, máquinas virtuales) y los .jar no: solo con el menú.
        let nombre = info.display_name().to_lowercase();
        if es_comprimido(info)
            && !nombre.ends_with(".iso")
            && !nombre.ends_with(".jar")
            && f.path().is_some()
            && let Some(destino) = f.parent()
        {
            if self.cancelar.borrow().is_none() {
                self.entrar_tras_extraer.set(true);
            }
            self.trabajar(Trabajo::Extraer { archivos: vec![f], destino });
            return;
        }
        // Los programas nunca se ejecutan sin preguntar.
        if let Some(ruta) = f.path()
            && let Some(tipo) = ops::tipo_programa(&ruta)
        {
            if ops::se_puede_ejecutar(&ruta) {
                self.preguntar_ejecutar(ruta, tipo, info.display_name().to_string());
                return;
            }
            if tipo == ops::Programa::Binario {
                self.estado.set_text(&format!(
                    "«{}» es un programa sin permiso para ejecutarse: clic derecho → Permitir ejecutar.",
                    info.display_name()
                ));
                return;
            }
        }
        let ctx = gdk::Display::default().map(|d| d.app_launch_context());
        if let Err(e) = gio::AppInfo::launch_default_for_uri(&f.uri(), ctx.as_ref()) {
            self.estado
                .set_text(&format!("No se pudo abrir «{}»: {}", info.display_name(), e.message()));
        }
    }

    fn preguntar_ejecutar(self: &Rc<Self>, ruta: PathBuf, tipo: ops::Programa, nombre: String) {
        const CANCELAR: &str = "Cancelar";
        const TEXTO: &str = "Abrir como texto";
        const TERMINAL: &str = "Ejecutar en la terminal";
        const EJECUTAR: &str = "Ejecutar";
        let v = self.clone();
        glib::spawn_future_local(async move {
            let mut botones = vec![(CANCELAR, Tono::Normal)];
            if tipo == ops::Programa::Guion {
                botones.push((TEXTO, Tono::Normal));
            }
            botones.push((TERMINAL, Tono::Normal));
            botones.push((EJECUTAR, Tono::Destacado));
            let (elegido, _) = dialogo::preguntar(
                &v.win,
                &format!("¿Ejecutar «{nombre}»?"),
                "Es un programa. Ejecútalo solo si sabes de dónde viene y confías en él.",
                &botones,
                None,
            )
            .await;
            let Some(&(boton, _)) = elegido.and_then(|i| botones.get(i)) else { return };
            let carpeta = ruta.parent().map(Path::to_path_buf).unwrap_or_else(|| PathBuf::from("/"));
            let r = ruta.to_string_lossy().into_owned();
            let c = carpeta.to_string_lossy().into_owned();
            match boton {
                TEXTO => crate::abrir_modo(&["texto", &r]),
                TERMINAL => {
                    // La terminal se cierra cuando acaba el programa: se espera a
                    // Intro para poder leer lo que escribió.
                    let guion = r#""$1"; echo; read -rp "El programa terminó. Pulsa Intro para cerrar…" _"#;
                    crate::abrir_modo(&["terminal", "-d", &c, "-e", "bash", "-c", guion, "lumen", &r]);
                }
                EJECUTAR => {
                    let lanzado = std::process::Command::new(&ruta)
                        .current_dir(&carpeta)
                        .stdin(std::process::Stdio::null())
                        .stdout(std::process::Stdio::null())
                        .stderr(std::process::Stdio::null())
                        .spawn();
                    match lanzado {
                        Ok(mut hijo) => {
                            crate::grupos::mover(hijo.id(), "lumen-programa");
                            std::thread::spawn(move || {
                                let _ = hijo.wait();
                            });
                            v.estado.set_text(&format!("«{nombre}» en marcha."));
                        }
                        Err(e) => v.estado.set_text(&format!("No se pudo ejecutar «{nombre}»: {e}")),
                    }
                }
                _ => {}
            }
        });
    }

    fn permitir_ejecutar(&self, ruta: &Path, nombre: &str) {
        match ops::permitir_ejecutar(ruta) {
            Ok(()) => self.estado.set_text(&format!("«{nombre}» ya se puede ejecutar con doble clic.")),
            Err(e) => self.estado.set_text(&format!("No se pudo cambiar «{nombre}»: {e}")),
        }
    }

    fn copiar(&self, cortar: bool) {
        let archivos: Vec<gio::File> = self.seleccionados().into_iter().map(|(f, _)| f).collect();
        if archivos.is_empty() {
            return;
        }
        if let Err(e) = self.win.clipboard().set_content(Some(&proveedor_archivos(&archivos))) {
            self.estado.set_text(&format!("No se pudo copiar: {e}"));
            return;
        }
        CORTE.with(|c| {
            *c.borrow_mut() = if cortar {
                archivos.iter().map(|f| f.uri().to_string()).collect()
            } else {
                Vec::new()
            }
        });
        let n = archivos.len();
        self.estado.set_text(&format!(
            "{n} {} — pega con Ctrl+V",
            match (cortar, n) {
                (true, 1) => "elemento cortado",
                (true, _) => "elementos cortados",
                (false, 1) => "elemento copiado",
                (false, _) => "elementos copiados",
            }
        ));
        // Para que lo cortado se vea atenuado (o deje de verse así).
        self.rejilla.queue_draw();
        self.dir.items_changed(0, 0, 0);
    }

    fn pegar(self: &Rc<Self>, destino: gio::File) {
        if en_papelera(&destino) {
            return;
        }
        let v = self.clone();
        glib::spawn_future_local(async move {
            let Ok(valor) = v
                .win
                .clipboard()
                .read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT)
                .await
            else {
                v.estado.set_text("No hay archivos en el portapapeles.");
                return;
            };
            let Ok(lista) = valor.get::<gdk::FileList>() else { return };
            let origenes = lista.files();
            if origenes.is_empty() {
                return;
            }
            // Si es justo lo que se cortó aquí, se mueve; si no, se copia.
            let cortado = CORTE.with(|c| {
                let c = c.borrow();
                !c.is_empty() && origenes.iter().all(|f| c.contains(&f.uri().to_string()))
            });
            if cortado {
                CORTE.with(|c| c.borrow_mut().clear());
                v.trabajar(Trabajo::Mover { origenes, destino });
            } else {
                v.trabajar(Trabajo::Copiar { origenes, destino });
            }
        });
    }

    fn renombrar(self: &Rc<Self>) {
        let elegidos = self.seleccionados();
        let [(archivo, info)] = elegidos.as_slice() else { return };
        if en_papelera(archivo) {
            return;
        }
        let (v, archivo, viejo) = (self.clone(), archivo.clone(), info.display_name().to_string());
        // Se deja seleccionado el nombre sin la extensión.
        let hasta = match viejo.rfind('.') {
            Some(i) if i > 0 && !es_carpeta(info) => viejo[..i].chars().count(),
            _ => viejo.chars().count(),
        };
        glib::spawn_future_local(async move {
            let Some(nuevo) = dialogo::pedir_texto(&v.win, "Cambiar el nombre", "Renombrar", &viejo, hasta).await else {
                return;
            };
            if nuevo == viejo {
                return;
            }
            match archivo.set_display_name_future(&nuevo, glib::Priority::DEFAULT).await {
                Ok(f) => {
                    *v.deshacer.borrow_mut() = Some(ops::Deshacer::Movidos(vec![(f.clone(), archivo.clone())]));
                    v.elegir_al_cargar(f);
                    if v.en_subcarpetas() {
                        v.buscar();
                    }
                }
                Err(e) => v.estado.set_text(&format!("No se pudo renombrar: {}", e.message())),
            }
        });
    }

    fn nueva_carpeta(self: &Rc<Self>) {
        let carpeta = self.aqui();
        if en_papelera(&carpeta) {
            return;
        }
        let v = self.clone();
        glib::spawn_future_local(async move {
            let Some(nombre) = dialogo::pedir_texto(&v.win, "Nueva carpeta", "Crear", "Carpeta nueva", usize::MAX).await else {
                return;
            };
            let nueva = carpeta.child(&nombre);
            match nueva.make_directory_future(glib::Priority::DEFAULT).await {
                Ok(()) => {
                    *v.deshacer.borrow_mut() = Some(ops::Deshacer::Creados(vec![nueva.clone()]));
                    v.elegir_al_cargar(nueva);
                }
                Err(e) => v.estado.set_text(&format!("No se pudo crear: {}", e.message())),
            }
        });
    }

    /// A la papelera, o para siempre si `definitivo` (o si ya está en la papelera).
    fn borrar(self: &Rc<Self>, definitivo: bool) {
        let archivos: Vec<gio::File> = self.seleccionados().into_iter().map(|(f, _)| f).collect();
        if archivos.is_empty() {
            return;
        }
        let definitivo = definitivo || en_papelera(&self.actual.borrow());
        if !definitivo {
            self.trabajar(Trabajo::Papelera(archivos));
            return;
        }
        let v = self.clone();
        glib::spawn_future_local(async move {
            let que = match archivos.as_slice() {
                [uno] => format!("«{}»", nombre_de(uno)),
                varios => format!("{} elementos", varios.len()),
            };
            let (elegido, _) = dialogo::preguntar(
                &v.win,
                &format!("¿Eliminar {que} para siempre?"),
                "No pasará por la papelera y no se podrá recuperar.",
                &[("Cancelar", Tono::Normal), ("Eliminar", Tono::Peligro)],
                None,
            )
            .await;
            if elegido == Some(1) {
                v.trabajar(Trabajo::Borrar(archivos));
            }
        });
    }

    fn restaurar(self: &Rc<Self>) {
        let elementos: Vec<(gio::File, String)> = self
            .seleccionados()
            .into_iter()
            .filter_map(|(f, info)| Some((f, info.attribute_byte_string("trash::orig-path")?.to_string())))
            .collect();
        if !elementos.is_empty() {
            self.trabajar(Trabajo::Restaurar(elementos));
        }
    }

    fn vaciar_papelera(self: &Rc<Self>) {
        let v = self.clone();
        glib::spawn_future_local(async move {
            let (elegido, _) = dialogo::preguntar(
                &v.win,
                "¿Vaciar la papelera?",
                "Todo lo que contiene se eliminará para siempre.",
                &[("Cancelar", Tono::Normal), ("Vaciar", Tono::Peligro)],
                None,
            )
            .await;
            if elegido == Some(1) {
                v.trabajar(Trabajo::VaciarPapelera);
            }
        });
    }

    /// Lanza una operación larga y atiende su avance, sus preguntas y su final.
    fn trabajar(self: &Rc<Self>, trabajo: Trabajo) {
        if self.cancelar.borrow().is_some() {
            self.estado.set_text("Espera a que termine la operación en curso.");
            return;
        }
        let cancelar = gio::Cancellable::new();
        *self.cancelar.borrow_mut() = Some(cancelar.clone());
        let avisos = ops::lanzar(trabajo, cancelar);
        self.progreso_texto.set_text("Preparando…");
        self.progreso_barra.set_fraction(0.0);
        // Las operaciones instantáneas no llegan a enseñar la barra.
        let mostrar = glib::timeout_add_local_once(std::time::Duration::from_millis(350), {
            let v = self.debil();
            move || {
                if let Some(v) = v.upgrade()
                    && v.cancelar.borrow().is_some()
                {
                    v.progreso.set_reveal_child(true);
                }
            }
        });
        let v = self.clone();
        glib::spawn_future_local(async move {
            let _ = mostrar;
            while let Ok(aviso) = avisos.recv().await {
                match aviso {
                    Aviso::Progreso(texto, fraccion) => {
                        v.progreso_texto.set_text(&texto);
                        if fraccion < 0.0 {
                            v.progreso_barra.pulse();
                        } else {
                            v.progreso_barra.set_fraction(fraccion);
                        }
                    }
                    Aviso::Conflicto(nombre, respuesta) => {
                        let (elegido, todos) = dialogo::preguntar(
                            &v.win,
                            &format!("Ya existe «{nombre}»"),
                            "En la carpeta de destino hay un elemento con el mismo nombre.",
                            &[
                                ("Omitir", Tono::Normal),
                                ("Conservar ambos", Tono::Normal),
                                ("Reemplazar", Tono::Destacado),
                            ],
                            Some("Hacer lo mismo con los demás"),
                        )
                        .await;
                        let decision = match elegido {
                            Some(0) => Decision::Omitir,
                            Some(1) => Decision::Renombrar,
                            Some(2) => Decision::Reemplazar,
                            _ => Decision::Cancelar,
                        };
                        let _ = respuesta.send((decision, todos));
                    }
                    Aviso::Fin(errores, deshacer) => {
                        v.cancelar.borrow_mut().take();
                        v.progreso.set_reveal_child(false);
                        v.pintar_libre();
                        let entrar = v.entrar_tras_extraer.replace(false) && errores.is_empty();
                        let extraida = match &deshacer {
                            Some(ops::Deshacer::Creados(c)) if entrar && c.len() == 1 => Some(c[0].clone()),
                            _ => None,
                        };
                        *v.deshacer.borrow_mut() = deshacer;
                        if let Some(carpeta) = extraida {
                            v.ir(carpeta, true);
                        }
                        // Los resultados de una búsqueda no se actualizan solos.
                        if v.en_subcarpetas() {
                            v.buscar();
                        }
                        if !errores.is_empty() {
                            let mut texto = errores.iter().take(6).cloned().collect::<Vec<_>>().join("\n");
                            if errores.len() > 6 {
                                texto.push_str(&format!("\n… y {} más", errores.len() - 6));
                            }
                            dialogo::preguntar(
                                &v.win,
                                "No se pudo completar todo",
                                &texto,
                                &[("Entendido", Tono::Destacado)],
                                None,
                            )
                            .await;
                        }
                        break;
                    }
                }
            }
        });
    }

    // ── Menús ──

    fn menu_contexto(self: &Rc<Self>, x: f64, y: f64, sobre_elemento: bool) {
        let m = Menu::nuevo(&self.vistas);
        let elegidos = self.seleccionados();
        let actual = self.aqui();
        let papelera = en_papelera(&actual);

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

        if papelera {
            if sobre_elemento && !elegidos.is_empty() {
                opcion!("Restaurar", "", v => v.restaurar());
                opcion!("Eliminar para siempre", "Supr", v => v.borrar(true));
                m.separador();
            }
            let vaciar = opcion!("Vaciar la papelera", "", v => v.vaciar_papelera());
            vaciar.set_sensitive(self.dir.n_items() > 0);
            m.abrir(x, y);
            return;
        }

        if sobre_elemento && !elegidos.is_empty() {
            let uno = (elegidos.len() == 1).then(|| elegidos[0].clone());
            if let Some((archivo, info)) = &uno {
                let info2 = info.clone();
                opcion!("Abrir", "Intro", v => v.abrir(&info2));
                if es_carpeta(info) {
                    let (f1, f2, f3) = (archivo.clone(), archivo.clone(), archivo.clone());
                    opcion!("Abrir en una pestaña nueva", "", v => v.pestana_nueva(f3.clone()));
                    opcion!("Abrir en una ventana nueva", "", v => {
                        if let Some(app) = v.win.application() {
                            Ventana::nueva(&app, f1.clone());
                        }
                    });
                    if let Some(ruta) = f2.path() {
                        let ruta = ruta.to_string_lossy().into_owned();
                        let r2 = ruta.clone();
                        m.opcion("Abrir en la terminal", "", move || crate::abrir_modo(&["terminal", "-d", &ruta]));
                        m.opcion("Abrir en Código de Lumen", "", move || crate::abrir_modo(&["biacodigo", &r2]));
                    }
                } else if let Some(tipo) = info.content_type() {
                    // Código y texto: también en Código de Lumen (con su proyecto, si lo tiene).
                    if gio::content_type_is_a(&tipo, "text/plain")
                        && let Some(ruta) = archivo.path()
                    {
                        let ruta = ruta.to_string_lossy().into_owned();
                        m.opcion("Abrir en Código de Lumen", "", move || crate::abrir_modo(&["biacodigo", &ruta]));
                    }
                    // Otras aplicaciones que saben abrir este tipo de archivo.
                    let predeterminada = gio::AppInfo::default_for_type(&tipo, false);
                    let otras: Vec<gio::AppInfo> = gio::AppInfo::all_for_type(&tipo)
                        .into_iter()
                        .filter(|a| predeterminada.as_ref().is_none_or(|p| !p.equal(a)))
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
                                    eprintln!("lumen archivos: {e}");
                                }
                            });
                        }
                    }
                }
                // Un resultado de búsqueda: ir a donde está.
                if info.has_attribute(DONDE)
                    && let Some(padre) = archivo.parent()
                {
                    let aqui = archivo.clone();
                    opcion!("Abrir la carpeta que lo contiene", "", v => {
                        v.ir(padre.clone(), true);
                        v.elegir_al_cargar(aqui.clone());
                    });
                }
                m.separador();
            }
            opcion!("Cortar", "Ctrl+X", v => v.copiar(true));
            opcion!("Copiar", "Ctrl+C", v => v.copiar(false));
            if let Some((archivo, info)) = &uno {
                if es_carpeta(info) {
                    let destino = archivo.clone();
                    opcion!("Pegar dentro", "", v => v.pegar(destino.clone()));
                }
                opcion!("Cambiar el nombre…", "F2", v => v.renombrar());
                if let Some(ruta) = archivo.path() {
                    if !es_carpeta(info) && ops::tipo_programa(&ruta).is_some() && !ops::se_puede_ejecutar(&ruta) {
                        let (ruta, nombre) = (ruta.clone(), info.display_name().to_string());
                        opcion!("Permitir ejecutar", "", v => v.permitir_ejecutar(&ruta, &nombre));
                    }
                    if !es_carpeta(info) && crate::fondo::es_imagen(&ruta) {
                        let imagen = ruta.clone();
                        m.opcion("Poner como fondo de pantalla", "", move || {
                            // Se guarda la ruta (la imagen no se mueve) y se avisa a la sesión.
                            if crate::fondo::guardar(Some(&imagen)) {
                                crate::orden("fondo-recargar");
                            }
                        });
                    }
                    let ruta = ruta.to_string_lossy().into_owned();
                    opcion!("Copiar la ruta", "", v => v.win.clipboard().set_text(&ruta));
                }
            }
            m.separador();
            if elegidos.iter().all(|(_, i)| es_comprimido(i)) {
                opcion!("Extraer aquí", "", v => v.extraer());
            }
            opcion!("Comprimir…", "", v => v.comprimir());
            if let Some((archivo, info)) = &uno
                && es_carpeta(info)
            {
                let f = archivo.clone();
                opcion!("Añadir a los marcadores", "", v => v.marcador(&f, true));
            }
            m.separador();
            opcion!("Mover a la papelera", "Supr", v => v.borrar(false));
            opcion!("Eliminar para siempre…", "Mayús+Supr", v => v.borrar(true));
            m.separador();
            opcion!("Propiedades", "Alt+Intro", v => v.propiedades());
        } else {
            opcion!("Nueva carpeta…", "Ctrl+Mayús+N", v => v.nueva_carpeta());
            let destino = actual.clone();
            opcion!("Pegar", "Ctrl+V", v => v.pegar(destino.clone()));
            opcion!("Seleccionar todo", "Ctrl+A", v => { v.seleccion.select_all(); });
            if let Some(texto) = self.texto_deshacer() {
                opcion!(&texto, "Ctrl+Z", v => v.deshacer());
            }
            m.separador();
            let aqui = actual.clone();
            opcion!("Añadir a los marcadores", "Ctrl+D", v => v.marcador(&aqui, true));
            if let Some(ruta) = actual.path() {
                let ruta = ruta.to_string_lossy().into_owned();
                let r2 = ruta.clone();
                m.opcion("Abrir la terminal aquí", "", move || crate::abrir_modo(&["terminal", "-d", &ruta]));
                m.opcion("Abrir la carpeta en Código de Lumen", "", move || crate::abrir_modo(&["biacodigo", &r2]));
            }
            opcion!("Propiedades de la carpeta", "", v => v.propiedades());
        }
        m.abrir(x, y);
    }

    fn menu_opciones(self: &Rc<Self>, boton: &gtk::Button) {
        let m = Menu::nuevo(boton);
        let marca = |texto: &str, puesta: bool| if puesta { format!("✓  {texto}") } else { format!("     {texto}") };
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
        opcion!("Nueva carpeta…", "Ctrl+Mayús+N", v => v.nueva_carpeta());
        opcion!("Nueva pestaña", "Ctrl+T", v => v.pestana_nueva(v.aqui()));
        opcion!("Nueva ventana", "Ctrl+N", v => {
            if let Some(app) = v.win.application() {
                Ventana::nueva(&app, v.aqui());
            }
        });
        opcion!("Escribir la ruta…", "Ctrl+L", v => v.editar_ruta());
        opcion!("Recargar", "F5", v => v.recargar());
        let deshacer = opcion!(&self.texto_deshacer().unwrap_or_else(|| "Deshacer".into()), "Ctrl+Z", v => v.deshacer());
        deshacer.set_sensitive(self.deshacer.borrow().is_some());
        m.separador();
        opcion!(&marca("Mostrar archivos ocultos", self.ocultos.get()), "Ctrl+H", v => v.alternar_ocultos());
        m.separador();
        m.titulo("Ordenar por");
        for (texto, cual) in [("Nombre", Orden::Nombre), ("Tamaño", Orden::Tamano), ("Fecha de cambio", Orden::Fecha)] {
            opcion!(&marca(texto, self.orden.get() == cual), "", v => {
                v.orden.set(cual);
                v.clasificador.changed(gtk::SorterChange::Different);
                v.guardar_prefs();
            });
        }
        opcion!(&marca("Orden inverso", self.inverso.get()), "", v => {
            v.inverso.set(!v.inverso.get());
            v.clasificador.changed(gtk::SorterChange::Inverted);
            v.guardar_prefs();
        });
        let ancho = boton.width() as f64;
        m.abrir(ancho / 2.0, boton.height() as f64);
    }

    // ── Propiedades ──

    fn propiedades(self: &Rc<Self>) {
        let elegidos = self.seleccionados();
        // Sin selección, las propiedades son las de la carpeta que se está viendo.
        let archivos: Vec<gio::File> = if elegidos.is_empty() {
            vec![self.aqui()]
        } else {
            elegidos.into_iter().map(|(f, _)| f).collect()
        };
        let ventana = gtk::Window::builder()
            .transient_for(&self.win)
            .modal(true)
            .resizable(false)
            .title("Propiedades")
            .build();
        ventana.add_css_class("dialogo");
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 14);
        caja.add_css_class("dialogo-caja");
        ventana.set_child(Some(&caja));

        let cabecera = gtk::Box::new(gtk::Orientation::Horizontal, 14);
        let icono = gtk::Image::from_icon_name("folder");
        icono.set_pixel_size(56);
        let titulo = gtk::Label::new(None);
        titulo.add_css_class("subtitulo");
        titulo.set_ellipsize(pango::EllipsizeMode::Middle);
        titulo.set_width_chars(22);
        titulo.set_max_width_chars(34);
        titulo.set_xalign(0.0);
        cabecera.append(&icono);
        cabecera.append(&titulo);
        caja.append(&cabecera);

        let tabla = gtk::Grid::new();
        tabla.set_row_spacing(8);
        tabla.set_column_spacing(18);
        caja.append(&tabla);
        let fila = Cell::new(0);
        let dato = |nombre: &str, valor: &str| -> gtk::Label {
            let n = gtk::Label::new(Some(nombre));
            n.add_css_class("tenue");
            n.set_halign(gtk::Align::End);
            n.set_valign(gtk::Align::Start);
            let v = gtk::Label::new(Some(valor));
            v.set_halign(gtk::Align::Start);
            v.set_xalign(0.0);
            v.set_wrap(true);
            v.set_wrap_mode(pango::WrapMode::WordChar);
            v.set_max_width_chars(38);
            tabla.attach(&n, 0, fila.get(), 1, 1);
            tabla.attach(&v, 1, fila.get(), 1, 1);
            fila.set(fila.get() + 1);
            v
        };

        let consulta = "standard::*,time::modified,unix::mode,owner::user,owner::group,trash::orig-path";
        if let [archivo] = archivos.as_slice() {
            titulo.set_text(&nombre_de(archivo));
            if let Ok(info) = archivo.query_info(consulta, gio::FileQueryInfoFlags::NONE, gio::Cancellable::NONE) {
                if let Some(i) = info.icon() {
                    icono.set_from_gicon(&i);
                }
                if let Some(tipo) = info.content_type() {
                    dato("Tipo", &gio::content_type_get_description(&tipo));
                }
                if let Some(original) = info.attribute_byte_string("trash::orig-path") {
                    dato("Estaba en", &original);
                } else if let Some(padre) = archivo.parent() {
                    let donde = padre.path().map(|p| p.to_string_lossy().into_owned()).unwrap_or_else(|| padre.uri().to_string());
                    dato("Ubicación", &donde);
                }
                if info.is_symlink()
                    && let Some(destino) = info.symlink_target()
                {
                    dato("Enlaza a", &destino.to_string_lossy());
                }
                let cuando = fecha(&info);
                if !cuando.is_empty() {
                    dato("Modificado", &cuando);
                }
                if info.has_attribute("unix::mode") {
                    let modo = info.attribute_uint32("unix::mode");
                    let letras: String = (0..9)
                        .map(|i| if modo & (0o400 >> i) != 0 { ['r', 'w', 'x'][i % 3] } else { '-' })
                        .collect();
                    let dueno = info.attribute_string("owner::user").unwrap_or_default();
                    let grupo = info.attribute_string("owner::group").unwrap_or_default();
                    dato("Permisos", &format!("{letras}  ({:03o})", modo & 0o777));
                    if !dueno.is_empty() {
                        dato("Dueño", &format!("{dueno} : {grupo}"));
                    }
                }
            }
        } else {
            titulo.set_text(&format!("{} elementos", archivos.len()));
            icono.set_icon_name(Some("document-multiple"));
        }

        // El tamaño de una carpeta hay que sumarlo: se calcula aparte y se va viendo.
        let tam = dato("Tamaño", "Calculando…");
        let cancelar = gio::Cancellable::new();
        ventana.connect_close_request({
            let cancelar = cancelar.clone();
            move |_| {
                cancelar.cancel();
                glib::Propagation::Proceed
            }
        });
        let (tx, rx) = async_channel::unbounded::<(u64, u64, bool)>();
        std::thread::spawn(move || {
            fn sumar(f: &gio::File, c: &gio::Cancellable, cuenta: &mut (u64, u64), tx: &async_channel::Sender<(u64, u64, bool)>, raiz: bool) {
                if c.is_cancelled() {
                    return;
                }
                let Ok(info) = f.query_info("standard::type,standard::size", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, Some(c)) else {
                    return;
                };
                if info.file_type() == gio::FileType::Directory {
                    if let Ok(hijos) = f.enumerate_children("standard::name", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, Some(c)) {
                        for h in hijos.flatten() {
                            sumar(&f.child(h.name()), c, cuenta, tx, false);
                        }
                    }
                    if !raiz {
                        cuenta.1 += 1;
                    }
                } else {
                    cuenta.0 += info.size().max(0) as u64;
                    cuenta.1 += 1;
                }
                if cuenta.1 % 500 == 0 {
                    let _ = tx.send_blocking((cuenta.0, cuenta.1, false));
                }
            }
            let mut cuenta = (0u64, 0u64);
            let varios = archivos.len() > 1;
            for f in &archivos {
                sumar(f, &cancelar, &mut cuenta, &tx, !varios);
            }
            let _ = tx.send_blocking((cuenta.0, cuenta.1, true));
        });
        glib::spawn_future_local({
            let tam = tam.downgrade();
            async move {
                while let Ok((bytes, elementos, fin)) = rx.recv().await {
                    let Some(tam) = tam.upgrade() else { return };
                    let texto = match elementos {
                        0 | 1 => glib::format_size(bytes).to_string(),
                        n => format!("{} · {n} elementos", glib::format_size(bytes)),
                    };
                    tam.set_text(&if fin { texto } else { format!("{texto}…") });
                }
            }
        });

        let cerrar = gtk::Button::with_label("Cerrar");
        cerrar.add_css_class("ajustes-boton");
        cerrar.set_halign(gtk::Align::End);
        cerrar.connect_clicked({
            let ventana = ventana.downgrade();
            move |_| {
                if let Some(v) = ventana.upgrade() {
                    v.close();
                }
            }
        });
        caja.append(&cerrar);
        let teclas = gtk::EventControllerKey::new();
        teclas.connect_key_pressed({
            let ventana = ventana.downgrade();
            move |_, tecla, _, _| {
                if tecla == gdk::Key::Escape
                    && let Some(v) = ventana.upgrade()
                {
                    v.close();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        ventana.add_controller(teclas);
        ventana.present();
    }
}

/// El nombre; en los resultados de una búsqueda, con la subcarpeta delante.
fn con_ubicacion(info: &gio::FileInfo) -> String {
    match info.attribute_string(DONDE).filter(|d| !d.is_empty()) {
        Some(donde) => format!("{donde}/{}", info.display_name()),
        None => info.display_name().to_string(),
    }
}

/// Atenúa lo que está «cortado» a la espera de pegarse.
fn marcar_corte(caja: &gtk::Widget, info: &gio::FileInfo) {
    let cortado = archivo_de(info)
        .is_some_and(|f| CORTE.with(|c| c.borrow().contains(&f.uri().to_string())));
    clase(caja, "cortado", cortado);
}

/// Lo que se ofrece al copiar o arrastrar archivos. Con archivos de este
/// disco, la lista de GTK tal cual. Si alguno no lo es (otro equipo por SFTP,
/// un móvil…), solo `text/uri-list`: GTK ofrecería además el portal de
/// transferencia, que solo admite archivos locales; al fallar, la otra
/// ventana recibía «nada en el portapapeles» y soltar no hacía nada
/// (2026-11-26). `text/uri-list` la lee GTK como lista de archivos igual.
fn proveedor_archivos(archivos: &[gio::File]) -> gdk::ContentProvider {
    if archivos.iter().all(|f| f.path().is_some()) {
        return gdk::ContentProvider::for_value(&gdk::FileList::from_array(archivos).to_value());
    }
    let mut lista = String::new();
    for f in archivos {
        lista.push_str(&f.uri());
        lista.push_str("\r\n");
    }
    gdk::ContentProvider::for_bytes("text/uri-list", &glib::Bytes::from_owned(lista.into_bytes()))
}
