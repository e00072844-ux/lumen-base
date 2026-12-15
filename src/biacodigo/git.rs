//! Git con el programa `git` (nada de bibliotecas): el estado del repositorio,
//! las diferencias de un archivo partidas en trozos, preparar y quitar
//! (también un trozo suelto, con `git apply --cached`), confirmar, ramas y la
//! autoría de cada línea (`git blame`). También las diferencias línea a línea
//! entre el último commit y lo que hay en la pestaña, para el margen.
//!
//! Todo esto es bloqueante: se llama desde un hilo (`gio::spawn_blocking`).
//! `git status` va con `GIT_OPTIONAL_LOCKS=0` para que no reescriba el índice:
//! Código de Lumen vigila la carpeta `.git` y se despertaría a sí mismo sin fin.

use std::io::Write;
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// `git -C raiz …` sin preguntas por la terminal ni colores.
fn git(raiz: &Path) -> Command {
    let mut c = Command::new("git");
    c.arg("-C").arg(raiz);
    c.env("GIT_TERMINAL_PROMPT", "0").env("GIT_OPTIONAL_LOCKS", "0").env("GIT_PAGER", "cat");
    c.stdin(Stdio::null());
    c
}

/// Lo que git dijo al fallar (la última línea con algo, sin «fatal: »).
fn error_de(salida: &std::process::Output) -> String {
    let err = String::from_utf8_lossy(&salida.stderr);
    let out = String::from_utf8_lossy(&salida.stdout);
    let texto = if err.trim().is_empty() { out } else { err };
    let lineas: Vec<&str> = texto.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("hint:")).collect();
    if lineas.is_empty() {
        return "git falló sin decir por qué.".into();
    }
    lineas
        .iter()
        .map(|l| l.trim_start_matches("fatal: ").trim_start_matches("error: "))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Ejecuta y devuelve la salida, o el error de git.
fn correr(mut c: Command, entrada: Option<&[u8]>) -> Result<Vec<u8>, String> {
    if entrada.is_some() {
        c.stdin(Stdio::piped());
    }
    c.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut hijo = c.spawn().map_err(|e| format!("No pude ejecutar git: {e}"))?;
    if let Some(datos) = entrada
        && let Some(mut s) = hijo.stdin.take()
    {
        // Si git se cierra antes de leerlo todo, ya dirá por qué.
        let _ = s.write_all(datos);
    }
    let salida = hijo.wait_with_output().map_err(|e| format!("git: {e}"))?;
    if salida.status.success() { Ok(salida.stdout) } else { Err(error_de(&salida)) }
}

/// La carpeta `.git` de verdad (en un worktree, `.git` es un archivo).
pub fn carpeta_git(raiz: &Path) -> Option<PathBuf> {
    let s = correr({
        let mut c = git(raiz);
        c.args(["rev-parse", "--absolute-git-dir"]);
        c
    }, None)
    .ok()?;
    let t = String::from_utf8_lossy(&s).trim().to_string();
    (!t.is_empty()).then(|| PathBuf::from(t))
}

// ── Estado ──────────────────────────────────────────────────────────────────

/// Un archivo con cambios. `indice` y `arbol` son las letras de git
/// (`M` cambiado, `A` añadido, `D` borrado, `R` renombrado, `.` nada; `?`
/// sin seguir; en un conflicto, `U` o lo que toque).
#[derive(Clone, Debug, PartialEq)]
pub struct Entrada {
    pub ruta: String,
    /// El nombre de antes, si se renombró.
    pub vieja: Option<String>,
    pub indice: char,
    pub arbol: char,
    pub conflicto: bool,
}

impl Entrada {
    pub fn sin_seguir(&self) -> bool {
        self.indice == '?'
    }
    /// Tiene algo preparado (en el índice).
    pub fn preparada(&self) -> bool {
        !self.conflicto && !matches!(self.indice, '.' | '?')
    }
    /// Tiene cambios sin preparar (o es nuevo sin seguir, o está en conflicto).
    pub fn sin_preparar(&self) -> bool {
        self.conflicto || self.sin_seguir() || self.arbol != '.'
    }
    /// La letra que se enseña en una lista (preparado o no).
    pub fn letra(&self, preparado: bool) -> char {
        if self.conflicto {
            return 'C';
        }
        if self.sin_seguir() {
            return 'U';
        }
        let c = if preparado { self.indice } else { self.arbol };
        if c == '.' { 'M' } else { c }
    }
    /// La letra para el árbol de archivos (lo más llamativo de las dos).
    pub fn letra_arbol(&self) -> char {
        if self.conflicto {
            'C'
        } else if self.sin_seguir() {
            'U'
        } else if self.arbol != '.' {
            self.letra(false)
        } else {
            self.letra(true)
        }
    }
}

/// Qué quiere decir cada letra.
pub fn que_es(letra: char) -> &'static str {
    match letra {
        'M' => "cambiado",
        'A' => "añadido",
        'D' => "borrado",
        'R' => "renombrado",
        'C' => "en conflicto",
        'U' => "nuevo, sin seguir",
        'T' => "cambió de tipo",
        _ => "cambiado",
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Estado {
    /// La rama; `None` si HEAD no está en ninguna (detached).
    pub rama: Option<String>,
    /// El commit de HEAD; `None` en un repositorio sin commits.
    pub oid: Option<String>,
    pub arriba: Option<String>,
    pub adelante: u32,
    pub atras: u32,
    pub entradas: Vec<Entrada>,
}

impl Estado {
    pub fn preparadas(&self) -> impl Iterator<Item = &Entrada> {
        self.entradas.iter().filter(|e| e.preparada())
    }
    pub fn sin_preparar(&self) -> impl Iterator<Item = &Entrada> {
        self.entradas.iter().filter(|e| e.sin_preparar())
    }
    pub fn de(&self, ruta: &str) -> Option<&Entrada> {
        self.entradas.iter().find(|e| e.ruta == ruta)
    }
    /// «main ↑2 ↓1», «(sin rama) 1a2b3c4».
    pub fn rotulo_rama(&self) -> String {
        let mut t = match (&self.rama, &self.oid) {
            (Some(r), _) => r.clone(),
            (None, Some(o)) => format!("(sin rama) {}", &o[..o.len().min(7)]),
            (None, None) => "(sin rama)".into(),
        };
        if self.adelante > 0 {
            t.push_str(&format!(" ↑{}", self.adelante));
        }
        if self.atras > 0 {
            t.push_str(&format!(" ↓{}", self.atras));
        }
        t
    }
}

/// El estado del repositorio de `raiz`; `None` si no es un repositorio.
pub fn estado(raiz: &Path) -> Option<Estado> {
    let mut c = git(raiz);
    c.args(["status", "--porcelain=v2", "--branch", "-z", "--untracked-files=all"]);
    correr(c, None).ok().map(|s| leer_estado(&s))
}

/// Lee `git status --porcelain=v2 --branch -z`.
pub fn leer_estado(bytes: &[u8]) -> Estado {
    let mut e = Estado::default();
    let partes: Vec<String> = bytes
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    let mut i = 0;
    while i < partes.len() {
        let p = &partes[i];
        i += 1;
        if let Some(resto) = p.strip_prefix("# ") {
            let (clave, valor) = resto.split_once(' ').unwrap_or((resto, ""));
            match clave {
                "branch.oid" if valor != "(initial)" => e.oid = Some(valor.to_string()),
                "branch.head" if valor != "(detached)" => e.rama = Some(valor.to_string()),
                "branch.upstream" => e.arriba = Some(valor.to_string()),
                "branch.ab" => {
                    for n in valor.split_whitespace() {
                        if let Some(a) = n.strip_prefix('+') {
                            e.adelante = a.parse().unwrap_or(0);
                        } else if let Some(b) = n.strip_prefix('-') {
                            e.atras = b.parse().unwrap_or(0);
                        }
                    }
                }
                _ => {}
            }
            continue;
        }
        let tipo = p.chars().next().unwrap_or(' ');
        let xy = |s: &str| {
            let mut c = s.chars();
            (c.next().unwrap_or('.'), c.next().unwrap_or('.'))
        };
        match tipo {
            '1' => {
                // 1 XY sub mH mI mW hH hI ruta
                let campos: Vec<&str> = p.splitn(9, ' ').collect();
                if let [_, codigo, .., ruta] = campos.as_slice() {
                    let (x, y) = xy(codigo);
                    e.entradas.push(Entrada { ruta: ruta.to_string(), vieja: None, indice: x, arbol: y, conflicto: false });
                }
            }
            '2' => {
                // 2 XY sub mH mI mW hH hI Xscore ruta \0 vieja
                let campos: Vec<&str> = p.splitn(10, ' ').collect();
                let vieja = partes.get(i).cloned();
                i += 1;
                if let [_, codigo, .., ruta] = campos.as_slice() {
                    let (x, y) = xy(codigo);
                    e.entradas.push(Entrada { ruta: ruta.to_string(), vieja, indice: x, arbol: y, conflicto: false });
                }
            }
            'u' => {
                // u XY sub m1 m2 m3 mW h1 h2 h3 ruta
                let campos: Vec<&str> = p.splitn(11, ' ').collect();
                if let [_, codigo, .., ruta] = campos.as_slice() {
                    let (x, y) = xy(codigo);
                    e.entradas.push(Entrada { ruta: ruta.to_string(), vieja: None, indice: x, arbol: y, conflicto: true });
                }
            }
            '?' => {
                e.entradas.push(Entrada { ruta: p[2..].to_string(), vieja: None, indice: '?', arbol: '?', conflicto: false });
            }
            _ => {}
        }
    }
    e.entradas.sort_by(|a, b| a.ruta.cmp(&b.ruta));
    e
}

// ── Diferencias de git (`git diff`) ─────────────────────────────────────────

/// Un trozo de un diff unificado: la cabecera `@@ -a,b +c,d @@` y sus líneas
/// (con su primer carácter: ` `, `+`, `-` o `\`).
#[derive(Clone, Debug, PartialEq)]
pub struct Trozo {
    pub cabecera: String,
    pub viejo: u32,
    pub nuevo: u32,
    pub lineas: Vec<String>,
}

impl Trozo {
    /// Desde qué línea del archivo nuevo empieza lo que cambia (desde 1).
    pub fn primera_cambiada(&self) -> u32 {
        let mut n = self.nuevo;
        for l in &self.lineas {
            match l.chars().next() {
                Some('+') | Some('-') => return n.max(1),
                Some(' ') => n += 1,
                _ => {}
            }
        }
        self.nuevo.max(1)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct DiffArchivo {
    /// `diff --git …`, `index …`, `--- a/…`, `+++ b/…` (lo que va antes de los trozos).
    pub cabeza: Vec<String>,
    pub trozos: Vec<Trozo>,
    pub binario: bool,
    pub nuevo: bool,
    pub borrado: bool,
}

impl DiffArchivo {
    /// ¿Se pueden preparar o quitar sus trozos uno a uno?
    pub fn por_trozos(&self) -> bool {
        !self.binario && !self.nuevo && !self.borrado && !self.trozos.is_empty()
    }
    pub fn vacio(&self) -> bool {
        self.trozos.is_empty() && !self.binario
    }
}

/// «@@ -10,4 +12,6 @@ fn x» → (10, 12).
fn numeros_cabecera(c: &str) -> Option<(u32, u32)> {
    let dentro = c.strip_prefix("@@ ")?;
    let mut it = dentro.split_whitespace();
    let viejo = it.next()?.strip_prefix('-')?;
    let nuevo = it.next()?.strip_prefix('+')?;
    let n = |s: &str| s.split(',').next().and_then(|x| x.parse().ok());
    Some((n(viejo)?, n(nuevo)?))
}

/// Lee la salida de `git diff` (de uno o varios archivos).
pub fn leer_diff(texto: &str) -> Vec<DiffArchivo> {
    let mut v: Vec<DiffArchivo> = Vec::new();
    for linea in texto.split('\n') {
        if linea.starts_with("diff --git ") {
            v.push(DiffArchivo { cabeza: vec![linea.to_string()], ..Default::default() });
            continue;
        }
        let Some(a) = v.last_mut() else { continue };
        if linea.starts_with("@@ ") {
            let (viejo, nuevo) = numeros_cabecera(linea).unwrap_or((0, 0));
            a.trozos.push(Trozo { cabecera: linea.to_string(), viejo, nuevo, lineas: Vec::new() });
        } else if let Some(t) = a.trozos.last_mut() {
            if matches!(linea.chars().next(), Some(' ' | '+' | '-' | '\\')) {
                t.lineas.push(linea.to_string());
            }
        } else {
            if linea.starts_with("new file mode") {
                a.nuevo = true;
            } else if linea.starts_with("deleted file mode") {
                a.borrado = true;
            } else if linea.starts_with("Binary files") || linea.starts_with("GIT binary patch") {
                a.binario = true;
            }
            if !linea.is_empty() {
                a.cabeza.push(linea.to_string());
            }
        }
    }
    v
}

/// El parche de un solo trozo, para `git apply`.
pub fn parche_de(a: &DiffArchivo, i: usize) -> String {
    let mut t = String::new();
    for l in &a.cabeza {
        t.push_str(l);
        t.push('\n');
    }
    if let Some(trozo) = a.trozos.get(i) {
        t.push_str(&trozo.cabecera);
        t.push('\n');
        for l in &trozo.lineas {
            t.push_str(l);
            t.push('\n');
        }
    }
    t
}

/// Las diferencias de un archivo: sin preparar (índice → disco), preparadas
/// (HEAD → índice), o de un archivo nuevo sin seguir (nada → disco).
pub fn diff(raiz: &Path, ruta: &str, preparado: bool, sin_seguir: bool) -> Result<DiffArchivo, String> {
    let mut c = git(raiz);
    c.args(["-c", "core.quotepath=off", "diff", "--no-color", "--no-ext-diff"]);
    let salida = if sin_seguir {
        // --no-index sale con 1 cuando hay diferencias: no es un fallo.
        c.args(["--no-index", "--", "/dev/null", ruta]);
        c.stdout(Stdio::piped()).stderr(Stdio::piped());
        let s = c.output().map_err(|e| format!("No pude ejecutar git: {e}"))?;
        if s.status.code() == Some(0) || s.status.code() == Some(1) { s.stdout } else { return Err(error_de(&s)) }
    } else {
        if preparado {
            c.arg("--cached");
        }
        c.args(["--", ruta]);
        correr(c, None)?
    };
    let texto = String::from_utf8_lossy(&salida);
    Ok(leer_diff(&texto).into_iter().next().unwrap_or_default())
}

/// Aplica un parche: al índice (`indice`), o al disco; al revés con `revertir`.
pub fn aplicar(raiz: &Path, parche: &str, indice: bool, revertir: bool) -> Result<(), String> {
    let mut c = git(raiz);
    c.args(["apply", "--whitespace=nowarn"]);
    if indice {
        c.arg("--cached");
    }
    if revertir {
        c.arg("-R");
    }
    c.arg("-");
    correr(c, Some(parche.as_bytes())).map(|_| ())
}

pub fn preparar(raiz: &Path, rutas: &[String]) -> Result<(), String> {
    let mut c = git(raiz);
    c.args(["add", "-A", "--"]).args(rutas);
    correr(c, None).map(|_| ())
}

pub fn preparar_todo(raiz: &Path) -> Result<(), String> {
    let mut c = git(raiz);
    c.args(["add", "-A"]);
    correr(c, None).map(|_| ())
}

/// Saca del índice (lo de disco no se toca). Sin commits aún, con `rm --cached`.
pub fn quitar(raiz: &Path, rutas: &[String], hay_commits: bool) -> Result<(), String> {
    let mut c = git(raiz);
    if hay_commits {
        c.args(["restore", "--staged", "--"]).args(rutas);
    } else {
        c.args(["rm", "--cached", "-r", "-q", "--"]).args(rutas);
    }
    correr(c, None).map(|_| ())
}

/// Deja en disco lo que hay en el índice (se pierden los cambios sin preparar).
pub fn descartar(raiz: &Path, rutas: &[String]) -> Result<(), String> {
    let mut c = git(raiz);
    c.args(["restore", "--"]).args(rutas);
    correr(c, None).map(|_| ())
}

/// `git commit` con el mensaje por la entrada. Devuelve la primera línea de
/// lo que dice git («[main 1a2b3c4] mensaje»).
pub fn confirmar(raiz: &Path, mensaje: &str) -> Result<String, String> {
    let mut c = git(raiz);
    c.args(["commit", "-F", "-"]);
    let s = correr(c, Some(mensaje.as_bytes()))?;
    Ok(String::from_utf8_lossy(&s).lines().next().unwrap_or("").trim().to_string())
}

pub fn iniciar(raiz: &Path) -> Result<(), String> {
    let mut c = git(raiz);
    c.arg("init");
    correr(c, None).map(|_| ())
}

/// Lo que había en el último commit (`None`: no está en HEAD, o no es texto).
pub fn en_head(raiz: &Path, ruta: &str) -> Option<String> {
    let mut c = git(raiz);
    c.args(["show", &format!("HEAD:{ruta}")]);
    let s = correr(c, None).ok()?;
    if s.contains(&0) {
        return None;
    }
    String::from_utf8(s).ok()
}

// ── Ramas ───────────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct Rama {
    pub nombre: String,
    pub actual: bool,
    /// Del remoto («origin/x»).
    pub remota: bool,
    pub cuando: String,
    pub asunto: String,
}

/// Las ramas, la última en usarse primero.
pub fn ramas(raiz: &Path) -> Vec<Rama> {
    let mut c = git(raiz);
    c.args([
        "for-each-ref",
        "--sort=-committerdate",
        "--format=%(HEAD)%00%(refname)%00%(refname:short)%00%(committerdate:relative)%00%(subject)",
        "refs/heads",
        "refs/remotes",
    ]);
    let Ok(s) = correr(c, None) else { return Vec::new() };
    leer_ramas(&String::from_utf8_lossy(&s))
}

fn leer_ramas(texto: &str) -> Vec<Rama> {
    texto
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split('\0').collect();
            let [cabeza, completo, corto, cuando, asunto] = c.as_slice() else { return None };
            // «origin/HEAD» apunta a otra rama: no es una rama en sí.
            if completo.ends_with("/HEAD") {
                return None;
            }
            Some(Rama {
                nombre: corto.to_string(),
                actual: *cabeza == "*",
                remota: completo.starts_with("refs/remotes/"),
                cuando: cuando.to_string(),
                asunto: asunto.to_string(),
            })
        })
        .collect()
}

/// ¿Vale como nombre de rama?
pub fn nombre_valido(raiz: &Path, nombre: &str) -> bool {
    if nombre.trim().is_empty() {
        return false;
    }
    let mut c = git(raiz);
    c.args(["check-ref-format", "--branch", nombre]);
    correr(c, None).is_ok()
}

/// Cambia a una rama. Una remota («origin/x») se sigue con una local «x».
pub fn cambiar_rama(raiz: &Path, r: &Rama) -> Result<(), String> {
    let mut c = git(raiz);
    if r.remota {
        let local = r.nombre.split_once('/').map(|x| x.1).unwrap_or(&r.nombre);
        c.args(["switch", "-c", local, "--track", &r.nombre]);
    } else {
        c.args(["switch", &r.nombre]);
    }
    correr(c, None).map(|_| ())
}

pub fn rama_nueva(raiz: &Path, nombre: &str) -> Result<(), String> {
    let mut c = git(raiz);
    c.args(["switch", "-c", nombre]);
    correr(c, None).map(|_| ())
}

// ── Autoría (blame) ─────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct Autoria {
    pub commit: String,
    pub autor: String,
    /// Segundos desde 1970.
    pub cuando: i64,
    pub asunto: String,
}

impl Autoria {
    pub fn sin_confirmar(&self) -> bool {
        self.commit.bytes().all(|b| b == b'0')
    }
}

/// Quién escribió cada línea de `contenido` (lo de la pestaña, guardado o
/// no). Una entrada por línea; `None` si git no sabe nada (archivo sin seguir).
pub fn autoria(raiz: &Path, ruta: &str, contenido: &str) -> Option<Vec<std::sync::Arc<Autoria>>> {
    let mut c = git(raiz);
    c.args(["blame", "--porcelain", "--contents", "-", "--", ruta]);
    let s = correr(c, Some(contenido.as_bytes())).ok()?;
    Some(leer_autoria(&String::from_utf8_lossy(&s)))
}

fn leer_autoria(texto: &str) -> Vec<std::sync::Arc<Autoria>> {
    use std::collections::HashMap;
    use std::sync::Arc as Rc;
    let mut vistos: HashMap<String, Rc<Autoria>> = HashMap::new();
    let mut por_linea: Vec<(usize, String)> = Vec::new();
    let mut actual: Option<(String, usize)> = None;
    let mut nuevo: Option<Autoria> = None;
    for l in texto.lines() {
        if let Some(contenido) = l.strip_prefix('\t') {
            let _ = contenido;
            if let Some((sha, linea)) = actual.take() {
                if let Some(a) = nuevo.take() {
                    vistos.insert(sha.clone(), Rc::new(a));
                }
                por_linea.push((linea, sha));
            }
            continue;
        }
        let mut campos = l.split(' ');
        let primero = campos.next().unwrap_or("");
        if primero.len() == 40 && primero.bytes().all(|b| b.is_ascii_hexdigit()) {
            let linea = campos.nth(1).and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
            actual = Some((primero.to_string(), linea));
            if !vistos.contains_key(primero) {
                nuevo = Some(Autoria { commit: primero.to_string(), autor: String::new(), cuando: 0, asunto: String::new() });
            }
            continue;
        }
        if let Some(a) = nuevo.as_mut() {
            if let Some(v) = l.strip_prefix("author ") {
                a.autor = v.to_string();
            } else if let Some(v) = l.strip_prefix("author-time ") {
                a.cuando = v.trim().parse().unwrap_or(0);
            } else if let Some(v) = l.strip_prefix("summary ") {
                a.asunto = v.to_string();
            }
        }
    }
    let n = por_linea.iter().map(|x| x.0).max().unwrap_or(0);
    let vacio = Rc::new(Autoria { commit: "0".repeat(40), autor: String::new(), cuando: 0, asunto: String::new() });
    let mut v = vec![vacio; n];
    for (linea, sha) in por_linea {
        if let (Some(a), true) = (vistos.get(&sha), linea >= 1) {
            v[linea - 1] = a.clone();
        }
    }
    v
}

/// «hace 3 días», «hace un momento».
pub fn hace(segundos: i64, ahora: i64) -> String {
    let d = (ahora - segundos).max(0);
    let (n, uno, varios) = match d {
        0..60 => return "hace un momento".into(),
        60..3600 => (d / 60, "minuto", "minutos"),
        3600..86400 => (d / 3600, "hora", "horas"),
        86400..2_592_000 => (d / 86400, "día", "días"),
        2_592_000..31_536_000 => (d / 2_592_000, "mes", "meses"),
        _ => (d / 31_536_000, "año", "años"),
    };
    if n == 1 { format!("hace 1 {uno}") } else { format!("hace {n} {varios}") }
}

// ── Margen: lo de la pestaña frente al último commit ────────────────────────

/// Un cambio entre el texto de HEAD (`viejo`) y el de la pestaña (`nuevo`),
/// en líneas desde 0. `nuevo` vacío: se borraron líneas delante de `nuevo.start`.
#[derive(Clone, Debug, PartialEq)]
pub struct Cambio {
    pub viejo: Range<usize>,
    pub nuevo: Range<usize>,
}

impl Cambio {
    pub fn anadido(&self) -> bool {
        self.viejo.is_empty()
    }
    pub fn borrado(&self) -> bool {
        self.nuevo.is_empty()
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Linea {
    Anadida,
    Cambiada,
    /// Se borró algo justo debajo de esta línea.
    BorradoDebajo,
    /// Se borró algo justo encima (solo en la primera línea).
    BorradoEncima,
}

/// Parte en líneas igual que el búfer: «a\nb\n» son tres («a», «b», «»).
pub fn lineas(t: &str) -> Vec<&str> {
    t.split('\n').collect()
}

/// Los cambios entre `viejo` y `nuevo`, línea a línea. Con tope de tiempo:
/// en un archivo enorme muy distinto, mejor un resultado algo peor que
/// trabar el editor.
pub fn cambios(viejo: &str, nuevo: &str) -> Vec<Cambio> {
    let (a, b) = (lineas(viejo), lineas(nuevo));
    let tope = std::time::Instant::now() + std::time::Duration::from_millis(150);
    let ops = similar::capture_diff_slices_deadline(similar::Algorithm::Myers, &a, &b, Some(tope));
    let mut v: Vec<Cambio> = Vec::new();
    for op in ops {
        let (etiqueta, o, n) = op.as_tag_tuple();
        if etiqueta == similar::DiffTag::Equal {
            continue;
        }
        // Un borrado seguido de un añadido en el mismo sitio es un cambio.
        if let Some(u) = v.last_mut()
            && u.viejo.end == o.start
            && u.nuevo.end == n.start
        {
            u.viejo.end = o.end;
            u.nuevo.end = n.end;
            continue;
        }
        v.push(Cambio { viejo: o, nuevo: n });
    }
    v
}

/// Qué marca lleva cada línea de la pestaña (`total` líneas).
pub fn marcas(cambios: &[Cambio], total: usize) -> Vec<Option<Linea>> {
    let mut m = vec![None; total];
    for c in cambios {
        if c.borrado() {
            if c.nuevo.start == 0 {
                if let Some(x) = m.get_mut(0) {
                    x.get_or_insert(Linea::BorradoEncima);
                }
            } else if let Some(x) = m.get_mut(c.nuevo.start - 1) {
                x.get_or_insert(Linea::BorradoDebajo);
            }
            continue;
        }
        let tipo = if c.anadido() { Linea::Anadida } else { Linea::Cambiada };
        for l in c.nuevo.clone() {
            if let Some(x) = m.get_mut(l) {
                *x = Some(tipo);
            }
        }
    }
    m
}

/// Dónde ha ido a parar la línea `l` (desde 0) de `viejo` en `nuevo`, con
/// los cambios entre los dos. Si la línea se cambió, el principio del cambio.
pub fn trasladar(cambios: &[Cambio], l: usize) -> usize {
    let mut desplaza: isize = 0;
    for c in cambios {
        if l < c.viejo.start {
            break;
        }
        if l < c.viejo.end {
            return c.nuevo.start + (l - c.viejo.start).min(c.nuevo.len().saturating_sub(1));
        }
        desplaza += c.nuevo.len() as isize - c.viejo.len() as isize;
    }
    (l as isize + desplaza).max(0) as usize
}

/// El cambio que toca la línea `l` (desde 0) de la pestaña.
pub fn cambio_en(cambios: &[Cambio], l: usize) -> Option<&Cambio> {
    cambios.iter().find(|c| {
        if c.borrado() { c.nuevo.start == l + 1 || (c.nuevo.start == 0 && l == 0) } else { c.nuevo.contains(&l) }
    })
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn estado_porcelana() {
        let s = b"# branch.oid 1a2b3c4d5e\0# branch.head main\0# branch.upstream origin/main\0# branch.ab +2 -1\0\
1 .M N... 100644 100644 100644 aaa bbb src/main.rs\0\
1 A. N... 000000 100644 100644 000 ccc nuevo con espacio.txt\0\
1 MM N... 100644 100644 100644 aaa bbb Cargo.toml\0\
2 R. N... 100644 100644 100644 aaa aaa R100 src/b.rs\0src/a.rs\0\
u UU N... 100644 100644 100644 100644 a b c conflicto.rs\0\
? sin/seguir.py\0";
        let e = leer_estado(s);
        assert_eq!(e.rama.as_deref(), Some("main"));
        assert_eq!((e.adelante, e.atras), (2, 1));
        assert_eq!(e.rotulo_rama(), "main ↑2 ↓1");
        assert_eq!(e.entradas.len(), 6);
        let m = e.de("src/main.rs").unwrap();
        assert!(!m.preparada() && m.sin_preparar());
        assert_eq!(m.letra(false), 'M');
        let n = e.de("nuevo con espacio.txt").unwrap();
        assert!(n.preparada() && !n.sin_preparar());
        assert_eq!(n.letra(true), 'A');
        let c = e.de("Cargo.toml").unwrap();
        assert!(c.preparada() && c.sin_preparar());
        let r = e.de("src/b.rs").unwrap();
        assert_eq!(r.vieja.as_deref(), Some("src/a.rs"));
        assert_eq!(r.letra(true), 'R');
        let u = e.de("conflicto.rs").unwrap();
        assert!(u.conflicto && !u.preparada() && u.letra_arbol() == 'C');
        let q = e.de("sin/seguir.py").unwrap();
        assert!(q.sin_seguir() && q.letra_arbol() == 'U');
        assert_eq!(e.preparadas().count(), 3);
        assert_eq!(e.sin_preparar().count(), 4);
    }

    #[test]
    fn repositorio_nuevo_y_sin_rama() {
        let e = leer_estado(b"# branch.oid (initial)\0# branch.head master\0");
        assert_eq!((e.oid, e.rama.as_deref()), (None, Some("master")));
        let e = leer_estado(b"# branch.oid 0123456789abcdef\0# branch.head (detached)\0");
        assert_eq!(e.rotulo_rama(), "(sin rama) 0123456");
    }

    const DIFF: &str = "diff --git a/src/x.rs b/src/x.rs
index 1111111..2222222 100644
--- a/src/x.rs
+++ b/src/x.rs
@@ -1,4 +1,4 @@
 uno
-dos
+DOS
 tres
 cuatro
@@ -10,3 +10,4 @@ fn algo() {
 diez
 once
+once y medio
 doce
\\ No newline at end of file
diff --git a/nuevo.txt b/nuevo.txt
new file mode 100644
index 0000000..3333333
--- /dev/null
+++ b/nuevo.txt
@@ -0,0 +1 @@
+hola
diff --git a/img.png b/img.png
index 1..2 100644
Binary files a/img.png and b/img.png differ
";

    #[test]
    fn leer_un_diff() {
        let v = leer_diff(DIFF);
        assert_eq!(v.len(), 3);
        let a = &v[0];
        assert_eq!(a.cabeza.len(), 4);
        assert_eq!(a.trozos.len(), 2);
        assert_eq!((a.trozos[1].viejo, a.trozos[1].nuevo), (10, 10));
        assert_eq!(a.trozos[0].primera_cambiada(), 2);
        assert_eq!(a.trozos[1].primera_cambiada(), 12);
        assert_eq!(a.trozos[1].lineas.last().unwrap(), "\\ No newline at end of file");
        assert!(a.por_trozos());
        assert!(v[1].nuevo && !v[1].por_trozos());
        assert!(v[2].binario && !v[2].vacio());
        let p = parche_de(a, 1);
        assert!(p.starts_with("diff --git a/src/x.rs b/src/x.rs\nindex"));
        assert!(p.contains("@@ -10,3 +10,4 @@ fn algo() {\n diez\n"));
        assert!(!p.contains("DOS"));
        assert!(p.ends_with("\\ No newline at end of file\n"));
    }

    /// Un repositorio de verdad en una carpeta temporal (si hay git).
    fn repo(nombre: &str) -> Option<PathBuf> {
        let d = std::env::temp_dir().join(format!("lumen-git-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).ok()?;
        let ok = |args: &[&str]| Command::new("git").arg("-C").arg(&d).args(args).output().is_ok_and(|s| s.status.success());
        if !ok(&["init", "-q", "-b", "main"]) {
            return None;
        }
        ok(&["config", "user.name", "Prueba"]);
        ok(&["config", "user.email", "prueba@ejemplo.invalid"]);
        ok(&["config", "commit.gpgsign", "false"]);
        Some(d)
    }

    #[test]
    fn preparar_un_trozo_y_confirmar() {
        let Some(d) = repo("trozos") else { return };
        let original: String = (1..=30).map(|i| format!("línea {i}\n")).collect();
        std::fs::write(d.join("a.txt"), &original).unwrap();
        preparar(&d, &["a.txt".into()]).unwrap();
        assert!(confirmar(&d, "primero").unwrap().contains("primero"));
        // Dos cambios separados: dos trozos.
        let cambiado = original.replace("línea 2\n", "línea DOS\n").replace("línea 28\n", "línea VEINTIOCHO\n");
        std::fs::write(d.join("a.txt"), &cambiado).unwrap();
        let e = estado(&d).unwrap();
        assert_eq!(e.rama.as_deref(), Some("main"));
        assert!(e.de("a.txt").unwrap().sin_preparar());
        let a = diff(&d, "a.txt", false, false).unwrap();
        assert_eq!(a.trozos.len(), 2);
        // Solo el segundo al índice.
        aplicar(&d, &parche_de(&a, 1), true, false).unwrap();
        let preparado = diff(&d, "a.txt", true, false).unwrap();
        assert_eq!(preparado.trozos.len(), 1);
        assert!(preparado.trozos[0].lineas.iter().any(|l| l == "+línea VEINTIOCHO"));
        let resto = diff(&d, "a.txt", false, false).unwrap();
        assert_eq!(resto.trozos.len(), 1);
        assert!(resto.trozos[0].lineas.iter().any(|l| l == "+línea DOS"));
        // Quitarlo otra vez del índice.
        aplicar(&d, &parche_de(&preparado, 0), true, true).unwrap();
        assert!(diff(&d, "a.txt", true, false).unwrap().vacio());
        // Descartar el primero en disco.
        let a = diff(&d, "a.txt", false, false).unwrap();
        aplicar(&d, &parche_de(&a, 0), false, true).unwrap();
        let disco = std::fs::read_to_string(d.join("a.txt")).unwrap();
        assert!(disco.contains("línea 2\n") && disco.contains("línea VEINTIOCHO"));
        // Lo de HEAD, y la autoría de lo que hay ahora.
        assert_eq!(en_head(&d, "a.txt").as_deref(), Some(original.as_str()));
        let quien = autoria(&d, "a.txt", &disco).unwrap();
        assert_eq!(quien.len(), 30);
        assert_eq!(quien[0].autor, "Prueba");
        assert_eq!(quien[0].asunto, "primero");
        assert!(quien[27].sin_confirmar());
        // Un archivo nuevo sin seguir: su diff es todo añadido.
        std::fs::write(d.join("otro.txt"), "hola\n").unwrap();
        let n = diff(&d, "otro.txt", false, true).unwrap();
        assert!(n.nuevo && n.trozos[0].lineas == vec!["+hola".to_string()]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ramas_y_nombres() {
        let Some(d) = repo("ramas") else { return };
        std::fs::write(d.join("a"), "a\n").unwrap();
        preparar_todo(&d).unwrap();
        confirmar(&d, "uno").unwrap();
        assert!(nombre_valido(&d, "arreglo/menu"));
        assert!(!nombre_valido(&d, "con espacio"));
        assert!(!nombre_valido(&d, ""));
        rama_nueva(&d, "arreglo/menu").unwrap();
        let v = ramas(&d);
        assert_eq!(v.len(), 2);
        assert!(v.iter().any(|r| r.nombre == "arreglo/menu" && r.actual && !r.remota));
        let main = v.iter().find(|r| r.nombre == "main").unwrap().clone();
        cambiar_rama(&d, &main).unwrap();
        assert_eq!(estado(&d).unwrap().rama.as_deref(), Some("main"));
        // Un error de git llega en una frase.
        let e = rama_nueva(&d, "main").unwrap_err();
        assert!(e.contains("main"), "{e}");
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn leer_ramas_salta_head_del_remoto() {
        let t = "*\0refs/heads/main\0main\0hace 2 días\0Arreglo\n \0refs/remotes/origin/HEAD\0origin\0hace 2 días\0x\n \0refs/remotes/origin/dev\0origin/dev\0hace 1 mes\0y\n";
        let v = leer_ramas(t);
        assert_eq!(v.len(), 2);
        assert!(v[0].actual && !v[0].remota);
        assert!(v[1].remota && v[1].nombre == "origin/dev");
    }

    #[test]
    fn cambios_del_margen() {
        let viejo = "a\nb\nc\nd\ne\n";
        // b cambia, entre d y e entran dos, y se borra la a.
        let nuevo = "B\nc\nd\nx\ny\ne\n";
        let v = cambios(viejo, nuevo);
        let m = marcas(&v, lineas(nuevo).len());
        assert_eq!(m[0], Some(Linea::Cambiada), "{v:?}");
        assert_eq!(m[1], None);
        assert_eq!((m[3], m[4]), (Some(Linea::Anadida), Some(Linea::Anadida)));
        assert_eq!(m[5], None);
        // Borrar «c»: la marca va en la línea de encima.
        let v = cambios(viejo, "a\nb\nd\ne\n");
        assert_eq!(v, vec![Cambio { viejo: 2..3, nuevo: 2..2 }]);
        let m = marcas(&v, 5);
        assert_eq!(m[1], Some(Linea::BorradoDebajo));
        assert_eq!(cambio_en(&v, 1), Some(&v[0]));
        assert_eq!(cambio_en(&v, 2), None);
        // Borrar la primera.
        let v = cambios(viejo, "b\nc\nd\ne\n");
        assert_eq!(marcas(&v, 5)[0], Some(Linea::BorradoEncima));
        assert!(cambios(viejo, viejo).is_empty());
    }

    #[test]
    fn trasladar_lineas() {
        let viejo = "a\nb\nc\nd\ne\n";
        // Dos líneas nuevas arriba y la «d» cambiada.
        let nuevo = "x\ny\na\nb\nc\nD\ne\n";
        let v = cambios(viejo, nuevo);
        assert_eq!(trasladar(&v, 0), 2);
        assert_eq!(trasladar(&v, 2), 4);
        assert_eq!(trasladar(&v, 3), 5);
        assert_eq!(trasladar(&v, 4), 6);
        // Se borra la «b»: lo de debajo sube.
        let v = cambios(viejo, "a\nc\nd\ne\n");
        assert_eq!(trasladar(&v, 0), 0);
        assert_eq!(trasladar(&v, 3), 2);
        assert_eq!(trasladar(&v, 1), 1);
    }

    #[test]
    fn hace_cuanto() {
        assert_eq!(hace(1000, 1030), "hace un momento");
        assert_eq!(hace(0, 120), "hace 2 minutos");
        assert_eq!(hace(0, 3600), "hace 1 hora");
        assert_eq!(hace(0, 3 * 86400), "hace 3 días");
        assert_eq!(hace(0, 400 * 86400), "hace 1 año");
    }

    #[test]
    fn autoria_porcelana() {
        let sha = "a".repeat(40);
        let cero = "0".repeat(40);
        let t = format!(
            "{sha} 1 1 2\nauthor Ana\nauthor-mail <a@b>\nauthor-time 1700000000\nsummary Primero\nfilename x\n\tuno\n{sha} 2 2\n\tdos\n{cero} 3 3 1\nauthor Not Committed Yet\nauthor-time 1800000000\nsummary Version of x from -\nfilename x\n\ttres\n"
        );
        let v = leer_autoria(&t);
        assert_eq!(v.len(), 3);
        assert_eq!((v[0].autor.as_str(), v[1].asunto.as_str()), ("Ana", "Primero"));
        assert!(std::sync::Arc::ptr_eq(&v[0], &v[1]));
        assert!(v[2].sin_confirmar());
    }
}
