//! Buscar (y reemplazar) en todo el proyecto (Ctrl+Mayús+F), con `rg`.
//!
//! `rg --json` corre en un hilo y los resultados llegan archivo a archivo,
//! así que la lista se va llenando sin bloquear. Respeta `.gitignore` (no
//! entra en `target/`), mira también los ocultos menos `.git`, y se corta a
//! las `MAX_COINCIDENCIAS`.
//!
//! Reemplazar usa el crate `regex`, que es el mismo motor que `rg`, y lo
//! aplica línea a línea, igual que busca `rg`: lo que se ve en la lista es lo
//! que se reemplaza. Los archivos abiertos se cambian en su pestaña (se puede
//! deshacer con Ctrl+Z y guardar después); los cerrados, en disco, y el
//! panel ofrece deshacerlo.

use crate::barra::{boton_icono, clase};
use gtk::prelude::*;
use gtk::{glib, pango};
use regex::{NoExpand, Regex, RegexBuilder};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

pub const MAX_COINCIDENCIAS: usize = 2000;
/// Una línea más larga se enseña recortada alrededor de lo encontrado.
const ANCHO_VISTA: usize = 160;

// ── La consulta ─────────────────────────────────────────────────────────────

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Consulta {
    pub texto: String,
    /// Distinguir mayúsculas (si no, da igual).
    pub mayusculas: bool,
    pub palabra: bool,
    /// Expresión regular (si no, texto tal cual).
    pub regex: bool,
    /// Solo en estos archivos/carpetas (separados por comas: `src, *.rs`).
    pub incluir: String,
    /// Menos en estos.
    pub excluir: String,
}

/// Un patrón de la lista de incluir/excluir para `rg -g`. Una carpeta que
/// existe («src») vale por todo lo de dentro.
fn patron_glob(p: &str, raiz: &Path) -> String {
    let p = p.trim().trim_start_matches("./").trim_end_matches('/');
    let comodin = p.contains(['*', '?', '[', '{']);
    if !comodin && raiz.join(p).is_dir() { format!("{p}/**") } else { p.to_string() }
}

fn lista(texto: &str) -> impl Iterator<Item = &str> {
    texto.split(',').map(str::trim).filter(|s| !s.is_empty())
}

/// Los argumentos de `rg` para esta consulta (sin el programa). Con `solo_archivos`,
/// solo la lista de archivos con alguna coincidencia.
pub fn args_rg(c: &Consulta, raiz: &Path, solo_archivos: bool) -> Vec<String> {
    let mut a: Vec<String> = Vec::new();
    a.push(if solo_archivos { "--files-with-matches".into() } else { "--json".into() });
    a.extend(["--hidden", "-g", "!.git", "--max-filesize", "4M"].map(String::from));
    a.push(if c.mayusculas { "-s".into() } else { "-i".into() });
    if c.palabra {
        a.push("-w".into());
    }
    if !c.regex {
        a.push("-F".into());
    }
    for p in lista(&c.incluir) {
        a.push("-g".into());
        a.push(patron_glob(p, raiz));
    }
    for p in lista(&c.excluir) {
        a.push("-g".into());
        a.push(format!("!{}", patron_glob(p, raiz)));
    }
    a.push("-e".into());
    a.push(c.texto.clone());
    a.push("--".into());
    a.push(".".into());
    a
}

/// La expresión equivalente para reemplazar (y para comprobar que es válida).
pub fn regex_de(c: &Consulta) -> Result<Regex, String> {
    let base = if c.regex { c.texto.clone() } else { regex::escape(&c.texto) };
    let patron = if c.palabra { format!(r"\b(?:{base})\b") } else { base };
    RegexBuilder::new(&patron)
        .case_insensitive(!c.mayusculas)
        .build()
        .map_err(|e| format!("La expresión no vale: {}", e.to_string().lines().last().unwrap_or("error")))
}

// ── Resultados ──────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct Coincidencia {
    /// Línea (desde 1).
    pub linea: i32,
    /// Columnas en caracteres (desde 0) dentro de la línea.
    pub desde: usize,
    pub hasta: usize,
    /// La línea entera (sin el salto).
    pub texto: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Resultado {
    /// Relativa a la raíz.
    pub ruta: String,
    pub coincidencias: Vec<Coincidencia>,
}

/// Lo que interesa de una línea de `rg --json`.
#[derive(Debug, PartialEq)]
pub enum Linea {
    Empieza(String),
    Coincide(Vec<Coincidencia>),
    Acaba,
    Otra,
}

fn chars_hasta(texto: &str, byte: usize) -> usize {
    let mut b = byte.min(texto.len());
    while !texto.is_char_boundary(b) {
        b -= 1;
    }
    texto[..b].chars().count()
}

pub fn leer_linea_rg(linea: &str) -> Linea {
    let Ok(v) = serde_json::from_str::<Value>(linea) else { return Linea::Otra };
    let d = &v["data"];
    match v["type"].as_str() {
        Some("begin") => match d["path"]["text"].as_str() {
            Some(r) => Linea::Empieza(r.trim_start_matches("./").to_string()),
            None => Linea::Otra,
        },
        Some("end") => Linea::Acaba,
        Some("match") => {
            // Una línea que no es UTF-8 viene en base64: no se enseña.
            let Some(texto) = d["lines"]["text"].as_str() else { return Linea::Otra };
            let texto = texto.trim_end_matches(['\n', '\r']).to_string();
            let n = d["line_number"].as_i64().unwrap_or(1) as i32;
            let v = d["submatches"]
                .as_array()
                .map(|l| {
                    l.iter()
                        .filter_map(|s| {
                            let a = s["start"].as_u64()? as usize;
                            let b = s["end"].as_u64()? as usize;
                            Some(Coincidencia { linea: n, desde: chars_hasta(&texto, a), hasta: chars_hasta(&texto, b), texto: texto.clone() })
                        })
                        .collect()
                })
                .unwrap_or_default();
            Linea::Coincide(v)
        }
        _ => Linea::Otra,
    }
}

/// Reemplaza línea a línea (como busca `rg`), conservando los saltos de
/// línea tal cual. Devuelve el texto nuevo y cuántos reemplazos hizo.
pub fn reemplazar_texto(texto: &str, re: &Regex, por: &str, literal: bool) -> (String, usize) {
    let mut salida = String::with_capacity(texto.len());
    let mut n = 0;
    for trozo in texto.split_inclusive('\n') {
        let cuerpo = trozo.trim_end_matches('\n').trim_end_matches('\r');
        let fin = &trozo[cuerpo.len()..];
        let cuantas = re.find_iter(cuerpo).count();
        if cuantas == 0 {
            salida.push_str(trozo);
            continue;
        }
        n += cuantas;
        if literal {
            salida.push_str(&re.replace_all(cuerpo, NoExpand(por)));
        } else {
            salida.push_str(&re.replace_all(cuerpo, por));
        }
        salida.push_str(fin);
    }
    (salida, n)
}

/// Lo que se ve de una línea: recortada alrededor de lo encontrado.
fn trozo_visible(c: &Coincidencia) -> (String, String, String) {
    let chars: Vec<char> = c.texto.chars().collect();
    let (a, b) = (c.desde.min(chars.len()), c.hasta.min(chars.len()));
    // Sin la sangría del principio.
    let sangria = chars.iter().take_while(|ch| ch.is_whitespace()).count().min(a);
    let mut ini = sangria;
    let mut antes_puntos = false;
    // La barra es estrecha: lo encontrado tiene que verse, con poco delante.
    if b - ini > ANCHO_VISTA || a.saturating_sub(ini) > 16 {
        ini = a.saturating_sub(12).max(sangria);
        antes_puntos = ini > sangria;
    }
    let fin_max = (ini + ANCHO_VISTA).max(b).min(chars.len());
    let antes: String = chars[ini..a].iter().collect();
    let medio: String = chars[a..b].iter().collect();
    let mut despues: String = chars[b..fin_max].iter().collect();
    if fin_max < chars.len() {
        despues.push('…');
    }
    (if antes_puntos { format!("…{antes}") } else { antes }, medio, despues)
}

/// «1 archivo», «3 archivos».
pub fn plural(n: usize, uno: &str, varios: &str) -> String {
    if n == 1 { format!("1 {uno}") } else { format!("{n} {varios}") }
}

// ── Ejecutar rg en un hilo ──────────────────────────────────────────────────

pub enum Lote {
    Archivo(Resultado),
    /// Terminó; `true` si se cortó por llegar al máximo.
    Fin(bool),
    Error(String),
}

/// Lanza `rg` y manda los resultados archivo a archivo. El `Child` queda
/// guardado para poder pararlo si llega otra búsqueda.
fn lanzar(raiz: &Path, args: Vec<String>, tx: async_channel::Sender<Lote>, proceso: Arc<Mutex<Option<Child>>>) {
    let hijo = Command::new("rg").args(&args).current_dir(raiz).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn();
    let mut hijo = match hijo {
        Ok(h) => h,
        Err(e) => {
            let _ = tx.send_blocking(Lote::Error(format!("No pude ejecutar rg: {e}")));
            return;
        }
    };
    let salida = hijo.stdout.take();
    let errores = hijo.stderr.take();
    if let Ok(mut p) = proceso.lock() {
        *p = Some(hijo);
    }
    std::thread::Builder::new()
        .name("lumen-rg".into())
        .spawn(move || {
            let mut actual: Option<Resultado> = None;
            let mut total = 0usize;
            let mut cortado = false;
            if let Some(s) = salida {
                for l in BufReader::new(s).lines() {
                    let Ok(l) = l else { break };
                    match leer_linea_rg(&l) {
                        Linea::Empieza(r) => actual = Some(Resultado { ruta: r, coincidencias: Vec::new() }),
                        Linea::Coincide(v) => {
                            if let Some(a) = actual.as_mut() {
                                total += v.len();
                                a.coincidencias.extend(v);
                            }
                        }
                        Linea::Acaba => {
                            if let Some(a) = actual.take()
                                && !a.coincidencias.is_empty()
                                && tx.send_blocking(Lote::Archivo(a)).is_err()
                            {
                                break;
                            }
                            if total >= MAX_COINCIDENCIAS {
                                cortado = true;
                                break;
                            }
                        }
                        Linea::Otra => {}
                    }
                }
            }
            let mut error = String::new();
            if let Ok(mut p) = proceso.lock()
                && let Some(mut h) = p.take()
            {
                if cortado {
                    let _ = h.kill();
                } else if let Some(mut e) = errores {
                    use std::io::Read;
                    let _ = e.read_to_string(&mut error);
                }
                let _ = h.wait();
            }
            let error = error.trim();
            // Los avisos de rg con resultados (un archivo sin permiso) no tapan lo encontrado.
            if !error.is_empty() && !cortado && total == 0 {
                let _ = tx.send_blocking(Lote::Error(error.lines().next().unwrap_or(error).to_string()));
            }
            let _ = tx.send_blocking(Lote::Fin(cortado));
        })
        .ok();
}

/// Los archivos (absolutos) con alguna coincidencia: todos, sin tope.
pub fn archivos_con(raiz: &Path, c: &Consulta) -> Vec<PathBuf> {
    let salida = Command::new("rg").args(args_rg(c, raiz, true)).current_dir(raiz).output();
    match salida {
        Ok(s) => String::from_utf8_lossy(&s.stdout)
            .lines()
            .filter(|l| !l.is_empty())
            .map(|l| raiz.join(l.trim_start_matches("./")))
            .collect(),
        Err(_) => Vec::new(),
    }
}

// ── Panel ───────────────────────────────────────────────────────────────────

/// Lo que el panel le pide a la ventana.
#[derive(Default)]
pub struct Avisos {
    /// Ir a una coincidencia: ruta absoluta, línea, columnas (caracteres).
    pub ir: Option<Rc<dyn Fn(PathBuf, i32, usize, usize)>>,
    /// Reemplazar en todo el proyecto.
    pub reemplazar: Option<Rc<dyn Fn(Consulta, String)>>,
    /// Deshacer el último reemplazo en disco.
    pub deshacer: Option<Rc<dyn Fn()>>,
}

enum Fila {
    Archivo(PathBuf),
    Coincidencia(PathBuf, Coincidencia),
}

pub struct PanelBuscar {
    pub raiz: gtk::Box,
    carpeta: PathBuf,
    entrada: gtk::SearchEntry,
    reemplazo: gtk::Entry,
    fila_reemplazo: gtk::Box,
    incluir: gtk::Entry,
    excluir: gtk::Entry,
    mayus: gtk::ToggleButton,
    palabra: gtk::ToggleButton,
    expresion: gtk::ToggleButton,
    resumen: gtk::Label,
    b_deshacer: gtk::Button,
    lista: gtk::ListBox,
    filas: RefCell<Vec<Fila>>,
    /// Cada búsqueda nueva sube el número; lo que llegue de una vieja se tira.
    vuelta: Cell<u64>,
    proceso: Arc<Mutex<Option<Child>>>,
    cuenta: Cell<(usize, usize)>,
    pub avisos: RefCell<Avisos>,
}

fn alternar(texto: &str, ayuda: &str) -> gtk::ToggleButton {
    let b = gtk::ToggleButton::with_label(texto);
    b.add_css_class("plano");
    b.add_css_class("biacodigo-opcion");
    b.set_tooltip_text(Some(ayuda));
    b
}

impl PanelBuscar {
    pub fn nuevo(carpeta: &Path) -> Rc<Self> {
        let entrada = gtk::SearchEntry::new();
        entrada.set_placeholder_text(Some("Buscar en el proyecto"));
        entrada.set_hexpand(true);
        entrada.set_search_delay(300);
        let mayus = alternar("Aa", "Distinguir mayúsculas");
        let palabra = alternar("ab", "Palabra entera");
        let expresion = alternar(".*", "Expresión regular");
        let opciones = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        opciones.append(&mayus);
        opciones.append(&palabra);
        opciones.append(&expresion);
        let b_reemp = gtk::ToggleButton::new();
        b_reemp.set_icon_name("edit-find-replace-symbolic");
        b_reemp.add_css_class("plano");
        b_reemp.set_tooltip_text(Some("Reemplazar"));
        let fila_buscar = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        fila_buscar.append(&b_reemp);
        fila_buscar.append(&entrada);

        let reemplazo = gtk::Entry::new();
        reemplazo.set_placeholder_text(Some("Reemplazar por"));
        reemplazo.set_hexpand(true);
        let b_todo = boton_icono("edit-find-replace-symbolic", "Reemplazar en todos los archivos");
        let fila_reemplazo = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        fila_reemplazo.append(&reemplazo);
        fila_reemplazo.append(&b_todo);
        fila_reemplazo.set_visible(false);

        let incluir = gtk::Entry::new();
        incluir.set_placeholder_text(Some("Solo en (p. ej. src, *.rs)"));
        let excluir = gtk::Entry::new();
        excluir.set_placeholder_text(Some("Menos en (p. ej. tests, *.md)"));
        let b_filtros = gtk::ToggleButton::new();
        b_filtros.set_icon_name("view-more-horizontal-symbolic");
        b_filtros.add_css_class("plano");
        b_filtros.set_tooltip_text(Some("Filtrar por carpetas o archivos"));
        let filtros = gtk::Box::new(gtk::Orientation::Vertical, 4);
        filtros.append(&incluir);
        filtros.append(&excluir);
        filtros.set_visible(false);

        let fila_opciones = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        fila_opciones.append(&opciones);
        let hueco = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        hueco.set_hexpand(true);
        fila_opciones.append(&hueco);
        fila_opciones.append(&b_filtros);

        let resumen = gtk::Label::new(None);
        resumen.set_xalign(0.0);
        resumen.set_wrap(true);
        resumen.add_css_class("terminal-lateral-detalle");
        let b_deshacer = gtk::Button::with_label("Deshacer el reemplazo");
        b_deshacer.add_css_class("ajustes-boton");
        b_deshacer.set_visible(false);

        let lista = gtk::ListBox::new();
        lista.add_css_class("terminal-lateral-lista");
        lista.add_css_class("biacodigo-resultados");
        lista.set_selection_mode(gtk::SelectionMode::Single);
        lista.set_activate_on_single_click(true);
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&lista)
            .build();

        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 6);
        raiz.add_css_class("biacodigo-buscar");
        raiz.append(&fila_buscar);
        raiz.append(&fila_reemplazo);
        raiz.append(&fila_opciones);
        raiz.append(&filtros);
        raiz.append(&resumen);
        raiz.append(&b_deshacer);
        raiz.append(&rollo);

        let p = Rc::new(Self {
            raiz,
            carpeta: carpeta.to_path_buf(),
            entrada,
            reemplazo,
            fila_reemplazo,
            incluir,
            excluir,
            mayus,
            palabra,
            expresion,
            resumen,
            b_deshacer,
            lista,
            filas: RefCell::default(),
            vuelta: Cell::new(0),
            proceso: Arc::new(Mutex::new(None)),
            cuenta: Cell::new((0, 0)),
            avisos: RefCell::default(),
        });

        b_reemp.connect_toggled({
            let w = Rc::downgrade(&p);
            move |b| {
                if let Some(p) = w.upgrade() {
                    p.fila_reemplazo.set_visible(b.is_active());
                    p.buscar();
                }
            }
        });
        b_filtros.connect_toggled({
            let f = filtros.clone();
            move |b| f.set_visible(b.is_active())
        });
        p.entrada.connect_search_changed({
            let w = Rc::downgrade(&p);
            move |_| {
                if let Some(p) = w.upgrade() {
                    p.buscar();
                }
            }
        });
        for e in [&p.reemplazo, &p.incluir, &p.excluir] {
            let w = Rc::downgrade(&p);
            e.connect_activate(move |_| {
                if let Some(p) = w.upgrade() {
                    p.buscar();
                }
            });
        }
        // La vista previa del reemplazo se repinta al escribirlo.
        p.reemplazo.connect_changed({
            let w = Rc::downgrade(&p);
            move |_| {
                if let Some(p) = w.upgrade() {
                    p.repintar_previa();
                }
            }
        });
        for t in [&p.mayus, &p.palabra, &p.expresion] {
            let w = Rc::downgrade(&p);
            t.connect_toggled(move |_| {
                if let Some(p) = w.upgrade() {
                    p.buscar();
                }
            });
        }
        b_todo.connect_clicked({
            let w = Rc::downgrade(&p);
            move |_| {
                if let Some(p) = w.upgrade() {
                    let c = p.consulta();
                    if c.texto.is_empty() {
                        return;
                    }
                    let f = p.avisos.borrow().reemplazar.clone();
                    if let Some(f) = f {
                        f(c, p.reemplazo.text().to_string());
                    }
                }
            }
        });
        p.b_deshacer.connect_clicked({
            let w = Rc::downgrade(&p);
            move |_| {
                if let Some(p) = w.upgrade() {
                    let f = p.avisos.borrow().deshacer.clone();
                    if let Some(f) = f {
                        f();
                    }
                }
            }
        });
        p.lista.connect_row_activated({
            let w = Rc::downgrade(&p);
            move |_, fila| {
                let Some(p) = w.upgrade() else { return };
                let i = fila.index();
                if i < 0 {
                    return;
                }
                let destino = match p.filas.borrow().get(i as usize) {
                    Some(Fila::Coincidencia(r, c)) => Some((r.clone(), c.linea, c.desde, c.hasta)),
                    Some(Fila::Archivo(r)) => Some((r.clone(), 1, 0, 0)),
                    None => None,
                };
                let ir = p.avisos.borrow().ir.clone();
                if let (Some((r, l, a, b)), Some(ir)) = (destino, ir) {
                    ir(r, l, a, b);
                }
            }
        });
        p
    }

    /// Enseña el panel: el buscador con el foco y, si se da, ese texto.
    pub fn enfocar(&self, texto: Option<&str>) {
        if let Some(t) = texto.filter(|t| !t.is_empty() && !t.contains('\n')) {
            self.entrada.set_text(t);
        }
        self.entrada.grab_focus();
        self.entrada.select_region(0, -1);
    }

    pub fn consulta(&self) -> Consulta {
        Consulta {
            texto: self.entrada.text().to_string(),
            mayusculas: self.mayus.is_active(),
            palabra: self.palabra.is_active(),
            regex: self.expresion.is_active(),
            incluir: self.incluir.text().to_string(),
            excluir: self.excluir.text().to_string(),
        }
    }

    /// Enseña u oculta «Deshacer el reemplazo».
    pub fn poner_deshacer(&self, si: bool) {
        self.b_deshacer.set_visible(si);
    }

    fn parar(&self) {
        if let Ok(mut p) = self.proceso.lock()
            && let Some(h) = p.as_mut()
        {
            let _ = h.kill();
        }
    }

    pub fn buscar(self: &Rc<Self>) {
        self.parar();
        let vuelta = self.vuelta.get() + 1;
        self.vuelta.set(vuelta);
        self.lista.remove_all();
        self.filas.borrow_mut().clear();
        self.cuenta.set((0, 0));
        let c = self.consulta();
        if c.texto.is_empty() {
            self.resumen.set_text("");
            return;
        }
        if let Err(e) = regex_de(&c) {
            self.resumen.set_text(&e);
            clase(&self.resumen, "aviso", true);
            return;
        }
        clase(&self.resumen, "aviso", false);
        self.resumen.set_text("Buscando…");
        let (tx, rx) = async_channel::unbounded();
        lanzar(&self.carpeta, args_rg(&c, &self.carpeta, false), tx, self.proceso.clone());
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            while let Ok(lote) = rx.recv().await {
                let Some(p) = w.upgrade() else { return };
                if p.vuelta.get() != vuelta {
                    return;
                }
                match lote {
                    Lote::Archivo(r) => p.anadir(r),
                    Lote::Error(e) => {
                        p.resumen.set_text(&e);
                        clase(&p.resumen, "aviso", true);
                        return;
                    }
                    Lote::Fin(cortado) => {
                        let (n, archivos) = p.cuenta.get();
                        let en = plural(archivos, "archivo", "archivos");
                        let texto = match (n, cortado) {
                            (0, _) => "Sin resultados.".to_string(),
                            (n, true) => format!("Más de {n} coincidencias en {en}: afina la búsqueda."),
                            (1, false) => "1 coincidencia.".to_string(),
                            (n, false) => format!("{n} coincidencias en {en}."),
                        };
                        p.resumen.set_text(&texto);
                        return;
                    }
                }
            }
        });
    }

    fn anadir(&self, r: Resultado) {
        let (n, a) = self.cuenta.get();
        self.cuenta.set((n + r.coincidencias.len(), a + 1));
        let ruta = self.carpeta.join(&r.ruta);
        let nombre = r.ruta.rsplit('/').next().unwrap_or(&r.ruta).to_string();
        let carpeta = r.ruta.rsplit_once('/').map(|(d, _)| d.to_string()).unwrap_or_default();

        let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let icono = gtk::Image::from_icon_name("text-x-generic-symbolic");
        icono.add_css_class("terminal-lateral-icono");
        let n_l = gtk::Label::new(Some(&nombre));
        n_l.add_css_class("biacodigo-resultado-archivo");
        let d_l = gtk::Label::new(Some(&carpeta));
        d_l.add_css_class("terminal-lateral-detalle");
        d_l.set_ellipsize(pango::EllipsizeMode::Start);
        d_l.set_hexpand(true);
        d_l.set_xalign(0.0);
        let c_l = gtk::Label::new(Some(&r.coincidencias.len().to_string()));
        c_l.add_css_class("biacodigo-contador");
        cabeza.append(&icono);
        cabeza.append(&n_l);
        cabeza.append(&d_l);
        cabeza.append(&c_l);
        cabeza.set_tooltip_text(Some(&r.ruta));
        self.lista.append(&cabeza);
        self.filas.borrow_mut().push(Fila::Archivo(ruta.clone()));

        for c in r.coincidencias {
            let l = gtk::Label::new(None);
            l.set_xalign(0.0);
            l.set_ellipsize(pango::EllipsizeMode::End);
            l.add_css_class("biacodigo-resultado");
            l.set_margin_start(18);
            self.lista.append(&l);
            self.pintar_fila(&l, &c);
            self.filas.borrow_mut().push(Fila::Coincidencia(ruta.clone(), c));
        }
    }

    /// El texto de una fila: lo encontrado en negrita y, si se va a
    /// reemplazar, tachado con lo nuevo al lado.
    fn pintar_fila(&self, l: &gtk::Label, c: &Coincidencia) {
        let (antes, medio, despues) = trozo_visible(c);
        let esc = |s: &str| glib::markup_escape_text(s).to_string();
        let por = self.reemplazo.text();
        let nuevo = if self.fila_reemplazo.is_visible() {
            let cq = self.consulta();
            regex_de(&cq).ok().map(|re| {
                if cq.regex { re.replace(&medio, por.as_str()).into_owned() } else { re.replace(&medio, NoExpand(&por)).into_owned() }
            })
        } else {
            None
        };
        let centro = match nuevo {
            Some(n) => format!("<s>{}</s><b>{}</b>", esc(&medio), esc(&n)),
            None => format!("<b>{}</b>", esc(&medio)),
        };
        l.set_markup(&format!("{}{}{}", esc(&antes), centro, esc(&despues)));
        l.set_tooltip_text(Some(&format!("Línea {}", c.linea)));
    }

    fn repintar_previa(&self) {
        let filas = self.filas.borrow();
        let mut hijo = self.lista.first_child();
        let mut i = 0;
        while let Some(h) = hijo {
            if let (Some(Fila::Coincidencia(_, c)), Some(l)) =
                (filas.get(i), h.downcast_ref::<gtk::ListBoxRow>().and_then(|r| r.child()).and_downcast::<gtk::Label>())
            {
                self.pintar_fila(&l, c);
            }
            hijo = h.next_sibling();
            i += 1;
        }
    }
}

impl Drop for PanelBuscar {
    fn drop(&mut self) {
        self.parar();
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn consulta(texto: &str) -> Consulta {
        Consulta { texto: texto.into(), ..Default::default() }
    }

    #[test]
    fn argumentos_de_rg() {
        let raiz = std::env::temp_dir();
        let mut c = consulta("hola");
        let a = args_rg(&c, &raiz, false);
        assert!(a.contains(&"-F".to_string()) && a.contains(&"-i".to_string()));
        assert_eq!(&a[a.len() - 4..], &["-e", "hola", "--", "."]);
        c.regex = true;
        c.mayusculas = true;
        c.palabra = true;
        c.incluir = " *.rs , src ".into();
        c.excluir = "tests".into();
        let a = args_rg(&c, &raiz, true);
        assert_eq!(a[0], "--files-with-matches");
        assert!(!a.contains(&"-F".to_string()) && a.contains(&"-s".to_string()) && a.contains(&"-w".to_string()));
        assert!(a.windows(2).any(|w| w == ["-g", "*.rs"]));
        assert!(a.windows(2).any(|w| w == ["-g", "src"]));
        assert!(a.windows(2).any(|w| w == ["-g", "!tests"]));
        // Un texto que empieza por «-» va tras -e: no se toma por opción.
        let a = args_rg(&consulta("--version"), &raiz, false);
        assert!(a.windows(2).any(|w| w == ["-e", "--version"]));
    }

    #[test]
    fn una_carpeta_vale_por_su_contenido() {
        let d = std::env::temp_dir().join(format!("lumen-glob-{}", std::process::id()));
        std::fs::create_dir_all(d.join("src")).unwrap();
        assert_eq!(patron_glob("src", &d), "src/**");
        assert_eq!(patron_glob("./src/", &d), "src/**");
        assert_eq!(patron_glob("*.rs", &d), "*.rs");
        assert_eq!(patron_glob("noexiste", &d), "noexiste");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn leer_el_json_de_rg() {
        assert_eq!(leer_linea_rg(r#"{"type":"begin","data":{"path":{"text":"./src/a.rs"}}}"#), Linea::Empieza("src/a.rs".into()));
        let m = r#"{"type":"match","data":{"path":{"text":"a"},"lines":{"text":"  año foo\n"},"line_number":7,"submatches":[{"match":{"text":"foo"},"start":7,"end":10}]}}"#;
        // «año» ocupa 4 bytes y 3 letras: las columnas van en letras.
        assert_eq!(
            leer_linea_rg(m),
            Linea::Coincide(vec![Coincidencia { linea: 7, desde: 6, hasta: 9, texto: "  año foo".into() }])
        );
        assert_eq!(leer_linea_rg(r#"{"type":"end","data":{}}"#), Linea::Acaba);
        assert_eq!(leer_linea_rg(r#"{"type":"summary"}"#), Linea::Otra);
        assert_eq!(leer_linea_rg("basura"), Linea::Otra);
    }

    #[test]
    fn expresiones() {
        let mut c = consulta("a.b");
        assert!(regex_de(&c).unwrap().is_match("xA.Bx"));
        assert!(!regex_de(&c).unwrap().is_match("axb"));
        c.regex = true;
        assert!(regex_de(&c).unwrap().is_match("axb"));
        c.palabra = true;
        assert!(!regex_de(&c).unwrap().is_match("zaxb"));
        c.texto = "(".into();
        assert!(regex_de(&c).is_err());
    }

    #[test]
    fn reemplazar_linea_a_linea() {
        let re = regex_de(&consulta("foo")).unwrap();
        let (t, n) = reemplazar_texto("foo bar\r\nFOO\nnada\nfoo", &re, "x$1", true);
        assert_eq!(t, "x$1 bar\r\nx$1\nnada\nx$1");
        assert_eq!(n, 3);
        // Con expresión regular, los grupos sirven.
        let c = Consulta { texto: r"(\w+)=(\d+)".into(), regex: true, ..Default::default() };
        let (t, n) = reemplazar_texto("a=1 b=2\n", &regex_de(&c).unwrap(), "$2=$1", false);
        assert_eq!((t.as_str(), n), ("1=a 2=b\n", 2));
        // Nunca junta líneas, aunque la expresión pudiera saltar de una a otra.
        let c = Consulta { texto: r"a\sb".into(), regex: true, ..Default::default() };
        let (t, n) = reemplazar_texto("a\nb\n", &regex_de(&c).unwrap(), "X", false);
        assert_eq!((t.as_str(), n), ("a\nb\n", 0));
    }

    #[test]
    fn plurales() {
        assert_eq!(plural(1, "archivo", "archivos"), "1 archivo");
        assert_eq!(plural(0, "archivo", "archivos"), "0 archivos");
    }

    #[test]
    fn trozo_de_una_linea_larga() {
        let largo = format!("{}AQUI{}", "x".repeat(300), "y".repeat(300));
        let c = Coincidencia { linea: 1, desde: 300, hasta: 304, texto: largo };
        let (a, m, d) = trozo_visible(&c);
        assert!(a.starts_with('…') && a.chars().count() <= 13);
        assert_eq!(m, "AQUI");
        assert!(d.ends_with('…'));
        let c = Coincidencia { linea: 1, desde: 4, hasta: 7, texto: "    foo();".into() };
        assert_eq!(trozo_visible(&c), (String::new(), "foo".into(), "();".into()));
    }
}
