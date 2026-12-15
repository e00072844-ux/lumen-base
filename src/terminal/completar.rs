//! Autocompletado del editor de órdenes: rutas, programas del PATH,
//! subórdenes conocidas (git, dnf, systemctl, cargo, flatpak, lumen) y ramas
//! de git; y la sugerencia gris sacada del historial (como fish).
//!
//! Todo es lógica sin GTK, para poder probarlo.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Palabras tras las que viene otra orden (y se completa como programa).
const ANTES_DE_ORDEN: [&str; 12] = ["sudo", "|", "||", "&&", ";", "time", "nohup", "exec", "xargs", "watch", "env", "doas"];

const INTERNAS: [&str; 30] = [
    "alias", "bg", "bind", "builtin", "cd", "command", "declare", "dirs", "disown", "echo", "eval", "exec", "exit",
    "export", "fg", "hash", "help", "history", "jobs", "kill", "popd", "printf", "pushd", "pwd", "read", "set",
    "source", "type", "ulimit", "unset",
];

/// Subórdenes que se saben de memoria.
fn suborden(programa: &str) -> &'static [&'static str] {
    match programa {
        "git" => &[
            "add", "bisect", "blame", "branch", "checkout", "cherry-pick", "clone", "commit", "diff", "fetch", "grep",
            "init", "log", "merge", "mv", "pull", "push", "rebase", "remote", "reset", "restore", "revert", "rm",
            "show", "stash", "status", "switch", "tag", "worktree",
        ],
        "dnf" => &[
            "autoremove", "check-update", "clean", "copr", "distro-sync", "downgrade", "group", "history", "info",
            "install", "list", "makecache", "provides", "reinstall", "remove", "repolist", "repoquery", "search",
            "swap", "upgrade",
        ],
        "systemctl" => &[
            "cat", "daemon-reload", "disable", "edit", "enable", "is-active", "is-enabled", "list-timers",
            "list-unit-files", "list-units", "mask", "reload", "restart", "start", "status", "stop", "unmask",
            "--user",
        ],
        "cargo" => &[
            "add", "bench", "build", "check", "clean", "clippy", "doc", "fmt", "init", "install", "new", "publish",
            "remove", "run", "search", "test", "tree", "update",
        ],
        "flatpak" => &[
            "info", "install", "list", "override", "remote-add", "remotes", "repair", "run", "search", "uninstall",
            "update",
        ],
        "lumen" => &["ajustes", "anotar", "archivos", "biacodigo", "disco", "msg", "pulso", "terminal", "texto", "visor"],
        _ => &[],
    }
}

/// Subórdenes de git que llevan una rama detrás.
const GIT_CON_RAMA: [&str; 7] = ["checkout", "switch", "merge", "rebase", "branch", "diff", "log"];

/// Un trozo de la línea: dónde empieza (en bytes) y qué dice (sin escapes).
#[derive(Debug, Clone, PartialEq)]
pub struct Palabra {
    pub inicio: usize,
    pub texto: String,
}

/// Parte la línea hasta `hasta` en palabras (respeta `\ ` y comillas simples
/// o dobles). La última es la que se está escribiendo (puede ir vacía).
pub fn palabras(linea: &str, hasta: usize) -> Vec<Palabra> {
    let linea = &linea[..hasta.min(linea.len())];
    let mut v: Vec<Palabra> = Vec::new();
    let mut actual: Option<Palabra> = None;
    let mut comilla: Option<char> = None;
    let mut chars = linea.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        match (comilla, c) {
            (Some(q), c) if c == q => comilla = None,
            (Some(_), c) => actual.get_or_insert(Palabra { inicio: i, texto: String::new() }).texto.push(c),
            (None, '\\') => {
                let p = actual.get_or_insert(Palabra { inicio: i, texto: String::new() });
                if let Some((_, sig)) = chars.next() {
                    p.texto.push(sig);
                }
            }
            (None, '\'' | '"') => {
                actual.get_or_insert(Palabra { inicio: i, texto: String::new() });
                comilla = Some(c);
            }
            (None, c) if c.is_whitespace() => {
                if let Some(p) = actual.take() {
                    v.push(p);
                }
            }
            (None, '|' | ';' | '&') => {
                if let Some(p) = actual.take() {
                    v.push(p);
                }
                // `|`, `||`, `&&`, `;` cuentan como palabras propias.
                let mut s = c.to_string();
                if let Some(&(_, sig)) = chars.peek()
                    && (sig == c && c != ';')
                {
                    s.push(sig);
                    chars.next();
                }
                v.push(Palabra { inicio: i, texto: s });
            }
            (None, c) => actual.get_or_insert(Palabra { inicio: i, texto: String::new() }).texto.push(c),
        }
    }
    v.push(actual.unwrap_or(Palabra { inicio: linea.len(), texto: String::new() }));
    v
}

/// Escapa lo que el shell interpretaría.
pub fn escapar(texto: &str) -> String {
    let mut s = String::with_capacity(texto.len());
    for c in texto.chars() {
        if " \t'\"\\$&;|<>()!*?[]#`{}".contains(c) {
            s.push('\\');
        }
        s.push(c);
    }
    s
}

/// Lo que se puede poner en lugar de la palabra que se escribe.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidato {
    /// Lo que se ve en la lista.
    pub nombre: String,
    /// Lo que se escribe (ya escapado), sin el espacio o la barra final.
    pub texto: String,
    /// Detrás va «/» (carpeta) y no un espacio.
    pub carpeta: bool,
}

/// Lo que hace falta saber del entorno para completar.
pub struct Entorno<'a> {
    pub carpeta: &'a Path,
    pub programas: &'a BTreeSet<String>,
    pub ramas: &'a [String],
}

fn casa() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_default())
}

/// Rutas que empiezan por `palabra` (relativa a `carpeta`, con `~`).
fn rutas(palabra: &str, carpeta: &Path, solo_carpetas: bool) -> Vec<Candidato> {
    let (dir_escrito, prefijo) = match palabra.rfind('/') {
        Some(i) => (&palabra[..=i], &palabra[i + 1..]),
        None => ("", palabra),
    };
    let dir_real = if dir_escrito.is_empty() {
        carpeta.to_path_buf()
    } else if let Some(resto) = dir_escrito.strip_prefix("~/") {
        casa().join(resto)
    } else if dir_escrito.starts_with('/') {
        PathBuf::from(dir_escrito)
    } else {
        carpeta.join(dir_escrito)
    };
    let Ok(entradas) = std::fs::read_dir(&dir_real) else {
        return Vec::new();
    };
    let ocultos = prefijo.starts_with('.');
    let mut v: Vec<Candidato> = entradas
        .flatten()
        .filter_map(|e| {
            let nombre = e.file_name().to_string_lossy().into_owned();
            if nombre.starts_with('.') && !ocultos {
                return None;
            }
            if !nombre.starts_with(prefijo) {
                return None;
            }
            let carpeta = std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir());
            if solo_carpetas && !carpeta {
                return None;
            }
            Some(Candidato {
                texto: format!("{}{}", escapar_menos_tilde(dir_escrito), escapar(&nombre)),
                nombre: if carpeta { format!("{nombre}/") } else { nombre },
                carpeta,
            })
        })
        .collect();
    v.sort_by(|a, b| b.carpeta.cmp(&a.carpeta).then_with(|| a.nombre.to_lowercase().cmp(&b.nombre.to_lowercase())));
    v
}

/// Escapa una ruta escrita sin tocar el `~` del principio.
fn escapar_menos_tilde(dir: &str) -> String {
    match dir.strip_prefix('~') {
        Some(resto) => format!("~{}", escapar(resto)),
        None => escapar(dir),
    }
}

/// Los candidatos para la palabra que termina en `cursor`.
pub fn candidatos(linea: &str, cursor: usize, e: &Entorno) -> (usize, Vec<Candidato>) {
    let ps = palabras(linea, cursor);
    let actual = ps.last().cloned().unwrap_or(Palabra { inicio: cursor, texto: String::new() });
    let antes: Vec<&str> = ps[..ps.len() - 1].iter().map(|p| p.texto.as_str()).collect();
    // ¿Dónde empieza la orden que se escribe? Tras `sudo`, `|`, `&&`…
    let inicio_orden = antes.iter().rposition(|p| ANTES_DE_ORDEN.contains(p)).map_or(0, |i| i + 1);
    let de_la_orden = &antes[inicio_orden..];
    let w = actual.texto.as_str();
    let como_ruta = w.contains('/') || w.starts_with('~') || w.starts_with('.');

    let mut v: Vec<Candidato> = Vec::new();
    if de_la_orden.is_empty() && !como_ruta {
        // Un programa.
        let mut nombres: BTreeSet<&str> = e.programas.iter().map(String::as_str).filter(|p| p.starts_with(w)).collect();
        nombres.extend(INTERNAS.iter().copied().filter(|p| p.starts_with(w)));
        if !w.is_empty() {
            v = nombres
                .into_iter()
                .take(400)
                .map(|n| Candidato { nombre: n.to_string(), texto: escapar(n), carpeta: false })
                .collect();
        }
    } else if !como_ruta {
        let programa = de_la_orden[0];
        let sub: &[&str] = suborden(programa);
        if de_la_orden.len() == 1 && !sub.is_empty() && !w.starts_with('-') {
            v = sub
                .iter()
                .filter(|s| s.starts_with(w))
                .map(|s| Candidato { nombre: s.to_string(), texto: s.to_string(), carpeta: false })
                .collect();
        } else if programa == "git" && de_la_orden.len() >= 2 && GIT_CON_RAMA.contains(&de_la_orden[1]) {
            v = e
                .ramas
                .iter()
                .filter(|r| r.starts_with(w))
                .map(|r| Candidato { nombre: r.clone(), texto: escapar(r), carpeta: false })
                .collect();
        }
    }
    if v.is_empty() && !(de_la_orden.is_empty() && !como_ruta) {
        let solo_carpetas = de_la_orden.first().is_some_and(|p| matches!(*p, "cd" | "pushd" | "rmdir"));
        v = rutas(w, e.carpeta, solo_carpetas);
    }
    (actual.inicio, v)
}

/// Lo que tienen en común al principio todos los textos.
pub fn prefijo_comun(v: &[Candidato]) -> String {
    let Some(primero) = v.first() else { return String::new() };
    let mut fin = primero.texto.len();
    for c in &v[1..] {
        fin = fin.min(
            primero
                .texto
                .char_indices()
                .zip(c.texto.chars())
                .find(|((_, a), b)| a != b)
                .map_or(primero.texto.len().min(c.texto.len()), |((i, _), _)| i),
        );
    }
    primero.texto[..fin].to_string()
}

/// Lo que falta para la orden más reciente del historial que empieza igual.
pub fn sugerencia<'a>(texto: &str, historial: &'a [String]) -> Option<&'a str> {
    if texto.trim().is_empty() || texto.contains('\n') {
        return None;
    }
    historial
        .iter()
        .find(|h| h.len() > texto.len() && h.starts_with(texto) && !h.contains('\n'))
        .map(|h| &h[texto.len()..])
}

/// Programas que hay en el PATH.
pub fn programas_del_path() -> BTreeSet<String> {
    let mut v = BTreeSet::new();
    for dir in std::env::var("PATH").unwrap_or_default().split(':').filter(|d| !d.is_empty()) {
        let Ok(entradas) = std::fs::read_dir(dir) else { continue };
        for e in entradas.flatten() {
            use std::os::unix::fs::PermissionsExt;
            let es_programa = e.metadata().is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0);
            if es_programa {
                v.insert(e.file_name().to_string_lossy().into_owned());
            }
        }
    }
    v
}

/// Ramas locales de git del repositorio de `carpeta`.
pub fn ramas_git(carpeta: &Path) -> Vec<String> {
    let mut dir = Some(carpeta);
    while let Some(d) = dir {
        let git = d.join(".git");
        if git.is_dir() {
            let mut v = Vec::new();
            juntar_ramas(&git.join("refs/heads"), "", &mut v);
            if let Ok(empaquetadas) = std::fs::read_to_string(git.join("packed-refs")) {
                for l in empaquetadas.lines() {
                    if let Some(r) = l.split_whitespace().nth(1).and_then(|r| r.strip_prefix("refs/heads/")) {
                        v.push(r.to_string());
                    }
                }
            }
            v.sort();
            v.dedup();
            return v;
        }
        dir = d.parent();
    }
    Vec::new()
}

fn juntar_ramas(dir: &Path, prefijo: &str, v: &mut Vec<String>) {
    let Ok(entradas) = std::fs::read_dir(dir) else { return };
    for e in entradas.flatten() {
        let nombre = format!("{prefijo}{}", e.file_name().to_string_lossy());
        if e.path().is_dir() {
            juntar_ramas(&e.path(), &format!("{nombre}/"), v);
        } else {
            v.push(nombre);
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn textos(p: &[Palabra]) -> Vec<&str> {
        p.iter().map(|x| x.texto.as_str()).collect()
    }

    #[test]
    fn partir_en_palabras() {
        assert_eq!(textos(&palabras("ls -la mi\\ carpeta", 18)), vec!["ls", "-la", "mi carpeta"]);
        assert_eq!(textos(&palabras("git ", 4)), vec!["git", ""]);
        assert_eq!(textos(&palabras("echo 'a b' c", 12)), vec!["echo", "a b", "c"]);
        assert_eq!(textos(&palabras("ls | gr", 7)), vec!["ls", "|", "gr"]);
        assert_eq!(textos(&palabras("a && b", 6)), vec!["a", "&&", "b"]);
        assert_eq!(palabras("cd src", 6).last().unwrap().inicio, 3);
    }

    #[test]
    fn escapes() {
        assert_eq!(escapar("mi carpeta (2)"), "mi\\ carpeta\\ \\(2\\)");
        assert_eq!(escapar_menos_tilde("~/a b/"), "~/a\\ b/");
    }

    fn entorno<'a>(carpeta: &'a Path, programas: &'a BTreeSet<String>, ramas: &'a [String]) -> Entorno<'a> {
        Entorno { carpeta, programas, ramas }
    }

    #[test]
    fn programas_y_subordenes() {
        let programas: BTreeSet<String> = ["git", "gitk", "grep", "ls"].iter().map(|s| s.to_string()).collect();
        let ramas = vec!["main".to_string(), "salidas".to_string()];
        let e = entorno(Path::new("/"), &programas, &ramas);
        let (ini, v) = candidatos("gi", 2, &e);
        assert_eq!(ini, 0);
        assert_eq!(v.iter().map(|c| c.nombre.as_str()).collect::<Vec<_>>(), vec!["git", "gitk"]);
        let (_, v) = candidatos("sudo gr", 7, &e);
        assert_eq!(v[0].nombre, "grep");
        let (ini, v) = candidatos("git sta", 7, &e);
        assert_eq!(ini, 4);
        assert_eq!(v.iter().map(|c| c.nombre.as_str()).collect::<Vec<_>>(), vec!["stash", "status"]);
        let (_, v) = candidatos("git switch sa", 13, &e);
        assert_eq!(v[0].nombre, "salidas");
        assert_eq!(candidatos("", 0, &e).1, vec![]);
    }

    #[test]
    fn rutas_y_carpetas() {
        let dir = std::env::temp_dir().join(format!("lumen-completar-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("sub carpeta")).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("Cargo.toml"), "").unwrap();
        std::fs::write(dir.join("sub carpeta/dentro.txt"), "").unwrap();
        std::fs::write(dir.join(".oculto"), "").unwrap();
        let programas = BTreeSet::new();
        let e = entorno(&dir, &programas, &[]);
        let (_, v) = candidatos("cat s", 5, &e);
        assert_eq!(v.iter().map(|c| c.texto.as_str()).collect::<Vec<_>>(), vec!["src", "sub\\ carpeta"]);
        assert!(v.iter().all(|c| c.carpeta));
        let (_, v) = candidatos("cat sub\\ carpeta/", 17, &e);
        assert_eq!(v[0].texto, "sub\\ carpeta/dentro.txt");
        let (_, v) = candidatos("cd ", 3, &e);
        assert!(v.iter().all(|c| c.carpeta));
        let (_, v) = candidatos("cat .o", 6, &e);
        assert_eq!(v[0].nombre, ".oculto");
        let (_, v) = candidatos("./C", 3, &e);
        assert_eq!(v[0].texto, "./Cargo.toml");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn prefijo_y_sugerencia() {
        let c = |t: &str| Candidato { nombre: t.into(), texto: t.into(), carpeta: false };
        assert_eq!(prefijo_comun(&[c("status"), c("stash")]), "sta");
        assert_eq!(prefijo_comun(&[c("ñandú"), c("ñandúes")]), "ñandú");
        let h: Vec<String> = ["git status", "git push", "ls"].iter().map(|s| s.to_string()).collect();
        assert_eq!(sugerencia("git p", &h), Some("ush"));
        assert_eq!(sugerencia("git", &h), Some(" status"));
        assert_eq!(sugerencia("ls", &h), None);
        assert_eq!(sugerencia("", &h), None);
    }

    #[test]
    fn este_repositorio_tiene_ramas() {
        // Solo si se compila desde git (no desde un .tar.gz).
        if !Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/.git")).exists() {
            return;
        }
        let ramas = ramas_git(Path::new(env!("CARGO_MANIFEST_DIR")));
        assert!(ramas.iter().any(|r| r == "main"), "{ramas:?}");
    }
}
