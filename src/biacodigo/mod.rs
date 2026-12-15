//! `lumen biacodigo [CARPETA|ARCHIVO…]`: el editor de proyectos de Lumen.
//!
//! Una ventana por proyecto (una carpeta; si es un repositorio git, su raíz).
//! A la izquierda el árbol de archivos, en el centro las pestañas con el
//! mismo editor que `lumen texto` (`crate::documento`), y la paleta de la
//! terminal para abrir archivos (Ctrl+P) y para todas las acciones
//! (Ctrl+Mayús+P). Cada proyecto recuerda sus pestañas y dónde estaba el
//! cursor.

mod abajo;
mod arbol;
mod buscar;
mod division;
mod cambios;
mod completar;
mod diferencias;
mod git;
mod margen;
mod lateral;
mod lenguaje;
mod lsp;
mod problemas;
mod recetas;
mod nuevo;
mod proyecto;
mod simbolos;
mod tareas;

use crate::barra::{boton_icono, clase};
use crate::dialogo::{self, Tono};
use crate::documento::{self, Busqueda, Documento, GRANDE, Prefs, SelectorLenguaje};
use crate::menu::Menu;
use crate::terminal::paleta::{Elemento, Paleta};
use arbol::Arbol;
use division::{Lugar, Segunda};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use proyecto::{Abierto, Sesion};
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

const NOMBRE: &str = "Código de Lumen";

// ── Preferencias ────────────────────────────────────────────────────────────

fn ruta_prefs() -> PathBuf {
    glib::user_config_dir().join("lumen").join("biacodigo.conf")
}

/// En código las líneas largas no se parten (como en cualquier editor de código).
fn prefs_base() -> Prefs {
    Prefs { ajuste: false, ..Prefs::default() }
}

thread_local! {
    static PREFS: RefCell<Prefs> = RefCell::new(Prefs::leer(&ruta_prefs(), prefs_base()));
    static VENTANAS: RefCell<Vec<Weak<Ventana>>> = const { RefCell::new(Vec::new()) };
}

fn prefs() -> Prefs {
    PREFS.with(|p| p.borrow().clone())
}

fn ventanas() -> Vec<Rc<Ventana>> {
    VENTANAS.with(|v| v.borrow().iter().filter_map(Weak::upgrade).collect())
}

fn cambiar_prefs(f: impl FnOnce(&mut Prefs)) {
    PREFS.with(|p| f(&mut p.borrow_mut()));
    let p = prefs();
    p.guardar(&ruta_prefs());
    documento::poner_letra(p.zoom);
    for v in ventanas() {
        for t in v.pestanas.borrow().iter() {
            t.doc.aplicar_prefs(&p);
        }
        documento::aplicar_prefs_vista(&v.segunda.vista, &p);
        // Las terminales de abajo, con la misma letra que el editor.
        for t in v.abajo.terminales.borrow().iter() {
            t.panel.estado.zoom(p.zoom);
        }
    }
}

/// El tema (el mismo que la terminal): esquema del editor y barras.
fn poner_tema(id: &str) {
    crate::terminal::colores::poner_tema(id);
    recolorear();
}

/// Tras cambiar el tema (aquí o en la terminal): los editores, con su esquema.
fn recolorear() {
    for v in ventanas() {
        for t in v.pestanas.borrow().iter() {
            t.doc.poner_esquema(None);
        }
    }
}

// ── Programa ────────────────────────────────────────────────────────────────

pub fn ejecutar(args: &[String]) -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("dev.lumen.BIAcodigo")
        // CAN_OVERRIDE_APP_ID: para probarlo aparte (`--gapplication-app-id=…`)
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE | gio::ApplicationFlags::CAN_OVERRIDE_APP_ID)
        .build();
    app.connect_startup(|_| {
        crate::estilo();
        documento::instalar_letra();
        cambios::instalar_icono();
        documento::poner_letra(prefs().zoom);
        // El tema de la terminal, también aquí (y si se cambia allí, cambia aquí).
        crate::terminal::colores::aplicar_css();
        crate::terminal::colores::vigilar_tema();
        crate::terminal::colores::al_cambiar_tema(recolorear);
        // Ctrl+clic en «src/main.rs:4:20» en una terminal de abajo: aquí mismo.
        crate::terminal::lienzo::al_abrir_lugar(|ruta, l, c| {
            let todas = ventanas();
            let v = todas.iter().find(|v| v.raiz().is_some_and(|r| ruta.starts_with(r))).or(todas.last()).cloned();
            if let Some(v) = v {
                v.abrir(ruta.to_path_buf(), Some((l, c)));
                v.win.present();
            }
        });
    });
    app.connect_command_line(|app, orden| {
        let rutas: Vec<(PathBuf, Option<(i32, i32)>)> = orden
            .arguments()
            .iter()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .filter(|a| !a.starts_with('-'))
            .filter_map(|a| {
                let (ruta, pos) = separar_posicion(&a, orden.cwd().as_deref());
                orden.create_file_for_arg(&ruta).path().map(|r| (r, pos))
            })
            .collect();
        let nueva = orden.arguments().iter().any(|a| a == "--ventana");
        if rutas.is_empty() {
            let ultima = if nueva { None } else { ventanas().pop() };
            ultima.unwrap_or_else(|| Ventana::nueva(app)).win.present();
            return 0.into();
        }
        for (ruta, pos) in rutas {
            let raiz = proyecto::raiz_de(&ruta);
            let v = ventana_de(app, &raiz, nueva);
            if ruta.is_file() || !ruta.exists() {
                v.abrir(ruta, pos);
            }
            v.win.present();
        }
        0.into()
    });
    let mut todos = vec!["lumen-biacodigo".to_string()];
    todos.extend_from_slice(args);
    app.run_with_args(&todos)
}

/// «src/main.rs:4:20» → («src/main.rs», línea 4, columna 20), si el archivo
/// con ese nombre tal cual no existe y sin el final sí.
fn separar_posicion(arg: &str, cwd: Option<&Path>) -> (String, Option<(i32, i32)>) {
    let existe = |r: &str| {
        let p = Path::new(r);
        if p.is_absolute() { p.exists() } else { cwd.map_or(p.exists(), |c| c.join(p).exists()) }
    };
    if existe(arg) {
        return (arg.to_string(), None);
    }
    let partes: Vec<&str> = arg.rsplitn(3, ':').collect();
    let n = |s: &str| s.parse::<i32>().ok();
    match partes.as_slice() {
        [c, l, r] if n(c).is_some() && n(l).is_some() && existe(r) => (r.to_string(), Some((n(l).unwrap(), n(c).unwrap()))),
        [l, r, ..] if n(l).is_some() => {
            let resto = arg.rsplit_once(':').map(|x| x.0).unwrap_or(r);
            if existe(resto) { (resto.to_string(), Some((n(l).unwrap(), 1))) } else { (arg.to_string(), None) }
        }
        _ => (arg.to_string(), None),
    }
}

/// La ventana del proyecto `raiz`: la que ya lo tenga abierto, una sin
/// proyecto, o una nueva.
fn ventana_de(app: &gtk::Application, raiz: &Path, nueva: bool) -> Rc<Ventana> {
    if !nueva {
        let todas = ventanas();
        if let Some(v) = todas.iter().find(|v| v.raiz().as_deref() == Some(raiz)) {
            return v.clone();
        }
        if let Some(v) = todas.iter().find(|v| v.raiz().is_none()) {
            v.abrir_proyecto(raiz);
            return v.clone();
        }
    }
    let v = Ventana::nueva(app);
    v.abrir_proyecto(raiz);
    v
}

// ── Pestaña ─────────────────────────────────────────────────────────────────

struct Pestana {
    doc: Rc<Documento>,
    ficha: gtk::Box,
    boton: gtk::ToggleButton,
    titulo: gtk::Label,
    /// Lo que cambió desde el último commit (ver margen.rs).
    margen: Rc<margen::Margen>,
    /// El servidor del lenguaje (ver lenguaje.rs) y sus piezas en la vista.
    lsp: lenguaje::DocLsp,
    proveedores: RefCell<Option<(completar::Completar, completar::Ayuda)>>,
}

// ── Ventana ─────────────────────────────────────────────────────────────────

struct Ventana {
    win: gtk::ApplicationWindow,
    /// Carpeta raíz del proyecto (ninguna: pantalla de inicio).
    proyecto: RefCell<Option<PathBuf>>,
    /// Archivos del proyecto (relativos), para Ctrl+P.
    archivos: RefCell<Vec<String>>,
    /// Lo último abierto primero (rutas absolutas), para Ctrl+P.
    usados: RefCell<Vec<PathBuf>>,
    arbol: RefCell<Option<Rc<Arbol>>>,
    /// Barra lateral: Archivos, Buscar, Esquema (ver lateral.rs).
    lateral: gtk::Box,
    pila_lateral: gtk::Stack,
    botones_lateral: Vec<gtk::ToggleButton>,
    buscador: RefCell<Option<Rc<buscar::PanelBuscar>>>,
    esquema: Rc<simbolos::PanelEsquema>,
    vuelta_esquema: Cell<u64>,
    /// Ctrl+T: se calcula la primera vez y se tira al guardar.
    simbolos_proyecto: RefCell<Option<Rc<Vec<simbolos::Simbolo>>>>,
    /// Historial de saltos (ver division.rs).
    atras: RefCell<Vec<Lugar>>,
    adelante: RefCell<Vec<Lugar>>,
    /// Editor dividido: la pila de pestañas | la segunda vista.
    division: gtk::Paned,
    segunda: Segunda,
    /// El último «reemplazar en el proyecto» en disco: (ruta, antes, escrito).
    deshacer: RefCell<Vec<(PathBuf, String, String)>>,
    /// Panel de abajo: terminales, problemas (ver abajo.rs).
    abajo: Rc<abajo::Abajo>,
    /// Editor | panel de abajo.
    vertical: gtk::Paned,
    ultima_tarea: RefCell<Option<String>>,
    lado: gtk::Paned,
    b_lateral: gtk::ToggleButton,
    nombre_proyecto: gtk::Label,
    fichas: gtk::Box,
    pila: gtk::Stack,
    inicio: gtk::Box,
    pestanas: RefCell<Vec<Rc<Pestana>>>,
    actual: RefCell<Option<Rc<Pestana>>>,
    busqueda: Rc<Busqueda>,
    paleta: Rc<Paleta>,
    // Pie
    pos: gtk::Label,
    lenguaje_pie: Rc<SelectorLenguaje>,
    aviso: gtk::Label,
    fuera: gtk::Box,
    mirando_fuera: Cell<bool>,
    // Git (ver cambios.rs): el estado (`None`: no es un repositorio).
    git: RefCell<Option<git::Estado>>,
    cambios: Rc<cambios::PanelCambios>,
    diferencias: Rc<diferencias::VistaDiff>,
    vuelta_git: Cell<u64>,
    vigias_git: RefCell<Vec<gio::FileMonitor>>,
    b_rama: gtk::Button,
    rama: gtk::Label,
    autoria: gtk::Label,
    /// Ayuda del lenguaje (LSP).
    lenguaje: Rc<lenguaje::Lenguaje>,
}

impl Ventana {
    fn nueva(app: &gtk::Application) -> Rc<Self> {
        let win = gtk::ApplicationWindow::new(app);
        win.set_title(Some(NOMBRE));
        win.set_default_size(1200, 780);
        win.add_css_class("archivos");
        win.add_css_class("texto");
        win.add_css_class("biacodigo");

        // ── Barra superior ──
        let b_lateral = gtk::ToggleButton::new();
        b_lateral.set_icon_name("sidebar-show-symbolic");
        b_lateral.set_tooltip_text(Some("Barra lateral (Ctrl+B)"));
        b_lateral.add_css_class("plano");
        b_lateral.set_active(true);
        let nombre_proyecto = gtk::Label::new(Some(NOMBRE));
        nombre_proyecto.add_css_class("biacodigo-proyecto");
        nombre_proyecto.set_ellipsize(pango::EllipsizeMode::End);
        nombre_proyecto.set_max_width_chars(22);
        let b_proyecto = gtk::Button::new();
        b_proyecto.set_child(Some(&nombre_proyecto));
        b_proyecto.add_css_class("plano");
        b_proyecto.set_tooltip_text(Some("Proyectos recientes"));
        let fichas = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        fichas.set_hexpand(true);
        let rollo_fichas = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .hexpand(true)
            .child(&fichas)
            .build();
        let b_rapido = boton_icono("system-search-symbolic", "Abrir un archivo del proyecto (Ctrl+P)");
        let b_guardar = boton_icono("document-save-symbolic", "Guardar (Ctrl+S)");
        let b_menu = boton_icono("open-menu-symbolic", "Todas las acciones (Ctrl+Mayús+P)");
        let superior = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        superior.add_css_class("archivos-superior");
        superior.add_css_class("texto-superior");
        superior.append(&b_lateral);
        superior.append(&b_proyecto);
        superior.append(&rollo_fichas);
        superior.append(&b_rapido);
        superior.append(&b_guardar);
        superior.append(&b_menu);

        // ── Centro: documentos (o inicio) + barras de buscar ──
        let pila = gtk::Stack::new();
        pila.set_vexpand(true);
        pila.set_hexpand(true);
        let inicio = gtk::Box::new(gtk::Orientation::Vertical, 0);
        pila.add_named(&inicio, Some("inicio"));
        pila.add_named(&pagina_vacia(), Some("vacio"));

        let aviso = gtk::Label::new(None);
        aviso.set_halign(gtk::Align::Start);
        aviso.set_hexpand(true);
        aviso.set_ellipsize(pango::EllipsizeMode::Middle);
        let b_recargar = gtk::Button::with_label("Recargar");
        let b_mantener = gtk::Button::with_label("Mantener lo mío");
        for b in [&b_recargar, &b_mantener] {
            b.add_css_class("ajustes-boton");
        }
        let fuera = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        fuera.append(&b_recargar);
        fuera.append(&b_mantener);
        fuera.set_visible(false);
        let pos = gtk::Label::new(None);
        pos.add_css_class("cifra");
        let autoria = gtk::Label::new(None);
        autoria.set_ellipsize(pango::EllipsizeMode::End);
        autoria.set_max_width_chars(48);
        autoria.add_css_class("biacodigo-autoria");
        let rama = gtk::Label::new(None);
        rama.set_ellipsize(pango::EllipsizeMode::End);
        rama.set_max_width_chars(28);
        let dentro_rama = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        dentro_rama.append(&gtk::Image::from_icon_name(cambios::ICONO_RAMA));
        dentro_rama.append(&rama);
        let b_rama = gtk::Button::new();
        b_rama.set_child(Some(&dentro_rama));
        b_rama.add_css_class("plano");
        b_rama.add_css_class("biacodigo-rama");
        b_rama.set_visible(false);

        let enlace: Rc<RefCell<Weak<Ventana>>> = Rc::new(RefCell::new(Weak::new()));
        let doc_actual = {
            let e = enlace.clone();
            move || e.borrow().upgrade().and_then(|v| v.actual.borrow().as_ref().map(|p| p.doc.clone()))
        };
        let busqueda = Busqueda::nueva(doc_actual.clone(), {
            let aviso = aviso.clone();
            move |t| aviso.set_text(t)
        });
        let lenguaje = SelectorLenguaje::nuevo(doc_actual);

        let segunda = Segunda::nueva();
        let division = gtk::Paned::new(gtk::Orientation::Horizontal);
        division.set_start_child(Some(&pila));
        division.set_end_child(Some(&segunda.caja));
        division.set_shrink_start_child(false);
        division.set_shrink_end_child(false);
        division.set_vexpand(true);
        let centro = gtk::Box::new(gtk::Orientation::Vertical, 0);
        centro.append(&division);
        centro.append(&busqueda.caja);
        let (caja_lateral, pila_lateral, botones_lateral) = lateral::construir();

        let derecha = gtk::Paned::new(gtk::Orientation::Horizontal);
        derecha.set_start_child(Some(&centro));
        derecha.set_resize_end_child(false);
        derecha.set_shrink_start_child(false);
        derecha.set_shrink_end_child(false);
        derecha.set_hexpand(true);
        let lado = gtk::Paned::new(gtk::Orientation::Horizontal);
        lado.set_end_child(Some(&derecha));
        lado.set_resize_start_child(false);
        lado.set_shrink_start_child(false);
        lado.set_shrink_end_child(false);
        lado.set_position(260);
        lado.set_vexpand(true);

        let abajo = abajo::Abajo::nuevo();
        let vertical = gtk::Paned::new(gtk::Orientation::Vertical);
        vertical.set_start_child(Some(&lado));
        vertical.set_end_child(Some(&abajo.raiz));
        vertical.set_resize_end_child(false);
        vertical.set_shrink_start_child(false);
        vertical.set_shrink_end_child(false);
        vertical.set_vexpand(true);
        let paleta = Paleta::nueva();
        let capas = gtk::Overlay::new();
        capas.set_child(Some(&vertical));
        capas.add_overlay(&paleta.raiz);
        capas.set_vexpand(true);

        let pie = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        pie.add_css_class("archivos-pie");
        pie.append(&aviso);
        pie.append(&fuera);
        let ayuda_lenguaje = lenguaje::Lenguaje::nuevo();
        pie.append(&ayuda_lenguaje.etiqueta);
        pie.append(&autoria);
        pie.append(&b_rama);
        pie.append(&lenguaje.desplegable);
        pie.append(&pos);

        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        col.append(&superior);
        col.append(&capas);
        col.append(&pie);
        win.set_child(Some(&col));

        let v = Rc::new(Self {
            win,
            proyecto: RefCell::new(None),
            archivos: RefCell::default(),
            usados: RefCell::default(),
            arbol: RefCell::new(None),
            lateral: caja_lateral,
            pila_lateral,
            botones_lateral,
            buscador: RefCell::new(None),
            esquema: simbolos::PanelEsquema::nuevo(),
            vuelta_esquema: Cell::new(0),
            simbolos_proyecto: RefCell::new(None),
            atras: RefCell::default(),
            adelante: RefCell::default(),
            division,
            segunda,
            deshacer: RefCell::default(),
            abajo,
            vertical,
            ultima_tarea: RefCell::new(None),
            lado,
            b_lateral,
            nombre_proyecto,
            fichas,
            pila,
            inicio,
            pestanas: RefCell::default(),
            actual: RefCell::default(),
            busqueda,
            paleta,
            pos,
            lenguaje_pie: lenguaje,
            aviso,
            fuera,
            mirando_fuera: Cell::new(false),
            git: RefCell::new(None),
            cambios: cambios::PanelCambios::nuevo(),
            diferencias: diferencias::VistaDiff::nueva(),
            vuelta_git: Cell::new(0),
            vigias_git: RefCell::default(),
            b_rama,
            rama,
            autoria,
            lenguaje: ayuda_lenguaje,
        });
        *enlace.borrow_mut() = Rc::downgrade(&v);
        v.conectar_lateral();
        v.conectar_segunda();
        v.conectar_abajo();
        v.conectar_git();
        VENTANAS.with(|l| {
            let mut l = l.borrow_mut();
            l.retain(|w| w.strong_count() > 0);
            l.push(Rc::downgrade(&v));
        });
        v.win.connect_destroy({
            let v = v.clone();
            move |_| {
                v.pestanas.borrow_mut().clear();
                v.actual.borrow_mut().take();
                v.arbol.borrow_mut().take();
                v.buscador.borrow_mut().take();
                v.segunda.doc.borrow_mut().take();
                v.vigias_git.borrow_mut().clear();
                v.lenguaje.apagar_todo();
            }
        });
        *v.paleta.al_cerrar.borrow_mut() = Some({
            let w = Rc::downgrade(&v);
            Rc::new(move || {
                if let Some(v) = w.upgrade()
                    && let Some(p) = v.actual.borrow().as_ref()
                {
                    p.doc.vista.grab_focus();
                }
            })
        });

        let conectar = |b: &gtk::Button, f: fn(&Rc<Ventana>)| {
            let w = Rc::downgrade(&v);
            b.connect_clicked(move |_| {
                if let Some(v) = w.upgrade() {
                    f(&v);
                }
            });
        };
        conectar(&b_rapido, |v| v.rapido());
        conectar(&b_guardar, |v| v.guardar(false));
        conectar(&b_menu, |v| v.ordenes());
        conectar(&b_recargar, |v| v.resolver_fuera(true));
        conectar(&b_mantener, |v| v.resolver_fuera(false));
        b_proyecto.connect_clicked({
            let w = Rc::downgrade(&v);
            move |b| {
                if let Some(v) = w.upgrade() {
                    v.menu_recientes(b);
                }
            }
        });
        v.b_lateral.connect_toggled({
            let w = Rc::downgrade(&v);
            move |b| {
                if let Some(v) = w.upgrade() {
                    v.poner_lateral(b.is_active());
                }
            }
        });
        v.win.connect_is_active_notify({
            let w = Rc::downgrade(&v);
            move |win| {
                if let Some(v) = w.upgrade()
                    && win.is_active()
                {
                    v.mirar_fuera();
                }
            }
        });

        // ── Teclado ──
        let teclas = gtk::EventControllerKey::new();
        teclas.set_propagation_phase(gtk::PropagationPhase::Capture);
        teclas.connect_key_pressed({
            let w = Rc::downgrade(&v);
            move |_, tecla, _, mods| {
                let Some(v) = w.upgrade() else { return glib::Propagation::Proceed };
                let ctrl = mods.contains(gdk::ModifierType::CONTROL_MASK);
                let mayus = mods.contains(gdk::ModifierType::SHIFT_MASK);
                let alt = mods.contains(gdk::ModifierType::ALT_MASK);
                // En minúsculas: GTK llama «Left», «Escape», «Page_Down»… a las teclas.
                let nombre = tecla.to_lower().name().map(|n| n.to_lowercase()).unwrap_or_default();
                // Con la paleta abierta, las teclas son suyas (salvo reabrirla).
                if v.paleta.abierta() && !(ctrl && matches!(nombre.as_str(), "p")) {
                    return glib::Propagation::Proceed;
                }
                // Ctrl+? (y F1 fuera de las terminales): la ayuda de atajos.
                if crate::atajos::es_ayuda(tecla, mods, v.terminal_con_foco().is_none()) {
                    crate::atajos::mostrar(&v.win, "biacodigo");
                    return glib::Propagation::Stop;
                }
                // Lo de todas partes, también con el foco en una terminal de abajo.
                match (ctrl, mayus, alt, nombre.as_str()) {
                    (true, false, false, "j") | (true, false, false, "ntilde") => {
                        v.alternar_abajo();
                        return glib::Propagation::Stop;
                    }
                    (true, true, false, "b") => {
                        v.menu_tareas();
                        return glib::Propagation::Stop;
                    }
                    (false, false, false, "f5") => {
                        v.repetir_tarea();
                        return glib::Propagation::Stop;
                    }
                    (false, _, false, "f8") => {
                        v.ir_problema(!mayus);
                        return glib::Propagation::Stop;
                    }
                    // También desde la terminal (en bash, Ctrl+Q casi no se usa).
                    (true, false, false, "q") => {
                        v.win.close();
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
                // En una terminal de abajo, Ctrl+letra es de bash (Ctrl+W borra
                // una palabra, Ctrl+R busca…): solo se quedan los atajos con Mayús.
                if let Some(t) = v.terminal_con_foco() {
                    match (ctrl, mayus, alt, nombre.as_str()) {
                        (true, true, false, "c") => t.panel.copiar(),
                        (true, true, false, "v") => t.panel.pegar(),
                        (true, true, false, "p") => v.ordenes(),
                        (true, true, false, "f") => v.mostrar_lateral("buscar"),
                        (true, true, false, "e") => v.mostrar_lateral("archivos"),
                        (true, true, false, "g") => v.mostrar_lateral("cambios"),
                        (true, true, false, "r") => v.menu_recetas(),
                        _ => return glib::Propagation::Proceed,
                    }
                    return glib::Propagation::Stop;
                }
                // Escape en la vista de diferencias: de vuelta al editor.
                if v.diff_visible() && !ctrl && !alt && nombre == "escape" {
                    v.cerrar_diff();
                    return glib::Propagation::Stop;
                }
                if !alt && v.busqueda.tecla(ctrl, mayus, &nombre) {
                    return glib::Propagation::Stop;
                }
                match (ctrl, mayus, alt, nombre.as_str()) {
                    (true, false, false, "p") => v.rapido(),
                    (true, true, false, "p") => v.ordenes(),
                    (true, false, false, "o") => v.elegir_archivo(),
                    (true, false, false, "n") => {
                        v.pestana(None);
                    }
                    (true, false, false, "s") => v.guardar(false),
                    (true, true, false, "s") => v.guardar(true),
                    (true, false, true, "s") => v.guardar_todo(),
                    (true, false, false, "w") => v.cerrar_actual(),
                    (true, false, false, "q") => v.win.close(),
                    (true, false, false, "b") => v.b_lateral.set_active(!v.b_lateral.is_active()),
                    (true, true, false, "f") => v.mostrar_lateral("buscar"),
                    (true, true, false, "e") => v.mostrar_lateral("archivos"),
                    (true, true, false, "g") => v.mostrar_lateral("cambios"),
                    (true, true, false, "r") => v.menu_recetas(),
                    (true, true, false, "n") => v.proyecto_nuevo(),
                    (false, _, true, "f5") => v.ir_cambio(!mayus),
                    (false, false, false, "f12") => v.ir_definicion(),
                    (false, true, false, "f12") => v.referencias(),
                    (false, false, false, "f2") => v.renombrar_simbolo(),
                    (true, true, false, "i") => v.formatear_actual(),
                    (true, true, false, "o") => v.simbolos_archivo(),
                    (true, false, false, "t") => v.simbolos_proyecto(),
                    (true, true, false, "d") => v.dividir(),
                    (false, false, true, "left") => v.ir_atras(),
                    (false, false, true, "right") => v.ir_adelante(),
                    (true, false, false, "plus") | (true, false, false, "equal") | (true, false, false, "kp_add") => {
                        cambiar_prefs(|p| p.zoom = (p.zoom + 0.1).min(3.0))
                    }
                    (true, false, false, "minus") | (true, false, false, "kp_subtract") => {
                        cambiar_prefs(|p| p.zoom = (p.zoom - 0.1).max(0.5))
                    }
                    (true, false, false, "0") => cambiar_prefs(|p| p.zoom = 1.0),
                    (true, false, false, "page_down") | (true, false, false, "tab") => v.vecina(1),
                    (true, false, false, "page_up") | (true, true, false, "iso_left_tab") | (true, true, false, "tab") => {
                        v.vecina(-1)
                    }
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        });
        v.win.add_controller(teclas);

        // Los botones de atrás y adelante del ratón.
        let botones = gtk::GestureClick::builder().button(0).build();
        botones.set_propagation_phase(gtk::PropagationPhase::Capture);
        botones.connect_pressed({
            let w = Rc::downgrade(&v);
            move |g, _, _, _| {
                let Some(v) = w.upgrade() else { return };
                match g.current_button() {
                    8 => v.ir_atras(),
                    9 => v.ir_adelante(),
                    _ => return,
                }
                g.set_state(gtk::EventSequenceState::Claimed);
            }
        });
        v.win.add_controller(botones);

        // Soltar archivos: se abren; una carpeta abre su proyecto.
        let soltar = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        soltar.connect_drop({
            let w = Rc::downgrade(&v);
            move |_, valor, _, _| {
                let (Some(v), Ok(lista)) = (w.upgrade(), valor.get::<gdk::FileList>()) else { return false };
                for f in lista.files() {
                    let Some(r) = f.path() else { continue };
                    if r.is_dir() {
                        v.abrir_proyecto_aqui_o_aparte(&r);
                    } else {
                        v.abrir(r, None);
                    }
                }
                true
            }
        });
        v.win.add_controller(soltar);

        v.win.connect_close_request({
            let w = Rc::downgrade(&v);
            move |_| {
                let Some(v) = w.upgrade() else { return glib::Propagation::Proceed };
                v.guardar_sesion();
                let sucias: Vec<Rc<Pestana>> =
                    v.pestanas.borrow().iter().filter(|p| p.doc.buf.is_modified()).cloned().collect();
                let en_marcha = v.hay_programas_abajo();
                if sucias.is_empty() && !en_marcha {
                    return glib::Propagation::Proceed;
                }
                glib::spawn_future_local(async move {
                    if en_marcha {
                        let (r, _) = dialogo::preguntar(
                            &v.win,
                            "¿Cerrar Código de Lumen?",
                            "Hay un programa en marcha en la terminal de abajo y se cortará.",
                            &[("Cancelar", Tono::Normal), ("Cerrar", Tono::Peligro)],
                            None,
                        )
                        .await;
                        if r != Some(1) {
                            return;
                        }
                    }
                    for p in sucias {
                        v.mostrar(&p);
                        if !v.preguntar_guardar(&p).await {
                            return;
                        }
                    }
                    v.win.destroy();
                });
                glib::Propagation::Stop
            }
        });

        v.pintar_inicio();
        v.pintar_pagina();
        v.win.present();
        v
    }

    fn raiz(&self) -> Option<PathBuf> {
        self.proyecto.borrow().clone()
    }

    fn avisar(&self, t: &str) {
        self.aviso.remove_css_class("aviso");
        self.aviso.set_text(t);
        // Si no cabe en el pie, entero al pasar el ratón.
        self.aviso.set_tooltip_text((!t.is_empty()).then_some(t));
    }

    // ── Proyecto ──

    fn abrir_proyecto(self: &Rc<Self>, raiz: &Path) {
        if self.raiz().as_deref() == Some(raiz) {
            return;
        }
        *self.proyecto.borrow_mut() = Some(raiz.to_path_buf());
        proyecto::apuntar_reciente(raiz);
        let nombre = raiz.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| raiz.display().to_string());
        self.nombre_proyecto.set_text(&nombre);
        self.nombre_proyecto.set_tooltip_text(Some(&crate::terminal::situacion::ruta_bonita(&raiz.to_string_lossy())));

        let arbol = Arbol::nuevo(raiz, &self.win);
        {
            let mut av = arbol.avisos.borrow_mut();
            let w = Rc::downgrade(self);
            av.abrir = Some(Rc::new(move |r| {
                if let Some(v) = w.upgrade() {
                    v.abrir(r, None);
                }
            }));
            let w = Rc::downgrade(self);
            av.renombrado = Some(Rc::new(move |viejo, nuevo| {
                if let Some(v) = w.upgrade() {
                    v.renombrado(&viejo, &nuevo);
                }
            }));
            let w = Rc::downgrade(self);
            av.borrado = Some(Rc::new(move |_| {
                if let Some(v) = w.upgrade() {
                    v.mirar_fuera();
                }
            }));
            let w = Rc::downgrade(self);
            av.avisar = Some(Rc::new(move |t: &str| {
                if let Some(v) = w.upgrade() {
                    v.avisar(t);
                }
            }));
        }
        self.montar_lateral(raiz, &arbol.raiz);
        *self.arbol.borrow_mut() = Some(arbol);

        let sesion = Sesion::leer(raiz);
        self.lenguaje.apagado.set(!sesion.lsp);
        self.lado.set_position(sesion.ancho);
        self.b_lateral.set_active(sesion.lateral);
        self.poner_lateral(sesion.lateral);
        let mut abiertas = Vec::new();
        for a in &sesion.abiertos {
            let ruta = raiz.join(&a.ruta);
            if let Some(p) = self.abrir_ahora(&ruta) {
                p.doc.ir_a(a.linea, a.columna);
                abiertas.push(p);
            }
        }
        if let Some(p) = abiertas.get(sesion.actual.min(abiertas.len().saturating_sub(1))) {
            self.mostrar(p);
            // El cursor de la pestaña de delante, a la vista cuando ya tenga tamaño.
            let d = p.doc.clone();
            glib::idle_add_local_once(move || {
                let (l, c) = d.posicion();
                d.ir_a(l, c);
            });
        }
        self.abajo.problemas.poner_raiz(raiz);
        if sesion.abajo {
            self.poner_abajo(true);
            // Con la ventana ya con tamaño, el alto que tenía.
            let (vert, alto) = (self.vertical.clone(), sesion.alto);
            glib::idle_add_local_once(move || {
                let h = vert.height();
                if h > alto + 100 {
                    vert.set_position(h - alto);
                }
            });
        }
        self.refrescar_archivos();
        self.vigilar_git(raiz);
        self.refrescar_git_ya();
        self.pintar_pagina();
        self.pintar_titulo();
    }

    /// Una carpeta soltada o elegida: aquí si la ventana no tiene proyecto;
    /// si no, en su propia ventana.
    fn abrir_proyecto_aqui_o_aparte(self: &Rc<Self>, carpeta: &Path) {
        let raiz = proyecto::raiz_de(carpeta);
        if self.raiz().is_none() {
            self.abrir_proyecto(&raiz);
        } else if let Some(app) = self.win.application() {
            ventana_de(&app, &raiz, false).win.present();
        }
    }

    fn refrescar_archivos(self: &Rc<Self>) {
        let Some(raiz) = self.raiz() else { return };
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let lista = gio::spawn_blocking(move || proyecto::listar(&raiz)).await.unwrap_or_default();
            if let Some(v) = w.upgrade() {
                *v.archivos.borrow_mut() = lista;
            }
        });
    }

    fn guardar_sesion(&self) {
        let Some(raiz) = self.raiz() else { return };
        let lista = self.pestanas.borrow();
        let mut abiertos = Vec::new();
        let mut actual = 0;
        for p in lista.iter() {
            let Some(ruta) = p.doc.ruta() else { continue };
            if self.actual.borrow().as_ref().is_some_and(|a| Rc::ptr_eq(a, p)) {
                actual = abiertos.len();
            }
            let (linea, columna) = p.doc.posicion();
            abiertos.push(Abierto { ruta: proyecto::relativa(&raiz, &ruta), linea, columna });
        }
        let alto = if self.abajo.visible() { (self.vertical.height() - self.vertical.position()).max(80) } else { 260 };
        Sesion {
            abiertos,
            actual,
            lateral: self.b_lateral.is_active(),
            ancho: self.lado.position(),
            abajo: self.abajo.visible(),
            alto,
            lsp: !self.lenguaje.apagado.get(),
        }
        .guardar(&raiz);
    }

    fn poner_lateral(&self, si: bool) {
        if let Some(c) = self.lado.start_child() {
            c.set_visible(si);
        }
    }

    // ── Páginas ──

    /// Inicio (sin proyecto), «sin pestañas», o el documento actual.
    fn pintar_pagina(&self) {
        // Con pestañas, la pila ya enseña la suya (la pone `mostrar`); aquí
        // solo se sale del inicio o de «sin pestañas».
        let en_portada = matches!(self.pila.visible_child_name().as_deref(), Some("inicio") | Some("vacio"));
        if let Some(p) = self.actual.borrow().as_ref() {
            if en_portada {
                self.pila.set_visible_child(&p.doc.pagina);
            }
        } else if self.raiz().is_some() {
            self.pila.set_visible_child_name("vacio");
        } else {
            self.pila.set_visible_child_name("inicio");
        }
        let hay_proyecto = self.raiz().is_some();
        self.b_lateral.set_visible(hay_proyecto);
        self.lenguaje_pie.desplegable.set_visible(self.actual.borrow().is_some());
    }

    fn pintar_inicio(self: &Rc<Self>) {
        while let Some(h) = self.inicio.first_child() {
            self.inicio.remove(&h);
        }
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 10);
        caja.set_halign(gtk::Align::Center);
        caja.set_valign(gtk::Align::Center);
        caja.set_size_request(420, -1);
        caja.add_css_class("biacodigo-inicio");
        let titulo = gtk::Label::new(Some(NOMBRE));
        titulo.add_css_class("biacodigo-inicio-titulo");
        let sub = gtk::Label::new(Some("Empieza un proyecto nuevo o abre uno que ya tengas."));
        sub.add_css_class("tenue");
        caja.append(&titulo);
        caja.append(&sub);
        let botones = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        botones.set_halign(gtk::Align::Center);
        botones.set_margin_top(10);
        let b_nuevo = gtk::Button::with_label("Proyecto nuevo…");
        b_nuevo.add_css_class("ajustes-boton");
        b_nuevo.add_css_class("destacado");
        b_nuevo.set_tooltip_text(Some("Empezar de cero en Python, Rust, C o C++ (Ctrl+Mayús+N)"));
        let b_carpeta = gtk::Button::with_label("Abrir carpeta…");
        b_carpeta.add_css_class("ajustes-boton");
        let b_archivo = gtk::Button::with_label("Abrir archivo…");
        b_archivo.add_css_class("ajustes-boton");
        botones.append(&b_nuevo);
        botones.append(&b_carpeta);
        botones.append(&b_archivo);
        caja.append(&botones);
        let w = Rc::downgrade(self);
        b_nuevo.connect_clicked(move |_| {
            if let Some(v) = w.upgrade() {
                v.proyecto_nuevo();
            }
        });
        let w = Rc::downgrade(self);
        b_carpeta.connect_clicked(move |_| {
            if let Some(v) = w.upgrade() {
                v.elegir_carpeta();
            }
        });
        let w = Rc::downgrade(self);
        b_archivo.connect_clicked(move |_| {
            if let Some(v) = w.upgrade() {
                v.elegir_archivo();
            }
        });
        let recientes = proyecto::recientes();
        if !recientes.is_empty() {
            let rotulo = gtk::Label::new(Some("Recientes"));
            rotulo.set_xalign(0.0);
            rotulo.set_margin_top(18);
            rotulo.add_css_class("biacodigo-inicio-rotulo");
            caja.append(&rotulo);
            for r in recientes.into_iter().take(8) {
                let nombre = r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let fila = gtk::Box::new(gtk::Orientation::Vertical, 0);
                let n = gtk::Label::new(Some(&nombre));
                n.set_xalign(0.0);
                let d = gtk::Label::new(Some(&crate::terminal::situacion::ruta_bonita(&r.to_string_lossy())));
                d.set_xalign(0.0);
                d.set_ellipsize(pango::EllipsizeMode::Middle);
                d.add_css_class("terminal-lateral-detalle");
                fila.append(&n);
                fila.append(&d);
                let b = gtk::Button::new();
                b.set_child(Some(&fila));
                b.add_css_class("biacodigo-reciente");
                let w = Rc::downgrade(self);
                b.connect_clicked(move |_| {
                    if let Some(v) = w.upgrade() {
                        v.abrir_proyecto(&r);
                    }
                });
                caja.append(&b);
            }
        }
        self.inicio.append(&caja);
    }

    fn pintar_titulo(&self) {
        let proyecto = self.raiz().and_then(|r| r.file_name().map(|n| n.to_string_lossy().into_owned()));
        let doc = self.actual.borrow().as_ref().map(|p| documento::titulo_ficha(&p.doc));
        let t = match (doc, proyecto) {
            (Some(d), Some(p)) => format!("{d} — {p} — {NOMBRE}"),
            (None, Some(p)) => format!("{p} — {NOMBRE}"),
            (Some(d), None) => format!("{d} — {NOMBRE}"),
            (None, None) => NOMBRE.to_string(),
        };
        self.win.set_title(Some(&t));
    }

    // ── Pestañas ──

    fn pestana(self: &Rc<Self>, archivo: Option<gio::File>) -> Rc<Pestana> {
        let doc = Documento::nuevo(&prefs(), archivo);
        let titulo = documento::etiqueta_ficha();
        let boton = gtk::ToggleButton::new();
        boton.set_child(Some(&titulo));
        boton.add_css_class("terminal-ficha");
        boton.set_hexpand(true);
        let cierre = boton_icono("window-close-symbolic", "Cerrar (Ctrl+W)");
        cierre.add_css_class("mini");
        let ficha = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        ficha.add_css_class("terminal-ficha-caja");
        ficha.append(&boton);
        ficha.append(&cierre);

        let margen = margen::Margen::nuevo(&doc);
        let p = Rc::new(Pestana { doc, ficha, boton, titulo, margen, lsp: Default::default(), proveedores: RefCell::new(None) });
        self.conectar_ctrl_clic(&p);
        p.margen.al_pulsar({
            let (v, p) = (Rc::downgrade(self), Rc::downgrade(&p));
            move |linea| {
                if let (Some(v), Some(p)) = (v.upgrade(), p.upgrade()) {
                    v.ver_cambio_margen(&p, linea);
                }
            }
        });
        self.pila.add_child(&p.doc.pagina);
        self.fichas.append(&p.ficha);
        self.pestanas.borrow_mut().push(p.clone());
        self.busqueda.vigilar(&p.doc);

        p.boton.connect_clicked({
            let (v, p) = (Rc::downgrade(self), Rc::downgrade(&p));
            move |_| {
                if let (Some(v), Some(p)) = (v.upgrade(), p.upgrade()) {
                    v.mostrar(&p);
                }
            }
        });
        cierre.connect_clicked({
            let (v, p) = (Rc::downgrade(self), Rc::downgrade(&p));
            move |_| {
                if let (Some(v), Some(p)) = (v.upgrade(), p.upgrade()) {
                    v.cerrar(&p);
                }
            }
        });
        let medio = gtk::GestureClick::builder().button(2).build();
        medio.connect_released({
            let (v, p) = (Rc::downgrade(self), Rc::downgrade(&p));
            move |_, _, _, _| {
                if let (Some(v), Some(p)) = (v.upgrade(), p.upgrade()) {
                    v.cerrar(&p);
                }
            }
        });
        p.ficha.add_controller(medio);
        p.doc.buf.connect_modified_changed({
            let (v, p) = (Rc::downgrade(self), Rc::downgrade(&p));
            move |_| {
                if let (Some(v), Some(p)) = (v.upgrade(), p.upgrade()) {
                    v.pintar_ficha(&p);
                }
            }
        });
        p.doc.buf.connect_changed({
            let (v, p) = (Rc::downgrade(self), Rc::downgrade(&p));
            move |_| {
                if let (Some(v), Some(p)) = (v.upgrade(), p.upgrade())
                    && v.es_actual(&p)
                {
                    v.programar_esquema();
                    // La línea cambió: su autoría ya no vale.
                    v.programar_autoria();
                }
            }
        });
        // Al volver a la vista principal (desde la segunda, por ejemplo).
        let foco = gtk::EventControllerFocus::new();
        foco.connect_enter({
            let (v, p) = (Rc::downgrade(self), Rc::downgrade(&p));
            move |_| {
                if let (Some(v), Some(p)) = (v.upgrade(), p.upgrade()) {
                    p.doc.poner_vista_activa(None);
                    if !v.es_actual(&p) {
                        v.fijar_actual(&p);
                    }
                }
            }
        });
        p.doc.vista.add_controller(foco);
        p.doc.buf.connect_cursor_position_notify({
            let (v, p) = (Rc::downgrade(self), Rc::downgrade(&p));
            move |_| {
                if let (Some(v), Some(p)) = (v.upgrade(), p.upgrade())
                    && v.es_actual(&p)
                {
                    v.pintar_pos(&p);
                }
            }
        });
        p.doc.al_cambiar_lenguaje({
            let (v, p) = (Rc::downgrade(self), Rc::downgrade(&p));
            move || {
                if let (Some(v), Some(p)) = (v.upgrade(), p.upgrade()) {
                    if v.es_actual(&p) {
                        v.lenguaje_pie.pintar(&p.doc);
                    }
                    // Otro lenguaje, quizá otro servidor.
                    v.lsp_reabrir(&p);
                }
            }
        });

        self.pintar_ficha(&p);
        self.mostrar(&p);
        p
    }

    fn es_actual(&self, p: &Rc<Pestana>) -> bool {
        self.actual.borrow().as_ref().is_some_and(|a| Rc::ptr_eq(a, p))
    }

    /// Enseña la pestaña en la vista principal y le da el foco.
    fn mostrar(self: &Rc<Self>, p: &Rc<Pestana>) {
        self.pila.set_visible_child(&p.doc.pagina);
        p.doc.poner_vista_activa(None);
        self.fijar_actual(p);
        p.doc.vista.grab_focus();
    }

    /// La pestaña con la que se trabaja (ficha marcada, pie, título,
    /// búsqueda, esquema), esté en la vista principal o en la segunda.
    fn fijar_actual(self: &Rc<Self>, p: &Rc<Pestana>) {
        let antes = self.actual.borrow_mut().replace(p.clone());
        self.busqueda.cambiado(antes.as_ref().map(|a| &a.doc));
        for otra in self.pestanas.borrow().iter() {
            let activa = Rc::ptr_eq(otra, p);
            otra.boton.set_active(activa);
            clase(&otra.ficha, "activa", activa);
        }
        if let Some(r) = p.doc.ruta() {
            let mut u = self.usados.borrow_mut();
            u.retain(|x| *x != r);
            u.insert(0, r);
            u.truncate(50);
        }
        self.pintar_pagina();
        self.pintar_ficha(p);
        self.pintar_pos(p);
        self.lenguaje_pie.pintar(&p.doc);
        self.pintar_aviso(p);
        self.refrescar_esquema();
        // El árbol enseña dónde está el archivo (despliega sus carpetas).
        if let (Some(r), Some(a)) = (p.doc.ruta(), self.arbol.borrow().as_ref()) {
            a.revelar(&r);
        }
    }

    fn vecina(self: &Rc<Self>, paso: i32) {
        let lista = self.pestanas.borrow().clone();
        let Some(actual) = self.actual.borrow().clone() else { return };
        let Some(i) = lista.iter().position(|p| Rc::ptr_eq(p, &actual)) else { return };
        let n = lista.len() as i32;
        let j = ((i as i32 + paso) % n + n) % n;
        self.mostrar(&lista[j as usize]);
    }

    fn pintar_ficha(&self, p: &Rc<Pestana>) {
        p.titulo.set_text(&documento::titulo_ficha(&p.doc));
        self.pintar_segunda(&p.doc);
        let ruta = p.doc.ruta().map(|r| r.display().to_string());
        p.ficha.set_tooltip_text(Some(ruta.as_deref().unwrap_or("Sin guardar todavía")));
        if self.es_actual(p) {
            self.pintar_titulo();
        }
    }

    fn pintar_pos(self: &Rc<Self>, p: &Rc<Pestana>) {
        let (l, c) = p.doc.posicion();
        let antes = self.pos.text();
        self.pos.set_text(&format!("Lín {l}, col {c}"));
        // La autoría, solo al cambiar de línea.
        if !antes.starts_with(&format!("Lín {l},")) {
            self.programar_autoria();
        }
    }

    fn pintar_aviso(&self, p: &Rc<Pestana>) {
        self.fuera.set_visible(false);
        if p.doc.convertido.get() {
            self.aviso.set_text("Convertido desde Latin-1: se guardará en UTF-8.");
            self.aviso.add_css_class("aviso");
            return;
        }
        self.aviso.remove_css_class("aviso");
        let texto = match (p.doc.ruta(), self.raiz()) {
            (Some(r), Some(raiz)) => proyecto::relativa(&raiz, &r),
            (Some(r), None) => r.display().to_string(),
            _ => String::new(),
        };
        self.aviso.set_text(&texto);
    }

    // ── Cambios de fuera ──

    fn mirar_fuera(self: &Rc<Self>) {
        // Lo de fuera también puede haber cambiado lo que ve git.
        self.refrescar_git();
        if self.mirando_fuera.get() {
            return;
        }
        for p in self.pestanas.borrow().iter() {
            if !p.doc.cambiado_fuera() {
                continue;
            }
            let existe = p.doc.ruta().is_some_and(|r| r.exists());
            if !existe {
                // Borrado (o movido) fuera: lo de la pestaña se conserva y, al
                // cerrar, se pregunta si guardarlo.
                p.doc.quedarse_sin_archivo();
                if self.es_actual(p) {
                    self.aviso.set_text(&format!("«{}» ya no existe en disco: si lo guardas, se vuelve a crear.", p.doc.nombre()));
                    self.aviso.add_css_class("aviso");
                }
            } else if p.doc.buf.is_modified() {
                if self.es_actual(p) {
                    self.mirando_fuera.set(true);
                    self.aviso.set_text("El archivo cambió en disco y aquí tienes cambios sin guardar.");
                    self.aviso.add_css_class("aviso");
                    self.fuera.set_visible(true);
                }
            } else if let Err(e) = p.doc.recargar() {
                self.avisar(&e);
            } else if self.es_actual(p) {
                self.avisar("Recargado: el archivo cambió en disco.");
            }
        }
    }

    fn resolver_fuera(self: &Rc<Self>, recargar: bool) {
        self.mirando_fuera.set(false);
        let Some(p) = self.actual.borrow().clone() else { return };
        if recargar {
            if let Err(e) = p.doc.recargar() {
                self.avisar(&e);
                return;
            }
        } else {
            p.doc.aceptar_cambio_fuera();
        }
        self.pintar_aviso(&p);
    }

    /// El árbol cambió el nombre de algo: las pestañas de dentro siguen al archivo.
    fn renombrado(self: &Rc<Self>, viejo: &Path, nuevo: &Path) {
        for p in self.pestanas.borrow().iter() {
            let Some(r) = p.doc.ruta() else { continue };
            let Ok(resto) = r.strip_prefix(viejo) else { continue };
            let destino = if resto.as_os_str().is_empty() { nuevo.to_path_buf() } else { nuevo.join(resto) };
            *p.doc.archivo.borrow_mut() = Some(gio::File::for_path(&destino));
            p.doc.aceptar_cambio_fuera();
            self.cargar_base(p);
            self.lsp_reabrir(p);
            self.pintar_ficha(p);
            if self.es_actual(p) {
                self.pintar_aviso(p);
            }
        }
    }

    // ── Abrir ──

    fn elegir_archivo(self: &Rc<Self>) {
        let dialogo = gtk::FileDialog::builder().title("Abrir archivo").modal(true).build();
        let dir = self
            .actual
            .borrow()
            .as_ref()
            .and_then(|p| p.doc.ruta())
            .and_then(|r| r.parent().map(Path::to_path_buf))
            .or_else(|| self.raiz());
        if let Some(d) = dir {
            dialogo.set_initial_folder(Some(&gio::File::for_path(d)));
        }
        let v = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(lista) = dialogo.open_multiple_future(Some(&v.win)).await {
                for i in 0..lista.n_items() {
                    if let Some(r) = lista.item(i).and_downcast::<gio::File>().and_then(|f| f.path()) {
                        v.abrir(r, None);
                    }
                }
            }
        });
    }

    fn elegir_carpeta(self: &Rc<Self>) {
        let dialogo = gtk::FileDialog::builder().title("Abrir carpeta").modal(true).build();
        let v = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(f) = dialogo.select_folder_future(Some(&v.win)).await
                && let Some(r) = f.path()
            {
                v.abrir_proyecto_aqui_o_aparte(&r);
            }
        });
    }

    /// Abre ya (sin preguntar): la pestaña que lo tenga, la vacía o una nueva.
    /// `None` si no se pudo (binario, sin permiso, demasiado grande).
    fn abrir_ahora(self: &Rc<Self>, ruta: &Path) -> Option<Rc<Pestana>> {
        let f = gio::File::for_path(ruta);
        if let Some(p) = self.pestanas.borrow().iter().find(|p| p.doc.es(&f)).cloned() {
            return Some(p);
        }
        if std::fs::metadata(ruta).map(|m| m.len()).unwrap_or(0) > GRANDE {
            return None;
        }
        let leido = match documento::leer_archivo(ruta) {
            Ok(l) => l,
            Err(e) => {
                self.avisar(&e);
                return None;
            }
        };
        let vacia = self.actual.borrow().clone().filter(|p| p.doc.vacio());
        let p = vacia.unwrap_or_else(|| self.pestana(Some(f.clone())));
        p.doc.cargar(&f, leido);
        self.cargar_base(&p);
        self.lsp_abrir(&p);
        self.marcar_problemas(&p.doc);
        self.pintar_ficha(&p);
        gtk::RecentManager::default().add_item(&f.uri());
        Some(p)
    }

    /// Abre `ruta` (y va a la línea:columna si se da). Pregunta antes de abrir
    /// algo enorme.
    fn abrir(self: &Rc<Self>, ruta: PathBuf, posicion: Option<(i32, i32)>) {
        self.abrir_con(ruta, posicion, None, true);
    }

    /// Abre `ruta`, va a la línea:columna y, si se da, selecciona de una
    /// columna a otra (en caracteres) de esa línea. Con `apuntar`, el sitio
    /// de antes queda en el historial (Alt+← vuelve).
    fn abrir_con(self: &Rc<Self>, ruta: PathBuf, posicion: Option<(i32, i32)>, seleccion: Option<(usize, usize)>, apuntar: bool) {
        if apuntar {
            self.apuntar_salto();
        }
        let colocar = move |d: &Documento| match (posicion, seleccion) {
            (Some((l, _)), Some((a, b))) => d.seleccionar(l, a, b),
            (Some((l, c)), None) => d.ir_a(l, c),
            _ => {}
        };
        let f = gio::File::for_path(&ruta);
        if let Some(p) = self.pestanas.borrow().iter().find(|p| p.doc.es(&f)).cloned() {
            self.mostrar(&p);
            colocar(&p.doc);
            return;
        }
        let v = self.clone();
        glib::spawn_future_local(async move {
            let pesa = std::fs::metadata(&ruta).map(|m| m.len()).unwrap_or(0);
            if pesa > GRANDE {
                let (r, _) = dialogo::preguntar(
                    &v.win,
                    "Archivo muy grande",
                    &format!("{} ocupa {}. Abrirlo puede tardar.", ruta.display(), glib::format_size(pesa)),
                    &[("Cancelar", Tono::Normal), ("Abrir", Tono::Destacado)],
                    None,
                )
                .await;
                if r != Some(1) {
                    return;
                }
                let leido = match documento::leer_archivo(&ruta) {
                    Ok(l) => l,
                    Err(e) => {
                        v.avisar(&e);
                        return;
                    }
                };
                let p = v.pestana(Some(f.clone()));
                p.doc.cargar(&f, leido);
                v.mostrar(&p);
                return;
            }
            if let Some(p) = v.abrir_ahora(&ruta) {
                v.mostrar(&p);
                colocar(&p.doc);
                v.guardar_sesion();
            }
        });
    }

    // ── Guardar ──

    fn guardar(self: &Rc<Self>, como: bool) {
        let Some(p) = self.actual.borrow().clone() else { return };
        let v = self.clone();
        glib::spawn_future_local(async move {
            v.guardar_pestana(&p, como).await;
        });
    }

    fn guardar_todo(self: &Rc<Self>) {
        let sucias: Vec<Rc<Pestana>> = self.pestanas.borrow().iter().filter(|p| p.doc.buf.is_modified()).cloned().collect();
        let v = self.clone();
        glib::spawn_future_local(async move {
            let mut n = 0;
            for p in &sucias {
                if v.guardar_pestana(p, false).await {
                    n += 1;
                }
            }
            v.avisar(&match n {
                0 => "No había nada que guardar.".to_string(),
                1 => "1 archivo guardado.".to_string(),
                n => format!("{n} archivos guardados."),
            });
        });
    }

    async fn guardar_pestana(self: &Rc<Self>, p: &Rc<Pestana>, como: bool) -> bool {
        let destino = if como || p.doc.archivo.borrow().is_none() {
            let dialogo = gtk::FileDialog::builder().title("Guardar como").modal(true).initial_name(p.doc.nombre()).build();
            let dir = p.doc.archivo.borrow().as_ref().and_then(|f| f.parent()).or_else(|| self.raiz().map(gio::File::for_path));
            if let Some(d) = dir {
                dialogo.set_initial_folder(Some(&d));
            }
            match dialogo.save_future(Some(&self.win)).await {
                Ok(f) => f,
                Err(_) => return false,
            }
        } else {
            p.doc.archivo.borrow().clone().unwrap()
        };
        if prefs().formatear {
            self.formatear(p, true).await;
        }
        match p.doc.escribir(&destino).await {
            Ok(()) => {
                self.mirando_fuera.set(false);
                self.pintar_ficha(p);
                self.pintar_aviso(p);
                gtk::RecentManager::default().add_item(&destino.uri());
                self.simbolos_proyecto.borrow_mut().take();
                self.refrescar_esquema();
                self.cargar_base(p);
                self.refrescar_git();
                self.lsp_guardado(p);
                // Un .gitignore nuevo cambia lo que se ve atenuado.
                if destino.basename().is_some_and(|n| n == Path::new(".gitignore"))
                    && let Some(a) = self.arbol.borrow().as_ref()
                {
                    a.refrescar_ignorados();
                }
                true
            }
            Err(e) => {
                let nombre = destino.parse_name();
                let texto = if e.matches(gio::IOErrorEnum::PermissionDenied) {
                    format!("No tienes permiso para escribir en «{nombre}». Usa «Guardar como» para otra ubicación.")
                } else {
                    format!("No pude guardar «{nombre}»: {}", e.message())
                };
                dialogo::preguntar(&self.win, "No se pudo guardar", &texto, &[("Entendido", Tono::Normal)], None).await;
                false
            }
        }
    }

    async fn preguntar_guardar(self: &Rc<Self>, p: &Rc<Pestana>) -> bool {
        let (r, _) = dialogo::preguntar(
            &self.win,
            &format!("¿Guardar los cambios de «{}»?", p.doc.nombre()),
            "Si no los guardas, se pierden.",
            &[("Cancelar", Tono::Normal), ("No guardar", Tono::Peligro), ("Guardar", Tono::Destacado)],
            None,
        )
        .await;
        match r {
            Some(1) => true,
            Some(2) => self.guardar_pestana(p, false).await,
            _ => false,
        }
    }

    fn cerrar_actual(self: &Rc<Self>) {
        match self.actual.borrow().clone() {
            Some(p) => self.cerrar(&p),
            // Sin pestañas, Ctrl+W cierra la ventana.
            None => self.win.close(),
        }
    }

    fn cerrar(self: &Rc<Self>, p: &Rc<Pestana>) {
        let v = self.clone();
        let p = p.clone();
        glib::spawn_future_local(async move {
            if p.doc.buf.is_modified() {
                v.mostrar(&p);
                if !v.preguntar_guardar(&p).await {
                    return;
                }
            }
            v.lsp_cerrar(&p);
            let lista = v.pestanas.borrow().clone();
            let i = lista.iter().position(|o| Rc::ptr_eq(o, &p)).unwrap_or(0);
            v.pestanas.borrow_mut().retain(|o| !Rc::ptr_eq(o, &p));
            v.pila.remove(&p.doc.pagina);
            v.fichas.remove(&p.ficha);
            v.segunda_sin(&p.doc);
            let quedan = v.pestanas.borrow().clone();
            if v.es_actual(&p) {
                v.actual.borrow_mut().take();
                match quedan.get(i.min(quedan.len().saturating_sub(1))) {
                    Some(otra) => v.mostrar(otra),
                    None => {
                        v.busqueda.cerrar();
                        v.pos.set_text("");
                        v.avisar("");
                        v.pintar_pagina();
                        v.pintar_titulo();
                    }
                }
            }
            v.guardar_sesion();
        });
    }

    // ── Ctrl+P y Ctrl+Mayús+P ──

    /// Ctrl+P: abrir un archivo del proyecto escribiendo parte del nombre.
    fn rapido(self: &Rc<Self>) {
        let Some(raiz) = self.raiz() else {
            self.elegir_archivo();
            return;
        };
        let usados = self.usados.borrow().clone();
        let mut elementos = Vec::new();
        // Lo abierto hace poco, primero.
        for (i, r) in usados.iter().enumerate() {
            if !r.is_file() {
                continue;
            }
            let rel = proyecto::relativa(&raiz, r);
            elementos.push(elemento_archivo(self, &raiz, &rel, 0, i == 0 && usados.len() > 1));
        }
        for rel in self.archivos.borrow().iter() {
            if usados.iter().any(|u| proyecto::relativa(&raiz, u) == *rel) {
                continue;
            }
            elementos.push(elemento_archivo(self, &raiz, rel, 1, false));
        }
        self.paleta.poner_ayuda("Abrir un archivo del proyecto (escribe parte del nombre o de la ruta)");
        self.paleta.abrir_lista(elementos);
        // Para la próxima vez, la lista al día.
        self.refrescar_archivos();
    }

    /// Ctrl+Mayús+P: todas las acciones.
    fn ordenes(self: &Rc<Self>) {
        let mut v: Vec<Elemento> = Vec::new();
        let mut accion = |titulo: &str, atajo: &str, icono: &'static str, grupo: u8, f: Rc<dyn Fn(&Rc<Ventana>)>| {
            let w = Rc::downgrade(self);
            v.push(Elemento {
                titulo: titulo.to_string(),
                detalle: String::new(),
                atajo: atajo.to_string(),
                icono,
                grupo,
                solo_buscando: false,
                hacer: Rc::new(move || {
                    if let Some(v) = w.upgrade() {
                        f(&v);
                    }
                }),
            });
        };
        let hay = self.raiz().is_some();
        if hay {
            accion("Abrir un archivo del proyecto", "Ctrl+P", "system-search-symbolic", 0, Rc::new(|v| v.rapido()));
        }
        accion("Abrir archivo…", "Ctrl+O", "document-open-symbolic", 0, Rc::new(|v| v.elegir_archivo()));
        accion("Abrir carpeta…", "", "folder-open-symbolic", 0, Rc::new(|v| v.elegir_carpeta()));
        accion("Archivo nuevo", "Ctrl+N", "document-new-symbolic", 0, Rc::new(|v| {
            v.pestana(None);
        }));
        accion("Proyecto nuevo…", "Ctrl+Mayús+N", "folder-new-symbolic", 0, Rc::new(|v| v.proyecto_nuevo()));
        accion("Recetas (scripts para automatizar)", "Ctrl+Mayús+R", "system-run-symbolic", 2, Rc::new(|v| v.menu_recetas()));
        accion("Guardar", "Ctrl+S", "document-save-symbolic", 1, Rc::new(|v| v.guardar(false)));
        accion("Guardar como…", "Ctrl+Mayús+S", "document-save-as-symbolic", 1, Rc::new(|v| v.guardar(true)));
        accion("Guardar todo", "Ctrl+Alt+S", "document-save-symbolic", 1, Rc::new(|v| v.guardar_todo()));
        accion("Cerrar la pestaña", "Ctrl+W", "window-close-symbolic", 1, Rc::new(|v| v.cerrar_actual()));
        accion("Buscar en el archivo", "Ctrl+F", "edit-find-symbolic", 2, Rc::new(|v| v.busqueda.mostrar_busqueda(false)));
        if hay {
            accion("Buscar en el proyecto", "Ctrl+Mayús+F", "system-search-symbolic", 2, Rc::new(|v| v.mostrar_lateral("buscar")));
            accion("Ir a un símbolo del proyecto", "Ctrl+T", "tag-symbolic", 2, Rc::new(|v| v.simbolos_proyecto()));
            accion("Esquema del archivo", "", "view-list-symbolic", 2, Rc::new(|v| v.mostrar_lateral("esquema")));
            accion("Archivos del proyecto", "Ctrl+Mayús+E", "folder-symbolic", 2, Rc::new(|v| v.mostrar_lateral("archivos")));
        }
        accion("Ir a un símbolo del archivo", "Ctrl+Mayús+O", "tag-symbolic", 2, Rc::new(|v| v.simbolos_archivo()));
        if hay {
            accion("Tareas (compilar, probar, ejecutar…)", "Ctrl+Mayús+B", "media-playback-start-symbolic", 2, Rc::new(|v| v.menu_tareas()));
            accion("Repetir la última tarea", "F5", "view-refresh-symbolic", 2, Rc::new(|v| v.repetir_tarea()));
            accion("Terminal (mostrar u ocultar)", "Ctrl+J", "utilities-terminal-symbolic", 2, Rc::new(|v| v.alternar_abajo()));
            accion("Terminal nueva", "", "utilities-terminal-symbolic", 2, Rc::new(|v| {
                if let Some(t) = v.nueva_terminal("Terminal") {
                    v.poner_abajo(true);
                    t.panel.enfocar();
                }
            }));
            accion("Problemas", "", "dialog-warning-symbolic", 2, Rc::new(|v| v.ver_problemas()));
            accion("Siguiente problema", "F8", "go-down-symbolic", 2, Rc::new(|v| v.ir_problema(true)));
            accion("Problema anterior", "Mayús+F8", "go-up-symbolic", 2, Rc::new(|v| v.ir_problema(false)));
        }

        accion("Atrás (donde estabas)", "Alt+←", "go-previous-symbolic", 2, Rc::new(|v| v.ir_atras()));
        accion("Adelante", "Alt+→", "go-next-symbolic", 2, Rc::new(|v| v.ir_adelante()));
        accion(
            if self.segunda.caja.is_visible() { "Quitar la división del editor" } else { "Dividir el editor" },
            "Ctrl+Mayús+D",
            "view-dual-symbolic",
            2,
            Rc::new(|v| v.dividir()),
        );
        accion("Ir a la definición", "F12 o Ctrl+clic", "go-jump-symbolic", 2, Rc::new(|v| v.ir_definicion()));
        accion("Dónde se usa (referencias)", "Mayús+F12", "edit-find-symbolic", 2, Rc::new(|v| v.referencias()));
        accion("Renombrar en todo el proyecto", "F2", "document-edit-symbolic", 2, Rc::new(|v| v.renombrar_simbolo()));
        accion("Formatear el archivo", "Ctrl+Mayús+I", "format-justify-left-symbolic", 2, Rc::new(|v| v.formatear_actual()));
        accion("Reemplazar en el archivo", "Ctrl+H", "edit-find-replace-symbolic", 2, Rc::new(|v| v.busqueda.mostrar_busqueda(true)));
        accion("Ir a la línea…", "Ctrl+G", "go-jump-symbolic", 2, Rc::new(|v| v.busqueda.mostrar_linea()));
        if hay {
            accion("Mostrar u ocultar la barra lateral", "Ctrl+B", "sidebar-show-symbolic", 3, Rc::new(|v| {
                v.b_lateral.set_active(!v.b_lateral.is_active())
            }));
            accion("Abrir una terminal en el proyecto", "", "utilities-terminal-symbolic", 3, Rc::new(|v| {
                if let Some(r) = v.raiz() {
                    crate::abrir_modo(&["terminal", "--carpeta", &r.to_string_lossy()]);
                }
            }));
            accion("Mostrar el proyecto en Archivos", "", "folder-symbolic", 3, Rc::new(|v| {
                if let Some(r) = v.raiz() {
                    crate::abrir_modo(&["archivos", &r.to_string_lossy()]);
                }
            }));
            accion("Volver a leer la lista de archivos", "", "view-refresh-symbolic", 3, Rc::new(|v| {
                v.refrescar_archivos();
                if let Some(a) = v.arbol.borrow().as_ref() {
                    a.refrescar_ignorados();
                }
                v.avisar("Lista de archivos al día.");
            }));
        }
        let p = prefs();
        let marca = |si: bool| if si { "  ✓" } else { "" };
        accion(&format!("Ajustar líneas largas{}", marca(p.ajuste)), "", "format-justify-left-symbolic", 4, Rc::new(|_| cambiar_prefs(|p| p.ajuste = !p.ajuste)));
        accion(&format!("Mapa lateral{}", marca(p.mapa)), "", "view-paged-symbolic", 4, Rc::new(|_| cambiar_prefs(|p| p.mapa = !p.mapa)));
        accion(&format!("Números de línea{}", marca(p.numeros)), "", "view-list-ordered-symbolic", 4, Rc::new(|_| cambiar_prefs(|p| p.numeros = !p.numeros)));
        accion(&format!("Margen en la columna 100{}", marca(p.margen)), "", "format-indent-more-symbolic", 4, Rc::new(|_| cambiar_prefs(|p| p.margen = !p.margen)));
        accion(&format!("Sangrar con espacios{}", marca(p.espacios)), "", "format-indent-more-symbolic", 4, Rc::new(|_| cambiar_prefs(|p| p.espacios = !p.espacios)));
        accion(&format!("Ancho de sangría: {} (cambiar)", p.sangria), "", "format-indent-more-symbolic", 4, Rc::new(|_| {
            cambiar_prefs(|p| p.sangria = match p.sangria { 2 => 4, 4 => 8, _ => 2 })
        }));
        accion(&format!("Formatear al guardar{}", marca(p.formatear)), "", "format-justify-left-symbolic", 4, Rc::new(|_| cambiar_prefs(|p| p.formatear = !p.formatear)));
        if hay {
            let apagado = self.lenguaje.apagado.get();
            accion(
                if apagado { "Encender la ayuda del lenguaje en este proyecto" } else { "Apagar la ayuda del lenguaje en este proyecto" },
                "",
                "system-shutdown-symbolic",
                4,
                Rc::new(move |v| v.lsp_poner(apagado)),
            );
            if !apagado {
                accion("Reiniciar la ayuda del lenguaje", "", "view-refresh-symbolic", 4, Rc::new(|v| v.lsp_poner(true)));
            }
        }
        let actual = crate::terminal::colores::tema_actual();
        for t in crate::terminal::colores::TEMAS.iter() {
            let id = t.id;
            let titulo = if t.id == actual { format!("Tema: {}  ✓", t.nombre) } else { format!("Tema: {}", t.nombre) };
            accion(&titulo, "", "color-select-symbolic", 4, Rc::new(move |v| {
                poner_tema(id);
                let nombre = crate::terminal::colores::TEMAS.iter().find(|t| t.id == id).map_or(id, |t| t.nombre);
                v.avisar(&format!("Tema: {nombre} (también en la terminal)"));
            }));
        }
        accion("Letra más grande", "Ctrl++", "zoom-in-symbolic", 4, Rc::new(|_| cambiar_prefs(|p| p.zoom = (p.zoom + 0.1).min(3.0))));
        accion("Letra más pequeña", "Ctrl+-", "zoom-out-symbolic", 4, Rc::new(|_| cambiar_prefs(|p| p.zoom = (p.zoom - 0.1).max(0.5))));
        accion(&format!("Letra normal (ahora {} %)", (p.zoom * 100.0).round()), "Ctrl+0", "zoom-original-symbolic", 4, Rc::new(|_| cambiar_prefs(|p| p.zoom = 1.0)));
        accion("Atajos de teclado", "Ctrl+?", "input-keyboard-symbolic", 5, Rc::new(|v| crate::atajos::mostrar(&v.win, "biacodigo")));
        accion("Ventana nueva", "", "window-new-symbolic", 5, Rc::new(|v| {
            if let Some(app) = v.win.application() {
                Ventana::nueva(&app);
            }
        }));
        accion("Cerrar la ventana", "Ctrl+Q", "window-close-symbolic", 5, Rc::new(|v| v.win.close()));
        // Los proyectos recientes, al buscar.
        for r in proyecto::recientes() {
            if self.raiz().as_deref() == Some(r.as_path()) {
                continue;
            }
            let nombre = r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let w = Rc::downgrade(self);
            let r2 = r.clone();
            v.push(Elemento {
                titulo: format!("Proyecto: {nombre}"),
                detalle: crate::terminal::situacion::ruta_bonita(&r.to_string_lossy()),
                atajo: String::new(),
                icono: "folder-symbolic",
                grupo: 6,
                solo_buscando: true,
                hacer: Rc::new(move || {
                    if let Some(v) = w.upgrade() {
                        v.abrir_proyecto_aqui_o_aparte(&r2);
                    }
                }),
            });
        }
        self.ordenes_git(&mut v);
        self.paleta.poner_ayuda("¿Qué quieres hacer?");
        self.paleta.abrir_lista(v);
    }

    fn menu_recientes(self: &Rc<Self>, boton: &gtk::Button) {
        let m = Menu::nuevo(boton);
        m.titulo("Proyectos recientes");
        let actual = self.raiz();
        let mut alguno = false;
        for r in proyecto::recientes().into_iter().take(10) {
            if actual.as_deref() == Some(r.as_path()) {
                continue;
            }
            alguno = true;
            let nombre = r.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let w = Rc::downgrade(self);
            m.opcion(&nombre, "", move || {
                if let Some(v) = w.upgrade() {
                    v.abrir_proyecto_aqui_o_aparte(&r);
                }
            });
        }
        if !alguno {
            m.titulo("(ninguno más)");
        }
        m.separador();
        let w = Rc::downgrade(self);
        m.opcion("Abrir carpeta…", "", move || {
            if let Some(v) = w.upgrade() {
                v.elegir_carpeta();
            }
        });
        let w = Rc::downgrade(self);
        m.opcion("Proyecto nuevo…", "Ctrl+Mayús+N", move || {
            if let Some(v) = w.upgrade() {
                v.proyecto_nuevo();
            }
        });
        m.abrir(boton.width() as f64 / 2.0, boton.height() as f64);
    }
}

/// Un archivo para la lista de Ctrl+P.
fn elemento_archivo(v: &Rc<Ventana>, raiz: &Path, rel: &str, grupo: u8, anterior: bool) -> Elemento {
    let nombre = rel.rsplit('/').next().unwrap_or(rel).to_string();
    let w = Rc::downgrade(v);
    let ruta = raiz.join(rel);
    Elemento {
        titulo: nombre,
        detalle: rel.to_string(),
        atajo: if anterior { "anterior".into() } else { String::new() },
        icono: icono_de(rel),
        grupo,
        solo_buscando: false,
        hacer: Rc::new(move || {
            if let Some(v) = w.upgrade() {
                v.abrir(ruta.clone(), None);
            }
        }),
    }
}

/// Icono por la extensión (los genéricos de Adwaita).
fn icono_de(ruta: &str) -> &'static str {
    let ext = ruta.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    match ext.as_str() {
        "rs" | "py" | "c" | "h" | "cpp" | "hpp" | "js" | "ts" | "java" | "kt" | "go" | "sh" | "lua" | "rb" => {
            "text-x-script-symbolic"
        }
        "md" | "txt" | "rst" => "text-x-generic-symbolic",
        "png" | "jpg" | "jpeg" | "svg" | "gif" | "webp" => "image-x-generic-symbolic",
        "toml" | "json" | "yaml" | "yml" | "kdl" | "conf" | "ini" | "css" => "preferences-other-symbolic",
        _ => "text-x-generic-symbolic",
    }
}

/// Proyecto abierto sin pestañas: cómo empezar.
fn pagina_vacia() -> gtk::Box {
    let caja = gtk::Box::new(gtk::Orientation::Vertical, 8);
    caja.set_halign(gtk::Align::Center);
    caja.set_valign(gtk::Align::Center);
    caja.add_css_class("biacodigo-inicio");
    for (tecla, que) in [
        ("Ctrl+P", "Abrir un archivo del proyecto"),
        ("Ctrl+Mayús+P", "Todas las acciones"),
        ("Ctrl+Mayús+F", "Buscar en todo el proyecto"),
        ("Ctrl+T", "Ir a una función o struct"),
        ("Ctrl+Mayús+B", "Compilar, probar, ejecutar…"),
        ("Ctrl+J", "Terminal"),
        ("Ctrl+Mayús+G", "Cambios de git"),
        ("Ctrl+Mayús+R", "Recetas: scripts para automatizar"),
        ("Ctrl+B", "Mostrar u ocultar los archivos"),
    ] {
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 16);
        let q = gtk::Label::new(Some(que));
        q.set_xalign(1.0);
        q.set_hexpand(true);
        q.add_css_class("tenue");
        let t = gtk::Label::new(Some(tecla));
        t.set_xalign(0.0);
        t.set_width_chars(14);
        t.add_css_class("biacodigo-tecla");
        fila.append(&q);
        fila.append(&t);
        caja.append(&fila);
    }
    caja
}

#[cfg(test)]
mod pruebas {
    #[test]
    fn iconos_por_extension() {
        assert_eq!(super::icono_de("src/main.rs"), "text-x-script-symbolic");
        assert_eq!(super::icono_de("Cargo.toml"), "preferences-other-symbolic");
        assert_eq!(super::icono_de("LICENSE"), "text-x-generic-symbolic");
    }
}
