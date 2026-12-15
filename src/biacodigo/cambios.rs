//! Git en la ventana: la página «Cambios» de la barra lateral (Ctrl+Mayús+G)
//! con lo preparado y lo sin preparar, el mensaje y «Confirmar»; la rama en
//! el pie (pulsando, cambiar de rama o crear una); quién escribió la línea
//! del cursor, también en el pie; el margen de cada pestaña (margen.rs) y la
//! vista de diferencias (diferencias.rs).
//!
//! El estado se vuelve a pedir a git cuando cambia algo en `.git` (el índice,
//! HEAD, `logs/HEAD`), al volver a la ventana, al guardar y al terminar una
//! orden en una terminal de abajo. Nunca se sube nada solo: «Subir» y «Traer»
//! se ejecutan a la vista en una terminal de abajo, donde git puede pedir la
//! contraseña.

use super::git::{self, Entrada, Estado, Rama};
use super::{Pestana, Ventana, proyecto};
use crate::barra::{boton_icono, clase};
use crate::dialogo::{self, Tono};
use crate::menu::Menu;
use crate::terminal::paleta::Elemento;
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};

pub const ICONO_RAMA: &str = "lumen-rama-symbolic";

/// El icono de rama (Adwaita no tiene): se deja en la caché y se añade al tema.
pub fn instalar_icono() {
    const SVG: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16"><g fill="#2e3436"><circle cx="4" cy="3" r="2"/><circle cx="4" cy="13" r="2"/><circle cx="12" cy="4" r="2"/><rect x="3" y="4" width="2" height="8"/><path d="M11 5.5h2V7c0 2.8-2.2 5-5 5H5v-2h3c1.7 0 3-1.3 3-3z"/></g></svg>"##;
    let carpeta = glib::user_cache_dir().join("lumen").join("iconos");
    let ruta = carpeta.join(format!("{ICONO_RAMA}.svg"));
    if std::fs::read_to_string(&ruta).ok().as_deref() != Some(SVG) {
        let _ = std::fs::create_dir_all(&carpeta);
        let _ = std::fs::write(&ruta, SVG);
    }
    if let Some(d) = gdk::Display::default() {
        gtk::IconTheme::for_display(&d).add_search_path(&carpeta);
    }
}

// ── La página «Cambios» ─────────────────────────────────────────────────────

/// Qué hay en cada fila de la lista.
#[derive(Clone)]
enum Fila {
    Titulo,
    Archivo(Entrada, bool),
}

pub struct PanelCambios {
    pub raiz: gtk::Box,
    pila: gtk::Stack,
    rama: gtk::Label,
    mensaje: gtk::TextView,
    pista: gtk::Label,
    b_confirmar: gtk::Button,
    lista: gtk::ListBox,
    vacio: gtk::Label,
    filas: RefCell<Vec<Fila>>,
    ventana: RefCell<Weak<Ventana>>,
}

impl PanelCambios {
    pub fn nuevo() -> Rc<Self> {
        // Sin git: ofrecer empezar.
        let sin = gtk::Box::new(gtk::Orientation::Vertical, 10);
        sin.set_valign(gtk::Align::Start);
        sin.set_margin_top(20);
        let t = gtk::Label::new(Some("Esta carpeta no usa git."));
        t.add_css_class("terminal-lateral-detalle");
        t.set_wrap(true);
        let b_iniciar = gtk::Button::with_label("Empezar a usar git aquí");
        b_iniciar.add_css_class("ajustes-boton");
        b_iniciar.set_halign(gtk::Align::Center);
        sin.append(&t);
        sin.append(&b_iniciar);

        // Cabecera: rama, refrescar, más.
        let rama = gtk::Label::new(None);
        rama.set_ellipsize(pango::EllipsizeMode::End);
        rama.set_xalign(0.0);
        let dentro = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        dentro.append(&gtk::Image::from_icon_name(ICONO_RAMA));
        dentro.append(&rama);
        let b_rama = gtk::Button::new();
        b_rama.set_child(Some(&dentro));
        b_rama.add_css_class("plano");
        b_rama.set_hexpand(true);
        b_rama.set_tooltip_text(Some("Cambiar de rama o crear una"));
        let b_refrescar = boton_icono("view-refresh-symbolic", "Volver a mirar");
        let b_mas = boton_icono("view-more-symbolic", "Más (subir, traer, historial…)");
        for b in [&b_refrescar, &b_mas] {
            b.add_css_class("mini");
        }
        let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        cabeza.add_css_class("biacodigo-arbol-cabeza");
        cabeza.append(&b_rama);
        cabeza.append(&b_refrescar);
        cabeza.append(&b_mas);

        // El mensaje, con su pista encima mientras está vacío.
        let mensaje = gtk::TextView::new();
        mensaje.set_wrap_mode(gtk::WrapMode::WordChar);
        mensaje.add_css_class("biacodigo-mensaje");
        mensaje.set_top_margin(6);
        mensaje.set_bottom_margin(6);
        mensaje.set_left_margin(8);
        mensaje.set_right_margin(8);
        let pista = gtk::Label::new(Some("Mensaje del commit (Ctrl+Intro)"));
        pista.add_css_class("tenue");
        pista.set_halign(gtk::Align::Start);
        pista.set_valign(gtk::Align::Start);
        pista.set_margin_start(9);
        pista.set_margin_top(6);
        pista.set_can_target(false);
        let capas = gtk::Overlay::new();
        let rollo_mensaje = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(54)
            .max_content_height(160)
            .propagate_natural_height(true)
            .child(&mensaje)
            .build();
        capas.set_child(Some(&rollo_mensaje));
        capas.add_overlay(&pista);
        let b_confirmar = gtk::Button::with_label("Confirmar");
        b_confirmar.add_css_class("ajustes-boton");
        b_confirmar.add_css_class("destacado");

        let lista = gtk::ListBox::new();
        lista.add_css_class("terminal-lateral-lista");
        lista.add_css_class("biacodigo-cambios");
        lista.set_activate_on_single_click(true);
        lista.set_selection_mode(gtk::SelectionMode::None);
        let vacio = gtk::Label::new(Some("Nada que confirmar: todo está como en el último commit."));
        vacio.add_css_class("terminal-lateral-detalle");
        vacio.set_wrap(true);
        vacio.set_margin_top(10);
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&lista)
            .build();
        let repo = gtk::Box::new(gtk::Orientation::Vertical, 6);
        repo.append(&capas);
        repo.append(&b_confirmar);
        repo.append(&vacio);
        repo.append(&rollo);

        let pila = gtk::Stack::new();
        pila.add_named(&repo, Some("repo"));
        pila.add_named(&sin, Some("sin"));
        pila.set_vexpand(true);
        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 4);
        raiz.append(&cabeza);
        raiz.append(&pila);

        let p = Rc::new(Self {
            raiz,
            pila,
            rama,
            mensaje,
            pista,
            b_confirmar,
            lista,
            vacio,
            filas: RefCell::default(),
            ventana: RefCell::new(Weak::new()),
        });
        let con = |b: &gtk::Button, f: fn(&Rc<Ventana>, &gtk::Button)| {
            let w = Rc::downgrade(&p);
            b.connect_clicked(move |b| {
                if let Some(v) = w.upgrade().and_then(|p| p.ventana.borrow().upgrade()) {
                    f(&v, b);
                }
            });
        };
        con(&b_rama, |v, _| v.menu_ramas());
        con(&b_refrescar, |v, _| v.refrescar_git_ya());
        con(&b_mas, |v, b| v.menu_git(b));
        con(&b_iniciar, |v, _| v.iniciar_git());
        con(&p.b_confirmar, |v, _| v.confirmar());
        p.mensaje.buffer().connect_changed({
            let pista = p.pista.clone();
            move |b| pista.set_visible(b.char_count() == 0)
        });
        let teclas = gtk::EventControllerKey::new();
        teclas.connect_key_pressed({
            let w = Rc::downgrade(&p);
            move |_, tecla, _, mods| {
                let intro = matches!(tecla, gdk::Key::Return | gdk::Key::KP_Enter);
                if intro
                    && mods.contains(gdk::ModifierType::CONTROL_MASK)
                    && let Some(v) = w.upgrade().and_then(|p| p.ventana.borrow().upgrade())
                {
                    v.confirmar();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        p.mensaje.add_controller(teclas);
        p.lista.connect_row_activated({
            let w = Rc::downgrade(&p);
            move |_, fila| {
                let Some(p) = w.upgrade() else { return };
                let f = p.filas.borrow().get(fila.index().max(0) as usize).cloned();
                if let (Some(Fila::Archivo(e, preparado)), Some(v)) = (f, p.ventana.borrow().upgrade()) {
                    v.ver_diff(&e, preparado);
                }
            }
        });
        p
    }

    pub fn texto_mensaje(&self) -> String {
        let b = self.mensaje.buffer();
        b.text(&b.start_iter(), &b.end_iter(), false).to_string()
    }

    pub fn limpiar_mensaje(&self) {
        self.mensaje.buffer().set_text("");
    }

    pub fn enfocar_mensaje(&self) {
        self.mensaje.grab_focus();
    }

    /// Pinta el estado (`None`: no es un repositorio).
    pub fn poner(&self, estado: Option<&Estado>) {
        let Some(e) = estado else {
            self.pila.set_visible_child_name("sin");
            self.rama.set_text("sin git");
            return;
        };
        self.pila.set_visible_child_name("repo");
        self.rama.set_text(&e.rotulo_rama());
        self.lista.remove_all();
        let mut filas = Vec::new();
        let preparadas: Vec<Entrada> = e.preparadas().cloned().collect();
        let sin: Vec<Entrada> = e.sin_preparar().cloned().collect();
        let n = preparadas.len();
        self.b_confirmar.set_label(&if n > 0 { format!("Confirmar ({n})") } else { "Confirmar".into() });
        self.vacio.set_visible(preparadas.is_empty() && sin.is_empty());
        if !preparadas.is_empty() {
            self.titulo("Preparados", preparadas.len(), true);
            filas.push(Fila::Titulo);
            for x in preparadas {
                self.fila(&x, true);
                filas.push(Fila::Archivo(x, true));
            }
        }
        if !sin.is_empty() {
            self.titulo("Cambios", sin.len(), false);
            filas.push(Fila::Titulo);
            for x in sin {
                self.fila(&x, false);
                filas.push(Fila::Archivo(x, false));
            }
        }
        *self.filas.borrow_mut() = filas;
    }

    fn titulo(&self, texto: &str, n: usize, preparados: bool) {
        let caja = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        let t = gtk::Label::new(Some(&format!("{} · {n}", texto.to_uppercase())));
        t.add_css_class("biacodigo-arbol-titulo");
        t.set_xalign(0.0);
        t.set_hexpand(true);
        caja.append(&t);
        let botones: Vec<(&str, &str, fn(&Rc<Ventana>))> = if preparados {
            vec![("list-remove-symbolic", "Quitar todo de lo preparado", |v| v.quitar_todo())]
        } else {
            vec![
                ("edit-undo-symbolic", "Descartar todos los cambios…", |v| v.descartar_todo()),
                ("list-add-symbolic", "Preparar todo", |v| v.preparar_todo()),
            ]
        };
        for (icono, ayuda, f) in botones {
            let b = boton_icono(icono, ayuda);
            b.add_css_class("mini");
            let w = self.ventana.borrow().clone();
            b.connect_clicked(move |_| {
                if let Some(v) = w.upgrade() {
                    f(&v);
                }
            });
            caja.append(&b);
        }
        let fila = gtk::ListBoxRow::new();
        fila.set_child(Some(&caja));
        fila.set_activatable(false);
        fila.add_css_class("biacodigo-cambios-titulo");
        self.lista.append(&fila);
    }

    fn fila(&self, e: &Entrada, preparado: bool) {
        let letra_c = e.letra(preparado);
        let letra = gtk::Label::new(Some(&letra_c.to_string()));
        letra.add_css_class("biacodigo-git-letra");
        letra.add_css_class(clase_letra(letra_c));
        letra.set_width_chars(2);
        let (carpeta, nombre) = match e.ruta.rsplit_once('/') {
            Some((c, n)) => (c.to_string(), n.to_string()),
            None => (String::new(), e.ruta.clone()),
        };
        let n = gtk::Label::new(Some(&nombre));
        n.set_xalign(0.0);
        n.set_ellipsize(pango::EllipsizeMode::Middle);
        n.add_css_class(clase_letra(letra_c));
        if letra_c == 'D' {
            n.add_css_class("biacodigo-tachado");
        }
        let d = gtk::Label::new(Some(&carpeta));
        d.set_xalign(0.0);
        d.set_hexpand(true);
        d.set_ellipsize(pango::EllipsizeMode::Start);
        d.add_css_class("terminal-lateral-detalle");
        let caja = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        caja.append(&n);
        caja.append(&d);
        let mut ayuda = format!("{} — {}", e.ruta, git::que_es(letra_c));
        if let Some(v) = &e.vieja {
            ayuda.push_str(&format!(" (antes {v})"));
        }
        caja.set_tooltip_text(Some(&ayuda));
        let botones: Vec<(&str, &str, u8)> = if preparado {
            vec![("list-remove-symbolic", "Quitar de lo preparado", 0)]
        } else {
            let mut b = vec![("document-open-symbolic", "Abrir el archivo", 3)];
            if !e.conflicto {
                b.push(("edit-undo-symbolic", if e.sin_seguir() { "Borrar el archivo nuevo…" } else { "Descartar los cambios…" }, 1));
            }
            b.push(("list-add-symbolic", if e.conflicto { "Marcar como resuelto (preparar)" } else { "Preparar" }, 2));
            b
        };
        for (icono, texto, que) in botones {
            let b = boton_icono(icono, texto);
            b.add_css_class("mini");
            b.add_css_class("biacodigo-cambios-boton");
            let (w, e) = (self.ventana.borrow().clone(), e.clone());
            b.connect_clicked(move |_| {
                let Some(v) = w.upgrade() else { return };
                match que {
                    0 => v.quitar(vec![e.ruta.clone()]),
                    1 => v.descartar(vec![e.clone()]),
                    2 => v.preparar(vec![e.ruta.clone()]),
                    _ => {
                        if let Some(r) = v.raiz() {
                            v.abrir(r.join(&e.ruta), None);
                        }
                    }
                }
            });
            caja.append(&b);
        }
        caja.append(&letra);
        let fila = gtk::ListBoxRow::new();
        fila.set_child(Some(&caja));
        self.lista.append(&fila);
    }
}

/// La clase de color de una letra de git.
pub fn clase_letra(c: char) -> &'static str {
    match c {
        'A' | 'U' => "biacodigo-git-nuevo",
        'D' | 'C' => "biacodigo-git-borrado",
        'R' => "biacodigo-git-renombrado",
        _ => "biacodigo-git-cambiado",
    }
}

/// Lo que ve el árbol: letra por archivo y las carpetas con algo dentro.
pub fn para_arbol(e: &Estado) -> (HashMap<String, char>, HashSet<String>) {
    let mut letras = HashMap::new();
    let mut carpetas = HashSet::new();
    for x in &e.entradas {
        letras.insert(x.ruta.clone(), x.letra_arbol());
        let mut r = x.ruta.as_str();
        while let Some((padre, _)) = r.rsplit_once('/') {
            if !carpetas.insert(padre.to_string()) {
                break;
            }
            r = padre;
        }
    }
    (letras, carpetas)
}

// ── La ventana ──────────────────────────────────────────────────────────────

impl Ventana {
    pub(super) fn conectar_git(self: &Rc<Self>) {
        *self.cambios.ventana.borrow_mut() = Rc::downgrade(self);
        *self.diferencias.ventana.borrow_mut() = Rc::downgrade(self);
        self.pila_lateral.add_named(&self.cambios.raiz, Some("cambios"));
        self.pila.add_named(&self.diferencias.raiz, Some("diferencias"));
        let w = Rc::downgrade(self);
        self.b_rama.connect_clicked(move |_| {
            if let Some(v) = w.upgrade() {
                v.menu_ramas();
            }
        });
    }

    fn es_git(&self) -> bool {
        self.git.borrow().is_some()
    }

    /// Vigila la carpeta `.git` (índice, HEAD) y `logs/HEAD` (commits, cambios
    /// de rama): lo que se haga con git desde cualquier sitio se ve aquí.
    pub(super) fn vigilar_git(self: &Rc<Self>, raiz: &Path) {
        self.vigias_git.borrow_mut().clear();
        let raiz = raiz.to_path_buf();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let r = raiz.clone();
            let Some(carpeta) = gio::spawn_blocking(move || git::carpeta_git(&r)).await.ok().flatten() else { return };
            let Some(v) = w.upgrade() else { return };
            if v.raiz().as_deref() != Some(raiz.as_path()) {
                return;
            }
            let mut vigias = Vec::new();
            let dir = gio::File::for_path(&carpeta).monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE);
            let log = gio::File::for_path(carpeta.join("logs").join("HEAD")).monitor_file(gio::FileMonitorFlags::NONE, gio::Cancellable::NONE);
            for m in [dir, log].into_iter().flatten() {
                let w = Rc::downgrade(&v);
                m.connect_changed(move |_, f, otro, _| {
                    // Los cerrojos van y vienen: lo que cuenta es lo que queda.
                    // Ojo: git escribe «index.lock» y lo renombra a «index»; el
                    // aviso del renombrado trae «index.lock» y, aparte, «index».
                    let cerrojo = |f: &gio::File| f.basename().is_some_and(|n| n.to_string_lossy().ends_with(".lock"));
                    if cerrojo(f) && otro.is_none_or(cerrojo) {
                        return;
                    }
                    if let Some(v) = w.upgrade() {
                        v.refrescar_git();
                    }
                });
                vigias.push(m);
            }
            *v.vigias_git.borrow_mut() = vigias;
        });
    }

    /// Pide el estado cuando las cosas se calman un momento.
    pub(super) fn refrescar_git(self: &Rc<Self>) {
        if self.raiz().is_none() {
            return;
        }
        let vuelta = self.vuelta_git.get() + 1;
        self.vuelta_git.set(vuelta);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
            if let Some(v) = w.upgrade()
                && v.vuelta_git.get() == vuelta
            {
                v.refrescar_git_ya();
            }
        });
    }

    pub(super) fn refrescar_git_ya(self: &Rc<Self>) {
        let Some(raiz) = self.raiz() else { return };
        let vuelta = self.vuelta_git.get() + 1;
        self.vuelta_git.set(vuelta);
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let r = raiz.clone();
            let e = gio::spawn_blocking(move || git::estado(&r)).await.ok().flatten();
            if let Some(v) = w.upgrade()
                && v.vuelta_git.get() == vuelta
                && v.raiz().as_deref() == Some(raiz.as_path())
            {
                v.poner_estado(e);
            }
        });
    }

    fn poner_estado(self: &Rc<Self>, e: Option<Estado>) {
        let antes = self.git.borrow().clone();
        let cambio_head = antes.as_ref().map(|a| a.oid.clone()) != e.as_ref().map(|x| x.oid.clone());
        self.cambios.poner(e.as_ref());
        if let Some(a) = self.arbol.borrow().as_ref() {
            let (letras, carpetas) = e.as_ref().map(para_arbol).unwrap_or_default();
            a.poner_git(letras, carpetas);
        }
        match &e {
            Some(x) => {
                self.rama.set_text(&x.rotulo_rama());
                let mut ayuda = "Rama actual: pulsa para cambiar o crear una".to_string();
                if let Some(arriba) = &x.arriba {
                    ayuda.push_str(&format!("\nSigue a {arriba}"));
                    if x.adelante > 0 {
                        ayuda.push_str(&format!("\n↑{}: commits tuyos sin subir", x.adelante));
                    }
                    if x.atras > 0 {
                        ayuda.push_str(&format!("\n↓{}: commits del remoto sin traer", x.atras));
                    }
                }
                self.b_rama.set_tooltip_text(Some(&ayuda));
                self.b_rama.set_visible(true);
            }
            None => self.b_rama.set_visible(false),
        }
        let n = e.as_ref().map_or(0, |x| x.entradas.len());
        if let Some(i) = super::lateral::PAGINAS.iter().position(|p| p.0 == "cambios") {
            let b = &self.botones_lateral[i];
            b.set_tooltip_text(Some(&if n > 0 { format!("Cambios de git: {n} (Ctrl+Mayús+G)") } else { "Cambios de git (Ctrl+Mayús+G)".into() }));
            clase(b, "biacodigo-con-cambios", n > 0);
        }
        *self.git.borrow_mut() = e;
        if cambio_head {
            // Commit nuevo o rama distinta: el margen y la autoría, desde cero.
            for p in self.pestanas.borrow().iter() {
                self.cargar_base(p);
            }
        }
        self.refrescar_diff();
    }

    /// El texto del último commit para el margen de la pestaña.
    pub(super) fn cargar_base(self: &Rc<Self>, p: &Rc<Pestana>) {
        p.margen.autoria_vieja.set(true);
        p.margen.autoria.borrow_mut().take();
        let (Some(raiz), Some(ruta)) = (self.raiz(), p.doc.ruta()) else {
            p.margen.poner_base(None);
            return;
        };
        if !self.es_git() || !ruta.starts_with(&raiz) {
            p.margen.poner_base(None);
            return;
        }
        let rel = proyecto::relativa(&raiz, &ruta);
        let (w, wv) = (Rc::downgrade(p), Rc::downgrade(self));
        glib::spawn_future_local(async move {
            let base = gio::spawn_blocking(move || git::en_head(&raiz, &rel)).await.ok().flatten();
            if let Some(p) = w.upgrade()
                && p.doc.ruta().as_deref() == Some(ruta.as_path())
            {
                p.margen.poner_base(base);
                // Con la base ya puesta, la autoría de la línea del cursor.
                if let Some(v) = wv.upgrade()
                    && v.es_actual(&p)
                {
                    v.programar_autoria();
                }
            }
        });
    }

    // ── Autoría de la línea del cursor ──

    pub(super) fn programar_autoria(self: &Rc<Self>) {
        let Some(p) = self.actual.borrow().clone() else {
            self.autoria.set_text("");
            return;
        };
        if !p.margen.autoria_vieja.get() {
            self.pintar_autoria(&p);
            return;
        }
        self.autoria.set_text("");
        if !p.margen.tiene_base() {
            return;
        }
        let vuelta = p.margen.vuelta_autoria.get() + 1;
        p.margen.vuelta_autoria.set(vuelta);
        let (w, wp) = (Rc::downgrade(self), Rc::downgrade(&p));
        glib::timeout_add_local_once(std::time::Duration::from_millis(500), move || {
            let (Some(v), Some(p)) = (w.upgrade(), wp.upgrade()) else { return };
            if p.margen.vuelta_autoria.get() != vuelta {
                return;
            }
            let (Some(raiz), Some(ruta)) = (v.raiz(), p.doc.ruta()) else { return };
            let rel = proyecto::relativa(&raiz, &ruta);
            let texto = p.doc.texto().to_string();
            p.margen.autoria_vieja.set(false);
            glib::spawn_future_local(async move {
                let a = gio::spawn_blocking(move || git::autoria(&raiz, &rel, &texto)).await.ok().flatten();
                if p.margen.vuelta_autoria.get() != vuelta {
                    return;
                }
                *p.margen.autoria.borrow_mut() = a;
                if v.es_actual(&p) {
                    v.pintar_autoria(&p);
                }
            });
        });
    }

    fn pintar_autoria(&self, p: &Rc<Pestana>) {
        let linea = p.doc.posicion().0 as usize;
        let a = p.margen.autoria.borrow().as_ref().and_then(|v| v.get(linea.saturating_sub(1)).cloned());
        let Some(a) = a else {
            self.autoria.set_text("");
            return;
        };
        if a.sin_confirmar() {
            self.autoria.set_text("Sin confirmar");
            self.autoria.set_tooltip_text(Some("Esta línea aún no está en ningún commit"));
            return;
        }
        let ahora = glib::DateTime::now_local().map(|d| d.to_unix()).unwrap_or(0);
        self.autoria.set_text(&format!("{}, {} · {}", a.autor, git::hace(a.cuando, ahora), a.asunto));
        let fecha = glib::DateTime::from_unix_local(a.cuando)
            .ok()
            .and_then(|d| d.format("%-d/%m/%Y %H:%M").ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        self.autoria.set_tooltip_text(Some(&format!("{} · {} · {fecha}\n{}", &a.commit[..8], a.autor, a.asunto)));
    }

    // ── Margen ──

    /// Se pulsó la raya del margen en la línea `linea` (desde 0).
    pub(super) fn ver_cambio_margen(self: &Rc<Self>, p: &Rc<Pestana>, linea: usize) {
        let Some(c) = p.margen.cambio_en(linea) else { return };
        let antes = p.margen.texto_antes(&c);
        let globo = gtk::Popover::new();
        globo.add_css_class("globo");
        globo.set_has_arrow(true);
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 8);
        caja.add_css_class("biacodigo-globo-cambio");
        let titulo = if c.anadido() {
            format!("{} nuevas desde el último commit", super::buscar::plural(c.nuevo.len(), "línea", "líneas"))
        } else if c.borrado() {
            format!("Se {} aquí:", if c.viejo.len() == 1 { "borró 1 línea".to_string() } else { format!("borraron {} líneas", c.viejo.len()) })
        } else {
            "Antes era así:".to_string()
        };
        let t = gtk::Label::new(Some(&titulo));
        t.set_xalign(0.0);
        t.add_css_class("biacodigo-arbol-titulo");
        caja.append(&t);
        if !antes.is_empty() {
            let corto: String = antes.lines().take(25).collect::<Vec<_>>().join("\n");
            let mas = antes.lines().count().saturating_sub(25);
            let l = gtk::Label::new(Some(&if mas > 0 { format!("{corto}\n… y {mas} más") } else { corto }));
            l.set_xalign(0.0);
            l.set_selectable(true);
            l.add_css_class("biacodigo-antes");
            let rollo = gtk::ScrolledWindow::builder()
                .max_content_height(320)
                .max_content_width(640)
                .propagate_natural_height(true)
                .propagate_natural_width(true)
                .child(&l)
                .build();
            caja.append(&rollo);
        }
        let botones = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let b_deshacer = gtk::Button::with_label("Deshacer este cambio");
        b_deshacer.add_css_class("ajustes-boton");
        let b_ant = boton_icono("go-up-symbolic", "Cambio anterior (Mayús+Alt+F5)");
        let b_sig = boton_icono("go-down-symbolic", "Cambio siguiente (Alt+F5)");
        let b_diff = gtk::Button::with_label("Ver el archivo entero");
        b_diff.add_css_class("ajustes-boton");
        b_diff.set_tooltip_text(Some("Las diferencias del archivo, por trozos"));
        botones.append(&b_deshacer);
        botones.append(&b_diff);
        let hueco = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        hueco.set_hexpand(true);
        botones.append(&hueco);
        botones.append(&b_ant);
        botones.append(&b_sig);
        caja.append(&botones);
        globo.set_child(Some(&caja));
        globo.set_parent(&p.margen.renderer);
        // Apunta a la línea en el margen.
        let vista = &p.doc.vista;
        if let Some(it) = p.doc.buf.iter_at_line(linea as i32) {
            let (y, alto) = vista.line_yrange(&it);
            let (_, yv) = vista.buffer_to_window_coords(gtk::TextWindowType::Widget, 0, y);
            let punto = vista.compute_point(&p.margen.renderer, &gtk::graphene::Point::new(0.0, yv as f32));
            let ancho = p.margen.renderer.width();
            if let Some(pt) = punto {
                globo.set_pointing_to(Some(&gdk::Rectangle::new(0, pt.y() as i32, ancho.max(1), alto.max(1))));
            }
        }
        globo.set_position(gtk::PositionType::Right);
        globo.connect_closed(|g| {
            let g = g.clone();
            glib::idle_add_local_once(move || g.unparent());
        });
        let wp = Rc::downgrade(p);
        let g = globo.clone();
        let c2 = c.clone();
        b_deshacer.connect_clicked(move |_| {
            g.popdown();
            if let Some(p) = wp.upgrade() {
                p.margen.deshacer(&c2);
            }
        });
        for (b, adelante) in [(&b_ant, false), (&b_sig, true)] {
            let (w, wp, g) = (Rc::downgrade(self), Rc::downgrade(p), globo.clone());
            b.connect_clicked(move |_| {
                g.popdown();
                if let (Some(v), Some(p)) = (w.upgrade(), wp.upgrade()) {
                    v.ir_cambio_desde(&p, linea, adelante, true);
                }
            });
        }
        let (w, g) = (Rc::downgrade(self), globo.clone());
        b_diff.connect_clicked(move |_| {
            g.popdown();
            if let Some(v) = w.upgrade() {
                v.diff_actual();
            }
        });
        globo.popup();
        // Si no, la etiqueta (seleccionable) se lleva el foco y sale toda seleccionada.
        b_deshacer.grab_focus();
    }

    /// Alt+F5 / Mayús+Alt+F5: al cambio siguiente o anterior del archivo.
    pub(super) fn ir_cambio(self: &Rc<Self>, adelante: bool) {
        let Some(p) = self.actual.borrow().clone() else { return };
        let linea = (p.doc.posicion().0 - 1).max(0) as usize;
        self.ir_cambio_desde(&p, linea, adelante, false);
    }

    fn ir_cambio_desde(self: &Rc<Self>, p: &Rc<Pestana>, linea: usize, adelante: bool, abrir_globo: bool) {
        if !p.margen.tiene_base() {
            self.avisar("Este archivo no está en el último commit.");
            return;
        }
        let Some(c) = p.margen.vecino(linea, adelante) else {
            self.avisar("Sin cambios desde el último commit.");
            return;
        };
        let destino = if c.borrado() { c.nuevo.start.saturating_sub(1) } else { c.nuevo.start };
        self.apuntar_salto();
        p.doc.ir_a(destino as i32 + 1, 1);
        let total = p.margen.cambios.borrow().len();
        let i = p.margen.cambios.borrow().iter().position(|x| *x == c).map_or(0, |i| i + 1);
        self.avisar(&format!("Cambio {i} de {total}"));
        if abrir_globo {
            let (w, wp) = (Rc::downgrade(self), Rc::downgrade(p));
            // Cuando la vista ya se movió.
            glib::timeout_add_local_once(std::time::Duration::from_millis(120), move || {
                if let (Some(v), Some(p)) = (w.upgrade(), wp.upgrade()) {
                    v.ver_cambio_margen(&p, destino);
                }
            });
        }
    }

    // ── Operaciones ──

    /// Ejecuta `f` con git en un hilo; al acabar, refresca y avisa (o enseña el error).
    /// `hecho`: lo que se dice si va bien; `intento`: «preparar el archivo»…
    pub(super) fn con_git(self: &Rc<Self>, hecho: &str, intento: &str, f: impl FnOnce(&Path) -> Result<String, String> + Send + 'static) {
        let Some(raiz) = self.raiz() else { return };
        let w = Rc::downgrade(self);
        let (que, intento) = (hecho.to_string(), intento.to_string());
        glib::spawn_future_local(async move {
            let r = gio::spawn_blocking(move || f(&raiz)).await.unwrap_or_else(|_| Err("git se cortó.".into()));
            let Some(v) = w.upgrade() else { return };
            match r {
                Ok(t) => v.avisar(if t.is_empty() { &que } else { &t }),
                Err(e) => {
                    dialogo::preguntar(&v.win, &format!("No se pudo {intento}"), &e, &[("Entendido", Tono::Normal)], None).await;
                }
            }
            v.refrescar_git_ya();
            v.mirar_fuera();
            v.refrescar_archivos();
        });
    }

    /// Las pestañas con cambios sin guardar de estos archivos (relativos).
    fn sin_guardar(&self, rutas: &[String]) -> Vec<String> {
        let Some(raiz) = self.raiz() else { return Vec::new() };
        self.pestanas
            .borrow()
            .iter()
            .filter(|p| p.doc.buf.is_modified())
            .filter_map(|p| p.doc.ruta())
            .map(|r| proyecto::relativa(&raiz, &r))
            .filter(|r| rutas.is_empty() || rutas.contains(r))
            .collect()
    }

    pub(super) fn preparar(self: &Rc<Self>, rutas: Vec<String>) {
        let sucias = self.sin_guardar(&rutas);
        let texto = if sucias.is_empty() {
            format!("Preparado: {}.", rutas.join(", "))
        } else {
            format!("Preparado lo guardado en disco ({} tiene cambios sin guardar).", sucias.join(", "))
        };
        self.con_git(&texto, "preparar", move |r| git::preparar(r, &rutas).map(|_| String::new()));
    }

    pub(super) fn preparar_todo(self: &Rc<Self>) {
        self.con_git("Todo preparado.", "preparar todo", |r| git::preparar_todo(r).map(|_| String::new()));
    }

    pub(super) fn quitar(self: &Rc<Self>, rutas: Vec<String>) {
        let hay = self.git.borrow().as_ref().is_some_and(|e| e.oid.is_some());
        self.con_git("Quitado de lo preparado.", "quitarlo de lo preparado", move |r| git::quitar(r, &rutas, hay).map(|_| String::new()));
    }

    pub(super) fn quitar_todo(self: &Rc<Self>) {
        let rutas: Vec<String> = self.git.borrow().as_ref().map(|e| e.preparadas().map(|x| x.ruta.clone()).collect()).unwrap_or_default();
        if !rutas.is_empty() {
            self.quitar(rutas);
        }
    }

    /// Descartar: vuelve a lo preparado (o al commit). Los nuevos sin seguir
    /// van a la papelera. Siempre pregunta.
    pub(super) fn descartar(self: &Rc<Self>, entradas: Vec<Entrada>) {
        if entradas.is_empty() {
            return;
        }
        let rutas: Vec<String> = entradas.iter().map(|e| e.ruta.clone()).collect();
        let sucias = self.sin_guardar(&rutas);
        if !sucias.is_empty() {
            self.avisar(&format!("{} tiene cambios sin guardar: guárdalos o deshazlos antes.", sucias.join(", ")));
            return;
        }
        let v = self.clone();
        glib::spawn_future_local(async move {
            let nuevos: Vec<String> = entradas.iter().filter(|e| e.sin_seguir()).map(|e| e.ruta.clone()).collect();
            let seguidos: Vec<String> = entradas.iter().filter(|e| !e.sin_seguir() && !e.conflicto).map(|e| e.ruta.clone()).collect();
            let nombre = |v: &[String]| if v.len() == 1 { format!("«{}»", v[0]) } else { format!("{} archivos", v.len()) };
            let mut partes = Vec::new();
            if !seguidos.is_empty() {
                partes.push(format!("Los cambios sin preparar de {} se pierden (lo preparado se queda).", nombre(&seguidos)));
            }
            if !nuevos.is_empty() {
                partes.push(format!("{} {} a la papelera.", nombre(&nuevos), if nuevos.len() == 1 { "es nuevo y va" } else { "son nuevos y van" }));
            }
            let (r, _) = dialogo::preguntar(&v.win, "¿Descartar los cambios?", &partes.join("\n\n"), &[("Cancelar", Tono::Normal), ("Descartar", Tono::Peligro)], None).await;
            if r != Some(1) {
                return;
            }
            let raiz = v.raiz().unwrap_or_default();
            let mut fallos = Vec::new();
            for n in &nuevos {
                if let Err(e) = gio::File::for_path(raiz.join(n)).trash(gio::Cancellable::NONE) {
                    fallos.push(format!("{n}: {}", e.message()));
                }
            }
            if !fallos.is_empty() {
                v.avisar(&format!("No pude llevar a la papelera: {}", fallos.join("; ")));
            }
            if seguidos.is_empty() {
                v.refrescar_git_ya();
                return;
            }
            v.con_git("Cambios descartados.", "descartar los cambios", move |r| git::descartar(r, &seguidos).map(|_| String::new()));
        });
    }

    pub(super) fn descartar_todo(self: &Rc<Self>) {
        let v: Vec<Entrada> = self.git.borrow().as_ref().map(|e| e.sin_preparar().filter(|x| !x.conflicto).cloned().collect()).unwrap_or_default();
        self.descartar(v);
    }

    /// «Confirmar»: con lo preparado; si no hay nada, ofrece prepararlo todo.
    pub(super) fn confirmar(self: &Rc<Self>) {
        let Some(e) = self.git.borrow().clone() else { return };
        let mensaje = self.cambios.texto_mensaje();
        if mensaje.trim().is_empty() {
            self.mostrar_lateral("cambios");
            self.cambios.enfocar_mensaje();
            self.avisar("Escribe primero el mensaje del commit.");
            return;
        }
        if e.entradas.iter().any(|x| x.conflicto) {
            self.avisar("Hay archivos en conflicto: resuélvelos y prepáralos antes de confirmar.");
            return;
        }
        let preparadas = e.preparadas().count();
        let sin = e.sin_preparar().count();
        if preparadas == 0 && sin == 0 {
            self.avisar("No hay nada que confirmar.");
            return;
        }
        let v = self.clone();
        glib::spawn_future_local(async move {
            let sucias = v.sin_guardar(&[]);
            let mut todo = false;
            if preparadas == 0 {
                let cuales = if sin == 1 { "el archivo con cambios".to_string() } else { format!("los {sin} archivos con cambios") };
                let mut texto = format!("No hay nada preparado. ¿Preparo {cuales} y confirmo?");
                if !sucias.is_empty() {
                    texto.push_str(&format!("\n\nSin guardar: {}. Se confirma lo que hay en disco.", sucias.join(", ")));
                }
                let (r, _) = dialogo::preguntar(&v.win, "¿Confirmar todo?", &texto, &[("Cancelar", Tono::Normal), ("Preparar todo y confirmar", Tono::Destacado)], None).await;
                if r != Some(1) {
                    return;
                }
                todo = true;
            } else if !sucias.is_empty() {
                let texto = format!("Sin guardar: {}. Se confirma lo preparado; lo de las pestañas no entra.", sucias.join(", "));
                let (r, _) = dialogo::preguntar(&v.win, "Hay archivos sin guardar", &texto, &[("Cancelar", Tono::Normal), ("Confirmar así", Tono::Destacado)], None).await;
                if r != Some(1) {
                    return;
                }
            }
            let Some(raiz) = v.raiz() else { return };
            let m = mensaje.clone();
            let r = gio::spawn_blocking(move || {
                if todo {
                    git::preparar_todo(&raiz)?;
                }
                git::confirmar(&raiz, &m)
            })
            .await
            .unwrap_or_else(|_| Err("git se cortó.".into()));
            match r {
                Ok(t) => {
                    v.cambios.limpiar_mensaje();
                    v.avisar(&format!("Confirmado: {t}"));
                }
                Err(e) => {
                    dialogo::preguntar(&v.win, "No se pudo confirmar", &e, &[("Entendido", Tono::Normal)], None).await;
                }
            }
            v.refrescar_git_ya();
        });
    }

    pub(super) fn iniciar_git(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.con_git("Repositorio git creado.", "empezar a usar git", move |r| git::iniciar(r).map(|_| String::new()));
        // La carpeta .git es nueva: hay que vigilarla.
        glib::timeout_add_local_once(std::time::Duration::from_millis(600), move || {
            if let Some(v) = w.upgrade()
                && let Some(r) = v.raiz()
            {
                v.vigilar_git(&r);
                if let Some(a) = v.arbol.borrow().as_ref() {
                    a.refrescar_ignorados();
                }
            }
        });
    }

    // ── Ramas ──

    pub(super) fn menu_ramas(self: &Rc<Self>) {
        let Some(raiz) = self.raiz() else { return };
        if !self.es_git() {
            self.mostrar_lateral("cambios");
            return;
        }
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let lista = gio::spawn_blocking(move || git::ramas(&raiz)).await.unwrap_or_default();
            let Some(v) = w.upgrade() else { return };
            let mut elementos = Vec::new();
            let w = Rc::downgrade(&v);
            elementos.push(Elemento {
                titulo: "Rama nueva…".into(),
                detalle: "Sale de donde estás ahora".into(),
                atajo: String::new(),
                icono: "list-add-symbolic",
                grupo: 0,
                solo_buscando: false,
                hacer: Rc::new(move || {
                    if let Some(v) = w.upgrade() {
                        v.pedir_rama_nueva();
                    }
                }),
            });
            for r in lista {
                let w = Rc::downgrade(&v);
                let actual = r.actual;
                let r2 = r.clone();
                elementos.push(Elemento {
                    titulo: if actual { format!("{}  ✓", r.nombre) } else { r.nombre.clone() },
                    detalle: format!("{} · {}", r.cuando, r.asunto),
                    atajo: if actual { "actual".into() } else if r.remota { "remota".into() } else { String::new() },
                    icono: ICONO_RAMA,
                    grupo: if r.remota { 2 } else { 1 },
                    solo_buscando: false,
                    hacer: Rc::new(move || {
                        if let Some(v) = w.upgrade()
                            && !actual
                        {
                            v.cambiar_rama(r2.clone());
                        }
                    }),
                });
            }
            v.paleta.poner_ayuda("Cambiar de rama (escribe parte del nombre)");
            v.paleta.abrir_lista(elementos);
        });
    }

    fn pedir_rama_nueva(self: &Rc<Self>) {
        let w = Rc::downgrade(self);
        self.paleta.abrir_formulario("Rama nueva", "Se crea aquí y pasas a ella. Lo que no esté confirmado viene contigo.", vec![("Nombre".into(), String::new())], "Crear", false, move |valores, _| {
            let Some(v) = w.upgrade() else { return };
            let nombre = valores.first().map(|x| x.1.trim().to_string()).unwrap_or_default();
            let Some(raiz) = v.raiz() else { return };
            if !git::nombre_valido(&raiz, &nombre) {
                v.avisar(&format!("«{nombre}» no vale como nombre de rama (sin espacios, sin «..», sin ~ ^ : ? * [)."));
                return;
            }
            let n = nombre.clone();
            v.con_git(&format!("Ahora estás en la rama nueva «{nombre}»."), &format!("crear la rama «{nombre}»"), move |r| git::rama_nueva(r, &n).map(|_| String::new()));
        });
    }

    fn cambiar_rama(self: &Rc<Self>, r: Rama) {
        let v = self.clone();
        glib::spawn_future_local(async move {
            let sucias = v.sin_guardar(&[]);
            if !sucias.is_empty() {
                let (resp, _) = dialogo::preguntar(
                    &v.win,
                    "Hay archivos sin guardar",
                    &format!("{}: guárdalos antes de cambiar de rama (al cambiar, los archivos de disco cambian).", sucias.join(", ")),
                    &[("Cancelar", Tono::Normal), ("Guardar todo y cambiar", Tono::Destacado)],
                    None,
                )
                .await;
                if resp != Some(1) {
                    return;
                }
                let lista: Vec<Rc<Pestana>> = v.pestanas.borrow().iter().filter(|p| p.doc.buf.is_modified()).cloned().collect();
                for p in &lista {
                    if !v.guardar_pestana(p, false).await {
                        return;
                    }
                }
            }
            let nombre = if r.remota { r.nombre.split_once('/').map(|x| x.1.to_string()).unwrap_or(r.nombre.clone()) } else { r.nombre.clone() };
            v.con_git(&format!("Ahora estás en «{nombre}»."), &format!("cambiar a «{nombre}»"), move |raiz| git::cambiar_rama(raiz, &r).map(|_| String::new()));
        });
    }

    // ── Más ──

    /// Una orden de git a la vista, en la terminal «Git» de abajo.
    fn en_terminal(self: &Rc<Self>, orden: &str) {
        self.poner_abajo(true);
        let libre = self.abajo.terminales.borrow().iter().find(|t| t.nombre.starts_with("Git") && t.panel.libre()).cloned();
        let Some(t) = libre.or_else(|| self.nueva_terminal("Git")) else { return };
        self.ver_terminal(&t);
        let orden = orden.to_string();
        let tt = Rc::downgrade(&t);
        let intentos = Cell::new(0);
        glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
            let Some(t) = tt.upgrade() else { return glib::ControlFlow::Break };
            intentos.set(intentos.get() + 1);
            if t.panel.esperando() || intentos.get() > 30 {
                t.panel.orden(&orden, true, true);
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    pub(super) fn subir(self: &Rc<Self>) {
        let e = self.git.borrow().clone();
        match e {
            Some(e) if e.arriba.is_none() && e.rama.is_some() => {
                let rama = e.rama.unwrap_or_default();
                self.en_terminal(&format!("git push -u origin {rama}"));
            }
            Some(_) => self.en_terminal("git push"),
            None => {}
        }
    }

    pub(super) fn menu_git(self: &Rc<Self>, boton: &gtk::Button) {
        let m = Menu::nuevo(boton);
        let opcion = |m: &Menu, texto: &str, atajo: &str, f: fn(&Rc<Ventana>)| {
            let w = Rc::downgrade(self);
            m.opcion(texto, atajo, move || {
                if let Some(v) = w.upgrade() {
                    f(&v);
                }
            });
        };
        opcion(&m, "Subir los commits (push)", "", |v| v.subir());
        opcion(&m, "Traer del remoto (pull)", "", |v| v.en_terminal("git pull"));
        opcion(&m, "Mirar el remoto (fetch)", "", |v| v.en_terminal("git fetch --prune"));
        m.separador();
        opcion(&m, "Historial", "", |v| v.en_terminal("git log --graph --oneline --decorate -n 40"));
        opcion(&m, "Cambiar de rama…", "", |v| v.menu_ramas());
        opcion(&m, "Rama nueva…", "", |v| v.pedir_rama_nueva());
        m.separador();
        opcion(&m, "Preparar todo", "", |v| v.preparar_todo());
        opcion(&m, "Quitar todo de lo preparado", "", |v| v.quitar_todo());
        opcion(&m, "Descartar todos los cambios…", "", |v| v.descartar_todo());
        m.abrir(boton.width() as f64 / 2.0, boton.height() as f64);
    }

    /// Las acciones de git para Ctrl+Mayús+P.
    pub(super) fn ordenes_git(self: &Rc<Self>, v: &mut Vec<Elemento>) {
        if self.raiz().is_none() {
            return;
        }
        let mut accion = |titulo: &str, atajo: &str, icono: &'static str, f: Rc<dyn Fn(&Rc<Ventana>)>| {
            let w = Rc::downgrade(self);
            v.push(Elemento {
                titulo: titulo.to_string(),
                detalle: String::new(),
                atajo: atajo.to_string(),
                icono,
                grupo: 3,
                solo_buscando: false,
                hacer: Rc::new(move || {
                    if let Some(v) = w.upgrade() {
                        f(&v);
                    }
                }),
            });
        };
        if !self.es_git() {
            accion("Git: empezar a usar git aquí", "", ICONO_RAMA, Rc::new(|v| v.iniciar_git()));
            return;
        }
        accion("Git: cambios", "Ctrl+Mayús+G", ICONO_RAMA, Rc::new(|v| v.mostrar_lateral("cambios")));
        accion("Git: confirmar", "", "object-select-symbolic", Rc::new(|v| v.confirmar()));
        accion("Git: ver los cambios de este archivo", "", "view-dual-symbolic", Rc::new(|v| v.diff_actual()));
        accion("Git: preparar este archivo", "", "list-add-symbolic", Rc::new(|v| {
            if let Some(r) = v.rel_actual() {
                v.preparar(vec![r]);
            }
        }));
        accion("Git: cambio siguiente del archivo", "Alt+F5", "go-down-symbolic", Rc::new(|v| v.ir_cambio(true)));
        accion("Git: cambio anterior del archivo", "Mayús+Alt+F5", "go-up-symbolic", Rc::new(|v| v.ir_cambio(false)));
        accion("Git: cambiar de rama", "", ICONO_RAMA, Rc::new(|v| v.menu_ramas()));
        accion("Git: rama nueva", "", "list-add-symbolic", Rc::new(|v| v.pedir_rama_nueva()));
        accion("Git: subir los commits (push)", "", "go-up-symbolic", Rc::new(|v| v.subir()));
        accion("Git: traer del remoto (pull)", "", "go-down-symbolic", Rc::new(|v| v.en_terminal("git pull")));
        accion("Git: historial", "", "document-open-recent-symbolic", Rc::new(|v| v.en_terminal("git log --graph --oneline --decorate -n 40")));
        accion("Git: preparar todo", "", "list-add-symbolic", Rc::new(|v| v.preparar_todo()));
    }

    /// La ruta relativa de la pestaña actual.
    pub(super) fn rel_actual(&self) -> Option<String> {
        let raiz = self.raiz()?;
        let r = self.actual.borrow().as_ref()?.doc.ruta()?;
        r.starts_with(&raiz).then(|| proyecto::relativa(&raiz, &r))
    }

    /// Las diferencias del archivo de la pestaña actual (lo sin preparar; si
    /// no hay, lo preparado).
    pub(super) fn diff_actual(self: &Rc<Self>) {
        let Some(rel) = self.rel_actual() else { return };
        let e = self.git.borrow().as_ref().and_then(|e| e.de(&rel).cloned());
        match e {
            Some(e) => {
                let preparado = !e.sin_preparar();
                self.ver_diff(&e, preparado);
            }
            None => self.avisar("Este archivo está como en el último commit."),
        }
    }

    pub(super) fn raiz_o_vacia(&self) -> PathBuf {
        self.raiz().unwrap_or_default()
    }
}
