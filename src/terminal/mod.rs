//! Terminal de Lumen (`lumen terminal`), escrita en Rust de arriba abajo:
//! el motor es `alacritty_terminal` y el dibujo es nuestro. Sustituyó a la
//! de VTE el 2026-11-20.
//!
//! Ventana → pestañas → paneles (un árbol de `gtk::Paned`), con barra
//! lateral, barra de estado, editor de órdenes, bloques y paleta.

mod cajas;
pub mod colores;
mod completar;
mod editor;
pub mod guardia;
pub(crate) mod guardadas;
pub(crate) mod integracion;
mod lateral;
pub(crate) mod lienzo;
pub(crate) mod marcas;
pub(crate) mod motor;
pub(crate) mod paleta;
pub(crate) mod panel;
mod rutas;
pub(crate) mod situacion;
mod teclas;

use crate::menu::Menu;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use guardadas::Guardada;
use lateral::{Accion, Lateral};
use paleta::{Elemento, Paleta};
use motor::Aviso;
use panel::Panel;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::time::{Duration, Instant};

struct Pestana {
    /// Lo que va en la pila: dentro, el árbol de paneles.
    raiz: gtk::Box,
    paneles: RefCell<Vec<Rc<Panel>>>,
    activo: RefCell<Weak<Panel>>,
    ficha: gtk::Box,
    boton: gtk::ToggleButton,
    icono: gtk::Image,
    titulo: gtk::Label,
}

impl Pestana {
    fn activo(&self) -> Option<Rc<Panel>> {
        self.activo.borrow().upgrade().or_else(|| self.paneles.borrow().first().cloned())
    }

    fn varios(&self) -> bool {
        self.paneles.borrow().len() > 1
    }
}

/// Las piezas de la barra de estado.
struct BarraEstado {
    carpeta: gtk::Label,
    rama: gtk::Label,
    programa: gtk::Label,
    /// Resultado de la última orden (con la integración del shell).
    ultima: gtk::Label,
    mensaje: gtk::Label,
    tamano: gtk::Label,
    mensaje_hasta: Cell<Option<Instant>>,
}

struct Ventana {
    win: gtk::ApplicationWindow,
    fichas: gtk::Box,
    pila: gtk::Stack,
    buscador: gtk::SearchEntry,
    barra_busqueda: gtk::Revealer,
    lateral: Rc<Lateral>,
    revelar_lateral: gtk::Revealer,
    boton_lateral: gtk::ToggleButton,
    estado: BarraEstado,
    pestanas: RefCell<Vec<Rc<Pestana>>>,
    escala: Cell<f64>,
    /// El editor de órdenes está puesto (Ctrl+Mayús+I).
    editor_si: Cell<bool>,
    /// La paleta de órdenes (Ctrl+Mayús+P), que también hace de formulario.
    paleta: Rc<Paleta>,
    /// Ya se confirmó cerrar la ventana.
    cerrando: Cell<bool>,
}

const OCUPADO: &str = "Hay un programa en marcha en este panel: no escribo en él";

thread_local! {
    /// Las ventanas abiertas de este proceso (para guardar la sesión de todas).
    static VENTANAS: RefCell<Vec<Weak<Ventana>>> = const { RefCell::new(Vec::new()) };
}

fn archivo_sesion() -> std::path::PathBuf {
    let config = std::env::var("XDG_CONFIG_HOME")
        .unwrap_or_else(|_| format!("{}/.config", std::env::var("HOME").unwrap_or_default()));
    std::path::PathBuf::from(config).join("lumen/terminal-sesion.json")
}

/// Guarda pestañas, paneles, carpetas y zoom de las ventanas abiertas, la
/// última que se usó primero (es la única que se vuelve a abrir).
fn guardar_sesion() {
    // Una terminal de emergencia (la principal estaba colgada) no pisa la sesión.
    if guardia::independiente() || situacion::opcion("recordar").as_deref() == Some("no") {
        return;
    }
    let mut vivas: Vec<Rc<Ventana>> = VENTANAS.with(|v| v.borrow().iter().filter_map(Weak::upgrade).collect());
    // GTK da las ventanas de la que tuvo el foco más reciente a la más antigua.
    if let Some(app) = vivas.first().and_then(|v| v.win.application()) {
        let orden = app.windows();
        vivas.sort_by_key(|v| orden.iter().position(|w| w == v.win.upcast_ref::<gtk::Window>()).unwrap_or(usize::MAX));
    }
    let escala = vivas.first().map_or(1.0, |v| v.escala.get());
    let ventanas: Vec<serde_json::Value> = vivas
        .iter()
        .map(|v| v.sesion())
        .filter(|s| s["pestanas"].as_array().is_some_and(|p| !p.is_empty()))
        .collect();
    let valor = serde_json::json!({ "version": 1, "escala": escala, "ventanas": ventanas });
    let archivo = archivo_sesion();
    if let Some(d) = archivo.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(&archivo, serde_json::to_string_pretty(&valor).unwrap_or_default());
}

/// Los programas que corren en estos paneles (sin contar el shell esperando).
fn en_marcha(paneles: &[Rc<Panel>]) -> Vec<String> {
    paneles.iter().filter_map(|p| p.situacion().programa).collect()
}

pub fn ejecutar(args: &[String]) -> glib::ExitCode {
    // CAN_OVERRIDE_APP_ID: para probarla aparte (`--gapplication-app-id=…`)
    // sin que la orden vaya a parar a la terminal que ya está abierta.
    let mut flags = gio::ApplicationFlags::HANDLES_COMMAND_LINE | gio::ApplicationFlags::CAN_OVERRIDE_APP_ID;
    // Si la terminal abierta está colgada, esta va por su cuenta en vez de
    // esperarla (y fallar a los 25 s).
    if guardia::abierta_y_colgada(&guardia::id_pedido(args, "dev.lumen.Terminal")) {
        eprintln!("lumen terminal: la terminal abierta no contesta; abro una independiente");
        flags |= gio::ApplicationFlags::NON_UNIQUE;
        guardia::marcar_independiente();
    }
    let app = gtk::Application::builder()
        .application_id("dev.lumen.Terminal")
        .flags(flags)
        .build();
    app.connect_startup(|_| {
        crate::estilo();
        guardia::vigilar_bucle();
    });
    // Un solo proceso para todas las ventanas.
    app.connect_command_line(|app, orden| {
        let args: Vec<String> = orden
            .arguments()
            .iter()
            .skip(1)
            .map(|a| a.to_string_lossy().into_owned())
            .collect();
        let mut carpeta = orden.cwd().map(|c| c.to_string_lossy().into_owned());
        let mut programa: Vec<String> = Vec::new();
        let mut i = 0;
        while i < args.len() {
            match args[i].as_str() {
                "-e" | "--" => {
                    programa = args[i + 1..].to_vec();
                    break;
                }
                "-d" | "--carpeta" if i + 1 < args.len() => {
                    carpeta = Some(args[i + 1].clone());
                    i += 1;
                }
                otro => {
                    if let Some(c) = otro.strip_prefix("--carpeta=") {
                        carpeta = Some(c.to_string());
                    }
                }
            }
            i += 1;
        }
        // Sin carpeta ni programa pedidos, la primera ventana trae lo de la última vez.
        let explicito = args.iter().any(|a| matches!(a.as_str(), "-e" | "--" | "-d" | "--carpeta") || a.starts_with("--carpeta="));
        if !explicito && !guardia::independiente() && app.windows().is_empty() && Ventana::restaurar(app) {
            return 0.into();
        }
        Ventana::nueva(app, carpeta, programa);
        0.into()
    });
    let mut todos = vec!["lumen-terminal".to_string()];
    todos.extend_from_slice(args);
    app.run_with_args(&todos)
}

/// Pone `nuevo` en el sitio de `viejo`, dentro de su padre (un `Paned` o la raíz).
fn reemplazar(viejo: &gtk::Widget, nuevo: &gtk::Widget) {
    let Some(padre) = viejo.parent() else { return };
    if let Some(p) = padre.downcast_ref::<gtk::Paned>() {
        if p.start_child().as_ref() == Some(viejo) {
            p.set_start_child(None::<&gtk::Widget>);
            p.set_start_child(Some(nuevo));
        } else {
            p.set_end_child(None::<&gtk::Widget>);
            p.set_end_child(Some(nuevo));
        }
    } else if let Some(b) = padre.downcast_ref::<gtk::Box>() {
        b.remove(viejo);
        b.append(nuevo);
    }
}

fn boton_estado(icono: &str, etiqueta: &gtk::Label) -> gtk::Button {
    let caja = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    caja.append(&gtk::Image::from_icon_name(icono));
    caja.append(etiqueta);
    let b = gtk::Button::new();
    b.set_child(Some(&caja));
    b.add_css_class("terminal-estado-boton");
    b
}

/// Una orden que tarda al menos esto avisa al terminar si no se estaba mirando.
const AVISO_TRAS_SEGUNDOS: u64 = 10;

#[derive(Clone, Copy)]
enum Lado {
    Arriba,
    Abajo,
    Izquierda,
    Derecha,
}

impl Ventana {
    fn nueva(app: &gtk::Application, carpeta: Option<String>, programa: Vec<String>) {
        let v = Ventana::construir(app);
        v.pestana(carpeta, programa);
        v.win.present();
    }

    /// La ventana con todo menos las pestañas.
    fn construir(app: &gtk::Application) -> Rc<Ventana> {
        let win = gtk::ApplicationWindow::new(app);
        win.set_title(Some("Terminal"));
        win.set_default_size(960, 600);
        win.add_css_class("terminal");
        win.add_css_class("terminal-nueva");

        // ── Tira de arriba: barra lateral, pestañas, dividir, nueva ──
        let boton_lateral = gtk::ToggleButton::new();
        boton_lateral.set_icon_name("sidebar-show-symbolic");
        boton_lateral.set_tooltip_text(Some("Barra lateral (Ctrl+Mayús+B)"));
        boton_lateral.add_css_class("terminal-tira-boton");
        let fichas = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        fichas.set_hexpand(true);
        let desliza = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .hexpand(true)
            .child(&fichas)
            .build();
        let lado = crate::barra::boton_icono("view-dual-symbolic", "Dividir a la derecha (Ctrl+Mayús+D)");
        let abajo = crate::barra::boton_icono("view-paged-symbolic", "Dividir hacia abajo (Ctrl+Mayús+E)");
        let mas = crate::barra::boton_icono("list-add-symbolic", "Nueva pestaña (Ctrl+Mayús+T)");
        let tira = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        tira.add_css_class("terminal-tira");
        tira.append(&boton_lateral);
        tira.append(&desliza);
        tira.append(&lado);
        tira.append(&abajo);
        tira.append(&mas);

        // ── Cuerpo: barra lateral y pestañas ──
        let lateral = Lateral::nuevo();
        let revelar_lateral = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideRight)
            .transition_duration(160)
            .child(&lateral.raiz)
            .build();
        let pila = gtk::Stack::new();
        pila.set_vexpand(true);
        pila.set_hexpand(true);
        let cuerpo = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        cuerpo.append(&revelar_lateral);
        cuerpo.append(&pila);

        // ── Búsqueda ──
        let buscador = gtk::SearchEntry::new();
        buscador.set_placeholder_text(Some("Buscar en el panel…"));
        buscador.set_hexpand(true);
        let anterior = crate::barra::boton_icono("go-up-symbolic", "Anterior (Intro)");
        let siguiente = crate::barra::boton_icono("go-down-symbolic", "Siguiente (Mayús+Intro)");
        let cerrar = crate::barra::boton_icono("window-close-symbolic", "Cerrar (Esc)");
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        fila.add_css_class("terminal-busqueda");
        fila.append(&buscador);
        fila.append(&anterior);
        fila.append(&siguiente);
        fila.append(&cerrar);
        let barra_busqueda = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .transition_duration(140)
            .child(&fila)
            .build();

        // ── Barra de estado ──
        let estado = BarraEstado {
            carpeta: gtk::Label::new(None),
            rama: gtk::Label::new(None),
            programa: gtk::Label::new(None),
            ultima: gtk::Label::new(None),
            mensaje: gtk::Label::new(None),
            tamano: gtk::Label::new(None),
            mensaje_hasta: Cell::new(None),
        };
        estado.carpeta.set_ellipsize(pango::EllipsizeMode::Start);
        estado.carpeta.set_max_width_chars(48);
        estado.mensaje.set_hexpand(true);
        estado.mensaje.set_xalign(0.0);
        estado.mensaje.set_ellipsize(pango::EllipsizeMode::End);
        estado.mensaje.add_css_class("terminal-estado-mensaje");
        estado.rama.add_css_class("terminal-estado-rama");
        estado.programa.add_css_class("terminal-estado-programa");
        estado.tamano.add_css_class("terminal-estado-tamano");
        let boton_carpeta = boton_estado("folder-symbolic", &estado.carpeta);
        boton_carpeta.set_tooltip_text(Some("Abrir en Archivos"));
        let barra_estado = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        barra_estado.add_css_class("terminal-estado");
        barra_estado.append(&boton_carpeta);
        barra_estado.append(&estado.rama);
        barra_estado.append(&estado.programa);
        barra_estado.append(&estado.ultima);
        barra_estado.append(&estado.mensaje);
        barra_estado.append(&estado.tamano);

        let columna = gtk::Box::new(gtk::Orientation::Vertical, 0);
        columna.append(&tira);
        columna.append(&cuerpo);
        columna.append(&barra_busqueda);
        columna.append(&barra_estado);
        // La paleta flota encima de todo.
        let paleta = Paleta::nueva();
        let encima = gtk::Overlay::new();
        encima.set_child(Some(&columna));
        encima.add_overlay(&paleta.raiz);
        win.set_child(Some(&encima));
        colores::aplicar_css();
        colores::vigilar_tema();

        let v = Rc::new(Self {
            win,
            fichas,
            pila,
            buscador,
            barra_busqueda,
            lateral,
            revelar_lateral,
            boton_lateral,
            cerrando: Cell::new(false),
            estado,
            pestanas: RefCell::default(),
            escala: Cell::new(1.0),
            editor_si: Cell::new(situacion::opcion("editor").as_deref() != Some("no")),
            paleta,
        });
        // Cada minuto: ¿toca apagar el modelo local por falta de uso?
        glib::timeout_add_local(Duration::from_secs(60), {
            let v = Rc::downgrade(&v);
            move || {
                if v.upgrade().is_none() {
                    return glib::ControlFlow::Break;
                }
                guardar_sesion();
                glib::ControlFlow::Continue
            }
        });
        *v.paleta.al_cerrar.borrow_mut() = Some(Rc::new({
            let v = Rc::downgrade(&v);
            move || {
                if let Some(p) = v.upgrade().and_then(|v| v.panel_activo()) {
                    p.enfocar();
                }
            }
        }));

        // ── Botones ──
        let con = |f: fn(&Rc<Ventana>)| {
            let v = Rc::downgrade(&v);
            move || {
                if let Some(v) = v.upgrade() {
                    f(&v);
                }
            }
        };
        mas.connect_clicked({
            let f = con(|v| v.pestana(v.carpeta_actual(), Vec::new()));
            move |_| f()
        });
        lado.connect_clicked({
            let f = con(|v| v.dividir(gtk::Orientation::Horizontal));
            move |_| f()
        });
        abajo.connect_clicked({
            let f = con(|v| v.dividir(gtk::Orientation::Vertical));
            move |_| f()
        });
        v.boton_lateral.connect_toggled({
            let v = Rc::downgrade(&v);
            move |b| {
                if let Some(v) = v.upgrade() {
                    v.mostrar_lateral(b.is_active());
                }
            }
        });
        boton_carpeta.connect_clicked({
            let f = con(|v| {
                if let Some(c) = v.carpeta_actual() {
                    crate::abrir_modo(&["archivos", &c]);
                }
            });
            move |_| f()
        });
        v.lateral.al_pedir({
            let v = Rc::downgrade(&v);
            move |a| {
                if let Some(v) = v.upgrade() {
                    v.hacer(a);
                }
            }
        });

        // ── Búsqueda ──
        // Al escribir se busca desde el final; Intro sube, Mayús+Intro baja.
        v.buscador.connect_search_changed({
            let v = Rc::downgrade(&v);
            move |entrada| {
                if let Some(v) = v.upgrade() {
                    v.buscar(&entrada.text(), false, true);
                }
            }
        });
        let buscar = {
            let v = Rc::downgrade(&v);
            move |abajo: bool| {
                if let Some(v) = v.upgrade() {
                    v.buscar(&v.buscador.text(), abajo, false);
                }
            }
        };
        v.buscador.connect_activate({
            let buscar = buscar.clone();
            move |_| buscar(false)
        });
        v.buscador.connect_next_match({
            let buscar = buscar.clone();
            move |_| buscar(true)
        });
        v.buscador.connect_previous_match({
            let buscar = buscar.clone();
            move |_| buscar(false)
        });
        anterior.connect_clicked({
            let buscar = buscar.clone();
            move |_| buscar(false)
        });
        siguiente.connect_clicked(move |_| buscar(true));
        let cerrar_busqueda = con(|v| {
            v.barra_busqueda.set_reveal_child(false);
            if let Some(p) = v.panel_activo() {
                p.estado.quitar_seleccion();
                p.enfocar();
            }
        });
        v.buscador.connect_stop_search({
            let c = cerrar_busqueda.clone();
            move |_| c()
        });
        cerrar.connect_clicked(move |_| cerrar_busqueda());

        // ── Atajos ──
        let teclas = gtk::EventControllerKey::new();
        teclas.set_propagation_phase(gtk::PropagationPhase::Capture);
        teclas.connect_key_pressed({
            let v = Rc::downgrade(&v);
            move |_, tecla, _, estado| {
                let Some(v) = v.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if v.atajo(tecla, estado) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
            }
        });
        v.win.add_controller(teclas);

        // Cada segundo: nombres de las pestañas, barra de estado y lateral.
        glib::timeout_add_local(Duration::from_secs(1), {
            let v = Rc::downgrade(&v);
            move || match v.upgrade() {
                Some(v) => {
                    v.nombrar();
                    glib::ControlFlow::Continue
                }
                None => glib::ControlFlow::Break,
            }
        });

        // Los manejadores solo guardan referencias débiles; esta es la fuerte que
        // mantiene viva la ventana, y se suelta al cerrarla. Ojo: en GTK4
        // «destroy» solo llega al soltar la última referencia, y esta lo es, así
        // que nunca llegaba; «unrealize» sí ocurre al cerrarla.
        v.win.connect_unrealize({
            let v = RefCell::new(Some(v.clone()));
            move |_| {
                if let Some(v) = v.borrow_mut().take() {
                    v.soltar();
                }
            }
        });
        if situacion::opcion("lateral").as_deref() == Some("si") {
            v.boton_lateral.set_active(true);
        }
        VENTANAS.with(|w| w.borrow_mut().push(Rc::downgrade(&v)));
        // Cerrar la ventana: si hay algo en marcha, se pregunta; y si es la
        // última, se guarda la sesión para la próxima vez.
        v.win.connect_close_request({
            let v = Rc::downgrade(&v);
            move |_| {
                let Some(v) = v.upgrade() else { return glib::Propagation::Proceed };
                if v.cerrando.get() {
                    return glib::Propagation::Proceed;
                }
                let todos: Vec<Rc<Panel>> = v.pestanas.borrow().iter().flat_map(|t| t.paneles.borrow().clone()).collect();
                let corriendo = en_marcha(&todos);
                if corriendo.is_empty() {
                    v.antes_de_cerrar();
                    return glib::Propagation::Proceed;
                }
                v.confirmar("¿Cerrar la ventana?", corriendo, "Cerrar la ventana", |v| {
                    v.cerrando.set(true);
                    v.antes_de_cerrar();
                    v.win.close();
                });
                glib::Propagation::Stop
            }
        });
        v
    }

    /// Los atajos de la ventana. `true` si la tecla era uno.
    fn atajo(self: &Rc<Self>, tecla: gdk::Key, estado: gdk::ModifierType) -> bool {
        let ctrl = estado.contains(gdk::ModifierType::CONTROL_MASK);
        let mayus = estado.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = estado.contains(gdk::ModifierType::ALT_MASK);

        // Alt+flechas: de un panel a otro (solo si hay varios; si no, son del programa).
        if alt && !ctrl && !mayus && self.actual().is_some_and(|p| p.varios()) {
            let lado = match tecla {
                gdk::Key::Left => Some(Lado::Izquierda),
                gdk::Key::Right => Some(Lado::Derecha),
                gdk::Key::Up => Some(Lado::Arriba),
                gdk::Key::Down => Some(Lado::Abajo),
                _ => None,
            };
            if let Some(l) = lado {
                self.mover_foco(l);
                return true;
            }
        }
        if !ctrl {
            return false;
        }
        if crate::atajos::es_ayuda(tecla, estado, false) {
            crate::atajos::mostrar(&self.win, "terminal");
            return true;
        }
        // Con Mayús la tecla puede llegar como «t» o como «T».
        let tecla = if mayus { tecla.to_upper() } else { tecla };
        match (tecla, mayus) {
            (gdk::Key::C, true) => {
                if let Some(p) = self.panel_activo() {
                    p.copiar();
                }
            }
            (gdk::Key::V, true) => {
                if let Some(p) = self.panel_activo() {
                    p.pegar();
                }
            }
            (gdk::Key::I, true) => self.alternar_editor(),
            (gdk::Key::P, true) => {
                if self.paleta.abierta() {
                    self.paleta.cerrar();
                } else {
                    self.abrir_paleta();
                }
            }
            (gdk::Key::T, true) => self.pestana(self.carpeta_actual(), Vec::new()),
            (gdk::Key::D, true) => self.dividir(gtk::Orientation::Horizontal),
            (gdk::Key::E, true) => self.dividir(gtk::Orientation::Vertical),
            (gdk::Key::W, true) => {
                if let (Some(t), Some(p)) = (self.actual(), self.panel_activo()) {
                    self.cerrar_panel_preguntando(&t, &p);
                }
            }
            (gdk::Key::B, true) => self.boton_lateral.set_active(!self.boton_lateral.is_active()),
            (gdk::Key::N, true) => {
                if let Some(app) = self.win.application() {
                    Ventana::nueva(&app, self.carpeta_actual(), Vec::new());
                }
            }
            (gdk::Key::F, true) => self.abrir_busqueda(),
            (gdk::Key::A, true) => {
                if let Some(p) = self.panel_activo() {
                    p.estado.seleccionar_todo();
                }
            }
            (gdk::Key::Up, true) => {
                if let Some(p) = self.panel_activo() {
                    p.estado.saltar(true);
                }
            }
            (gdk::Key::Down, true) => {
                if let Some(p) = self.panel_activo() {
                    p.estado.saltar(false);
                }
            }
            (gdk::Key::Page_Down | gdk::Key::Tab, false) => self.vecina(1),
            (gdk::Key::Page_Up, false) | (gdk::Key::ISO_Left_Tab, true) => self.vecina(-1),
            (gdk::Key::plus | gdk::Key::equal | gdk::Key::KP_Add, _) => self.zoom(self.escala.get() * 1.1),
            (gdk::Key::minus | gdk::Key::KP_Subtract, _) => self.zoom(self.escala.get() / 1.1),
            (gdk::Key::_0 | gdk::Key::KP_0, _) => self.zoom(1.0),
            _ => return false,
        }
        true
    }

    fn actual(&self) -> Option<Rc<Pestana>> {
        let visible = self.pila.visible_child()?;
        self.pestanas
            .borrow()
            .iter()
            .find(|p| p.raiz.upcast_ref::<gtk::Widget>() == &visible)
            .cloned()
    }

    fn panel_activo(&self) -> Option<Rc<Panel>> {
        self.actual()?.activo()
    }

    fn carpeta_actual(&self) -> Option<String> {
        self.panel_activo()?.situacion().carpeta
    }

    fn abrir_busqueda(&self) {
        self.barra_busqueda.set_reveal_child(true);
        self.buscador.grab_focus();
    }

    fn buscar(&self, texto: &str, abajo: bool, de_nuevo: bool) {
        let Some(p) = self.panel_activo() else { return };
        let hallado = p.estado.buscar(texto, abajo, de_nuevo);
        crate::barra::clase(&self.buscador, "sin-resultados", !texto.is_empty() && !hallado);
    }

    fn zoom(&self, escala: f64) {
        let escala = escala.clamp(0.5, 3.0);
        self.escala.set(escala);
        for t in self.pestanas.borrow().iter() {
            for p in t.paneles.borrow().iter() {
                p.estado.zoom(escala);
            }
        }
        self.pintar_estado();
    }

    /// Quita o pone el editor de órdenes en todos los paneles de todas las
    /// ventanas (la opción se guarda para todas: que no quede una a medias).
    fn alternar_editor(&self) {
        let si = !self.editor_si.get();
        situacion::poner_opcion("editor", if si { "si" } else { "no" });
        let vivas: Vec<Rc<Ventana>> = VENTANAS.with(|v| v.borrow().iter().filter_map(Weak::upgrade).collect());
        let mut todas: Vec<&Ventana> = vivas.iter().map(|v| &**v).collect();
        if !todas.iter().any(|v| std::ptr::eq(*v, self)) {
            todas.push(self);
        }
        for v in todas {
            v.editor_si.set(si);
            for t in v.pestanas.borrow().iter() {
                for p in t.paneles.borrow().iter() {
                    p.poner_editor(si);
                }
            }
        }
        if let Some(p) = self.panel_activo() {
            p.enfocar();
        }
        self.mensaje(if si { "Editor de órdenes puesto" } else { "Editor de órdenes quitado: se escribe en el shell" });
        self.pintar_estado();
    }

    fn mostrar_lateral(&self, si: bool) {
        self.revelar_lateral.set_reveal_child(si);
        situacion::poner_opcion("lateral", if si { "si" } else { "no" });
        if si {
            self.lateral.poner_carpeta(self.carpeta_actual());
            self.lateral.al_mostrar();
        }
    }

    /// Un aviso corto en la barra de estado.
    fn mensaje(&self, texto: &str) {
        self.estado.mensaje.set_text(texto);
        self.estado.mensaje_hasta.set(Some(Instant::now() + Duration::from_secs(5)));
    }

    /// Lo que pide la barra lateral, hecho en el panel activo.
    fn hacer(self: &Rc<Self>, a: Accion) {
        let Some(p) = self.panel_activo() else { return };
        let ocupado = OCUPADO;
        match a {
            Accion::UsarGuardada(nombre) => {
                if let Some(g) = guardadas::todas().into_iter().find(|g| g.nombre == nombre) {
                    self.usar_guardada(g);
                }
            }
            Accion::NuevaGuardada => self.nueva_guardada(),
            Accion::EditarGuardadas => self.editar_guardadas(),
            Accion::IrA(c) => {
                if p.libre() {
                    p.orden(&format!("cd -- {}", situacion::citar(&c)), true, true);
                    self.pronto();
                } else {
                    self.mensaje(ocupado);
                }
            }
            Accion::Insertar(t) => {
                if p.libre() {
                    p.orden(&t, false, false);
                } else {
                    self.mensaje(ocupado);
                }
            }
            Accion::Ejecutar(t) => {
                if p.libre() {
                    p.orden(&t, true, true);
                    self.pronto();
                } else {
                    self.mensaje(ocupado);
                }
            }
            Accion::Abrir(ruta) => {
                let uri = gio::File::for_path(&ruta).uri();
                lienzo::abrir_enlace(&uri);
            }
            Accion::AbrirEnArchivos(c) => crate::abrir_modo(&["archivos", &c]),
        }
    }

    // ── Paleta y órdenes guardadas ───────────────────────────────────

    /// Escribe `texto` en el panel activo (en el editor si está), y lo ejecuta si se pide.
    fn escribir(&self, texto: &str, ejecutar: bool) {
        let Some(p) = self.panel_activo() else { return };
        if !p.libre() {
            self.mensaje(OCUPADO);
            self.pintar_estado();
            return;
        }
        p.orden(texto, ejecutar, ejecutar);
        if !ejecutar {
            p.enfocar();
        }
    }

    fn usar_guardada(self: &Rc<Self>, g: Guardada) {
        let huecos = guardadas::huecos(&g.orden);
        if huecos.is_empty() {
            self.escribir(&g.orden, false);
            self.mensaje("Revisa la orden y pulsa Intro");
            self.pintar_estado();
            return;
        }
        let campos = huecos.into_iter().map(|h| (h.nombre, h.defecto)).collect();
        let v = Rc::downgrade(self);
        let orden = g.orden.clone();
        self.paleta.abrir_formulario(
            &g.nombre,
            &g.orden,
            campos,
            "Escribir en la terminal",
            true,
            move |valores, ejecutar| {
                if let Some(v) = v.upgrade() {
                    v.escribir(&guardadas::rellenar(&orden, &valores), ejecutar);
                }
            },
        );
    }

    /// Una receta: se piden sus huecos y se escribe la orden (Ctrl+Intro la ejecuta).
    fn usar_receta(self: &Rc<Self>, r: crate::recetas::Receta) {
        let orden = crate::recetas::orden(&r, &[]);
        if r.huecos.is_empty() {
            self.escribir(&orden, false);
            self.mensaje("Revisa la orden y pulsa Intro");
            self.pintar_estado();
            return;
        }
        let campos = r.huecos.iter().map(|h| (h.pregunta.clone(), h.defecto.clone())).collect();
        let vars: Vec<String> = r.huecos.iter().map(|h| h.var.clone()).collect();
        let detalle = if r.descripcion.is_empty() { orden } else { r.descripcion.clone() };
        let v = Rc::downgrade(self);
        self.paleta.abrir_formulario(&r.nombre.clone(), &detalle, campos, "Escribir en la terminal", true, move |valores, ejecutar| {
            if let Some(v) = v.upgrade() {
                let valores: Vec<(String, String)> = vars.iter().cloned().zip(valores.into_iter().map(|(_, x)| x)).collect();
                v.escribir(&crate::recetas::orden(&r, &valores), ejecutar);
            }
        });
    }

    /// Pide un nombre y guarda la orden.
    fn guardar_con_nombre(self: &Rc<Self>, orden: String) {
        let primera = orden.lines().next().unwrap_or_default();
        let sugerido: String = primera.chars().take(40).collect();
        let v = Rc::downgrade(self);
        let o = orden.clone();
        self.paleta.abrir_formulario(
            "Guardar la orden",
            &orden,
            vec![("Nombre".into(), sugerido.clone())],
            "Guardar",
            false,
            move |valores, _| {
                let nombre = valores.first().map(|(_, n)| n.trim().to_string()).filter(|n| !n.is_empty());
                let nombre = nombre.unwrap_or_else(|| sugerido.clone());
                guardadas::anadir(Guardada { nombre: nombre.clone(), orden: o.clone() });
                if let Some(v) = v.upgrade() {
                    v.lateral.recargar_guardadas();
                    v.mensaje(&format!("Orden guardada: {nombre} (Ctrl+Mayús+P para usarla)"));
                    v.pintar_estado();
                }
            },
        );
    }

    fn nueva_guardada(self: &Rc<Self>) {
        let v = Rc::downgrade(self);
        self.paleta.abrir_formulario(
            "Nueva orden guardada",
            "Huecos para rellenar al usarla: {{nombre}} o {{nombre:valor de siempre}}",
            vec![("Nombre".into(), String::new()), ("Orden".into(), String::new())],
            "Guardar",
            false,
            move |valores, _| {
                let campo = |i: usize| valores.get(i).map(|(_, x)| x.trim().to_string()).unwrap_or_default();
                let (nombre, orden) = (campo(0), campo(1));
                let Some(v) = v.upgrade() else { return };
                if orden.is_empty() {
                    v.mensaje("No guardé nada: la orden estaba vacía");
                } else {
                    let nombre = if nombre.is_empty() { orden.chars().take(40).collect() } else { nombre };
                    guardadas::anadir(Guardada { nombre: nombre.clone(), orden });
                    v.lateral.recargar_guardadas();
                    v.mensaje(&format!("Orden guardada: {nombre}"));
                }
                v.pintar_estado();
            },
        );
    }

    /// Abre el archivo de órdenes guardadas en el editor de textos de Lumen.
    fn editar_guardadas(&self) {
        let _ = guardadas::todas();
        let ruta = guardadas::ruta();
        crate::abrir_modo(&["texto", &ruta.to_string_lossy()]);
    }

    fn poner_tema(&self, id: &str) {
        colores::poner_tema(id);
        let nombre = colores::TEMAS.iter().find(|t| t.id == id).map_or(id, |t| t.nombre);
        self.mensaje(&format!("Tema: {nombre}"));
        self.pintar_estado();
    }

    /// Ctrl+Mayús+P: todo lo que se puede hacer, para buscarlo escribiendo.
    fn abrir_paleta(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        let con = |f: Box<dyn Fn(&Rc<Ventana>)>| -> Rc<dyn Fn()> {
            let w = w.clone();
            Rc::new(move || {
                if let Some(v) = w.upgrade() {
                    f(&v);
                }
            })
        };
        let elemento = |titulo: &str, detalle: &str, atajo: &str, icono: &'static str, grupo: u8, hacer: Rc<dyn Fn()>| Elemento {
            titulo: titulo.to_string(),
            detalle: detalle.to_string(),
            atajo: atajo.to_string(),
            icono,
            grupo,
            solo_buscando: grupo >= 4,
            hacer,
        };
        let mut v: Vec<Elemento> = Vec::new();
        let acciones: Vec<(&str, &str, &'static str, Box<dyn Fn(&Rc<Ventana>)>)> = vec![
            ("Nueva pestaña", "Ctrl+Mayús+T", "tab-new-symbolic", Box::new(|v| v.pestana(v.carpeta_actual(), Vec::new()))),
            ("Nueva ventana", "Ctrl+Mayús+N", "window-new-symbolic", Box::new(|v| {
                if let Some(app) = v.win.application() {
                    Ventana::nueva(&app, v.carpeta_actual(), Vec::new());
                }
            })),
            ("Dividir a la derecha", "Ctrl+Mayús+D", "view-dual-symbolic", Box::new(|v| v.dividir(gtk::Orientation::Horizontal))),
            ("Dividir hacia abajo", "Ctrl+Mayús+E", "view-paged-symbolic", Box::new(|v| v.dividir(gtk::Orientation::Vertical))),
            ("Cerrar el panel", "Ctrl+Mayús+W", "window-close-symbolic", Box::new(|v| {
                if let (Some(t), Some(p)) = (v.actual(), v.panel_activo()) {
                    v.cerrar_panel_preguntando(&t, &p);
                }
            })),
            ("Barra lateral", "Ctrl+Mayús+B", "sidebar-show-symbolic", Box::new(|v| v.boton_lateral.set_active(!v.boton_lateral.is_active()))),
            (if self.editor_si.get() { "Quitar el editor de órdenes" } else { "Poner el editor de órdenes" }, "Ctrl+Mayús+I", "document-edit-symbolic", Box::new(|v| v.alternar_editor())),
            ("Buscar en el panel", "Ctrl+Mayús+F", "edit-find-symbolic", Box::new(|v| v.abrir_busqueda())),
            ("Buscar en el historial", "Ctrl+R", "document-open-recent-symbolic", Box::new(|v| {
                v.boton_lateral.set_active(true);
                v.lateral.buscar_historial();
            })),
            ("Seleccionar todo", "Ctrl+Mayús+A", "edit-select-all-symbolic", Box::new(|v| {
                if let Some(p) = v.panel_activo() {
                    p.estado.seleccionar_todo();
                }
            })),
            ("Copiar la salida de la última orden", "", "edit-copy-symbolic", Box::new(|v| {
                if let Some(p) = v.panel_activo() {
                    match p.estado.ultima_terminada() {
                        Some(id) => p.copiar_salida(id),
                        None => v.mensaje("Aún no hay ninguna orden terminada"),
                    }
                }
            })),
            ("Repetir la última orden", "", "view-refresh-symbolic", Box::new(|v| {
                if let Some(p) = v.panel_activo()
                    && let Some(id) = p.estado.ultima_terminada()
                {
                    p.repetir(id);
                }
            })),
            ("Guardar la última orden…", "", "starred-symbolic", Box::new(|v| {
                if let Some(p) = v.panel_activo()
                    && let Some(id) = p.estado.ultima_terminada()
                {
                    p.guardar_orden(id);
                }
            })),
            ("Nueva orden guardada…", "", "list-add-symbolic", Box::new(|v| v.nueva_guardada())),
            ("Editar las órdenes guardadas", "", "document-edit-symbolic", Box::new(|v| v.editar_guardadas())),
            ("Plegar todas las salidas", "", "pan-up-symbolic", Box::new(|v| {
                if let Some(p) = v.panel_activo() {
                    p.estado.plegar_todas(true);
                }
            })),
            ("Desplegar todas las salidas", "", "pan-down-symbolic", Box::new(|v| {
                if let Some(p) = v.panel_activo() {
                    p.estado.plegar_todas(false);
                }
            })),
            ("Ir a la orden anterior", "Ctrl+Mayús+↑", "go-up-symbolic", Box::new(|v| {
                if let Some(p) = v.panel_activo() {
                    p.estado.saltar(true);
                }
            })),
            ("Ir a la orden siguiente", "Ctrl+Mayús+↓", "go-down-symbolic", Box::new(|v| {
                if let Some(p) = v.panel_activo() {
                    p.estado.saltar(false);
                }
            })),
            ("Limpiar la pantalla", "Ctrl+L", "edit-clear-symbolic", Box::new(|v| {
                if let Some(p) = v.panel_activo() {
                    p.estado.motor.escribir(b"\x0c".to_vec());
                    p.enfocar();
                }
            })),
            (
                if situacion::opcion("recordar").as_deref() == Some("no") {
                    "Recordar pestañas y paneles al cerrar (ahora no se recuerdan)"
                } else {
                    "No recordar pestañas y paneles al cerrar"
                },
                "",
                "document-open-recent-symbolic",
                Box::new(|v| {
                    let ahora_no = situacion::opcion("recordar").as_deref() == Some("no");
                    situacion::poner_opcion("recordar", if ahora_no { "si" } else { "no" });
                    if !ahora_no {
                        let _ = std::fs::remove_file(archivo_sesion());
                    }
                    v.mensaje(if ahora_no {
                        "Al cerrar se recordarán las pestañas y paneles"
                    } else {
                        "Ya no se recuerdan las pestañas: la próxima vez empieza de cero"
                    });
                    v.pintar_estado();
                }),
            ),
            ("Letra más grande", "Ctrl++", "zoom-in-symbolic", Box::new(|v| v.zoom(v.escala.get() * 1.1))),
            ("Letra más pequeña", "Ctrl+−", "zoom-out-symbolic", Box::new(|v| v.zoom(v.escala.get() / 1.1))),
            ("Letra de tamaño normal", "Ctrl+0", "zoom-original-symbolic", Box::new(|v| v.zoom(1.0))),
            ("Abrir esta carpeta en Archivos", "", "folder-open-symbolic", Box::new(|v| {
                if let Some(c) = v.carpeta_actual() {
                    crate::abrir_modo(&["archivos", &c]);
                }
            })),
        ];
        for (titulo, atajo, icono, f) in acciones {
            v.push(elemento(titulo, "", atajo, icono, 0, con(f)));
        }
        for g in guardadas::todas() {
            let w = w.clone();
            let detalle = g.orden.clone();
            let nombre = g.nombre.clone();
            v.push(elemento(&nombre, &detalle, "", "user-bookmarks-symbolic", 1, Rc::new(move || {
                if let Some(v) = w.upgrade() {
                    v.usar_guardada(g.clone());
                }
            })));
        }
        // Las recetas (las del proyecto de la carpeta actual, primero).
        let de_proyecto = self.carpeta_actual().and_then(|c| crate::recetas::carpeta_proyecto_de(std::path::Path::new(&c)));
        for r in crate::recetas::todas(de_proyecto.as_deref()) {
            let w = w.clone();
            let titulo = format!("Receta: {}", r.nombre);
            let detalle = r.descripcion.clone();
            v.push(elemento(&titulo, &detalle, "", "system-run-symbolic", 1, Rc::new(move || {
                if let Some(v) = w.upgrade() {
                    v.usar_receta(r.clone());
                }
            })));
        }
        for c in situacion::favoritos() {
            let w = w.clone();
            let titulo = format!("Ir a {}", situacion::carpeta_corta(&c));
            let detalle = situacion::ruta_bonita(&c);
            v.push(elemento(&titulo, &detalle, "", "folder-symbolic", 2, Rc::new(move || {
                if let Some(v) = w.upgrade() {
                    v.hacer(Accion::IrA(c.clone()));
                }
            })));
        }
        {
            let w = w.clone();
            v.push(elemento("Atajos de teclado", "todos los de la terminal y Código de Lumen", "Ctrl+?", "input-keyboard-symbolic", 3, Rc::new(move || {
                if let Some(v) = w.upgrade() {
                    crate::atajos::mostrar(&v.win, "terminal");
                }
            })));
        }
        let actual = colores::tema_actual();
        for t in colores::TEMAS.iter() {
            let w = w.clone();
            let titulo = format!("Tema: {}", t.nombre);
            let detalle = if t.id == actual { "el que está puesto" } else if t.id == "lumen" { "sigue a los ajustes de Lumen" } else { "" };
            let id = t.id;
            v.push(elemento(&titulo, detalle, "", "color-select-symbolic", 3, Rc::new(move || {
                if let Some(v) = w.upgrade() {
                    v.poner_tema(id);
                }
            })));
        }
        for orden in situacion::historial(&situacion::shell(), 300) {
            let w = w.clone();
            let titulo = orden.lines().next().unwrap_or_default().to_string();
            v.push(elemento(&titulo, "del historial", "", "document-open-recent-symbolic", 4, Rc::new(move || {
                if let Some(v) = w.upgrade() {
                    v.escribir(&orden, false);
                }
            })));
        }
        self.paleta.abrir_lista(v);
    }

    /// Una orden larga terminó y no se estaba mirando: aviso del escritorio.
    fn orden_terminada(&self, t: &Rc<Pestana>, p: &Rc<Panel>, evento: &marcas::Evento) {
        let marcas::Evento::Termina { codigo, duracion, texto } = evento else {
            return;
        };
        if duracion.as_secs() < AVISO_TRAS_SEGUNDOS {
            return;
        }
        let a_la_vista = self.win.is_active()
            && self.actual().is_some_and(|a| Rc::ptr_eq(&a, t))
            && t.activo().is_some_and(|a| Rc::ptr_eq(&a, p));
        if a_la_vista {
            return;
        }
        let Some(app) = self.win.application() else { return };
        let titulo = match codigo {
            Some(0) => "Orden terminada".to_string(),
            Some(c) => format!("Orden fallida (código {c})"),
            None => "Orden terminada".to_string(),
        };
        let orden = texto.as_deref().and_then(|t| t.lines().next()).unwrap_or("Terminal");
        let n = gio::Notification::new(&titulo);
        n.set_body(Some(&format!("{orden}\nTardó {}", situacion::duracion(duracion.as_secs()))));
        n.set_icon(&gio::ThemedIcon::new("utilities-terminal-symbolic"));
        app.send_notification(None, &n);
    }

    /// Repasar el estado enseguida (tras un `cd`), sin esperar al segundo.
    fn pronto(self: &Rc<Self>) {
        let v = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(250), move || {
            if let Some(v) = v.upgrade() {
                v.nombrar();
            }
        });
    }

    fn vecina(&self, paso: i32) {
        let pestanas = self.pestanas.borrow();
        let Some(actual) = self.actual() else { return };
        let Some(i) = pestanas.iter().position(|p| Rc::ptr_eq(p, &actual)) else {
            return;
        };
        let n = pestanas.len() as i32;
        let destino = pestanas[((i as i32 + paso).rem_euclid(n)) as usize].clone();
        drop(pestanas);
        self.mostrar(&destino);
    }

    fn mostrar(&self, t: &Rc<Pestana>) {
        self.pila.set_visible_child(&t.raiz);
        for otra in self.pestanas.borrow().iter() {
            let activa = Rc::ptr_eq(otra, t);
            otra.boton.set_active(activa);
            crate::barra::clase(&otra.ficha, "activa", activa);
        }
        crate::barra::clase(&t.ficha, "actividad", false);
        crate::barra::clase(&t.ficha, "campana", false);
        if let Some(p) = t.activo() {
            p.enfocar();
        }
        self.nombrar();
    }

    /// `p` pasa a ser el panel activo de su pestaña.
    fn activar(&self, t: &Rc<Pestana>, p: &Rc<Panel>) {
        *t.activo.borrow_mut() = Rc::downgrade(p);
        let varios = t.varios();
        for otro in t.paneles.borrow().iter() {
            crate::barra::clase(&otro.caja, "inactivo", varios && !Rc::ptr_eq(otro, p));
        }
        self.nombrar();
    }

    /// Nombres de las pestañas (carpeta o programa del panel activo), barra
    /// de estado y carpeta de la barra lateral.
    fn nombrar(&self) {
        let actual = self.actual();
        for t in self.pestanas.borrow().iter() {
            let Some(p) = t.activo() else { continue };
            let s = p.situacion();
            let carpeta = s
                .carpeta
                .as_deref()
                .map(situacion::carpeta_corta)
                .unwrap_or_else(|| "Terminal".into());
            let (mut nombre, icono) = match &s.programa {
                Some(prog) => (format!("{prog} · {carpeta}"), "media-playback-start-symbolic"),
                None => (carpeta, "folder-symbolic"),
            };
            let n = t.paneles.borrow().len();
            if n > 1 {
                nombre = format!("{nombre}  ({n})");
            }
            if t.titulo.text() != nombre {
                t.titulo.set_text(&nombre);
            }
            t.icono.set_icon_name(Some(icono));
            let mut ayuda = s.carpeta.as_deref().map(situacion::ruta_bonita).unwrap_or_default();
            if let Some(tp) = p.titulo_programa.borrow().as_deref() {
                ayuda = format!("{ayuda}\n{tp}");
            }
            t.ficha.set_tooltip_text(Some(ayuda.trim()));
            if actual.as_ref().is_some_and(|a| Rc::ptr_eq(a, t)) {
                self.win.set_title(Some(&nombre));
                if self.revelar_lateral.reveals_child() {
                    self.lateral.poner_carpeta(s.carpeta.clone());
                }
            }
        }
        self.pintar_estado();
    }

    fn pintar_estado(&self) {
        let e = &self.estado;
        if e.mensaje_hasta.get().is_some_and(|h| Instant::now() >= h) {
            e.mensaje.set_text("");
            e.mensaje_hasta.set(None);
        }
        let Some(p) = self.panel_activo() else { return };
        let s = p.situacion();
        e.carpeta.set_text(&s.carpeta.as_deref().map(situacion::ruta_bonita).unwrap_or_default());
        let rama = s.carpeta.as_deref().and_then(situacion::rama_git);
        e.rama.set_visible(rama.is_some());
        if let Some(r) = rama {
            e.rama.set_text(&format!("⎇ {r}"));
        }
        // Lo que corre: la orden tal como se escribió (con la integración) o
        // el nombre del programa (mirando /proc).
        let (en_marcha, ultima) = p.ordenes();
        e.programa.set_visible(s.programa.is_some());
        if let Some(prog) = &s.programa {
            let (nombre, segundos) = match &en_marcha {
                Some((Some(texto), t)) => (texto.lines().next().unwrap_or(prog).to_string(), Some(t.as_secs())),
                _ => (prog.clone(), s.desde),
            };
            let tiempo = segundos.map(|d| format!(" · {}", situacion::duracion(d))).unwrap_or_default();
            e.programa.set_text(&format!("▶ {nombre}{tiempo}"));
            e.programa.set_tooltip_text(Some(&nombre));
        }
        // La última orden terminada: ✓ o ✗ con su código, y cuánto tardó.
        let ultima = ultima.filter(|_| s.programa.is_none());
        e.ultima.set_visible(ultima.is_some());
        if let Some((codigo, duracion, texto)) = ultima {
            let tiempo = situacion::duracion(duracion.as_secs());
            let (marca, bien) = match codigo {
                Some(0) => ("✓".to_string(), true),
                Some(c) => (format!("✗ {c}"), false),
                None => ("✗".to_string(), false),
            };
            e.ultima.set_text(&format!("{marca} · {tiempo}"));
            e.ultima.set_tooltip_text(texto.as_deref());
            crate::barra::clase(&e.ultima, "bien", bien);
            crate::barra::clase(&e.ultima, "mal", !bien);
        }
        let tam = p.estado.tamano();
        let zoom = self.escala.get();
        let zoom = if (zoom - 1.0).abs() > 0.01 { format!(" · {:.0} %", zoom * 100.0) } else { String::new() };
        e.tamano.set_text(&format!("{}×{}{zoom}", tam.columnas, tam.filas));
    }

    // ── Paneles ──────────────────────────────────────────────────────

    /// Crea un panel para la pestaña `t` (sin colocarlo en el árbol).
    fn crear_panel(self: &Rc<Self>, t: &Rc<Pestana>, orden: &[String], carpeta: Option<String>) -> Option<Rc<Panel>> {
        let (p, avisos) = match Panel::nuevo(orden, carpeta, self.escala.get(), self.editor_si.get(), &[]) {
            Ok(x) => x,
            Err(e) => {
                eprintln!("lumen terminal: no pude abrir «{}»: {e}", orden.join(" "));
                self.mensaje(&format!("No pude abrir el programa: {e}"));
                return None;
            }
        };
        t.paneles.borrow_mut().push(p.clone());
        *p.al_guardar.borrow_mut() = Some(Rc::new({
            let v = Rc::downgrade(self);
            move |texto: String| {
                if let Some(v) = v.upgrade() {
                    v.guardar_con_nombre(texto);
                }
            }
        }));
        *p.al_buscar.borrow_mut() = Some(Rc::new({
            let v = Rc::downgrade(self);
            move || {
                if let Some(v) = v.upgrade() {
                    v.boton_lateral.set_active(true);
                    v.lateral.buscar_historial();
                }
            }
        }));
        *p.al_avisar.borrow_mut() = Some(Rc::new({
            let v = Rc::downgrade(self);
            move |texto: &str| {
                if let Some(v) = v.upgrade() {
                    v.mensaje(texto);
                    v.pintar_estado();
                }
            }
        }));

        *p.estado.al_menu.borrow_mut() = Some(Rc::new({
            let (v, t, p) = (Rc::downgrade(self), Rc::downgrade(t), Rc::downgrade(&p));
            move |x, y, enlace| {
                if let (Some(v), Some(t), Some(p)) = (v.upgrade(), t.upgrade(), p.upgrade()) {
                    v.menu(&t, &p, enlace, x, y);
                }
            }
        }));
        *p.estado.al_foco.borrow_mut() = Some(Rc::new({
            let (v, t, p) = (Rc::downgrade(self), Rc::downgrade(t), Rc::downgrade(&p));
            move || {
                if let (Some(v), Some(t), Some(p)) = (v.upgrade(), t.upgrade(), p.upgrade()) {
                    v.activar(&t, &p);
                }
            }
        }));

        // Lo que cuenta el motor.
        glib::spawn_future_local({
            let (v, t, p) = (Rc::downgrade(self), Rc::downgrade(t), Rc::downgrade(&p));
            async move {
                while let Ok(aviso) = avisos.recv().await {
                    let (Some(v), Some(t), Some(p)) = (v.upgrade(), t.upgrade(), p.upgrade()) else {
                        break;
                    };
                    let es_cambio = matches!(aviso, Aviso::Cambio);
                    let visible = v.actual().is_some_and(|a| Rc::ptr_eq(&a, &t));
                    match p.estado.atender(aviso) {
                        None => {
                            if es_cambio && !visible {
                                crate::barra::clase(&t.ficha, "actividad", true);
                            }
                        }
                        Some(Aviso::Titulo(tp)) => *p.titulo_programa.borrow_mut() = tp,
                        Some(Aviso::Orden(evento)) => {
                            p.actualizar_editor();
                            v.orden_terminada(&t, &p, &evento);
                            v.nombrar();
                        }
                        Some(Aviso::Campana) => {
                            if !visible {
                                crate::barra::clase(&t.ficha, "campana", true);
                            }
                        }
                        Some(Aviso::Fin) => {
                            v.cerrar_panel(&t, &p);
                            break;
                        }
                        Some(_) => {}
                    }
                }
            }
        });
        Some(p)
    }

    /// Parte el panel activo en dos; el nuevo empieza en la misma carpeta.
    fn dividir(self: &Rc<Self>, orientacion: gtk::Orientation) {
        let (Some(t), Some(viejo)) = (self.actual(), self.panel_activo()) else {
            return;
        };
        let carpeta = viejo.situacion().carpeta;
        let Some(nuevo) = self.crear_panel(&t, &[], carpeta) else { return };
        let medida = if orientacion == gtk::Orientation::Horizontal {
            viejo.caja.width()
        } else {
            viejo.caja.height()
        };
        let reparto = gtk::Paned::new(orientacion);
        reparto.set_shrink_start_child(false);
        reparto.set_shrink_end_child(false);
        reemplazar(viejo.caja.upcast_ref(), reparto.upcast_ref());
        reparto.set_start_child(Some(&viejo.caja));
        reparto.set_end_child(Some(&nuevo.caja));
        if medida > 0 {
            reparto.set_position(medida / 2);
        }
        nuevo.enfocar();
        self.activar(&t, &nuevo);
    }

    /// Cierra un panel; si era el último, la pestaña.
    fn cerrar_panel(self: &Rc<Self>, t: &Rc<Pestana>, p: &Rc<Panel>) {
        {
            let mut paneles = t.paneles.borrow_mut();
            let Some(i) = paneles.iter().position(|x| Rc::ptr_eq(x, p)) else {
                return;
            };
            paneles.remove(i);
        }
        if t.paneles.borrow().is_empty() {
            self.cerrar_pestana(t);
            return;
        }
        let caja: &gtk::Widget = p.caja.upcast_ref();
        let mut vecino: Option<gtk::Widget> = None;
        if let Some(reparto) = caja.parent().and_downcast::<gtk::Paned>() {
            let hermano = if reparto.start_child().as_ref() == Some(caja) {
                reparto.end_child()
            } else {
                reparto.start_child()
            };
            reparto.set_start_child(None::<&gtk::Widget>);
            reparto.set_end_child(None::<&gtk::Widget>);
            if let Some(h) = hermano {
                reemplazar(reparto.upcast_ref(), &h);
                vecino = Some(h);
            }
        } else {
            t.raiz.remove(caja);
        }
        // El foco pasa a un panel de donde estaba el cerrado.
        let siguiente = {
            let paneles = t.paneles.borrow();
            vecino
                .and_then(|h| {
                    paneles
                        .iter()
                        .find(|x| x.caja.upcast_ref::<gtk::Widget>() == &h || x.caja.is_ancestor(&h))
                        .cloned()
                })
                .or_else(|| paneles.first().cloned())
        };
        if let Some(s) = siguiente {
            s.enfocar();
            self.activar(t, &s);
        }
    }

    /// Pasa el foco al panel que hay a ese lado del activo.
    fn mover_foco(&self, lado: Lado) {
        let (Some(t), Some(a)) = (self.actual(), self.panel_activo()) else {
            return;
        };
        let Some(ra) = a.caja.compute_bounds(&t.raiz) else { return };
        let (ax0, ay0, ax1, ay1) = (ra.x(), ra.y(), ra.x() + ra.width(), ra.y() + ra.height());
        let mut mejor: Option<(f32, Rc<Panel>)> = None;
        for p in t.paneles.borrow().iter() {
            if Rc::ptr_eq(p, &a) {
                continue;
            }
            let Some(r) = p.caja.compute_bounds(&t.raiz) else { continue };
            let (x0, y0, x1, y1) = (r.x(), r.y(), r.x() + r.width(), r.y() + r.height());
            let cruza_v = y0 < ay1 && y1 > ay0;
            let cruza_h = x0 < ax1 && x1 > ax0;
            let distancia = match lado {
                Lado::Derecha if cruza_v && x0 >= ax1 - 2.0 => x0 - ax1,
                Lado::Izquierda if cruza_v && x1 <= ax0 + 2.0 => ax0 - x1,
                Lado::Abajo if cruza_h && y0 >= ay1 - 2.0 => y0 - ay1,
                Lado::Arriba if cruza_h && y1 <= ay0 + 2.0 => ay0 - y1,
                _ => continue,
            };
            if mejor.as_ref().is_none_or(|(d, _)| distancia < *d) {
                mejor = Some((distancia, p.clone()));
            }
        }
        if let Some((_, p)) = mejor {
            p.enfocar();
        }
    }

    // ── Pestañas ─────────────────────────────────────────────────────

    fn cerrar_pestana(self: &Rc<Self>, t: &Rc<Pestana>) {
        let era_actual = self.actual().is_some_and(|a| Rc::ptr_eq(&a, t));
        let i = {
            let mut pestanas = self.pestanas.borrow_mut();
            let Some(i) = pestanas.iter().position(|x| Rc::ptr_eq(x, t)) else {
                return;
            };
            pestanas.remove(i);
            i
        };
        t.paneles.borrow_mut().clear();
        self.fichas.remove(&t.ficha);
        self.pila.remove(&t.raiz);
        let quedan = self.pestanas.borrow().len();
        if quedan == 0 {
            self.win.close();
            return;
        }
        if era_actual {
            let vecina = self.pestanas.borrow()[i.min(quedan - 1)].clone();
            self.mostrar(&vecina);
        }
    }

    /// Una pestaña con su ficha arriba, aún sin paneles ni sitio en la ventana.
    fn pestana_vacia(self: &Rc<Self>, nombre: &str) -> Rc<Pestana> {
        let raiz = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let icono = gtk::Image::from_icon_name("folder-symbolic");
        icono.add_css_class("terminal-ficha-icono");
        let titulo = gtk::Label::new(Some(nombre));
        titulo.set_ellipsize(pango::EllipsizeMode::End);
        titulo.set_max_width_chars(24);
        let punto = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        punto.add_css_class("terminal-ficha-punto");
        punto.set_valign(gtk::Align::Center);
        let dentro = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        dentro.append(&icono);
        dentro.append(&titulo);
        dentro.append(&punto);
        let boton = gtk::ToggleButton::new();
        boton.set_child(Some(&dentro));
        boton.add_css_class("terminal-ficha");
        let cierre = crate::barra::boton_icono("window-close-symbolic", "Cerrar pestaña");
        cierre.add_css_class("mini");
        let ficha = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        ficha.add_css_class("terminal-ficha-caja");
        ficha.append(&boton);
        ficha.append(&cierre);

        let t = Rc::new(Pestana {
            raiz,
            paneles: RefCell::default(),
            activo: RefCell::new(Weak::new()),
            ficha,
            boton,
            icono,
            titulo,
        });
        t.boton.connect_clicked({
            let (v, t) = (Rc::downgrade(self), Rc::downgrade(&t));
            move |_| {
                if let (Some(v), Some(t)) = (v.upgrade(), t.upgrade()) {
                    v.mostrar(&t);
                }
            }
        });
        cierre.connect_clicked({
            let (v, t) = (Rc::downgrade(self), Rc::downgrade(&t));
            move |_| {
                if let (Some(v), Some(t)) = (v.upgrade(), t.upgrade()) {
                    v.cerrar_pestana_preguntando(&t);
                }
            }
        });
        t
    }

    /// Pone en la ventana una pestaña ya llena y la enseña.
    fn registrar_pestana(self: &Rc<Self>, t: &Rc<Pestana>) {
        self.pila.add_child(&t.raiz);
        self.fichas.append(&t.ficha);
        self.pestanas.borrow_mut().push(t.clone());
        self.mostrar(t);
        if let Some(p) = t.activo() {
            self.activar(t, &p);
        }
    }

    fn pestana(self: &Rc<Self>, carpeta: Option<String>, programa: Vec<String>) {
        let nombre = carpeta.as_deref().map(situacion::carpeta_corta).unwrap_or_else(|| "Terminal".into());
        let t = self.pestana_vacia(&nombre);
        let Some(p) = self.crear_panel(&t, &programa, carpeta) else {
            if self.pestanas.borrow().is_empty() {
                self.win.close();
            }
            return;
        };
        t.raiz.append(&p.caja);
        *t.activo.borrow_mut() = Rc::downgrade(&p);
        self.registrar_pestana(&t);
    }

    // ── Sesión: recordar pestañas y paneles ──────────────────────────

    /// El árbol de paneles de `w` como JSON; `orden` recibe los paneles por orden.
    fn nodo(&self, t: &Pestana, w: &gtk::Widget, orden: &mut Vec<Rc<Panel>>) -> Option<serde_json::Value> {
        if let Some(r) = w.downcast_ref::<gtk::Paned>() {
            let a = r.start_child().and_then(|c| self.nodo(t, &c, orden));
            let b = r.end_child().and_then(|c| self.nodo(t, &c, orden));
            return match (a, b) {
                (Some(a), Some(b)) => {
                    let horizontal = r.orientation() == gtk::Orientation::Horizontal;
                    let total = if horizontal { r.width() } else { r.height() };
                    let parte = if total > 0 { r.position() as f64 / total as f64 } else { 0.5 };
                    Some(serde_json::json!({
                        "division": if horizontal { "h" } else { "v" },
                        "posicion": parte.clamp(0.1, 0.9),
                        "a": a,
                        "b": b,
                    }))
                }
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            };
        }
        let p = t.paneles.borrow().iter().find(|p| p.caja.upcast_ref::<gtk::Widget>() == w).cloned()?;
        let carpeta = p.situacion().carpeta;
        orden.push(p);
        Some(serde_json::json!({ "carpeta": carpeta }))
    }

    /// Lo que hay en esta ventana, para volver a ponerlo otro día.
    fn sesion(&self) -> serde_json::Value {
        let actual = self.actual();
        let mut pestanas = Vec::new();
        let mut activa = 0;
        for t in self.pestanas.borrow().iter() {
            let Some(raiz) = t.raiz.first_child() else { continue };
            let mut orden = Vec::new();
            let Some(arbol) = self.nodo(t, &raiz, &mut orden) else { continue };
            if actual.as_ref().is_some_and(|a| Rc::ptr_eq(a, t)) {
                activa = pestanas.len();
            }
            let activo = t.activo().and_then(|a| orden.iter().position(|x| Rc::ptr_eq(x, &a))).unwrap_or(0);
            pestanas.push(serde_json::json!({ "arbol": arbol, "activo": activo }));
        }
        serde_json::json!({ "pestanas": pestanas, "activa": activa })
    }

    /// Vuelve a montar un árbol de paneles guardado.
    fn arbol_a_widget(self: &Rc<Self>, t: &Rc<Pestana>, nodo: &serde_json::Value) -> Option<gtk::Widget> {
        if let Some(dir) = nodo["division"].as_str() {
            let a = self.arbol_a_widget(t, &nodo["a"]);
            let b = self.arbol_a_widget(t, &nodo["b"]);
            return match (a, b) {
                (Some(a), Some(b)) => {
                    let orientacion = if dir == "h" { gtk::Orientation::Horizontal } else { gtk::Orientation::Vertical };
                    let reparto = gtk::Paned::new(orientacion);
                    reparto.set_shrink_start_child(false);
                    reparto.set_shrink_end_child(false);
                    reparto.set_start_child(Some(&a));
                    reparto.set_end_child(Some(&b));
                    // La proporción se pone cuando ya se sabe cuánto mide.
                    let parte = nodo["posicion"].as_f64().unwrap_or(0.5).clamp(0.1, 0.9);
                    let hecho = Cell::new(false);
                    reparto.connect_notify_local(Some("max-position"), move |r, _| {
                        if !hecho.get() && r.max_position() > 0 {
                            hecho.set(true);
                            r.set_position((r.max_position() as f64 * parte) as i32);
                        }
                    });
                    Some(reparto.upcast())
                }
                (Some(x), None) | (None, Some(x)) => Some(x),
                (None, None) => None,
            };
        }
        let carpeta = nodo["carpeta"].as_str().map(str::to_string);
        let p = self.crear_panel(t, &[], carpeta)?;
        Some(p.caja.clone().upcast())
    }

    fn pestana_restaurada(self: &Rc<Self>, valor: &serde_json::Value) {
        let t = self.pestana_vacia("Terminal");
        let Some(w) = self.arbol_a_widget(&t, &valor["arbol"]) else { return };
        t.raiz.append(&w);
        let mut orden = Vec::new();
        self.nodo(&t, &w, &mut orden);
        let activo = valor["activo"].as_u64().unwrap_or(0) as usize;
        if let Some(p) = orden.get(activo).or(orden.first()) {
            *t.activo.borrow_mut() = Rc::downgrade(p);
        }
        self.registrar_pestana(&t);
    }

    /// Vuelve a abrir la ventana que se usó la última vez, con sus pestañas y
    /// paneles. Solo una: si al apagar había varias, abrir la terminal al día
    /// siguiente sacaba todas de golpe. `false` si no había nada que abrir.
    fn restaurar(app: &gtk::Application) -> bool {
        if situacion::opcion("recordar").as_deref() == Some("no") {
            return false;
        }
        let Some(guardada) = std::fs::read_to_string(archivo_sesion())
            .ok()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        else {
            return false;
        };
        let ventanas = guardada["ventanas"].as_array().cloned().unwrap_or_default();
        let ventanas: Vec<_> = ventanas
            .into_iter()
            .filter(|v| v["pestanas"].as_array().is_some_and(|p| !p.is_empty()))
            .collect();
        if ventanas.is_empty() {
            return false;
        }
        let escala = guardada["escala"].as_f64().unwrap_or(1.0).clamp(0.5, 3.0);
        for valor in ventanas.into_iter().take(1) {
            let v = Ventana::construir(app);
            v.escala.set(escala);
            for p in valor["pestanas"].as_array().into_iter().flatten() {
                v.pestana_restaurada(p);
            }
            if v.pestanas.borrow().is_empty() {
                v.pestana(None, Vec::new());
            }
            let activa = valor["activa"].as_u64().unwrap_or(0) as usize;
            let t = v.pestanas.borrow().get(activa).cloned();
            if let Some(t) = t {
                v.mostrar(&t);
            }
            v.pintar_estado();
            v.win.present();
        }
        true
    }

    /// La ventana ya se destruyó: fuera de la lista de abiertas y sus shells
    /// cortados. Sin esto, algún cierre que aún la sujeta la dejaba viva: el
    /// guardado de cada minuto la contaba y al día siguiente salían dos ventanas.
    fn soltar(self: &Rc<Self>) {
        VENTANAS.with(|w| w.borrow_mut().retain(|x| x.upgrade().is_some_and(|x| !Rc::ptr_eq(&x, self))));
        let pestanas: Vec<Rc<Pestana>> = self.pestanas.borrow_mut().drain(..).collect();
        for t in pestanas {
            for p in t.paneles.borrow_mut().drain(..) {
                let pid = p.pid();
                if pid > 0 {
                    unsafe { libc::kill(pid, libc::SIGHUP) };
                }
            }
        }
    }

    /// Antes de cerrarse: si es la última ventana, guarda la sesión.
    fn antes_de_cerrar(&self) {
        let vivas = VENTANAS.with(|v| v.borrow().iter().filter(|w| w.upgrade().is_some()).count());
        if vivas <= 1 {
            guardar_sesion();
        }
    }

    // ── Cerrar con lo que está en marcha ─────────────────────────────

    /// Si hay programas en marcha, pregunta antes de `hacer`.
    fn confirmar(self: &Rc<Self>, titulo: &str, programas: Vec<String>, boton: &str, hacer: impl Fn(&Rc<Ventana>) + 'static) {
        if programas.is_empty() {
            hacer(self);
            return;
        }
        let mut lista = programas;
        lista.sort();
        lista.dedup();
        let detalle = format!("Sigue en marcha: {}. Si cierras, se cortará.", lista.join(", "));
        let v = Rc::downgrade(self);
        self.paleta.abrir_formulario(titulo, &detalle, Vec::new(), boton, false, move |_, _| {
            if let Some(v) = v.upgrade() {
                hacer(&v);
            }
        });
    }

    fn cerrar_pestana_preguntando(self: &Rc<Self>, t: &Rc<Pestana>) {
        let corriendo = en_marcha(&t.paneles.borrow());
        let t = t.clone();
        self.confirmar("¿Cerrar la pestaña?", corriendo, "Cerrar la pestaña", move |v| v.cerrar_pestana(&t));
    }

    fn cerrar_panel_preguntando(self: &Rc<Self>, t: &Rc<Pestana>, p: &Rc<Panel>) {
        let corriendo = en_marcha(std::slice::from_ref(p));
        let (t, p) = (t.clone(), p.clone());
        self.confirmar("¿Cerrar el panel?", corriendo, "Cerrar el panel", move |v| v.cerrar_panel(&t, &p));
    }

    fn menu(self: &Rc<Self>, t: &Rc<Pestana>, p: &Rc<Panel>, enlace: Option<String>, x: f64, y: f64) {
        let m = Menu::nuevo(&p.lienzo);
        let con = |f: Box<dyn Fn(&Rc<Ventana>)>| {
            let v = Rc::downgrade(self);
            move || {
                if let Some(v) = v.upgrade() {
                    f(&v);
                }
            }
        };
        if let Some(e) = enlace {
            let e2 = e.clone();
            m.opcion("Abrir enlace", "Ctrl+clic", move || lienzo::abrir_enlace(&e));
            m.opcion("Copiar enlace", "", {
                let l = p.lienzo.clone();
                move || l.clipboard().set_text(&e2)
            });
            m.separador();
        }
        // Acciones del bloque (la orden) que hay bajo el puntero.
        if let Some(id) = p.estado.bloque_en(x, y) {
            let accion = |texto: &str, f: fn(&Panel, i64)| {
                let p = Rc::downgrade(p);
                m.opcion(texto, "", move || {
                    if let Some(p) = p.upgrade() {
                        f(&p, id);
                    }
                });
            };
            accion("Copiar la orden", |p, id| p.copiar_orden(id));
            accion("Copiar la salida", |p, id| p.copiar_salida(id));
            accion("Repetir la orden", |p, id| p.repetir(id));
            accion("Plegar o desplegar la salida", |p, id| p.estado.plegar(id));
            accion("Guardar la orden…", |p, id| p.guardar_orden(id));
            // Las carpetas que menciona la orden (`cd ~/x`, `ls fotos`, `pwd`…).
            for r in p.rutas(id) {
                let texto = format!("Abrir {} en Archivos", situacion::ruta_bonita(&r.to_string_lossy()));
                let p = Rc::downgrade(p);
                m.opcion(&texto, "", move || {
                    if let Some(p) = p.upgrade() {
                        p.abrir_en_archivos(&r);
                    }
                });
            }
            m.separador();
        }
        let copiar = m.opcion("Copiar", "Ctrl+Mayús+C", {
            let e = p.estado.clone();
            move || e.copiar()
        });
        copiar.set_sensitive(p.estado.texto_seleccionado().is_some());
        m.opcion("Pegar", "Ctrl+Mayús+V", {
            let p = Rc::downgrade(p);
            move || {
                if let Some(p) = p.upgrade() {
                    p.pegar();
                }
            }
        });
        m.opcion("Seleccionar todo", "Ctrl+Mayús+A", {
            let e = p.estado.clone();
            move || e.seleccionar_todo()
        });
        m.separador();
        m.opcion("Paleta de órdenes…", "Ctrl+Mayús+P", con(Box::new(|v| v.abrir_paleta())));
        m.opcion("Buscar…", "Ctrl+Mayús+F", con(Box::new(|v| v.abrir_busqueda())));
        m.separador();
        m.opcion("Dividir a la derecha", "Ctrl+Mayús+D", con(Box::new(|v| v.dividir(gtk::Orientation::Horizontal))));
        m.opcion("Dividir hacia abajo", "Ctrl+Mayús+E", con(Box::new(|v| v.dividir(gtk::Orientation::Vertical))));
        if t.varios() {
            let (t2, p2) = (Rc::downgrade(t), Rc::downgrade(p));
            m.opcion(
                "Cerrar este panel",
                "Ctrl+Mayús+W",
                con(Box::new(move |v| {
                    if let (Some(t), Some(p)) = (t2.upgrade(), p2.upgrade()) {
                        v.cerrar_panel_preguntando(&t, &p);
                    }
                })),
            );
        }
        m.separador();
        m.opcion("Nueva pestaña", "Ctrl+Mayús+T", con(Box::new(|v| v.pestana(v.carpeta_actual(), Vec::new()))));
        m.opcion(
            "Nueva ventana",
            "Ctrl+Mayús+N",
            con(Box::new(|v| {
                if let Some(app) = v.win.application() {
                    Ventana::nueva(&app, v.carpeta_actual(), Vec::new());
                }
            })),
        );
        m.opcion(
            if self.editor_si.get() { "Quitar el editor de órdenes" } else { "Poner el editor de órdenes" },
            "Ctrl+Mayús+I",
            con(Box::new(|v| v.alternar_editor())),
        );
        m.opcion(
            "Barra lateral",
            "Ctrl+Mayús+B",
            con(Box::new(|v| v.boton_lateral.set_active(!v.boton_lateral.is_active()))),
        );
        m.opcion(
            "Abrir esta carpeta en Archivos",
            "",
            con(Box::new(|v| {
                if let Some(c) = v.carpeta_actual() {
                    crate::abrir_modo(&["archivos", &c]);
                }
            })),
        );
        m.abrir(x, y);
    }
}
