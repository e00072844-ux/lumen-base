//! `lumen vigilar`: arranca la interfaz y la vuelve a arrancar si se cae.
//!
//! niri lo lanza al empezar la sesión. Los errores de la interfaz van a
//! `~/.cache/lumen/interfaz.err` (antes se perdían en /dev/null).
//! - Sale con 0 (`lumen msg salir`): el vigilante también termina.
//! - Sale con `REINICIAR` (`lumen msg reiniciar`): se relanza en el acto.
//! - Cualquier otra salida es una caída: se relanza tras 1 s; con 5 caídas en
//!   un minuto se rinde para no quedarse en un bucle.

use gtk::glib;
use std::collections::VecDeque;
use std::fs::OpenOptions;
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Código de salida con el que la interfaz pide que la vuelvan a lanzar.
pub const REINICIAR: i32 = 75;
const MAX_CAIDAS: usize = 5;
const VENTANA: Duration = Duration::from_secs(60);
const TOPE_REGISTRO: u64 = 1024 * 1024;

fn registro() -> PathBuf {
    let base = std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"));
    base.join("lumen").join("interfaz.err")
}

/// ¿Sigue viva la sesión gráfica? Si niri se fue, no tiene sentido relanzar.
fn wayland_vivo() -> bool {
    let (Some(dir), Some(pantalla)) = (std::env::var_os("XDG_RUNTIME_DIR"), std::env::var_os("WAYLAND_DISPLAY")) else {
        return false;
    };
    UnixStream::connect(PathBuf::from(dir).join(pantalla)).is_ok()
}

fn ahora() -> String {
    glib::DateTime::now_local()
        .and_then(|d| d.format("%F %T"))
        .map(|s| s.to_string())
        .unwrap_or_default()
}

fn anotar(texto: &str) {
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(registro()) {
        let _ = writeln!(f, "--- {} {texto}", ahora());
    }
}

pub fn ejecutar() -> glib::ExitCode {
    // Si niri muere, el vigilante se va con él.
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
    }
    let ruta = registro();
    if let Some(dir) = ruta.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let mut caidas: VecDeque<Instant> = VecDeque::new();
    loop {
        if !wayland_vivo() {
            return glib::ExitCode::SUCCESS;
        }
        // Rotación sencilla: un archivo actual y uno anterior.
        if std::fs::metadata(&ruta).map(|m| m.len() > TOPE_REGISTRO).unwrap_or(false) {
            let _ = std::fs::rename(&ruta, ruta.with_extension("err.1"));
        }
        anotar("arranca la interfaz");
        let Ok(yo) = std::env::current_exe() else {
            return glib::ExitCode::FAILURE;
        };
        // Si se actualizó el programa estando en marcha, la ruta nueva es sin « (deleted)».
        let yo = yo.to_string_lossy().trim_end_matches(" (deleted)").to_string();
        let err = OpenOptions::new().create(true).append(true).open(&ruta);
        let mut orden = Command::new(&yo);
        orden.stdin(Stdio::null()).stdout(Stdio::null());
        match err {
            Ok(f) => orden.stderr(f),
            Err(_) => orden.stderr(Stdio::null()),
        };
        let estado = match orden.spawn().and_then(|mut h| h.wait()) {
            Ok(e) => e,
            Err(e) => {
                anotar(&format!("no pude arrancarla: {e}"));
                return glib::ExitCode::FAILURE;
            }
        };
        match estado.code() {
            Some(0) => {
                anotar("la interfaz salió a petición");
                return glib::ExitCode::SUCCESS;
            }
            Some(REINICIAR) => {
                anotar("reinicio pedido");
                continue;
            }
            _ => {}
        }
        anotar(&format!("la interfaz se cayó ({estado})"));
        let t = Instant::now();
        caidas.push_back(t);
        while caidas.front().is_some_and(|c| t.duration_since(*c) > VENTANA) {
            caidas.pop_front();
        }
        if caidas.len() >= MAX_CAIDAS {
            anotar(&format!("{MAX_CAIDAS} caídas en un minuto: dejo de relanzarla"));
            return glib::ExitCode::FAILURE;
        }
        std::thread::sleep(Duration::from_secs(1));
    }
}
