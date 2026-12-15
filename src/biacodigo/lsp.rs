//! Cliente LSP propio (Language Server Protocol): habla con rust-analyzer,
//! pylsp o clangd por su entrada y su salida, con mensajes JSON-RPC
//! («Content-Length: N» + JSON). Un hilo escribe, otro lee; lo leído llega al
//! bucle de GTK por un canal y ahí se reparte: las respuestas a quien las
//! pidió, los avisos (diagnósticos, progreso) a `al_avisar`, y las preguntas
//! del servidor (configuración…) se contestan solas.
//!
//! Sin `lsp-types`: el JSON se lee a mano con `serde_json`, solo lo que usamos.
//! También aquí lo que no depende de GTK: columnas UTF-8/UTF-16, snippets y
//! markdown → marcado de Pango.

use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

use gtk::{gio, glib};
use gtk::prelude::*;

type Respuesta = Result<Value, String>;

/// El error de una petición que vale la pena repetir en un momento.
pub const REINTENTAR: &str = "reintentar";

/// Un servidor en marcha.
pub struct Cliente {
    pub nombre: String,
    escritor: std::sync::mpsc::Sender<Vec<u8>>,
    siguiente: Cell<i64>,
    pendientes: RefCell<HashMap<i64, async_channel::Sender<Respuesta>>>,
    /// Lo que el servidor dijo que sabe hacer (`capabilities`).
    pub capacidades: RefCell<Value>,
    /// Las columnas van en bytes (UTF-8) y no en UTF-16.
    pub utf8: Cell<bool>,
    hijo: RefCell<Option<Child>>,
    /// Avisos del servidor: (método, parámetros).
    pub al_avisar: RefCell<Option<Rc<dyn Fn(&str, &Value)>>>,
    /// El servidor se cerró (o se colgó).
    pub al_morir: RefCell<Option<Rc<dyn Fn()>>>,
    vivo: Cell<bool>,
    /// Lo que piden las preguntas `workspace/configuration` (por sección).
    pub configuracion: RefCell<Value>,
}

fn marco(v: &Value) -> Vec<u8> {
    let cuerpo = v.to_string();
    let mut m = format!("Content-Length: {}\r\n\r\n", cuerpo.len()).into_bytes();
    m.extend_from_slice(cuerpo.as_bytes());
    m
}

/// Lee un mensaje (`None` al cerrarse la tubería).
fn leer_mensaje(r: &mut impl BufRead) -> Option<Value> {
    let mut largo: Option<usize> = None;
    loop {
        let mut linea = String::new();
        if r.read_line(&mut linea).ok()? == 0 {
            return None;
        }
        let l = linea.trim_end();
        if l.is_empty() {
            if largo.is_some() {
                break;
            }
            continue;
        }
        if let Some((k, v)) = l.split_once(':')
            && k.eq_ignore_ascii_case("content-length")
        {
            largo = v.trim().parse().ok();
        }
    }
    let mut cuerpo = vec![0u8; largo?];
    r.read_exact(&mut cuerpo).ok()?;
    serde_json::from_slice(&cuerpo).ok()
}

pub fn uri_de(ruta: &Path) -> String {
    gio::File::for_path(ruta).uri().to_string()
}

pub fn ruta_de(uri: &str) -> Option<PathBuf> {
    gio::File::for_uri(uri).path()
}

/// ¿Está este programa en el PATH?
pub fn existe(programa: &str) -> bool {
    glib::find_program_in_path(programa).is_some()
}

impl Cliente {
    /// Arranca el servidor, lo inicia (`initialize`) y espera a que conteste.
    pub async fn arrancar(nombre: &str, orden: &[&str], raiz: &Path, opciones: Value) -> Result<Rc<Cliente>, String> {
        let mut hijo = Command::new(orden[0])
            .args(&orden[1..])
            .current_dir(raiz)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|e| format!("No pude arrancar {nombre}: {e}"))?;
        let mut entrada = hijo.stdin.take().ok_or("sin entrada")?;
        let salida = hijo.stdout.take().ok_or("sin salida")?;
        let (tx, rx) = std::sync::mpsc::channel::<Vec<u8>>();
        std::thread::spawn(move || {
            while let Ok(m) = rx.recv() {
                if entrada.write_all(&m).and_then(|_| entrada.flush()).is_err() {
                    break;
                }
            }
        });
        let (atx, arx) = async_channel::unbounded::<Value>();
        std::thread::spawn(move || {
            let mut r = BufReader::new(salida);
            while let Some(m) = leer_mensaje(&mut r) {
                if atx.send_blocking(m).is_err() {
                    break;
                }
            }
        });
        let c = Rc::new(Cliente {
            nombre: nombre.to_string(),
            escritor: tx,
            siguiente: Cell::new(1),
            pendientes: RefCell::default(),
            capacidades: RefCell::new(Value::Null),
            utf8: Cell::new(false),
            hijo: RefCell::new(Some(hijo)),
            al_avisar: RefCell::new(None),
            al_morir: RefCell::new(None),
            vivo: Cell::new(true),
            configuracion: RefCell::new(Value::Null),
        });
        let w = Rc::downgrade(&c);
        glib::spawn_future_local(async move {
            while let Ok(m) = arx.recv().await {
                let Some(c) = w.upgrade() else { return };
                c.atender(m);
            }
            // La salida se cerró: el servidor murió.
            if let Some(c) = w.upgrade() {
                c.vivo.set(false);
                for (_, tx) in c.pendientes.borrow_mut().drain() {
                    let _ = tx.try_send(Err(format!("{} se cerró.", c.nombre)));
                }
                let f = c.al_morir.borrow().clone();
                if let Some(f) = f {
                    f();
                }
            }
        });
        let raiz_uri = uri_de(raiz);
        let nombre_raiz = raiz.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let r = c
            .pedir_con_tope(
                "initialize",
                json!({
                    "processId": std::process::id(),
                    "clientInfo": {"name": "Código de Lumen"},
                    "rootUri": raiz_uri,
                    "rootPath": raiz.to_string_lossy(),
                    "workspaceFolders": [{"uri": raiz_uri, "name": nombre_raiz}],
                    "initializationOptions": opciones,
                    "capabilities": capacidades_cliente(),
                }),
                Duration::from_secs(60),
            )
            .await?;
        let caps = r.get("capabilities").cloned().unwrap_or(Value::Null);
        c.utf8.set(caps.get("positionEncoding").and_then(Value::as_str) == Some("utf-8"));
        *c.capacidades.borrow_mut() = caps;
        c.avisar("initialized", json!({}));
        Ok(c)
    }

    pub fn vivo(&self) -> bool {
        self.vivo.get()
    }

    fn enviar(&self, v: &Value) {
        let _ = self.escritor.send(marco(v));
    }

    /// Un aviso (sin respuesta).
    pub fn avisar(&self, metodo: &str, params: Value) {
        self.enviar(&json!({"jsonrpc": "2.0", "method": metodo, "params": params}));
    }

    /// Una petición, con tope de 10 s.
    pub async fn pedir(&self, metodo: &str, params: Value) -> Respuesta {
        self.pedir_con_tope(metodo, params, Duration::from_secs(10)).await
    }

    pub async fn pedir_con_tope(&self, metodo: &str, params: Value, tope: Duration) -> Respuesta {
        if !self.vivo.get() {
            return Err(format!("{} no está en marcha.", self.nombre));
        }
        let id = self.siguiente.get();
        self.siguiente.set(id + 1);
        let (tx, rx) = async_channel::bounded(1);
        self.pendientes.borrow_mut().insert(id, tx);
        self.enviar(&json!({"jsonrpc": "2.0", "id": id, "method": metodo, "params": params}));
        match glib::future_with_timeout(tope, rx.recv()).await {
            Ok(Ok(r)) => r,
            Ok(Err(_)) => Err(format!("{} se cerró.", self.nombre)),
            Err(_) => {
                self.pendientes.borrow_mut().remove(&id);
                self.avisar("$/cancelRequest", json!({"id": id}));
                Err(format!("{} tarda demasiado.", self.nombre))
            }
        }
    }

    fn atender(&self, m: Value) {
        let id = m.get("id").cloned();
        let metodo = m.get("method").and_then(Value::as_str).map(str::to_string);
        match (id, metodo) {
            // Respuesta a una petición nuestra.
            (Some(id), None) => {
                let Some(n) = id.as_i64() else { return };
                if let Some(tx) = self.pendientes.borrow_mut().remove(&n) {
                    let r = match m.get("error") {
                        // «content modified» / «cancelada»: el servidor aún carga o
                        // el texto cambió; quien pidió puede volver a intentarlo.
                        Some(e) if matches!(e.get("code").and_then(Value::as_i64), Some(-32801) | Some(-32800)) => Err(REINTENTAR.to_string()),
                        Some(e) => Err(e.get("message").and_then(Value::as_str).unwrap_or("error del servidor").to_string()),
                        None => Ok(m.get("result").cloned().unwrap_or(Value::Null)),
                    };
                    let _ = tx.try_send(r);
                }
            }
            // Pregunta del servidor: se contesta ya.
            (Some(id), Some(metodo)) => {
                let params = m.get("params").cloned().unwrap_or(Value::Null);
                let resultado = match metodo.as_str() {
                    "workspace/configuration" => {
                        let conf = self.configuracion.borrow();
                        let items = params.get("items").and_then(Value::as_array).cloned().unwrap_or_default();
                        Value::Array(
                            items
                                .iter()
                                .map(|i| {
                                    let seccion = i.get("section").and_then(Value::as_str).unwrap_or("");
                                    seccion.split('.').filter(|s| !s.is_empty()).fold(conf.clone(), |v, s| v.get(s).cloned().unwrap_or(Value::Null))
                                })
                                .collect(),
                        )
                    }
                    "workspace/workspaceFolders" => Value::Null,
                    // Ediciones que el servidor quiere hacer por su cuenta: no.
                    "workspace/applyEdit" => json!({"applied": false}),
                    _ => Value::Null,
                };
                self.enviar(&json!({"jsonrpc": "2.0", "id": id, "result": resultado}));
            }
            (None, Some(metodo)) => {
                let f = self.al_avisar.borrow().clone();
                if let Some(f) = f {
                    f(&metodo, m.get("params").unwrap_or(&Value::Null));
                }
            }
            _ => {}
        }
    }

    /// Cierra el servidor con buenos modos; si en 3 s no se ha ido, se mata.
    pub fn apagar(&self) {
        if self.vivo.get() {
            self.enviar(&json!({"jsonrpc": "2.0", "id": 0, "method": "shutdown", "params": null}));
            self.avisar("exit", Value::Null);
        }
        self.vivo.set(false);
        if let Some(mut h) = self.hijo.borrow_mut().take() {
            std::thread::spawn(move || {
                for _ in 0..30 {
                    if matches!(h.try_wait(), Ok(Some(_))) {
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(100));
                }
                let _ = h.kill();
                let _ = h.wait();
            });
        }
    }

    /// ¿El servidor sabe hacer esto? (`completionProvider`, `renameProvider`…)
    pub fn sabe(&self, que: &str) -> bool {
        match self.capacidades.borrow().get(que) {
            None | Some(Value::Null) | Some(Value::Bool(false)) => false,
            Some(_) => true,
        }
    }

    /// Los caracteres que abren el autocompletado («.», «:»…).
    pub fn disparadores(&self) -> Vec<char> {
        self.capacidades
            .borrow()
            .pointer("/completionProvider/triggerCharacters")
            .and_then(Value::as_array)
            .map(|v| v.iter().filter_map(Value::as_str).filter_map(|s| s.chars().next()).collect())
            .unwrap_or_default()
    }
}

impl Drop for Cliente {
    fn drop(&mut self) {
        self.apagar();
    }
}

fn capacidades_cliente() -> Value {
    json!({
        "general": {"positionEncodings": ["utf-8", "utf-16"]},
        "window": {"workDoneProgress": true},
        "workspace": {"configuration": true, "workspaceFolders": true, "applyEdit": false},
        "textDocument": {
            "synchronization": {"didSave": true, "willSave": false, "dynamicRegistration": false},
            "publishDiagnostics": {"relatedInformation": false},
            "hover": {"contentFormat": ["markdown", "plaintext"]},
            "completion": {
                "contextSupport": true,
                "completionItem": {
                    "snippetSupport": true,
                    "documentationFormat": ["markdown", "plaintext"],
                    "labelDetailsSupport": true,
                    "resolveSupport": {"properties": ["documentation", "detail", "additionalTextEdits"]}
                }
            },
            "definition": {"linkSupport": true},
            "references": {},
            "rename": {"prepareSupport": false},
            "formatting": {},
            "documentSymbol": {"hierarchicalDocumentSymbolSupport": true}
        }
    })
}

// ── Lo que no depende de GTK ────────────────────────────────────────────────

/// Unidades de la columna LSP (bytes o UTF-16) → caracteres de la línea.
pub fn a_caracteres(linea: &str, unidades: u32, utf8: bool) -> usize {
    let mut cuenta = 0u32;
    for (i, c) in linea.chars().enumerate() {
        if cuenta >= unidades {
            return i;
        }
        cuenta += if utf8 { c.len_utf8() as u32 } else { c.len_utf16() as u32 };
    }
    linea.chars().count()
}

/// Caracteres de la línea → unidades de la columna LSP.
pub fn de_caracteres(linea: &str, caracteres: usize, utf8: bool) -> u32 {
    linea.chars().take(caracteres).map(|c| if utf8 { c.len_utf8() as u32 } else { c.len_utf16() as u32 }).sum()
}

/// Una posición LSP (línea y columna en sus unidades, desde 0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pos {
    pub linea: u32,
    pub col: u32,
}

impl Pos {
    pub fn de(v: &Value) -> Option<Pos> {
        Some(Pos { linea: v.get("line")?.as_u64()? as u32, col: v.get("character")?.as_u64()? as u32 })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Edicion {
    pub desde: Pos,
    pub hasta: Pos,
    pub texto: String,
}

impl Edicion {
    pub fn de(v: &Value) -> Option<Edicion> {
        let r = v.get("range")?;
        Some(Edicion {
            desde: Pos::de(r.get("start")?)?,
            hasta: Pos::de(r.get("end")?)?,
            texto: v.get("newText")?.as_str()?.to_string(),
        })
    }
}

/// Las ediciones de un WorkspaceEdit, por archivo.
pub fn ediciones_de(cambio: &Value) -> Vec<(PathBuf, Vec<Edicion>)> {
    let mut v: Vec<(PathBuf, Vec<Edicion>)> = Vec::new();
    let mut meter = |uri: &str, eds: &Value| {
        let Some(ruta) = ruta_de(uri) else { return };
        let lista: Vec<Edicion> = eds.as_array().map(|a| a.iter().filter_map(Edicion::de).collect()).unwrap_or_default();
        match v.iter_mut().find(|(r, _)| *r == ruta) {
            Some((_, l)) => l.extend(lista),
            None => v.push((ruta, lista)),
        }
    };
    if let Some(dc) = cambio.get("documentChanges").and_then(Value::as_array) {
        for d in dc {
            // Solo las ediciones de texto (crear o renombrar archivos, no).
            if let (Some(uri), Some(eds)) = (d.pointer("/textDocument/uri").and_then(Value::as_str), d.get("edits")) {
                meter(uri, eds);
            }
        }
    } else if let Some(ch) = cambio.get("changes").and_then(Value::as_object) {
        for (uri, eds) in ch {
            meter(uri, eds);
        }
    }
    v
}

/// Aplica ediciones a un texto (lo que hace la pestaña, para probarlo).
#[cfg(test)]
pub fn aplicar(texto: &str, ediciones: &[Edicion], utf8: bool) -> String {
    let lineas: Vec<&str> = texto.split('\n').collect();
    // Desplazamiento en bytes de cada posición.
    let byte = |p: Pos| -> usize {
        let l = (p.linea as usize).min(lineas.len());
        let antes: usize = lineas[..l].iter().map(|x| x.len() + 1).sum();
        let Some(linea) = lineas.get(l) else { return texto.len() };
        let c = a_caracteres(linea, p.col, utf8);
        antes + linea.char_indices().nth(c).map(|x| x.0).unwrap_or(linea.len())
    };
    let mut eds: Vec<(usize, usize, &str)> = ediciones.iter().map(|e| (byte(e.desde), byte(e.hasta), e.texto.as_str())).collect();
    // De atrás adelante, para no mover lo que falta.
    eds.sort_by(|a, b| b.0.cmp(&a.0).then(b.1.cmp(&a.1)));
    let mut s = texto.to_string();
    for (a, b, t) in eds {
        if a <= b && b <= s.len() {
            s.replace_range(a..b, t);
        }
    }
    s
}

/// Un snippet («foo(${1:x}, $2)$0») → el texto y lo que queda seleccionado
/// después (en caracteres: el primer hueco, o el final `$0`).
pub fn expandir_snippet(s: &str) -> (String, Option<(usize, usize)>) {
    let mut out = String::new();
    let mut huecos: Vec<(u32, usize, usize)> = Vec::new();
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    let largo = |o: &String| o.chars().count();
    while i < cs.len() {
        let c = cs[i];
        if c == '\\' && i + 1 < cs.len() {
            out.push(cs[i + 1]);
            i += 2;
            continue;
        }
        if c == '$' && i + 1 < cs.len() {
            if cs[i + 1].is_ascii_digit() {
                let mut j = i + 1;
                let mut n = 0u32;
                while j < cs.len() && cs[j].is_ascii_digit() {
                    n = n * 10 + cs[j].to_digit(10).unwrap_or(0);
                    j += 1;
                }
                let p = largo(&out);
                huecos.push((n, p, p));
                i = j;
                continue;
            }
            if cs[i + 1] == '{' {
                // ${1:texto} o ${1|a,b|} o ${1}
                let mut j = i + 2;
                let mut n = 0u32;
                while j < cs.len() && cs[j].is_ascii_digit() {
                    n = n * 10 + cs[j].to_digit(10).unwrap_or(0);
                    j += 1;
                }
                let inicio = largo(&out);
                let mut prof = 1;
                let mut dentro = String::new();
                if j < cs.len() && (cs[j] == ':' || cs[j] == '|') {
                    j += 1;
                }
                while j < cs.len() {
                    match cs[j] {
                        '\\' if j + 1 < cs.len() => {
                            dentro.push(cs[j + 1]);
                            j += 1;
                        }
                        '{' => {
                            prof += 1;
                            dentro.push('{');
                        }
                        '}' => {
                            prof -= 1;
                            if prof == 0 {
                                break;
                            }
                            dentro.push('}');
                        }
                        c => dentro.push(c),
                    }
                    j += 1;
                }
                // Elección «a,b|»: la primera.
                let dentro = if dentro.ends_with('|') { dentro.trim_end_matches('|').split(',').next().unwrap_or("").to_string() } else { dentro };
                // Un hueco dentro de otro: se expande también.
                let (d, _) = expandir_snippet(&dentro);
                out.push_str(&d);
                huecos.push((n, inicio, largo(&out)));
                i = j + 1;
                continue;
            }
        }
        out.push(c);
        i += 1;
    }
    let sel = huecos.iter().filter(|h| h.0 > 0).min_by_key(|h| h.0).or(huecos.iter().find(|h| h.0 == 0)).map(|h| (h.1, h.2));
    (out, sel)
}

fn escapar(t: &str) -> String {
    glib::markup_escape_text(t).to_string()
}

/// Markdown sencillo (lo que mandan los servidores en el hover) → Pango.
/// Bloques de código en monoespaciada, `código`, **negrita**, *cursiva*,
/// títulos en negrita; enlaces, solo el texto.
pub fn markdown_a_pango(md: &str) -> String {
    let mut out: Vec<String> = Vec::new();
    let mut en_codigo = false;
    let mut bloque: Vec<String> = Vec::new();
    for linea in md.lines() {
        let t = linea.trim_end();
        if t.trim_start().starts_with("```") {
            if en_codigo {
                out.push(format!("<tt>{}</tt>", escapar(&bloque.join("\n"))));
                bloque.clear();
            }
            en_codigo = !en_codigo;
            continue;
        }
        if en_codigo {
            bloque.push(t.to_string());
            continue;
        }
        if t.trim() == "---" || t.trim() == "***" {
            out.push("<span alpha=\"40%\">────────</span>".into());
            continue;
        }
        let titulo = t.trim_start().starts_with('#');
        let sin = t.trim_start().trim_start_matches('#').trim_start();
        let l = linea_md(if titulo { sin } else { t });
        out.push(if titulo { format!("<b>{l}</b>") } else { l });
    }
    if en_codigo && !bloque.is_empty() {
        out.push(format!("<tt>{}</tt>", escapar(&bloque.join("\n"))));
    }
    // Sin líneas vacías repetidas ni al principio o al final.
    let mut v: Vec<String> = Vec::new();
    for l in out {
        if l.trim().is_empty() && v.last().is_none_or(|u: &String| u.trim().is_empty()) {
            continue;
        }
        v.push(l);
    }
    while v.last().is_some_and(|u| u.trim().is_empty()) {
        v.pop();
    }
    v.join("\n")
}

/// Una línea de markdown: `código`, **negrita**, *cursiva*, [texto](enlace).
fn linea_md(t: &str) -> String {
    let cs: Vec<char> = t.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    let buscar = |desde: usize, fin: &str| -> Option<usize> {
        let f: Vec<char> = fin.chars().collect();
        (desde..cs.len()).find(|&k| cs[k..].starts_with(&f))
    };
    while i < cs.len() {
        let resto: String = cs[i..].iter().collect();
        if cs[i] == '`'
            && let Some(f) = buscar(i + 1, "`")
        {
            out.push_str(&format!("<tt>{}</tt>", escapar(&cs[i + 1..f].iter().collect::<String>())));
            i = f + 1;
        } else if resto.starts_with("**")
            && let Some(f) = buscar(i + 2, "**")
        {
            out.push_str(&format!("<b>{}</b>", escapar(&cs[i + 2..f].iter().collect::<String>())));
            i = f + 2;
        } else if cs[i] == '*'
            && i + 1 < cs.len()
            && cs[i + 1] != ' '
            && let Some(f) = buscar(i + 1, "*")
        {
            out.push_str(&format!("<i>{}</i>", escapar(&cs[i + 1..f].iter().collect::<String>())));
            i = f + 1;
        } else if cs[i] == '['
            && let Some(f) = buscar(i + 1, "](")
            && let Some(g) = buscar(f + 2, ")")
        {
            out.push_str(&format!("<u>{}</u>", escapar(&cs[i + 1..f].iter().collect::<String>())));
            i = g + 1;
        } else if cs[i] == '\\' && i + 1 < cs.len() && cs[i + 1].is_ascii_punctuation() {
            out.push_str(&escapar(&cs[i + 1].to_string()));
            i += 2;
        } else {
            out.push_str(&escapar(&cs[i].to_string()));
            i += 1;
        }
    }
    out
}

/// El texto de un hover (MarkupContent, MarkedString o lista de ellos) en markdown.
pub fn texto_hover(v: &Value) -> String {
    fn uno(v: &Value) -> String {
        match v {
            Value::String(s) => s.clone(),
            Value::Object(o) => match (o.get("language").and_then(Value::as_str), o.get("value").and_then(Value::as_str)) {
                (Some(l), Some(x)) => format!("```{l}\n{x}\n```"),
                (None, Some(x)) => x.to_string(),
                _ => String::new(),
            },
            Value::Array(a) => a.iter().map(uno).collect::<Vec<_>>().join("\n\n"),
            _ => String::new(),
        }
    }
    uno(v.get("contents").unwrap_or(&Value::Null)).trim().to_string()
}

/// Los sitios de una respuesta de definición/referencias (Location,
/// Location[] o LocationLink[]): (ruta, línea, columna en unidades LSP).
pub fn sitios(v: &Value) -> Vec<(PathBuf, Pos)> {
    let uno = |x: &Value| -> Option<(PathBuf, Pos)> {
        let uri = x.get("uri").or(x.get("targetUri"))?.as_str()?;
        let rango = x.get("range").or(x.get("targetSelectionRange")).or(x.get("targetRange"))?;
        Some((ruta_de(uri)?, Pos::de(rango.get("start")?)?))
    };
    match v {
        Value::Array(a) => a.iter().filter_map(uno).collect(),
        Value::Object(_) => uno(v).into_iter().collect(),
        _ => Vec::new(),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn columnas_utf8_y_utf16() {
        let l = "let ñ = \"😀\"; x";
        // «😀» son 2 unidades UTF-16 y 4 bytes.
        let x = l.chars().position(|c| c == 'x').unwrap();
        let u16 = de_caracteres(l, x, false);
        let u8 = de_caracteres(l, x, true);
        assert_eq!(u16 as usize, x + 1);
        assert_eq!(u8 as usize, x + 1 + 3);
        assert_eq!(a_caracteres(l, u16, false), x);
        assert_eq!(a_caracteres(l, u8, true), x);
        assert_eq!(a_caracteres("abc", 99, false), 3);
    }

    #[test]
    fn mensajes() {
        let m = marco(&json!({"a": 1}));
        let mut r = std::io::Cursor::new([b"Content-Type: x\r\n".as_slice(), &m].concat());
        assert_eq!(leer_mensaje(&mut r), Some(json!({"a": 1})));
        assert_eq!(leer_mensaje(&mut r), None);
    }

    #[test]
    fn aplicar_ediciones() {
        let t = "fn viejo() {}\nfn main() { viejo(); ñ; viejo() }\n";
        let e = |l, a, b, s: &str| Edicion { desde: Pos { linea: l, col: a }, hasta: Pos { linea: l, col: b }, texto: s.into() };
        let r = aplicar(t, &[e(0, 3, 8, "nuevo"), e(1, 12, 17, "nuevo"), e(1, 24, 29, "nuevo")], false);
        assert_eq!(r, "fn nuevo() {}\nfn main() { nuevo(); ñ; nuevo() }\n");
        // Insertar al principio y al final.
        let r = aplicar("b", &[e(0, 0, 0, "a"), e(0, 1, 1, "c")], false);
        assert_eq!(r, "abc");
        // Varias líneas.
        let ed = Edicion { desde: Pos { linea: 0, col: 1 }, hasta: Pos { linea: 2, col: 1 }, texto: "-".into() };
        assert_eq!(aplicar("ab\ncd\nef", &[ed], false), "a-f");
    }

    #[test]
    fn ediciones_de_un_renombrado() {
        let v = json!({"changes": {"file:///tmp/a.rs": [{"range": {"start": {"line": 0, "character": 1}, "end": {"line": 0, "character": 2}}, "newText": "x"}]}});
        let e = ediciones_de(&v);
        assert_eq!(e.len(), 1);
        assert_eq!(e[0].0, PathBuf::from("/tmp/a.rs"));
        let v = json!({"documentChanges": [{"textDocument": {"uri": "file:///tmp/b%20c.rs", "version": 3}, "edits": [{"range": {"start": {"line": 1, "character": 0}, "end": {"line": 1, "character": 0}}, "newText": "y"}]}]});
        let e = ediciones_de(&v);
        assert_eq!(e[0].0, PathBuf::from("/tmp/b c.rs"));
        assert_eq!(e[0].1[0].desde.linea, 1);
    }

    #[test]
    fn snippets() {
        assert_eq!(expandir_snippet("println!(\"$1\")$0"), ("println!(\"\")".into(), Some((10, 10))));
        assert_eq!(expandir_snippet("suma(${1:a}, ${2:b})"), ("suma(a, b)".into(), Some((5, 6))));
        assert_eq!(expandir_snippet("nada"), ("nada".into(), None));
        assert_eq!(expandir_snippet("x$0"), ("x".into(), Some((1, 1))));
        assert_eq!(expandir_snippet("${1|uno,dos|}"), ("uno".into(), Some((0, 3))));
        assert_eq!(expandir_snippet("a\\$b"), ("a$b".into(), None));
        assert_eq!(expandir_snippet("if ${1:x == ${2:y}} {}").0, "if x == y {}");
    }

    #[test]
    fn markdown() {
        let m = markdown_a_pango("```rust\nfn suma(a: i32) -> i32\n```\n\n---\n\nSuma **dos** cosas: `a` y <b>.\n# Título");
        assert!(m.starts_with("<tt>fn suma(a: i32) -&gt; i32</tt>"), "{m}");
        assert!(m.contains("Suma <b>dos</b> cosas: <tt>a</tt> y &lt;b&gt;."));
        assert!(m.ends_with("<b>Título</b>"));
        assert_eq!(markdown_a_pango("[Vec](https://x) y *a*"), "<u>Vec</u> y <i>a</i>");
        assert_eq!(texto_hover(&json!({"contents": {"kind": "markdown", "value": "hola"}})), "hola");
        assert_eq!(texto_hover(&json!({"contents": [{"language": "python", "value": "x"}, "doc"]})), "```python\nx\n```\n\ndoc");
    }

    #[test]
    fn sitios_de_definicion() {
        let l = json!({"uri": "file:///tmp/a.rs", "range": {"start": {"line": 3, "character": 4}, "end": {"line": 3, "character": 8}}});
        assert_eq!(sitios(&l), vec![(PathBuf::from("/tmp/a.rs"), Pos { linea: 3, col: 4 })]);
        let enlaces = json!([{"targetUri": "file:///tmp/b.rs", "targetRange": {"start": {"line": 1, "character": 0}, "end": {"line": 9, "character": 0}}, "targetSelectionRange": {"start": {"line": 2, "character": 3}, "end": {"line": 2, "character": 5}}}]);
        assert_eq!(sitios(&enlaces), vec![(PathBuf::from("/tmp/b.rs"), Pos { linea: 2, col: 3 })]);
        assert!(sitios(&Value::Null).is_empty());
    }

    /// Con pylsp de verdad (si está): arrancar, abrir, errores, definición, hover.
    #[test]
    fn con_pylsp() {
        if !existe("pylsp") {
            return;
        }
        let d = std::env::temp_dir().join(format!("lumen-pylsp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let fuente = "def suma(a, b):\n    \"Suma dos números.\"\n    return a + b\n\n\nx = suma(1, 2)\nprint(y)\n";
        std::fs::write(d.join("app.py"), fuente).unwrap();
        let ctx = glib::MainContext::new();
        let d2 = d.clone();
        let r = ctx.with_thread_default(|| {
            ctx.block_on(async move {
                let c = Cliente::arrancar("pylsp", &["pylsp"], &d2, Value::Null).await?;
                let diagnosticos: Rc<RefCell<Vec<Value>>> = Rc::default();
                let dg = diagnosticos.clone();
                *c.al_avisar.borrow_mut() = Some(Rc::new(move |m: &str, p: &Value| {
                    if m == "textDocument/publishDiagnostics" {
                        dg.borrow_mut().extend(p.get("diagnostics").and_then(Value::as_array).cloned().unwrap_or_default());
                    }
                }));
                let uri = uri_de(&d2.join("app.py"));
                c.avisar("textDocument/didOpen", json!({"textDocument": {"uri": uri, "languageId": "python", "version": 1, "text": fuente}}));
                let def = c.pedir_con_tope("textDocument/definition", json!({"textDocument": {"uri": uri}, "position": {"line": 5, "character": 5}}), Duration::from_secs(20)).await?;
                assert_eq!(sitios(&def).first().map(|x| x.1.linea), Some(0), "{def}");
                let h = c.pedir_con_tope("textDocument/hover", json!({"textDocument": {"uri": uri}, "position": {"line": 5, "character": 5}}), Duration::from_secs(20)).await?;
                assert!(texto_hover(&h).contains("Suma dos números"), "{h}");
                // «y» no existe: pyflakes o ruff lo dicen.
                for _ in 0..40 {
                    if !diagnosticos.borrow().is_empty() {
                        break;
                    }
                    glib::timeout_future(Duration::from_millis(250)).await;
                }
                let d = diagnosticos.borrow();
                assert!(d.iter().any(|x| x.get("message").and_then(Value::as_str).is_some_and(|m| m.contains("y"))), "{d:?}");
                c.apagar();
                Ok::<(), String>(())
            })
        });
        let _ = std::fs::remove_dir_all(&d);
        r.expect("contexto de glib").expect("pylsp");
    }

    /// Con rust-analyzer de verdad (si está): arrancar, abrir, definición, hover.
    #[test]
    fn con_rust_analyzer() {
        if !existe("rust-analyzer") || !existe("cargo") {
            return;
        }
        let d = std::env::temp_dir().join(format!("lumen-lsp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("Cargo.toml"), "[package]\nname = \"p\"\nversion = \"0.1.0\"\nedition = \"2021\"\n").unwrap();
        let fuente = "fn suma(a: i32, b: i32) -> i32 {\n    a + b\n}\n\nfn main() {\n    let x = suma(1, 2);\n    println!(\"{x}\");\n}\n";
        std::fs::write(d.join("src/main.rs"), fuente).unwrap();
        let ctx = glib::MainContext::new();
        let d2 = d.clone();
        let r = ctx.with_thread_default(|| {
            ctx.block_on(async move {
                let c = Cliente::arrancar("rust-analyzer", &["rust-analyzer"], &d2, json!({"cargo": {"targetDir": true}, "checkOnSave": false})).await?;
                assert!(c.sabe("definitionProvider") && c.sabe("completionProvider"));
                let uri = uri_de(&d2.join("src/main.rs"));
                c.avisar("textDocument/didOpen", json!({"textDocument": {"uri": uri, "languageId": "rust", "version": 1, "text": fuente}}));
                // Hasta que termine de cargar el proyecto puede contestar vacío.
                let mut def = Vec::new();
                for _ in 0..60 {
                    let r = c.pedir_con_tope("textDocument/definition", json!({"textDocument": {"uri": uri}, "position": {"line": 5, "character": 14}}), Duration::from_secs(30)).await;
                    match r {
                        Ok(r) => def = sitios(&r),
                        Err(e) if e == REINTENTAR => {}
                        Err(e) => return Err(e),
                    }
                    if !def.is_empty() {
                        break;
                    }
                    glib::timeout_future(Duration::from_millis(500)).await;
                }
                assert_eq!(def.first().map(|x| x.1.linea), Some(0), "{def:?}");
                let h = c.pedir_con_tope("textDocument/hover", json!({"textDocument": {"uri": uri}, "position": {"line": 5, "character": 14}}), Duration::from_secs(30)).await?;
                assert!(texto_hover(&h).contains("fn suma"), "{h}");
                c.apagar();
                Ok::<(), String>(())
            })
        });
        let _ = std::fs::remove_dir_all(&d);
        r.expect("contexto de glib").expect("rust-analyzer");
    }
}
