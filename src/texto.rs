//! `lumen texto [ARCHIVO…]`: editor de texto con GtkSourceView.
//!
//! Un solo proceso: cada `lumen texto` añade pestañas a la última ventana.
//! Coloreado según el tipo de archivo, buscar y reemplazar, ir a una línea,
//! mapa lateral, ajuste de línea y zoom. Las preferencias van en
//! ~/.config/lumen/texto.conf. El documento, las barras de buscar y lo de
//! leer y escribir archivos están en `crate::documento` (lo comparte con
//! Código de Lumen).

use crate::barra::{boton_icono, clase};
use crate::dialogo::{self, Tono};
use crate::documento::{self, Busqueda, Documento, GRANDE, Prefs, SelectorLenguaje};
use crate::menu::Menu;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::{Rc, Weak};

// ── Preferencias ────────────────────────────────────────────────────────────

fn ruta_prefs() -> PathBuf {
    glib::user_config_dir().join("lumen").join("texto.conf")
}

thread_local! {
    static PREFS: RefCell<Prefs> = RefCell::new(Prefs::leer(&ruta_prefs(), Prefs::default()));
    static VENTANAS: RefCell<Vec<Weak<Ventana>>> = const { RefCell::new(Vec::new()) };
}

fn prefs() -> Prefs {
    PREFS.with(|p| p.borrow().clone())
}

/// Cambia una preferencia y la aplica en todas las ventanas abiertas.
fn cambiar_prefs(f: impl FnOnce(&mut Prefs)) {
    PREFS.with(|p| f(&mut p.borrow_mut()));
    let p = prefs();
    p.guardar(&ruta_prefs());
    documento::poner_letra(p.zoom);
    VENTANAS.with(|v| {
        for w in v.borrow().iter().filter_map(Weak::upgrade) {
            for t in w.pestanas.borrow().iter() {
                t.doc.aplicar_prefs(&p);
            }
        }
    });
}

// ── Programa ────────────────────────────────────────────────────────────────

pub fn ejecutar(args: &[String]) -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("dev.lumen.Texto")
        .flags(gio::ApplicationFlags::HANDLES_COMMAND_LINE)
        .build();
    app.connect_startup(|_| {
        crate::estilo();
        documento::instalar_letra();
        documento::poner_letra(prefs().zoom);
    });
    app.connect_command_line(|app, orden| {
        let archivos: Vec<gio::File> = orden
            .arguments()
            .iter()
            .skip(1)
            .filter(|a| !a.to_string_lossy().starts_with('-'))
            .map(|a| orden.create_file_for_arg(a))
            .collect();
        let nueva = orden.arguments().iter().any(|a| a == "--ventana");
        // Los archivos van a la última ventana usada, salvo que se pida otra.
        let ventana = if nueva { None } else { VENTANAS.with(|v| v.borrow().iter().rev().find_map(Weak::upgrade)) };
        let v = ventana.unwrap_or_else(|| Ventana::nueva(app));
        if archivos.is_empty() {
            if v.pestanas.borrow().is_empty() {
                v.pestana(None);
            }
        } else {
            for f in archivos {
                v.abrir(f);
            }
        }
        v.win.present();
        0.into()
    });
    let mut todos = vec!["lumen-texto".to_string()];
    todos.extend_from_slice(args);
    app.run_with_args(&todos)
}

// ── Pestaña ─────────────────────────────────────────────────────────────────

struct Pestana {
    doc: Rc<Documento>,
    ficha: gtk::Box,
    boton: gtk::ToggleButton,
    titulo: gtk::Label,
}

// ── Ventana ─────────────────────────────────────────────────────────────────

struct Ventana {
    win: gtk::ApplicationWindow,
    fichas: gtk::Box,
    pila: gtk::Stack,
    pestanas: RefCell<Vec<Rc<Pestana>>>,
    actual: RefCell<Option<Rc<Pestana>>>,
    busqueda: Rc<Busqueda>,
    // Pie
    pos: gtk::Label,
    lenguaje: Rc<SelectorLenguaje>,
    aviso: gtk::Label,
    /// Botones del aviso de «cambió en disco».
    fuera: gtk::Box,
    /// Para no preguntar dos veces seguidas por lo mismo.
    mirando_fuera: Cell<bool>,
}

impl Ventana {
    fn nueva(app: &gtk::Application) -> Rc<Self> {
        let win = gtk::ApplicationWindow::new(app);
        win.set_title(Some("Texto"));
        win.set_default_size(980, 680);
        win.add_css_class("archivos");
        win.add_css_class("texto");

        // ── Barra superior: abrir, nuevo, pestañas, buscar, menú ──
        let b_abrir = boton_icono("document-open-symbolic", "Abrir (Ctrl+O)");
        let b_nuevo = boton_icono("tab-new-symbolic", "Nuevo (Ctrl+N)");
        let fichas = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        fichas.set_hexpand(true);
        let rollo_fichas = gtk::ScrolledWindow::builder()
            .vscrollbar_policy(gtk::PolicyType::Never)
            .hscrollbar_policy(gtk::PolicyType::External)
            .hexpand(true)
            .child(&fichas)
            .build();
        let b_buscar = boton_icono("system-search-symbolic", "Buscar (Ctrl+F)");
        let b_guardar = boton_icono("document-save-symbolic", "Guardar (Ctrl+S)");
        let b_menu = boton_icono("open-menu-symbolic", "Opciones");
        let superior = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        superior.add_css_class("archivos-superior");
        superior.add_css_class("texto-superior");
        superior.append(&b_abrir);
        superior.append(&b_nuevo);
        superior.append(&rollo_fichas);
        superior.append(&b_buscar);
        superior.append(&b_guardar);
        superior.append(&b_menu);

        let pila = gtk::Stack::new();
        pila.set_vexpand(true);

        // ── Pie: aviso, lenguaje, posición ──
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

        // La búsqueda y el selector de lenguaje preguntan por el documento
        // actual; la ventana aún no existe, así que se enlaza después.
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

        let pie = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        pie.add_css_class("archivos-pie");
        pie.append(&aviso);
        pie.append(&fuera);
        pie.append(&lenguaje.desplegable);
        pie.append(&pos);

        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        col.append(&superior);
        col.append(&pila);
        col.append(&busqueda.caja);
        col.append(&pie);
        win.set_child(Some(&col));

        let v = Rc::new(Self {
            win,
            fichas,
            pila,
            pestanas: RefCell::default(),
            actual: RefCell::default(),
            busqueda,
            pos,
            lenguaje,
            aviso,
            fuera,
            mirando_fuera: Cell::new(false),
        });
        *enlace.borrow_mut() = Rc::downgrade(&v);
        VENTANAS.with(|l| {
            let mut l = l.borrow_mut();
            l.retain(|w| w.strong_count() > 0);
            l.push(Rc::downgrade(&v));
        });
        // La ventana guarda la referencia fuerte.
        v.win.connect_destroy({
            let v = v.clone();
            move |_| {
                v.pestanas.borrow_mut().clear();
                v.actual.borrow_mut().take();
            }
        });

        let conectar = |b: &gtk::Button, f: fn(&Rc<Ventana>)| {
            let w = Rc::downgrade(&v);
            b.connect_clicked(move |_| {
                if let Some(v) = w.upgrade() {
                    f(&v);
                }
            });
        };
        conectar(&b_abrir, |v| v.elegir());
        conectar(&b_nuevo, |v| {
            v.pestana(None);
        });
        conectar(&b_buscar, |v| v.busqueda.mostrar_busqueda(false));
        conectar(&b_guardar, |v| v.guardar(false));
        conectar(&b_recargar, |v| v.resolver_fuera(true));
        conectar(&b_mantener, |v| v.resolver_fuera(false));
        b_menu.connect_clicked({
            let w = Rc::downgrade(&v);
            move |b| {
                if let Some(v) = w.upgrade() {
                    v.menu(b);
                }
            }
        });

        // Al volver a la ventana: ¿algún archivo cambió en disco?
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
                // En minúsculas: GTK llama «Left», «Escape», «Page_Down»… a las teclas.
                let nombre = tecla.to_lower().name().map(|n| n.to_lowercase()).unwrap_or_default();
                if v.busqueda.tecla(ctrl, mayus, &nombre) {
                    return glib::Propagation::Stop;
                }
                match (ctrl, mayus, nombre.as_str()) {
                    (true, false, "o") => v.elegir(),
                    (true, false, "n") | (true, false, "t") => {
                        v.pestana(None);
                    }
                    (true, false, "s") => v.guardar(false),
                    (true, true, "s") => v.guardar(true),
                    (true, false, "w") => v.cerrar_actual(),
                    (true, false, "q") => v.win.close(),
                    (true, false, "plus") | (true, false, "equal") | (true, false, "kp_add") => {
                        cambiar_prefs(|p| p.zoom = (p.zoom + 0.1).min(3.0))
                    }
                    (true, false, "minus") | (true, false, "kp_subtract") => {
                        cambiar_prefs(|p| p.zoom = (p.zoom - 0.1).max(0.5))
                    }
                    (true, false, "0") => cambiar_prefs(|p| p.zoom = 1.0),
                    (true, false, "page_down") | (true, false, "tab") => v.vecina(1),
                    (true, false, "page_up") | (true, true, "iso_left_tab") | (true, true, "tab") => v.vecina(-1),
                    _ => return glib::Propagation::Proceed,
                }
                glib::Propagation::Stop
            }
        });
        v.win.add_controller(teclas);

        // Soltar archivos encima de la ventana los abre.
        let soltar = gtk::DropTarget::new(gdk::FileList::static_type(), gdk::DragAction::COPY);
        soltar.connect_drop({
            let w = Rc::downgrade(&v);
            move |_, valor, _, _| {
                let (Some(v), Ok(lista)) = (w.upgrade(), valor.get::<gdk::FileList>()) else { return false };
                for f in lista.files() {
                    v.abrir(f);
                }
                true
            }
        });
        v.win.add_controller(soltar);

        // Al cerrar: preguntar por lo que esté sin guardar.
        v.win.connect_close_request({
            let w = Rc::downgrade(&v);
            move |_| {
                let Some(v) = w.upgrade() else { return glib::Propagation::Proceed };
                let sucias: Vec<Rc<Pestana>> =
                    v.pestanas.borrow().iter().filter(|p| p.doc.buf.is_modified()).cloned().collect();
                if sucias.is_empty() {
                    return glib::Propagation::Proceed;
                }
                glib::spawn_future_local(async move {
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

        v.win.present();
        v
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

        let p = Rc::new(Pestana { doc, ficha, boton, titulo });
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
        // Clic central en la ficha: cerrar.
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
                if let (Some(v), Some(p)) = (v.upgrade(), p.upgrade())
                    && v.es_actual(&p)
                {
                    v.lenguaje.pintar(&p.doc);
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

    fn mostrar(&self, p: &Rc<Pestana>) {
        let antes = self.actual.borrow_mut().replace(p.clone());
        self.busqueda.cambiado(antes.as_ref().map(|a| &a.doc));
        self.pila.set_visible_child(&p.doc.pagina);
        for otra in self.pestanas.borrow().iter() {
            let activa = Rc::ptr_eq(otra, p);
            otra.boton.set_active(activa);
            clase(&otra.ficha, "activa", activa);
        }
        self.pintar_ficha(p);
        self.pintar_pos(p);
        self.lenguaje.pintar(&p.doc);
        self.pintar_aviso(p);
        p.doc.vista.grab_focus();
    }

    fn vecina(&self, paso: i32) {
        let lista = self.pestanas.borrow().clone();
        let Some(actual) = self.actual.borrow().clone() else { return };
        let Some(i) = lista.iter().position(|p| Rc::ptr_eq(p, &actual)) else { return };
        let n = lista.len() as i32;
        let j = ((i as i32 + paso) % n + n) % n;
        self.mostrar(&lista[j as usize]);
    }

    fn pintar_ficha(&self, p: &Rc<Pestana>) {
        let titulo = documento::titulo_ficha(&p.doc);
        p.titulo.set_text(&titulo);
        let ruta = p.doc.ruta().map(|r| r.display().to_string());
        p.ficha.set_tooltip_text(Some(ruta.as_deref().unwrap_or("Sin guardar todavía")));
        if self.es_actual(p) {
            self.win.set_title(Some(&format!("{titulo} — Texto")));
        }
    }

    fn pintar_pos(&self, p: &Rc<Pestana>) {
        let (l, c) = p.doc.posicion();
        self.pos.set_text(&format!("Lín {l}, col {c}"));
    }

    fn pintar_aviso(&self, p: &Rc<Pestana>) {
        self.fuera.set_visible(false);
        if p.doc.convertido.get() {
            self.aviso.set_text("Convertido desde Latin-1: se guardará en UTF-8.");
            self.aviso.add_css_class("aviso");
        } else {
            self.aviso.remove_css_class("aviso");
            let ruta = p.doc.ruta().map(|r| r.display().to_string());
            self.aviso.set_text(ruta.as_deref().unwrap_or(""));
        }
    }

    // ── Cambios de fuera ──

    /// Los archivos que cambiaron en disco: si no tienen cambios nuestros se
    /// recargan solos; si los tienen, se pregunta en el pie.
    fn mirar_fuera(self: &Rc<Self>) {
        if self.mirando_fuera.get() {
            return;
        }
        for p in self.pestanas.borrow().iter() {
            if !p.doc.cambiado_fuera() {
                continue;
            }
            if !p.doc.ruta().is_some_and(|r| r.exists()) {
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
                self.aviso.set_text(&e);
            } else if self.es_actual(p) {
                self.aviso.set_text("Recargado: el archivo cambió en disco.");
            }
        }
    }

    fn resolver_fuera(self: &Rc<Self>, recargar: bool) {
        self.mirando_fuera.set(false);
        let Some(p) = self.actual.borrow().clone() else { return };
        if recargar {
            if let Err(e) = p.doc.recargar() {
                self.aviso.set_text(&e);
                return;
            }
        } else {
            p.doc.aceptar_cambio_fuera();
        }
        self.pintar_aviso(&p);
    }

    // ── Abrir ──

    fn elegir(self: &Rc<Self>) {
        let dialogo = gtk::FileDialog::builder().title("Abrir").modal(true).build();
        if let Some(dir) = self.actual.borrow().as_ref().and_then(|p| p.doc.archivo.borrow().as_ref().and_then(|f| f.parent())) {
            dialogo.set_initial_folder(Some(&dir));
        }
        let v = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(lista) = dialogo.open_multiple_future(Some(&v.win)).await {
                for i in 0..lista.n_items() {
                    if let Some(f) = lista.item(i).and_downcast::<gio::File>() {
                        v.abrir(f);
                    }
                }
            }
        });
    }

    /// Abre `f` en una pestaña: la que ya lo tenga, la vacía sin tocar, o una nueva.
    fn abrir(self: &Rc<Self>, f: gio::File) {
        let ya = self.pestanas.borrow().iter().find(|p| p.doc.es(&f)).cloned();
        if let Some(p) = ya {
            self.mostrar(&p);
            return;
        }
        let Some(ruta) = f.path() else {
            self.aviso.set_text("Solo se pueden abrir archivos locales.");
            return;
        };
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
            }
            let leido = match documento::leer_archivo(&ruta) {
                Ok(l) => l,
                Err(e) => {
                    v.aviso.set_text(&e);
                    return;
                }
            };
            // Si la pestaña actual está vacía y sin archivo, se reutiliza.
            let vacia = v.actual.borrow().clone().filter(|p| p.doc.vacio());
            let p = match vacia {
                Some(p) => p,
                None => v.pestana(Some(f.clone())),
            };
            p.doc.cargar(&f, leido);
            v.mostrar(&p);
            gtk::RecentManager::default().add_item(&f.uri());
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

    /// `true` si quedó guardada.
    async fn guardar_pestana(self: &Rc<Self>, p: &Rc<Pestana>, como: bool) -> bool {
        let destino = if como || p.doc.archivo.borrow().is_none() {
            let dialogo = gtk::FileDialog::builder().title("Guardar como").modal(true).initial_name(p.doc.nombre()).build();
            if let Some(dir) = p.doc.archivo.borrow().as_ref().and_then(|f| f.parent()) {
                dialogo.set_initial_folder(Some(&dir));
            }
            match dialogo.save_future(Some(&self.win)).await {
                Ok(f) => f,
                Err(_) => return false,
            }
        } else {
            p.doc.archivo.borrow().clone().unwrap()
        };
        match p.doc.escribir(&destino).await {
            Ok(()) => {
                self.mirando_fuera.set(false);
                self.pintar_ficha(p);
                self.pintar_aviso(p);
                gtk::RecentManager::default().add_item(&destino.uri());
                true
            }
            Err(e) => {
                let nombre = destino.parse_name();
                let permiso = e.matches(gio::IOErrorEnum::PermissionDenied);
                let texto = if permiso {
                    format!("No tienes permiso para escribir en «{nombre}». Usa «Guardar como» para otra ubicación.")
                } else {
                    format!("No pude guardar «{nombre}»: {}", e.message())
                };
                dialogo::preguntar(&self.win, "No se pudo guardar", &texto, &[("Entendido", Tono::Normal)], None).await;
                false
            }
        }
    }

    /// Pregunta qué hacer con una pestaña modificada. `true` si se puede
    /// seguir cerrando.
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
        if let Some(p) = self.actual.borrow().clone() {
            self.cerrar(&p);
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
            let lista = v.pestanas.borrow().clone();
            let i = lista.iter().position(|o| Rc::ptr_eq(o, &p)).unwrap_or(0);
            v.pestanas.borrow_mut().retain(|o| !Rc::ptr_eq(o, &p));
            v.pila.remove(&p.doc.pagina);
            v.fichas.remove(&p.ficha);
            let quedan = v.pestanas.borrow().clone();
            if quedan.is_empty() {
                v.actual.borrow_mut().take();
                v.win.destroy();
            } else if v.es_actual(&p) {
                v.mostrar(&quedan[i.min(quedan.len() - 1)]);
            }
        });
    }

    // ── Menú ──

    fn menu(self: &Rc<Self>, boton: &gtk::Button) {
        let m = Menu::nuevo(boton);
        macro_rules! opcion {
            ($texto:expr, $atajo:expr, $v:ident => $cuerpo:expr) => {{
                let w = Rc::downgrade(self);
                m.opcion($texto, $atajo, move || {
                    if let Some($v) = w.upgrade() {
                        $cuerpo;
                    }
                });
            }};
        }
        opcion!("Nueva ventana", "", v => {
            if let Some(app) = v.win.application() {
                Ventana::nueva(&app).pestana(None);
            }
        });
        opcion!("Guardar como…", "Ctrl+Mayús+S", v => v.guardar(true));
        opcion!("Ir a la línea…", "Ctrl+G", v => v.busqueda.mostrar_linea());
        if let Some(ruta) = self.actual.borrow().as_ref().and_then(|p| p.doc.ruta()) {
            let dir = ruta.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
            m.opcion("Mostrar en Archivos", "", move || crate::abrir_modo(&["archivos", &dir]));
            let dir2 = ruta.parent().map(|d| d.to_string_lossy().into_owned()).unwrap_or_default();
            m.opcion("Abrir la carpeta en Código de Lumen", "", move || crate::abrir_modo(&["biacodigo", &dir2]));
        }
        m.separador();
        let p = prefs();
        let marca = |si: bool, t: &str| format!("{}{t}", if si { "✓  " } else { "     " });
        m.opcion(&marca(p.ajuste, "Ajustar líneas largas"), "", || cambiar_prefs(|p| p.ajuste = !p.ajuste));
        m.opcion(&marca(p.mapa, "Mapa lateral"), "", || cambiar_prefs(|p| p.mapa = !p.mapa));
        m.opcion(&marca(p.numeros, "Números de línea"), "", || cambiar_prefs(|p| p.numeros = !p.numeros));
        m.opcion(&marca(p.margen, "Margen en la columna 100"), "", || cambiar_prefs(|p| p.margen = !p.margen));
        m.opcion(&marca(p.espacios, "Sangrar con espacios"), "", || cambiar_prefs(|p| p.espacios = !p.espacios));
        let sangria = p.sangria;
        m.opcion(&format!("     Ancho de sangría: {sangria}"), "", move || {
            cambiar_prefs(|p| p.sangria = match p.sangria { 2 => 4, 4 => 8, _ => 2 })
        });
        m.separador();
        m.opcion(&format!("     Tamaño de letra: {} %", (p.zoom * 100.0).round()), "Ctrl+0", || cambiar_prefs(|p| p.zoom = 1.0));
        m.abrir(boton.width() as f64 / 2.0, boton.height() as f64);
    }
}
