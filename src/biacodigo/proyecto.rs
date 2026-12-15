//! El proyecto abierto en una ventana de Código de Lumen: su carpeta raíz, la lista
//! de sus archivos (para Ctrl+P), lo que git ignora (se ve atenuado en el
//! árbol), los proyectos recientes y la sesión de cada proyecto (pestañas
//! abiertas y dónde estaba el cursor).

use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Command;

/// Carpetas que nunca se recorren al listar sin git (pesan y no son código).
const PESADAS: &[&str] = &[
    ".git", "target", "node_modules", "__pycache__", ".venv", "venv", ".mypy_cache", ".pytest_cache",
    ".ruff_cache", ".tox", "build", "dist", ".cache", ".gradle", ".idea",
];
/// Ctrl+P no necesita más; un proyecto con más archivos es raro y lento de pintar.
pub const MAX_ARCHIVOS: usize = 50_000;
const MAX_RECIENTES: usize = 15;

/// La raíz del proyecto de `ruta`: la del repositorio git si lo hay; si no,
/// la propia carpeta (o la carpeta del archivo).
pub fn raiz_de(ruta: &Path) -> PathBuf {
    let carpeta = if ruta.is_dir() { ruta.to_path_buf() } else { ruta.parent().map(Path::to_path_buf).unwrap_or_default() };
    let salida = Command::new("git").arg("-C").arg(&carpeta).args(["rev-parse", "--show-toplevel"]).output();
    match salida {
        Ok(s) if s.status.success() => {
            let r = String::from_utf8_lossy(&s.stdout).trim().to_string();
            if r.is_empty() { carpeta } else { PathBuf::from(r) }
        }
        _ => carpeta,
    }
}

fn es_git(raiz: &Path) -> bool {
    raiz.join(".git").exists()
}

/// Separa la salida de git con `-z` (rutas terminadas en NUL).
fn partir_z(bytes: &[u8]) -> Vec<String> {
    bytes.split(|b| *b == 0).filter(|t| !t.is_empty()).map(|t| String::from_utf8_lossy(t).into_owned()).collect()
}

/// Todos los archivos del proyecto, relativos a la raíz y ordenados. Con git:
/// los seguidos y los nuevos que no se ignoran. Sin git: recorriendo las
/// carpetas (sin entrar en las pesadas ni en las ocultas).
pub fn listar(raiz: &Path) -> Vec<String> {
    let mut v = if es_git(raiz) {
        let s = Command::new("git")
            .arg("-C")
            .arg(raiz)
            .args(["ls-files", "-z", "--cached", "--others", "--exclude-standard"])
            .output();
        match s {
            Ok(s) if s.status.success() => partir_z(&s.stdout),
            _ => recorrer(raiz),
        }
    } else {
        recorrer(raiz)
    };
    // Con git, un archivo borrado pero aún en el índice sigue en la lista.
    v.retain(|r| raiz.join(r).is_file());
    v.sort();
    v.dedup();
    v.truncate(MAX_ARCHIVOS);
    v
}

fn recorrer(raiz: &Path) -> Vec<String> {
    let mut v = Vec::new();
    let mut pila = vec![raiz.to_path_buf()];
    while let Some(dir) = pila.pop() {
        let Ok(lista) = std::fs::read_dir(&dir) else { continue };
        for e in lista.flatten() {
            let nombre = e.file_name().to_string_lossy().into_owned();
            let Ok(tipo) = e.file_type() else { continue };
            if tipo.is_dir() {
                if !nombre.starts_with('.') && !PESADAS.contains(&nombre.as_str()) {
                    pila.push(e.path());
                }
            } else if tipo.is_file()
                && let Ok(rel) = e.path().strip_prefix(raiz)
            {
                v.push(rel.to_string_lossy().into_owned());
                if v.len() >= MAX_ARCHIVOS {
                    return v;
                }
            }
        }
    }
    v
}

/// Lo que git ignora (archivos y carpetas enteras), relativo a la raíz.
pub fn ignorados(raiz: &Path) -> HashSet<String> {
    if !es_git(raiz) {
        return PESADAS.iter().map(|s| s.to_string()).collect();
    }
    let s = Command::new("git")
        .arg("-C")
        .arg(raiz)
        .args(["ls-files", "-z", "--others", "--ignored", "--exclude-standard", "--directory"])
        .output();
    match s {
        Ok(s) if s.status.success() => partir_z(&s.stdout).into_iter().map(|r| r.trim_end_matches('/').to_string()).collect(),
        _ => HashSet::new(),
    }
}

/// ¿`rel` está ignorado (él o alguna carpeta que lo contiene)?
pub fn ignorado(ignorados: &HashSet<String>, rel: &str) -> bool {
    if ignorados.is_empty() {
        return false;
    }
    let mut actual = rel;
    loop {
        if ignorados.contains(actual) {
            return true;
        }
        match actual.rfind('/') {
            Some(i) => actual = &actual[..i],
            None => return false,
        }
    }
}

// ── Recientes ───────────────────────────────────────────────────────────────

fn ruta_recientes() -> PathBuf {
    gtk::glib::user_config_dir().join("lumen").join("biacodigo-recientes")
}

pub fn recientes() -> Vec<PathBuf> {
    std::fs::read_to_string(ruta_recientes())
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
        .collect()
}

pub fn apuntar_reciente(raiz: &Path) {
    let mut v = recientes();
    v.retain(|p| p != raiz);
    v.insert(0, raiz.to_path_buf());
    v.truncate(MAX_RECIENTES);
    let txt: String = v.iter().map(|p| format!("{}\n", p.display())).collect();
    let ruta = ruta_recientes();
    if let Some(d) = ruta.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(ruta, txt);
}

// ── Sesión de cada proyecto ─────────────────────────────────────────────────

/// Un archivo abierto en la sesión: ruta relativa a la raíz y posición.
#[derive(Debug, Clone, PartialEq)]
pub struct Abierto {
    pub ruta: String,
    pub linea: i32,
    pub columna: i32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Sesion {
    pub abiertos: Vec<Abierto>,
    /// Índice de la pestaña que estaba delante.
    pub actual: usize,
    pub lateral: bool,
    /// Ancho de la barra lateral.
    pub ancho: i32,
    /// El panel de abajo (terminal, problemas) estaba a la vista, y su alto.
    pub abajo: bool,
    pub alto: i32,
    /// La ayuda del lenguaje (servidores LSP) encendida en este proyecto.
    pub lsp: bool,
}

impl Default for Sesion {
    fn default() -> Self {
        Self { abiertos: Vec::new(), actual: 0, lateral: true, ancho: 260, abajo: false, alto: 260, lsp: true }
    }
}

/// FNV-1a: el mismo número siempre para la misma ruta (el de la biblioteca
/// estándar puede cambiar entre versiones de Rust).
fn huella(texto: &str) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in texto.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn ruta_sesion(raiz: &Path) -> PathBuf {
    let estado = std::env::var_os("XDG_STATE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()).join(".local/state"));
    estado.join("lumen").join("biacodigo").join(format!("{:016x}.json", huella(&raiz.to_string_lossy())))
}

impl Sesion {
    fn de_json(v: &Value) -> Sesion {
        let d = Sesion::default();
        let abiertos = v["abiertos"]
            .as_array()
            .map(|l| {
                l.iter()
                    .filter_map(|a| {
                        Some(Abierto {
                            ruta: a["ruta"].as_str()?.to_string(),
                            linea: a["linea"].as_i64().unwrap_or(1) as i32,
                            columna: a["columna"].as_i64().unwrap_or(1) as i32,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Sesion {
            abiertos,
            actual: v["actual"].as_u64().unwrap_or(0) as usize,
            lateral: v["lateral"].as_bool().unwrap_or(d.lateral),
            ancho: v["ancho"].as_i64().map(|a| (a as i32).clamp(120, 900)).unwrap_or(d.ancho),
            abajo: v["abajo"].as_bool().unwrap_or(d.abajo),
            alto: v["alto"].as_i64().map(|a| (a as i32).clamp(80, 2000)).unwrap_or(d.alto),
            lsp: v["lsp"].as_bool().unwrap_or(d.lsp),
        }
    }

    fn a_json(&self, raiz: &Path) -> Value {
        json!({
            "raiz": raiz.to_string_lossy(),
            "abiertos": self.abiertos.iter().map(|a| json!({"ruta": a.ruta, "linea": a.linea, "columna": a.columna})).collect::<Vec<_>>(),
            "actual": self.actual,
            "lateral": self.lateral,
            "ancho": self.ancho,
            "abajo": self.abajo,
            "alto": self.alto,
            "lsp": self.lsp,
        })
    }

    pub fn leer(raiz: &Path) -> Sesion {
        std::fs::read_to_string(ruta_sesion(raiz))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .map(|v| Sesion::de_json(&v))
            .unwrap_or_default()
    }

    pub fn guardar(&self, raiz: &Path) {
        let ruta = ruta_sesion(raiz);
        if let Some(d) = ruta.parent() {
            let _ = std::fs::create_dir_all(d);
        }
        // Escribir aparte y renombrar: un corte no deja el archivo a medias.
        let tmp = ruta.with_extension("json.tmp");
        if std::fs::write(&tmp, self.a_json(raiz).to_string()).is_ok() {
            let _ = std::fs::rename(&tmp, &ruta);
        }
    }
}

/// La ruta relativa a la raíz (si está dentro), si no la ruta entera.
pub fn relativa(raiz: &Path, ruta: &Path) -> String {
    ruta.strip_prefix(raiz).map(|r| r.to_string_lossy().into_owned()).unwrap_or_else(|_| ruta.to_string_lossy().into_owned())
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn carpeta(nombre: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lumen-bc-{nombre}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn listar_sin_git_salta_lo_pesado() {
        let d = carpeta("sin-git");
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join("target/debug")).unwrap();
        std::fs::create_dir_all(d.join(".oculta")).unwrap();
        std::fs::write(d.join("src/main.rs"), "").unwrap();
        std::fs::write(d.join("Cargo.toml"), "").unwrap();
        std::fs::write(d.join("target/debug/x"), "").unwrap();
        std::fs::write(d.join(".oculta/y"), "").unwrap();
        assert_eq!(listar(&d), vec!["Cargo.toml".to_string(), "src/main.rs".to_string()]);
        assert_eq!(raiz_de(&d.join("src/main.rs")), d.join("src"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn listar_con_git_respeta_gitignore() {
        let d = carpeta("con-git");
        let ok = Command::new("git").arg("-C").arg(&d).args(["init", "-q"]).status().is_ok_and(|s| s.success());
        if !ok {
            return; // sin git en la máquina de pruebas
        }
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join("target")).unwrap();
        std::fs::write(d.join(".gitignore"), "target/\n*.log\n").unwrap();
        std::fs::write(d.join("src/a.rs"), "").unwrap();
        std::fs::write(d.join("x.log"), "").unwrap();
        std::fs::write(d.join("target/b"), "").unwrap();
        assert_eq!(listar(&d), vec![".gitignore".to_string(), "src/a.rs".to_string()]);
        let ign = ignorados(&d);
        assert!(ignorado(&ign, "target"));
        assert!(ignorado(&ign, "target/b/c"));
        assert!(ignorado(&ign, "x.log"));
        assert!(!ignorado(&ign, "src/a.rs"));
        let real = std::fs::canonicalize(&d).unwrap();
        assert_eq!(std::fs::canonicalize(raiz_de(&d.join("src/a.rs"))).unwrap(), real);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn sesion_ida_y_vuelta() {
        let s = Sesion {
            abiertos: vec![
                Abierto { ruta: "src/main.rs".into(), linea: 10, columna: 4 },
                Abierto { ruta: "README.md".into(), linea: 1, columna: 1 },
            ],
            actual: 1,
            lateral: false,
            ancho: 300,
            abajo: true,
            alto: 300,
            lsp: false,
        };
        let raiz = Path::new("/tmp/x");
        assert_eq!(Sesion::de_json(&s.a_json(raiz)), s);
        // Basura: lo de siempre.
        assert_eq!(Sesion::de_json(&json!({"ancho": 5, "abiertos": [{"linea": 3}]})).ancho, 120);
        assert_eq!(Sesion::de_json(&json!(null)), Sesion::default());
    }

    #[test]
    fn huella_estable() {
        assert_eq!(huella(""), 0xcbf2_9ce4_8422_2325);
        assert_ne!(huella("/a"), huella("/b"));
    }
}
