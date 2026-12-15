//! Símbolos (funciones, structs, clases…) con Universal Ctags.
//!
//! - Esquema del archivo actual en la barra lateral, de lo que hay en la
//!   pestaña aunque no esté guardado (se le pasa a ctags una copia en
//!   `$XDG_RUNTIME_DIR`, con el mismo nombre para que reconozca el lenguaje).
//! - Ctrl+Mayús+O: saltar a un símbolo del archivo; Ctrl+T: de todo el
//!   proyecto (ctags sobre la lista de archivos de git, no sobre `target/`).
//!
//! Cuando llegue el LSP (fase 5) dará lo mismo pero entendiendo el código;
//! esto queda para los lenguajes sin servidor.

use gtk::prelude::*;
use gtk::{glib, pango};
use serde_json::Value;
use std::cell::RefCell;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;

#[derive(Clone, Debug, PartialEq)]
pub struct Simbolo {
    pub nombre: String,
    /// Tipo tal cual lo da ctags (`function`, `struct`…).
    pub tipo: String,
    pub linea: i32,
    /// Dentro de qué está (`A`, `m::A`…).
    pub ambito: Option<String>,
    /// Ruta relativa a donde se ejecutó ctags.
    pub ruta: String,
}

impl Simbolo {
    /// Profundidad para sangrar el esquema.
    pub fn nivel(&self) -> usize {
        self.ambito.as_deref().map_or(0, |a| 1 + a.matches("::").count() + a.matches('.').count())
    }
}

pub fn leer_linea(linea: &str) -> Option<Simbolo> {
    let v: Value = serde_json::from_str(linea).ok()?;
    if v["_type"] != "tag" {
        return None;
    }
    Some(Simbolo {
        nombre: v["name"].as_str()?.to_string(),
        tipo: v["kind"].as_str().unwrap_or("").to_string(),
        linea: v["line"].as_i64()? as i32,
        ambito: v["scope"].as_str().map(String::from),
        ruta: v["path"].as_str().unwrap_or("").to_string(),
    })
}

/// Lo que no merece salir en el esquema (ruido).
fn ruido(tipo: &str) -> bool {
    matches!(tipo, "local" | "parameter" | "label" | "import" | "namespace" | "unknown" | "heading3" | "packageName")
}

const CAMPOS: [&str; 4] = ["--output-format=json", "--fields=+nKS", "--extras=-F", "--sort=no"];

fn leer_salida(salida: &[u8]) -> Vec<Simbolo> {
    String::from_utf8_lossy(salida).lines().filter_map(leer_linea).filter(|s| !ruido(&s.tipo)).collect()
}

/// Los símbolos de un texto como si fuera el archivo `nombre`.
pub fn del_texto(nombre: &str, texto: &str) -> Vec<Simbolo> {
    let base = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from).unwrap_or_else(std::env::temp_dir);
    let dir = base.join("lumen-biacodigo").join(std::process::id().to_string());
    if std::fs::create_dir_all(&dir).is_err() {
        return Vec::new();
    }
    let copia = dir.join(if nombre.is_empty() { "sin-nombre.txt" } else { nombre });
    if std::fs::write(&copia, texto).is_err() {
        return Vec::new();
    }
    let s = Command::new("ctags").args(CAMPOS).arg("-f").arg("-").arg(&copia).output();
    let _ = std::fs::remove_file(&copia);
    let mut v = match s {
        Ok(s) => leer_salida(&s.stdout),
        Err(_) => Vec::new(),
    };
    v.sort_by_key(|s| s.linea);
    v
}

/// Los símbolos de todos los `archivos` (relativos a `raiz`).
pub fn del_proyecto(raiz: &Path, archivos: &[String]) -> Vec<Simbolo> {
    let hijo = Command::new("ctags")
        .args(CAMPOS)
        .args(["-f", "-", "-L", "-"])
        .current_dir(raiz)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn();
    let Ok(mut hijo) = hijo else { return Vec::new() };
    if let Some(mut entrada) = hijo.stdin.take() {
        let lista: String = archivos.iter().map(|a| format!("{a}\n")).collect();
        // En un hilo: si la lista es larga, ctags empieza a escribir antes
        // de que acabemos de dársela.
        std::thread::spawn(move || {
            let _ = entrada.write_all(lista.as_bytes());
        });
    }
    match hijo.wait_with_output() {
        Ok(s) => leer_salida(&s.stdout),
        Err(_) => Vec::new(),
    }
}

/// Nombre en español del tipo.
pub fn tipo_es(tipo: &str) -> &str {
    match tipo {
        "function" => "función",
        "method" => "método",
        "struct" => "struct",
        "class" => "clase",
        "module" => "módulo",
        "enum" => "enum",
        "enumerator" => "variante",
        "field" | "member" => "campo",
        "variable" => "variable",
        "constant" => "constante",
        "implementation" => "impl",
        "interface" | "trait" => "trait",
        "macro" => "macro",
        "typedef" => "tipo",
        "chapter" | "section" | "subsection" => "título",
        otro => otro,
    }
}

pub fn icono(tipo: &str) -> &'static str {
    match tipo {
        "function" | "method" | "macro" => "media-playback-start-symbolic",
        "struct" | "class" | "implementation" | "interface" | "trait" | "typedef" => "view-grid-symbolic",
        "enum" | "enumerator" => "view-list-bullet-symbolic",
        "module" => "folder-symbolic",
        "field" | "member" | "variable" | "constant" => "radio-symbolic",
        "chapter" | "section" | "subsection" => "format-justify-left-symbolic",
        _ => "tag-symbolic",
    }
}

// ── Panel del esquema ───────────────────────────────────────────────────────

pub struct PanelEsquema {
    pub raiz: gtk::Box,
    filtro: gtk::SearchEntry,
    lista: gtk::ListBox,
    vacio: gtk::Label,
    simbolos: RefCell<Vec<Simbolo>>,
    visibles: RefCell<Vec<usize>>,
    /// Ir a una línea del documento actual.
    pub ir: RefCell<Option<Rc<dyn Fn(i32)>>>,
}

impl PanelEsquema {
    pub fn nuevo() -> Rc<Self> {
        let filtro = gtk::SearchEntry::new();
        filtro.set_placeholder_text(Some("Filtrar símbolos"));
        let lista = gtk::ListBox::new();
        lista.add_css_class("terminal-lateral-lista");
        lista.set_activate_on_single_click(true);
        let vacio = gtk::Label::new(Some("Abre un archivo para ver sus funciones, structs y clases."));
        vacio.set_wrap(true);
        vacio.add_css_class("terminal-lateral-detalle");
        vacio.set_margin_top(12);
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&lista)
            .build();
        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 6);
        raiz.add_css_class("biacodigo-buscar");
        raiz.append(&filtro);
        raiz.append(&vacio);
        raiz.append(&rollo);
        let p = Rc::new(Self {
            raiz,
            filtro,
            lista,
            vacio,
            simbolos: RefCell::default(),
            visibles: RefCell::default(),
            ir: RefCell::new(None),
        });
        p.filtro.connect_search_changed({
            let w = Rc::downgrade(&p);
            move |_| {
                if let Some(p) = w.upgrade() {
                    p.pintar();
                }
            }
        });
        p.lista.connect_row_activated({
            let w = Rc::downgrade(&p);
            move |_, fila| {
                let Some(p) = w.upgrade() else { return };
                let linea = p
                    .visibles
                    .borrow()
                    .get(fila.index().max(0) as usize)
                    .and_then(|&i| p.simbolos.borrow().get(i).map(|s| s.linea));
                let ir = p.ir.borrow().clone();
                if let (Some(l), Some(ir)) = (linea, ir) {
                    ir(l);
                }
            }
        });
        p
    }

    pub fn poner(&self, simbolos: Vec<Simbolo>, hay_archivo: bool) {
        self.vacio.set_text(if hay_archivo {
            "No encuentro símbolos en este archivo."
        } else {
            "Abre un archivo para ver sus funciones, structs y clases."
        });
        *self.simbolos.borrow_mut() = simbolos;
        self.pintar();
    }

    fn pintar(&self) {
        self.lista.remove_all();
        let q = self.filtro.text().to_lowercase();
        let simbolos = self.simbolos.borrow();
        let mut visibles = Vec::new();
        for (i, s) in simbolos.iter().enumerate() {
            if !q.is_empty() && !s.nombre.to_lowercase().contains(&q) {
                continue;
            }
            visibles.push(i);
            let fila = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            // Sin filtro se sangra por ámbito; filtrando, todo a la izquierda.
            if q.is_empty() {
                fila.set_margin_start((s.nivel().min(6) * 14) as i32);
            }
            let ic = gtk::Image::from_icon_name(icono(&s.tipo));
            ic.add_css_class("terminal-lateral-icono");
            let n = gtk::Label::new(Some(&s.nombre));
            n.set_xalign(0.0);
            n.set_ellipsize(pango::EllipsizeMode::End);
            let t = gtk::Label::new(Some(tipo_es(&s.tipo)));
            t.add_css_class("terminal-lateral-detalle");
            t.set_hexpand(true);
            t.set_xalign(0.0);
            let l = gtk::Label::new(Some(&s.linea.to_string()));
            l.add_css_class("terminal-lateral-detalle");
            fila.append(&ic);
            fila.append(&n);
            fila.append(&t);
            fila.append(&l);
            self.lista.append(&fila);
        }
        self.vacio.set_visible(visibles.is_empty());
        *self.visibles.borrow_mut() = visibles;
    }
}

/// Saca los símbolos de un documento en otro hilo y los entrega en el de GTK.
pub fn en_segundo_plano(nombre: String, texto: String, hecho: impl FnOnce(Vec<Simbolo>) + 'static) {
    glib::spawn_future_local(async move {
        let v = gtk::gio::spawn_blocking(move || del_texto(&nombre, &texto)).await.unwrap_or_default();
        hecho(v);
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn leer_una_linea_de_ctags() {
        let l = r#"{"_type": "tag", "name": "nuevo", "path": "x.rs", "pattern": "/^    fn nuevo() {}$/", "line": 4, "kind": "method", "signature": "()", "scope": "A", "scopeKind": "implementation"}"#;
        let s = leer_linea(l).unwrap();
        assert_eq!((s.nombre.as_str(), s.tipo.as_str(), s.linea, s.nivel()), ("nuevo", "method", 4, 1));
        assert_eq!(leer_linea(r#"{"_type": "ptag", "name": "x"}"#), None);
        assert_eq!(leer_linea("basura"), None);
        let s = Simbolo { ambito: Some("m::A".into()), ..s };
        assert_eq!(s.nivel(), 2);
    }

    #[test]
    fn simbolos_de_un_texto_rust() {
        if Command::new("ctags").arg("--version").output().is_err() {
            return;
        }
        let v = del_texto("prueba.rs", "fn hola() {}\nstruct A { x: i32 }\nimpl A {\n    fn nuevo() -> A { A { x: 1 } }\n}\n");
        let nombres: Vec<(&str, i32)> = v.iter().map(|s| (s.nombre.as_str(), s.linea)).collect();
        assert!(nombres.contains(&("hola", 1)));
        assert!(nombres.contains(&("nuevo", 4)));
        // Ordenados por línea.
        assert!(v.windows(2).all(|w| w[0].linea <= w[1].linea));
    }
}
