//! La ayuda del lenguaje en la ventana: un servidor LSP por lenguaje y
//! proyecto (rust-analyzer, pylsp, clangd), que arranca al abrir el primer
//! archivo suyo. Las pestañas se le cuentan enteras (abrir, cada cambio un
//! momento después de escribir, guardar, cerrar), y él devuelve los errores
//! mientras escribes (al margen y a «Problemas»), el autocompletado y el
//! hover (completar.rs), ir a la definición (F12 o Ctrl+clic), las
//! referencias (Mayús+F12), renombrar (F2) y formatear (Ctrl+Mayús+I, o al
//! guardar si se quiere).
//!
//! Si el servidor no está instalado, se dice una vez con la orden para
//! instalarlo. Se puede apagar por proyecto (Ctrl+Mayús+P).

use super::lsp::{self, Cliente, Edicion, Pos};
use super::problemas::{Nivel, Problema};
use super::{Pestana, Ventana, proyecto};
use crate::documento::Documento;
use crate::terminal::paleta::Elemento;
use gtk::prelude::*;
use gtk::{gdk, glib};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::time::Duration;

/// Un servidor que sabemos arrancar.
pub struct Spec {
    pub clave: &'static str,
    orden: &'static [&'static str],
    /// (id del lenguaje en GtkSourceView, id en LSP).
    lenguajes: &'static [(&'static str, &'static str)],
    instalar: &'static str,
    /// Para qué sirve, en el aviso de «no está instalado».
    para: &'static str,
}

pub const SERVIDORES: &[Spec] = &[
    Spec {
        clave: "rust-analyzer",
        orden: &["rust-analyzer"],
        lenguajes: &[("rust", "rust")],
        instalar: "sudo dnf install rust-analyzer",
        para: "Rust",
    },
    Spec {
        clave: "pylsp",
        orden: &["pylsp"],
        lenguajes: &[("python", "python"), ("python3", "python")],
        instalar: "sudo dnf install python3-lsp-server python3-lsp-ruff",
        para: "Python",
    },
    Spec {
        clave: "clangd",
        orden: &["clangd", "--background-index", "--header-insertion=never"],
        lenguajes: &[("c", "c"), ("chdr", "c"), ("cpp", "cpp"), ("cpphdr", "cpp")],
        instalar: "sudo dnf install clang-tools-extra",
        para: "C y C++",
    },
];

/// Lo que se le dice al servidor de entrada y cuando pregunta por su configuración.
fn opciones(clave: &str) -> (Value, Value) {
    match clave {
        // Su propia carpeta de compilación: así su `cargo check` no bloquea
        // el `cargo build` de la terminal (y al revés).
        "rust-analyzer" => {
            let o = json!({"cargo": {"targetDir": true}, "check": {"command": "check"}});
            (o.clone(), json!({"rust-analyzer": o}))
        }
        // pycodestyle y mccabe dan mucho ruido de estilo; con python3-lsp-ruff
        // los errores los da ruff.
        "pylsp" => (Value::Null, json!({"pylsp": {"plugins": {"pycodestyle": {"enabled": false}, "mccabe": {"enabled": false}}}})),
        _ => (Value::Null, Value::Null),
    }
}

pub fn spec_de(id_lenguaje: &str) -> Option<(&'static Spec, &'static str)> {
    SERVIDORES.iter().find_map(|s| s.lenguajes.iter().find(|(g, _)| *g == id_lenguaje).map(|(_, l)| (s, *l)))
}

enum Servidor {
    /// Arrancando: las pestañas que esperan para abrirse en él.
    Arrancando(Vec<Weak<Pestana>>),
    Listo(Rc<Cliente>),
    /// Se cayó o no arrancó: no se insiste hasta «Reiniciar».
    Muerto,
}

/// Lo de la ventana.
pub struct Lenguaje {
    servidores: RefCell<HashMap<&'static str, Servidor>>,
    /// Diagnósticos por archivo (de todos los servidores).
    diagnosticos: RefCell<HashMap<PathBuf, Vec<Problema>>>,
    vuelta_diag: Cell<u64>,
    /// Servidores que faltan y ya se dijo.
    avisados: RefCell<HashSet<&'static str>>,
    /// El progreso en el pie («rust-analyzer: indexando 40 %»).
    pub etiqueta: gtk::Label,
    progreso: RefCell<Vec<(String, String)>>,
    pub apagado: Cell<bool>,
}

impl Lenguaje {
    pub fn nuevo() -> Rc<Self> {
        let etiqueta = gtk::Label::new(None);
        etiqueta.add_css_class("biacodigo-autoria");
        etiqueta.set_ellipsize(gtk::pango::EllipsizeMode::End);
        etiqueta.set_max_width_chars(40);
        etiqueta.set_visible(false);
        Rc::new(Self {
            servidores: RefCell::default(),
            diagnosticos: RefCell::default(),
            vuelta_diag: Cell::new(0),
            avisados: RefCell::default(),
            etiqueta,
            progreso: RefCell::default(),
            apagado: Cell::new(false),
        })
    }

    pub fn apagar_todo(&self) {
        let viejos: Vec<Servidor> = self.servidores.borrow_mut().drain().map(|(_, s)| s).collect();
        for s in viejos {
            if let Servidor::Listo(c) = s {
                c.apagar();
            }
        }
        self.diagnosticos.borrow_mut().clear();
        self.progreso.borrow_mut().clear();
        self.etiqueta.set_visible(false);
    }

    fn pintar_progreso(&self) {
        let p = self.progreso.borrow();
        match p.last() {
            Some((_, t)) => {
                self.etiqueta.set_text(t);
                self.etiqueta.set_tooltip_text(Some(&p.iter().map(|x| x.1.clone()).collect::<Vec<_>>().join("\n")));
                self.etiqueta.set_visible(true);
            }
            None => self.etiqueta.set_visible(false),
        }
    }
}

/// El estado LSP de una pestaña.
#[derive(Default)]
pub struct DocLsp {
    /// (servidor, uri, id del lenguaje) cuando está abierta en él.
    abierto: RefCell<Option<(Rc<Cliente>, String)>>,
    version: Cell<i32>,
    /// Hay cambios sin contar al servidor.
    sucio: Cell<bool>,
    vuelta: Cell<u64>,
    conectado: Cell<bool>,
}

impl DocLsp {
    pub fn version(&self) -> i32 {
        self.version.get()
    }

    pub fn cliente(&self) -> Option<(Rc<Cliente>, String)> {
        self.abierto.borrow().clone().filter(|(c, _)| c.vivo())
    }
}

/// Posición LSP del iterador.
pub fn pos_de(it: &gtk::TextIter, utf8: bool) -> Pos {
    let mut a = *it;
    a.set_line_offset(0);
    let mut fin = a;
    if !fin.ends_line() {
        fin.forward_to_line_end();
    }
    let linea = a.text(&fin).to_string();
    Pos { linea: it.line() as u32, col: lsp::de_caracteres(&linea, it.line_offset() as usize, utf8) }
}

/// Iterador de una posición LSP en el búfer.
pub fn iter_de(buf: &gtk::TextBuffer, p: Pos, utf8: bool) -> gtk::TextIter {
    let total = buf.line_count();
    if p.linea as i32 >= total {
        return buf.end_iter();
    }
    let Some(mut a) = buf.iter_at_line(p.linea as i32) else { return buf.end_iter() };
    let mut fin = a;
    if !fin.ends_line() {
        fin.forward_to_line_end();
    }
    let linea = a.text(&fin).to_string();
    let c = lsp::a_caracteres(&linea, p.col, utf8);
    a.set_line_offset(c.min(linea.chars().count()) as i32);
    a
}

/// Aplica ediciones en el búfer, en un solo paso de Ctrl+Z.
pub fn aplicar_en_buffer(buf: &gtk::TextBuffer, eds: &[Edicion], utf8: bool) {
    let mut v: Vec<(i32, i32, &str)> = eds.iter().map(|e| (iter_de(buf, e.desde, utf8).offset(), iter_de(buf, e.hasta, utf8).offset(), e.texto.as_str())).collect();
    v.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    buf.begin_user_action();
    for (a, b, t) in v {
        let mut ia = buf.iter_at_offset(a);
        let mut ib = buf.iter_at_offset(b);
        buf.delete(&mut ia, &mut ib);
        let mut ia = buf.iter_at_offset(a);
        buf.insert(&mut ia, t);
    }
    buf.end_user_action();
}

/// La columna (en caracteres, desde 1) de una posición LSP de un archivo
/// que quizá no está abierto.
fn columna_en(texto_linea: Option<&str>, p: Pos, utf8: bool) -> i32 {
    match texto_linea {
        Some(l) => lsp::a_caracteres(l, p.col, utf8) as i32 + 1,
        None => p.col as i32 + 1,
    }
}

impl Ventana {
    fn id_lenguaje(d: &Documento) -> Option<String> {
        use sourceview5::prelude::*;
        d.buf.language().map(|l| l.id().to_string())
    }

    /// El texto de la línea `l` (desde 0) de un archivo: de su pestaña si
    /// está abierto, si no del disco.
    fn linea_de(&self, ruta: &Path, l: u32) -> Option<String> {
        if let Some(p) = self.pestanas.borrow().iter().find(|p| p.doc.ruta().as_deref() == Some(ruta)) {
            let buf = &p.doc.buf;
            let a = buf.iter_at_line(l as i32)?;
            let mut b = a;
            if !b.ends_line() {
                b.forward_to_line_end();
            }
            return Some(a.text(&b).to_string());
        }
        std::fs::read_to_string(ruta).ok()?.split('\n').nth(l as usize).map(str::to_string)
    }

    // ── Abrir, cambiar, guardar, cerrar ──

    /// La pestaña entra en su servidor (si hay uno para su lenguaje).
    pub(super) fn lsp_abrir(self: &Rc<Self>, p: &Rc<Pestana>) {
        if self.lenguaje.apagado.get() || p.lsp.abierto.borrow().is_some() {
            return;
        }
        let (Some(raiz), Some(ruta)) = (self.raiz(), p.doc.ruta()) else { return };
        if !ruta.starts_with(&raiz) {
            return;
        }
        let Some(id) = Self::id_lenguaje(&p.doc) else { return };
        let Some((spec, _)) = spec_de(&id) else { return };
        self.lsp_vigilar(p);
        let estado = match self.lenguaje.servidores.borrow_mut().get_mut(spec.clave) {
            Some(Servidor::Listo(c)) => Some(Ok(c.clone())),
            Some(Servidor::Arrancando(lista)) => {
                lista.push(Rc::downgrade(p));
                Some(Err(()))
            }
            Some(Servidor::Muerto) => Some(Err(())),
            None => None,
        };
        match estado {
            Some(Ok(c)) => self.lsp_abrir_en(p, &c),
            Some(Err(())) => {}
            None => self.lsp_arrancar(spec, &raiz, p),
        }
    }

    fn lsp_arrancar(self: &Rc<Self>, spec: &'static Spec, raiz: &Path, p: &Rc<Pestana>) {
        if !lsp::existe(spec.orden[0]) {
            if self.lenguaje.avisados.borrow_mut().insert(spec.clave) {
                // Después de abrir (que pone la ruta en el pie), no antes.
                let w = Rc::downgrade(self);
                glib::timeout_add_local_once(Duration::from_millis(400), move || {
                    if let Some(v) = w.upgrade() {
                        v.avisar(&format!("Para autocompletar y ver errores al escribir en {}: {}", spec.para, spec.instalar));
                    }
                });
            }
            return;
        }
        self.lenguaje.servidores.borrow_mut().insert(spec.clave, Servidor::Arrancando(vec![Rc::downgrade(p)]));
        self.lenguaje.progreso.borrow_mut().push((format!("arranque-{}", spec.clave), format!("{}: arrancando…", spec.clave)));
        self.lenguaje.pintar_progreso();
        let (w, raiz) = (Rc::downgrade(self), raiz.to_path_buf());
        glib::spawn_future_local(async move {
            let (ini, conf) = opciones(spec.clave);
            let r = Cliente::arrancar(spec.clave, spec.orden, &raiz, ini).await;
            let Some(v) = w.upgrade() else { return };
            v.lenguaje.progreso.borrow_mut().retain(|x| x.0 != format!("arranque-{}", spec.clave));
            v.lenguaje.pintar_progreso();
            // Se apagó (o cambió de proyecto) mientras arrancaba.
            if v.raiz().as_deref() != Some(raiz.as_path()) || !v.lenguaje.servidores.borrow().contains_key(spec.clave) {
                if let Ok(c) = r {
                    c.apagar();
                }
                return;
            }
            let c = match r {
                Ok(c) => c,
                Err(e) => {
                    v.lenguaje.servidores.borrow_mut().insert(spec.clave, Servidor::Muerto);
                    v.avisar(&e);
                    return;
                }
            };
            *c.configuracion.borrow_mut() = conf.clone();
            if !conf.is_null() {
                c.avisar("workspace/didChangeConfiguration", json!({"settings": conf}));
            }
            let wv = Rc::downgrade(&v);
            *c.al_avisar.borrow_mut() = Some(Rc::new(move |metodo: &str, params: &Value| {
                if let Some(v) = wv.upgrade() {
                    v.lsp_aviso(spec.clave, metodo, params);
                }
            }));
            let wv = Rc::downgrade(&v);
            *c.al_morir.borrow_mut() = Some(Rc::new(move || {
                if let Some(v) = wv.upgrade() {
                    let estaba = matches!(v.lenguaje.servidores.borrow().get(spec.clave), Some(Servidor::Listo(_)));
                    if estaba {
                        v.lenguaje.servidores.borrow_mut().insert(spec.clave, Servidor::Muerto);
                        v.avisar(&format!("{} se cerró. Ctrl+Mayús+P → «Reiniciar la ayuda del lenguaje» para volver a arrancarlo.", spec.clave));
                        v.lenguaje.progreso.borrow_mut().retain(|x| !x.1.starts_with(spec.clave));
                        v.lenguaje.pintar_progreso();
                    }
                }
            }));
            let esperando = match v.lenguaje.servidores.borrow_mut().insert(spec.clave, Servidor::Listo(c.clone())) {
                Some(Servidor::Arrancando(l)) => l,
                _ => Vec::new(),
            };
            for p in esperando.iter().filter_map(Weak::upgrade) {
                if v.pestanas.borrow().iter().any(|x| Rc::ptr_eq(x, &p)) {
                    v.lsp_abrir_en(&p, &c);
                }
            }
            v.instalar_completar_todas();
        });
    }

    fn lsp_abrir_en(self: &Rc<Self>, p: &Rc<Pestana>, c: &Rc<Cliente>) {
        let Some(ruta) = p.doc.ruta() else { return };
        let Some(id) = Self::id_lenguaje(&p.doc) else { return };
        let Some((_, id_lsp)) = spec_de(&id) else { return };
        let uri = lsp::uri_de(&ruta);
        p.lsp.version.set(1);
        p.lsp.sucio.set(false);
        c.avisar("textDocument/didOpen", json!({"textDocument": {"uri": uri, "languageId": id_lsp, "version": 1, "text": p.doc.texto().as_str()}}));
        *p.lsp.abierto.borrow_mut() = Some((c.clone(), uri));
        self.instalar_completar(p);
    }

    /// Una vez por pestaña: al escribir, el cambio se cuenta un momento después.
    fn lsp_vigilar(self: &Rc<Self>, p: &Rc<Pestana>) {
        if p.lsp.conectado.replace(true) {
            return;
        }
        let wp = Rc::downgrade(p);
        p.doc.buf.connect_changed(move |_| {
            let Some(p) = wp.upgrade() else { return };
            if p.lsp.abierto.borrow().is_none() {
                return;
            }
            p.lsp.sucio.set(true);
            let vuelta = p.lsp.vuelta.get() + 1;
            p.lsp.vuelta.set(vuelta);
            let wp = Rc::downgrade(&p);
            glib::timeout_add_local_once(Duration::from_millis(150), move || {
                if let Some(p) = wp.upgrade()
                    && p.lsp.vuelta.get() == vuelta
                {
                    lsp_sincronizar(&p);
                }
            });
        });
    }

    pub(super) fn lsp_guardado(self: &Rc<Self>, p: &Rc<Pestana>) {
        // Guardado como otro archivo: se cierra el de antes y se abre el nuevo.
        let uri = p.doc.ruta().map(|r| lsp::uri_de(&r));
        let antes = p.lsp.abierto.borrow().as_ref().map(|x| x.1.clone());
        if antes.is_some() && antes != uri {
            self.lsp_reabrir(p);
            return;
        }
        if let Some((c, uri)) = p.lsp.cliente() {
            lsp_sincronizar(p);
            c.avisar("textDocument/didSave", json!({"textDocument": {"uri": uri}}));
        } else {
            self.lsp_abrir(p);
        }
    }

    pub(super) fn lsp_cerrar(&self, p: &Rc<Pestana>) {
        if let Some((c, uri)) = p.lsp.abierto.borrow_mut().take() {
            c.avisar("textDocument/didClose", json!({"textDocument": {"uri": uri}}));
        }
    }

    /// Cambió el archivo o el lenguaje: fuera y dentro otra vez.
    pub(super) fn lsp_reabrir(self: &Rc<Self>, p: &Rc<Pestana>) {
        self.lsp_cerrar(p);
        self.lsp_abrir(p);
    }

    // ── Avisos del servidor ──

    fn lsp_aviso(self: &Rc<Self>, clave: &'static str, metodo: &str, params: &Value) {
        match metodo {
            "textDocument/publishDiagnostics" => {
                let Some(ruta) = params.get("uri").and_then(Value::as_str).and_then(lsp::ruta_de) else { return };
                let utf8 = self.lsp_utf8(clave);
                let lista = params.get("diagnostics").and_then(Value::as_array).cloned().unwrap_or_default();
                let mut v = Vec::new();
                let mut lineas: HashMap<u32, Option<String>> = HashMap::new();
                for d in lista {
                    let nivel = match d.get("severity").and_then(Value::as_u64) {
                        Some(1) => Nivel::Error,
                        Some(2) => Nivel::Aviso,
                        // Las pistas (código sin usar…) no son problemas.
                        Some(4) => continue,
                        _ => Nivel::Nota,
                    };
                    let Some(desde) = d.pointer("/range/start").and_then(Pos::de) else { continue };
                    let texto = lineas.entry(desde.linea).or_insert_with(|| self.linea_de(&ruta, desde.linea));
                    let mut mensaje = d.get("message").and_then(Value::as_str).unwrap_or("").to_string();
                    let fuente = d.get("source").and_then(Value::as_str).unwrap_or("");
                    if !fuente.is_empty() {
                        mensaje.push_str(&format!(" ({fuente})"));
                    }
                    // Lo de `cargo check` (rustc, clippy) se calculó sobre lo
                    // guardado; lo propio del servidor, sobre la pestaña.
                    let en_disco = matches!(fuente, "rustc" | "clippy");
                    v.push(Problema { nivel, mensaje, ruta: ruta.clone(), linea: desde.linea as i32 + 1, columna: columna_en(texto.as_deref(), desde, utf8), en_disco });
                }
                {
                    let mut d = self.lenguaje.diagnosticos.borrow_mut();
                    if v.is_empty() {
                        d.remove(&ruta);
                    } else {
                        d.insert(ruta, v);
                    }
                }
                self.programar_diagnosticos();
            }
            "$/progress" => {
                let token = params.get("token").map(|t| t.to_string()).unwrap_or_default();
                let valor = params.get("value").cloned().unwrap_or(Value::Null);
                let clave_token = format!("{clave}:{token}");
                let mut prog = self.lenguaje.progreso.borrow_mut();
                match valor.get("kind").and_then(Value::as_str) {
                    Some("end") => prog.retain(|x| x.0 != clave_token),
                    Some(tipo) => {
                        let anterior = prog.iter().find(|x| x.0 == clave_token).map(|x| x.1.clone());
                        let titulo = valor.get("title").and_then(Value::as_str).map(traducir_progreso);
                        let titulo = titulo.or_else(|| anterior.as_ref().map(|a| a.split(": ").nth(1).unwrap_or("").split(" · ").next().unwrap_or("").to_string())).unwrap_or_default();
                        let mut t = format!("{clave}: {titulo}");
                        if let Some(m) = valor.get("message").and_then(Value::as_str).filter(|m| !m.is_empty()) {
                            t.push_str(&format!(" · {m}"));
                        }
                        if let Some(pc) = valor.get("percentage").and_then(Value::as_u64) {
                            t.push_str(&format!(" {pc} %"));
                        }
                        let _ = tipo;
                        match prog.iter_mut().find(|x| x.0 == clave_token) {
                            Some(x) => x.1 = t,
                            None => prog.push((clave_token, t)),
                        }
                    }
                    None => {}
                }
                drop(prog);
                self.lenguaje.pintar_progreso();
            }
            "window/showMessage" => {
                // Solo errores y avisos (los informativos son ruido).
                if params.get("type").and_then(Value::as_u64).is_some_and(|t| t <= 2)
                    && let Some(m) = params.get("message").and_then(Value::as_str)
                {
                    self.avisar(&format!("{clave}: {}", m.lines().next().unwrap_or(m)));
                }
            }
            _ => {}
        }
    }

    fn lsp_utf8(&self, clave: &str) -> bool {
        match self.lenguaje.servidores.borrow().get(clave) {
            Some(Servidor::Listo(c)) => c.utf8.get(),
            _ => false,
        }
    }

    /// Los diagnósticos llegan a ráfagas: se pintan cuando se calman.
    fn programar_diagnosticos(self: &Rc<Self>) {
        let vuelta = self.lenguaje.vuelta_diag.get() + 1;
        self.lenguaje.vuelta_diag.set(vuelta);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(120), move || {
            if let Some(v) = w.upgrade()
                && v.lenguaje.vuelta_diag.get() == vuelta
            {
                v.pintar_diagnosticos();
            }
        });
    }

    fn pintar_diagnosticos(&self) {
        let mut todos: Vec<Problema> = self.lenguaje.diagnosticos.borrow().values().flatten().cloned().collect();
        todos.sort_by(|a, b| a.nivel.cmp(&b.nivel).then(a.ruta.cmp(&b.ruta)).then(a.linea.cmp(&b.linea)));
        if todos == self.abajo.problemas.analizador() {
            return;
        }
        self.abajo.problemas.poner_analizador(todos);
        self.problemas_cambiados();
    }

    /// Los diagnósticos de una línea (desde 0) de un archivo, para el hover.
    pub(super) fn diagnosticos_en(&self, ruta: &Path, linea: i32) -> Vec<Problema> {
        self.lenguaje.diagnosticos.borrow().get(ruta).map(|v| v.iter().filter(|p| p.linea - 1 == linea).cloned().collect()).unwrap_or_default()
    }

    // ── Acciones ──

    /// La pestaña actual, su servidor y la posición del cursor (con lo
    /// último escrito ya contado al servidor).
    fn lsp_aqui(&self) -> Option<(Rc<Pestana>, Rc<Cliente>, String, Pos)> {
        let p = self.actual.borrow().clone()?;
        let Some((c, uri)) = p.lsp.cliente() else {
            let hay = Self::id_lenguaje(&p.doc).and_then(|id| spec_de(&id)).is_some();
            self.avisar(if self.lenguaje.apagado.get() {
                "La ayuda del lenguaje está apagada en este proyecto (Ctrl+Mayús+P para encenderla)."
            } else if hay {
                "El servidor del lenguaje aún no está listo."
            } else {
                "No hay ayuda del lenguaje para este archivo."
            });
            return None;
        };
        lsp_sincronizar(&p);
        let it = p.doc.buf.iter_at_offset(p.doc.buf.cursor_position());
        let pos = pos_de(&it, c.utf8.get());
        Some((p, c, uri, pos))
    }

    /// F12 / Ctrl+clic: a la definición de lo que hay bajo el cursor.
    pub(super) fn ir_definicion(self: &Rc<Self>) {
        let Some((_, c, uri, pos)) = self.lsp_aqui() else { return };
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let r = c.pedir("textDocument/definition", json!({"textDocument": {"uri": uri}, "position": {"line": pos.linea, "character": pos.col}})).await;
            let Some(v) = w.upgrade() else { return };
            match r {
                Ok(r) => {
                    let sitios = lsp::sitios(&r);
                    match sitios.len() {
                        0 => v.avisar("No encuentro la definición."),
                        1 => v.ir_sitio(&sitios[0].0, sitios[0].1, c.utf8.get()),
                        _ => v.lista_sitios("Definiciones", sitios, c.utf8.get()),
                    }
                }
                Err(e) => v.avisar(&error_lsp(&e)),
            }
        });
    }

    fn ir_sitio(self: &Rc<Self>, ruta: &Path, p: Pos, utf8: bool) {
        let col = columna_en(self.linea_de(ruta, p.linea).as_deref(), p, utf8);
        self.abrir_con(ruta.to_path_buf(), Some((p.linea as i32 + 1, col)), None, true);
    }

    fn lista_sitios(self: &Rc<Self>, titulo: &str, sitios: Vec<(PathBuf, Pos)>, utf8: bool) {
        let raiz = self.raiz().unwrap_or_default();
        let mut cache: HashMap<PathBuf, Vec<String>> = HashMap::new();
        let elementos: Vec<Elemento> = sitios
            .into_iter()
            .map(|(ruta, p)| {
                let abierta = self.pestanas.borrow().iter().any(|x| x.doc.ruta().as_deref() == Some(ruta.as_path()));
                let texto = if abierta {
                    self.linea_de(&ruta, p.linea).unwrap_or_default()
                } else {
                    let lineas = cache.entry(ruta.clone()).or_insert_with(|| {
                        std::fs::read_to_string(&ruta).map(|t| t.split('\n').map(str::to_string).collect()).unwrap_or_default()
                    });
                    lineas.get(p.linea as usize).cloned().unwrap_or_default()
                };
                let col = columna_en(Some(&texto), p, utf8);
                let w = Rc::downgrade(self);
                let r2 = ruta.clone();
                Elemento {
                    titulo: texto.trim().chars().take(120).collect(),
                    detalle: format!("{}:{}", proyecto::relativa(&raiz, &ruta), p.linea + 1),
                    atajo: String::new(),
                    icono: "go-jump-symbolic",
                    grupo: 0,
                    solo_buscando: false,
                    hacer: Rc::new(move || {
                        if let Some(v) = w.upgrade() {
                            v.abrir_con(r2.clone(), Some((p.linea as i32 + 1, col)), None, true);
                        }
                    }),
                }
            })
            .collect();
        self.paleta.poner_ayuda(titulo);
        self.paleta.abrir_lista(elementos);
    }

    /// Mayús+F12: dónde se usa.
    pub(super) fn referencias(self: &Rc<Self>) {
        let Some((_, c, uri, pos)) = self.lsp_aqui() else { return };
        let w = Rc::downgrade(self);
        self.avisar("Buscando referencias…");
        glib::spawn_future_local(async move {
            let r = c
                .pedir_con_tope(
                    "textDocument/references",
                    json!({"textDocument": {"uri": uri}, "position": {"line": pos.linea, "character": pos.col}, "context": {"includeDeclaration": true}}),
                    Duration::from_secs(30),
                )
                .await;
            let Some(v) = w.upgrade() else { return };
            match r {
                Ok(r) => {
                    let mut s = lsp::sitios(&r);
                    s.sort_by(|a, b| a.0.cmp(&b.0).then(a.1.linea.cmp(&b.1.linea)));
                    if s.is_empty() {
                        v.avisar("Sin referencias.");
                        return;
                    }
                    let n = super::buscar::plural(s.len(), "referencia", "referencias");
                    v.avisar(&format!("{n}."));
                    v.lista_sitios(&format!("{n} (escribe para filtrar)"), s, c.utf8.get());
                }
                Err(e) => v.avisar(&error_lsp(&e)),
            }
        });
    }

    /// F2: renombrar en todo el proyecto.
    pub(super) fn renombrar_simbolo(self: &Rc<Self>) {
        let Some((p, c, uri, pos)) = self.lsp_aqui() else { return };
        if !c.sabe("renameProvider") {
            self.avisar(&format!("{} no sabe renombrar.", c.nombre));
            return;
        }
        // La palabra bajo el cursor, como punto de partida.
        let it = p.doc.buf.iter_at_offset(p.doc.buf.cursor_position());
        let (mut a, mut b) = (it, it);
        while a.backward_char() {
            if !(a.char().is_alphanumeric() || a.char() == '_') {
                a.forward_char();
                break;
            }
        }
        while !b.is_end() && (b.char().is_alphanumeric() || b.char() == '_') {
            b.forward_char();
        }
        let palabra = a.text(&b).to_string();
        if palabra.is_empty() {
            self.avisar("Pon el cursor sobre un nombre para renombrarlo.");
            return;
        }
        let w = Rc::downgrade(self);
        self.paleta.abrir_formulario(
            "Renombrar",
            &format!("«{palabra}» en todo el proyecto. Los archivos tocados se abren con el cambio sin guardar: revísalos y guarda (Ctrl+Alt+S)."),
            vec![("Nombre nuevo".into(), palabra.clone())],
            "Renombrar",
            false,
            move |valores, _| {
                let Some(v) = w.upgrade() else { return };
                let nuevo = valores.first().map(|x| x.1.trim().to_string()).unwrap_or_default();
                if nuevo.is_empty() || nuevo == palabra {
                    return;
                }
                let (c, uri, w) = (c.clone(), uri.clone(), Rc::downgrade(&v));
                glib::spawn_future_local(async move {
                    let r = c
                        .pedir_con_tope(
                            "textDocument/rename",
                            json!({"textDocument": {"uri": uri}, "position": {"line": pos.linea, "character": pos.col}, "newName": nuevo}),
                            Duration::from_secs(30),
                        )
                        .await;
                    let Some(v) = w.upgrade() else { return };
                    match r {
                        Ok(r) if !r.is_null() => v.aplicar_cambio_proyecto(&r, c.utf8.get(), "Renombrado"),
                        Ok(_) => v.avisar("No hay nada que renombrar ahí."),
                        Err(e) => v.avisar(&error_lsp(&e)),
                    }
                });
            },
        );
    }

    /// Un WorkspaceEdit: cada archivo se abre (si no lo estaba) y se cambia
    /// en su pestaña, sin guardar.
    fn aplicar_cambio_proyecto(self: &Rc<Self>, cambio: &Value, utf8: bool, que: &str) {
        let lista = lsp::ediciones_de(cambio);
        let (mut archivos, mut total, mut fallos) = (0, 0, Vec::new());
        let actual = self.actual.borrow().clone();
        for (ruta, eds) in &lista {
            if eds.is_empty() {
                continue;
            }
            match self.abrir_ahora(ruta) {
                Some(p) => {
                    aplicar_en_buffer(p.doc.buf.upcast_ref(), eds, utf8);
                    archivos += 1;
                    total += eds.len();
                }
                None => fallos.push(ruta.display().to_string()),
            }
        }
        if let Some(a) = actual {
            self.mostrar(&a);
        }
        let mut t = format!(
            "{que}: {} en {} (sin guardar; Ctrl+Alt+S guarda todo).",
            super::buscar::plural(total, "cambio", "cambios"),
            super::buscar::plural(archivos, "archivo", "archivos")
        );
        if !fallos.is_empty() {
            t.push_str(&format!(" No pude abrir: {}.", fallos.join(", ")));
        }
        self.avisar(&t);
    }

    /// Ctrl+Mayús+I: formatear el archivo con su servidor. Devuelve si lo hizo.
    pub(super) async fn formatear(self: &Rc<Self>, p: &Rc<Pestana>, callado: bool) -> bool {
        let Some((c, uri)) = p.lsp.cliente() else {
            if !callado {
                self.avisar("No hay servidor del lenguaje para formatear este archivo.");
            }
            return false;
        };
        if !c.sabe("documentFormattingProvider") {
            if !callado {
                self.avisar(&format!("{} no sabe formatear.", c.nombre));
            }
            return false;
        }
        lsp_sincronizar(p);
        let pr = super::prefs();
        let version = p.lsp.version.get();
        let r = c
            .pedir("textDocument/formatting", json!({"textDocument": {"uri": uri}, "options": {"tabSize": pr.sangria, "insertSpaces": pr.espacios}}))
            .await;
        // Si se escribió mientras tanto, las posiciones ya no valen.
        if p.lsp.version.get() != version || p.lsp.sucio.get() {
            return false;
        }
        match r {
            Ok(Value::Array(a)) => {
                let eds: Vec<Edicion> = a.iter().filter_map(Edicion::de).collect();
                if !eds.is_empty() {
                    let (l, col) = p.doc.posicion();
                    aplicar_en_buffer(p.doc.buf.upcast_ref(), &eds, c.utf8.get());
                    p.doc.ir_a(l, col);
                }
                if !callado {
                    self.avisar(if eds.is_empty() { "Ya estaba formateado." } else { "Formateado." });
                }
                true
            }
            Ok(_) => true,
            Err(e) => {
                if !callado {
                    self.avisar(&error_lsp(&e));
                }
                false
            }
        }
    }

    pub(super) fn formatear_actual(self: &Rc<Self>) {
        let Some(p) = self.actual.borrow().clone() else { return };
        let v = self.clone();
        glib::spawn_future_local(async move {
            v.formatear(&p, false).await;
        });
    }

    // ── Encender, apagar, reiniciar ──

    pub(super) fn lsp_poner(self: &Rc<Self>, encendido: bool) {
        self.lenguaje.apagado.set(!encendido);
        let lista = self.pestanas.borrow().clone();
        for p in &lista {
            self.lsp_cerrar(p);
        }
        self.lenguaje.apagar_todo();
        self.lenguaje.avisados.borrow_mut().clear();
        self.pintar_diagnosticos();
        if encendido {
            for p in &lista {
                self.lsp_abrir(p);
            }
        }
        self.guardar_sesion();
        self.avisar(if encendido { "Ayuda del lenguaje encendida." } else { "Ayuda del lenguaje apagada en este proyecto." });
    }

    /// Ctrl+clic en el código: a la definición.
    pub(super) fn conectar_ctrl_clic(self: &Rc<Self>, p: &Rc<Pestana>) {
        let g = gtk::GestureClick::builder().button(1).build();
        g.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (w, wp) = (Rc::downgrade(self), Rc::downgrade(p));
        g.connect_pressed(move |g, n, x, y| {
            if n != 1 || !g.current_event_state().contains(gdk::ModifierType::CONTROL_MASK) {
                return;
            }
            let (Some(v), Some(p)) = (w.upgrade(), wp.upgrade()) else { return };
            if p.lsp.cliente().is_none() {
                return;
            }
            let vista = &p.doc.vista;
            let (bx, by) = vista.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
            let Some(it) = vista.iter_at_location(bx, by) else { return };
            p.doc.buf.place_cursor(&it);
            g.set_state(gtk::EventSequenceState::Claimed);
            v.ir_definicion();
        });
        p.doc.vista.add_controller(g);
    }
}

/// Cuenta al servidor lo último escrito (si no estaba contado).
pub fn lsp_sincronizar(p: &Pestana) {
    if !p.lsp.sucio.get() {
        return;
    }
    let Some((c, uri)) = p.lsp.cliente() else { return };
    p.lsp.sucio.set(false);
    let v = p.lsp.version.get() + 1;
    p.lsp.version.set(v);
    c.avisar("textDocument/didChange", json!({"textDocument": {"uri": uri, "version": v}, "contentChanges": [{"text": p.doc.texto().as_str()}]}));
}

fn error_lsp(e: &str) -> String {
    if e == lsp::REINTENTAR {
        return "El servidor aún está cargando el proyecto: prueba en un momento.".into();
    }
    // Formateadores que el servidor llama por fuera y no están instalados.
    for (prog, paquete) in [("rustfmt", "rustfmt"), ("black", "python3-black"), ("ruff", "ruff")] {
        if e.contains(prog) && (e.contains("spawn") || e.contains("not found") || e.contains("No such file")) {
            return format!("Para formatear hace falta {prog}: sudo dnf install {paquete}");
        }
    }
    e.lines().next().unwrap_or(e).to_string()
}

/// Los títulos de progreso más corrientes, en castellano.
fn traducir_progreso(t: &str) -> String {
    let bajo = t.to_lowercase();
    let r = match bajo.as_str() {
        "indexing" => "indexando",
        "roots scanned" => "leyendo el proyecto",
        "fetching" => "leyendo Cargo",
        "loading" | "loading proc-macros" => "cargando",
        "building" | "building build-artifacts" | "building crategraph" => "preparando",
        "cargo check" => "cargo check",
        "background index" | "indexing files" => "indexando",
        _ => return t.to_string(),
    };
    r.to_string()
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn servidores_por_lenguaje() {
        assert_eq!(spec_de("rust").map(|x| (x.0.clave, x.1)), Some(("rust-analyzer", "rust")));
        assert_eq!(spec_de("python3").map(|x| (x.0.clave, x.1)), Some(("pylsp", "python")));
        assert_eq!(spec_de("cpphdr").map(|x| (x.0.clave, x.1)), Some(("clangd", "cpp")));
        assert!(spec_de("markdown").is_none());
        assert_eq!(traducir_progreso("Indexing"), "indexando");
        assert_eq!(traducir_progreso("Otra cosa"), "Otra cosa");
    }
}
