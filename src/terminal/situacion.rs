//! Lo que se sabe de un panel mirando desde fuera: carpeta, programa en
//! marcha y desde cuándo, rama de git; y el historial y los favoritos.
//! Todo sale de /proc y de archivos: no hace falta que el shell coopere.

use std::path::{Path, PathBuf};

pub struct Situacion {
    pub carpeta: Option<String>,
    /// Programa en primer plano, si no es el propio shell.
    pub programa: Option<String>,
    /// Segundos que lleva en marcha ese programa.
    pub desde: Option<u64>,
}

/// Los campos de /proc/PID/stat que van después del nombre (empezando por el 3).
fn campos_stat(pid: i32) -> Option<Vec<String>> {
    let s = std::fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let resto = &s[s.rfind(')')? + 1..];
    Some(resto.split_whitespace().map(str::to_string).collect())
}

/// Segundos que lleva vivo un proceso.
fn edad(pid: i32) -> Option<u64> {
    let inicio: f64 = campos_stat(pid)?.get(19)?.parse().ok()?;
    let tics = unsafe { libc::sysconf(libc::_SC_CLK_TCK) } as f64;
    let arriba: f64 = std::fs::read_to_string("/proc/uptime").ok()?.split_whitespace().next()?.parse().ok()?;
    Some((arriba - inicio / tics).max(0.0) as u64)
}

pub fn de(pid: i32) -> Situacion {
    let carpeta = std::fs::read_link(format!("/proc/{pid}/cwd"))
        .ok()
        .map(|c| c.to_string_lossy().into_owned());
    // Campo 8: el grupo que tiene la terminal ahora mismo.
    let grupo = campos_stat(pid)
        .and_then(|c| c.get(5)?.parse::<i32>().ok())
        .filter(|g| *g > 0 && *g != pid);
    let programa = grupo
        .and_then(|g| std::fs::read_to_string(format!("/proc/{g}/comm")).ok())
        .map(|c| c.trim().to_string())
        .filter(|c| !c.is_empty());
    let desde = if programa.is_some() { grupo.and_then(edad) } else { None };
    Situacion { carpeta, programa, desde }
}

/// El shell de la cuenta (el de /etc/passwd, no el de quien nos lanzó).
pub fn shell() -> String {
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_shell.is_null() {
            let s = std::ffi::CStr::from_ptr((*pw).pw_shell).to_string_lossy().into_owned();
            if !s.is_empty() {
                return s;
            }
        }
    }
    std::env::var("SHELL").unwrap_or_else(|_| "/bin/sh".into())
}

fn casa() -> String {
    std::env::var("HOME").unwrap_or_default()
}

/// «~» para la carpeta personal, si no el último trozo de la ruta.
pub fn carpeta_corta(ruta: &str) -> String {
    let casa = casa();
    if !casa.is_empty() && ruta == casa {
        return "~".into();
    }
    match ruta.rsplit('/').find(|t| !t.is_empty()) {
        Some(t) => t.to_string(),
        None => "/".into(),
    }
}

/// La ruta con «~» en vez de la carpeta personal.
pub fn ruta_bonita(ruta: &str) -> String {
    let casa = casa();
    match ruta.strip_prefix(&casa) {
        Some(resto) if !casa.is_empty() && (resto.is_empty() || resto.starts_with('/')) => format!("~{resto}"),
        _ => ruta.to_string(),
    }
}

/// «45 s», «3 min», «2 h 5 min».
pub fn duracion(segundos: u64) -> String {
    match segundos {
        0..60 => format!("{segundos} s"),
        60..3600 => format!("{} min", segundos / 60),
        _ => {
            let (h, m) = (segundos / 3600, segundos % 3600 / 60);
            if m == 0 { format!("{h} h") } else { format!("{h} h {m} min") }
        }
    }
}

/// Cita una ruta para el shell: 'así', con las comillas de dentro escapadas.
pub fn citar(texto: &str) -> String {
    format!("'{}'", texto.replace('\'', r"'\''"))
}

/// La rama a partir del contenido de HEAD.
fn rama_de_head(head: &str) -> Option<String> {
    let head = head.trim();
    if let Some(r) = head.strip_prefix("ref:") {
        let r = r.trim();
        return Some(r.strip_prefix("refs/heads/").unwrap_or(r).to_string());
    }
    // Sin rama (HEAD suelto): los 7 primeros del commit.
    (head.len() >= 7 && head.chars().all(|c| c.is_ascii_hexdigit())).then(|| head[..7].to_string())
}

/// Rama de git de la carpeta (buscando `.git` hacia arriba).
pub fn rama_git(carpeta: &str) -> Option<String> {
    let mut dir = Some(Path::new(carpeta));
    while let Some(d) = dir {
        let git = d.join(".git");
        let carpeta_git: Option<PathBuf> = if git.is_dir() {
            Some(git)
        } else if git.is_file() {
            // Worktrees y submódulos: «gitdir: ruta».
            let t = std::fs::read_to_string(&git).ok()?;
            let ruta = t.trim().strip_prefix("gitdir:")?.trim().to_string();
            Some(d.join(ruta))
        } else {
            None
        };
        if let Some(g) = carpeta_git {
            return rama_de_head(&std::fs::read_to_string(g.join("HEAD")).ok()?);
        }
        dir = d.parent();
    }
    None
}

// ── Historial ──────────────────────────────────────────────────────────

/// Órdenes del historial, de la más nueva a la más vieja y sin repetir.
fn ordenes_de(texto: &str, fish: bool, maximo: usize) -> Vec<String> {
    let lineas: Vec<String> = if fish {
        texto
            .lines()
            .filter_map(|l| l.strip_prefix("- cmd: "))
            .map(|l| l.replace("\\n", "\n").replace("\\\\", "\\"))
            .collect()
    } else {
        texto
            .lines()
            // Las marcas de tiempo de bash (HISTTIMEFORMAT) empiezan por «#123…».
            .filter(|l| !(l.starts_with('#') && l[1..].chars().all(|c| c.is_ascii_digit()) && l.len() > 1))
            .map(str::to_string)
            .collect()
    };
    let mut vistas = std::collections::HashSet::new();
    let mut salida = Vec::new();
    for l in lineas.into_iter().rev() {
        let l = l.trim_end().to_string();
        if l.trim().is_empty() || !vistas.insert(l.clone()) {
            continue;
        }
        salida.push(l);
        if salida.len() >= maximo {
            break;
        }
    }
    salida
}

/// Historial del shell de la cuenta (bash o fish).
pub fn historial(shell: &str, maximo: usize) -> Vec<String> {
    let fish = shell.ends_with("fish");
    let archivo = if fish {
        let datos = std::env::var("XDG_DATA_HOME").unwrap_or_else(|_| format!("{}/.local/share", casa()));
        PathBuf::from(datos).join("fish/fish_history")
    } else {
        std::env::var("HISTFILE").map(PathBuf::from).unwrap_or_else(|_| PathBuf::from(casa()).join(".bash_history"))
    };
    let bytes = std::fs::read(archivo).unwrap_or_default();
    ordenes_de(&String::from_utf8_lossy(&bytes), fish, maximo)
}

// ── Favoritos ──────────────────────────────────────────────────────────

fn archivo_favoritos() -> PathBuf {
    let config = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| format!("{}/.config", casa()));
    PathBuf::from(config).join("lumen/terminal-favoritos")
}

pub fn favoritos() -> Vec<String> {
    std::fs::read_to_string(archivo_favoritos())
        .unwrap_or_default()
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn guardar_favoritos(lista: &[String]) {
    let archivo = archivo_favoritos();
    if let Some(d) = archivo.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let mut texto = lista.join("\n");
    texto.push('\n');
    if let Err(e) = std::fs::write(&archivo, texto) {
        eprintln!("lumen terminal: no pude guardar {}: {e}", archivo.display());
    }
}

// ── Preferencias de la terminal (clave = valor) ───────────────────────

/// El archivo de las preferencias (el tema lo comparten terminal y Código de Lumen).
pub fn ruta_opciones() -> PathBuf {
    archivo_opciones()
}

fn archivo_opciones() -> PathBuf {
    let config = std::env::var("XDG_CONFIG_HOME").unwrap_or_else(|_| format!("{}/.config", casa()));
    let dir = PathBuf::from(config).join("lumen");
    let archivo = dir.join("terminal.conf");
    // Cuando estaba a prueba se llamaba «terminal-nueva.conf»: se trae una vez.
    let viejo = dir.join("terminal-nueva.conf");
    if !archivo.exists() && viejo.exists() {
        let _ = std::fs::rename(&viejo, &archivo);
    }
    archivo
}

pub fn opcion(clave: &str) -> Option<String> {
    std::fs::read_to_string(archivo_opciones())
        .ok()?
        .lines()
        .filter_map(|l| l.split_once('='))
        .find(|(k, _)| k.trim() == clave)
        .map(|(_, v)| v.trim().to_string())
}

pub fn poner_opcion(clave: &str, valor: &str) {
    let archivo = archivo_opciones();
    let viejo = std::fs::read_to_string(&archivo).unwrap_or_default();
    let mut lineas: Vec<String> = viejo
        .lines()
        .filter(|l| l.split_once('=').is_none_or(|(k, _)| k.trim() != clave))
        .map(str::to_string)
        .collect();
    lineas.push(format!("{clave} = {valor}"));
    if let Some(d) = archivo.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(&archivo, lineas.join("\n") + "\n");
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn nombres_de_carpeta() {
        let casa = std::env::var("HOME").unwrap();
        assert_eq!(carpeta_corta(&casa), "~");
        assert_eq!(carpeta_corta("/"), "/");
        assert_eq!(carpeta_corta("/usr/share/"), "share");
        assert_eq!(ruta_bonita(&format!("{casa}/Proyectos")), "~/Proyectos");
        assert_eq!(ruta_bonita(&format!("{casa}x")), format!("{casa}x"));
        assert_eq!(ruta_bonita("/etc"), "/etc");
    }

    #[test]
    fn duraciones() {
        assert_eq!(duracion(5), "5 s");
        assert_eq!(duracion(125), "2 min");
        assert_eq!(duracion(7200), "2 h");
        assert_eq!(duracion(7500), "2 h 5 min");
    }

    #[test]
    fn comillas_para_el_shell() {
        assert_eq!(citar("/home/a b"), "'/home/a b'");
        assert_eq!(citar("it's"), r"'it'\''s'");
    }

    #[test]
    fn ramas() {
        assert_eq!(rama_de_head("ref: refs/heads/main\n").as_deref(), Some("main"));
        assert_eq!(rama_de_head("ref: refs/heads/feat/x").as_deref(), Some("feat/x"));
        assert_eq!(rama_de_head("0123456789abcdef0123").as_deref(), Some("0123456"));
        assert_eq!(rama_de_head("basura"), None);
        // Este mismo repositorio, si se compila desde git (no desde un .tar.gz).
        if std::path::Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/.git")).exists() {
            assert!(rama_git(env!("CARGO_MANIFEST_DIR")).is_some());
        }
        assert_eq!(rama_git("/"), None);
    }

    #[test]
    fn historial_de_bash_y_fish() {
        let bash = "ls\n#1700000000\ncd /tmp\nls\n\ngit status\n";
        assert_eq!(ordenes_de(bash, false, 10), vec!["git status", "ls", "cd /tmp"]);
        assert_eq!(ordenes_de(bash, false, 2), vec!["git status", "ls"]);
        let fish = "- cmd: ls\n  when: 1\n- cmd: echo a\\nb\n  when: 2\n";
        assert_eq!(ordenes_de(fish, true, 10), vec!["echo a\nb", "ls"]);
    }

    #[test]
    fn sabe_la_carpeta_de_un_proceso() {
        let s = de(std::process::id() as i32);
        assert!(s.carpeta.is_some());
    }
}
