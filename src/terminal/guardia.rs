//! Que una terminal colgada no deje sin terminal.
//!
//! Todas las ventanas de `lumen terminal` viven en un solo proceso. Si ese
//! proceso deja de contestar, abrir otra terminal se quedaba esperando 25 s y
//! fallaba («Failed to register: tiempo de expiración»), como pasó el
//! 2026-11-25. Ahora:
//! - Antes de arrancar se pregunta al proceso abierto con un plazo corto; si
//!   no contesta, esta terminal arranca por su cuenta (independiente).
//! - Un hilo vigila el bucle principal: si pasa `PLAZO` sin latir, deja en
//!   `~/.cache/lumen/terminal-congelada-*.txt` qué hacía cada hilo, para
//!   saber la causa la próxima vez.

use gtk::{gio, glib};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static INDEPENDIENTE: AtomicBool = AtomicBool::new(false);

/// Esta terminal arrancó aparte porque la abierta no contestaba: no restaura
/// ni guarda la sesión (es de la otra).
pub fn marcar_independiente() {
    INDEPENDIENTE.store(true, Ordering::Relaxed);
}

pub fn independiente() -> bool {
    INDEPENDIENTE.load(Ordering::Relaxed)
}

/// Lo que puede tardar en contestar la terminal abierta.
const ESPERA_RESPUESTA_MS: i32 = 3000;
/// Sin latir durante esto, se da el bucle principal por colgado.
const PLAZO: Duration = Duration::from_secs(15);

/// La ruta de D-Bus que GApplication usa para un id («dev.lumen.Terminal» →
/// «/dev/lumen/Terminal»).
pub fn ruta_dbus(id: &str) -> String {
    let mut r = String::from("/");
    r.extend(id.chars().map(|c| match c {
        '.' => '/',
        '-' => '_',
        c => c,
    }));
    r
}

/// El id que se usará: el de `--gapplication-app-id=…` si viene, si no el normal.
pub fn id_pedido(args: &[String], normal: &str) -> String {
    let mut i = 0;
    while i < args.len() {
        if let Some(v) = args[i].strip_prefix("--gapplication-app-id=") {
            return v.to_string();
        }
        if args[i] == "--gapplication-app-id" && i + 1 < args.len() {
            return args[i + 1].clone();
        }
        i += 1;
    }
    normal.to_string()
}

/// ¿Hay ya una terminal abierta con este id y no contesta? Pregunta por sus
/// acciones (`org.gtk.Actions.DescribeAll`), que se atienden en su bucle
/// principal: si está colgado, no llega la respuesta. (`Peer.Ping` no sirve:
/// lo contesta el hilo de D-Bus aunque la ventana esté congelada.)
pub fn abierta_y_colgada(id: &str) -> bool {
    let Ok(bus) = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE) else {
        return false;
    };
    let tiene = bus
        .call_sync(
            Some("org.freedesktop.DBus"),
            "/org/freedesktop/DBus",
            "org.freedesktop.DBus",
            "NameHasOwner",
            Some(&(id,).into()),
            Some(glib::VariantTy::new("(b)").unwrap()),
            gio::DBusCallFlags::NONE,
            1000,
            gio::Cancellable::NONE,
        )
        .ok()
        .and_then(|v| v.get::<(bool,)>())
        .is_some_and(|(b,)| b);
    if !tiene {
        return false;
    }
    bus.call_sync(
        Some(id),
        &ruta_dbus(id),
        "org.gtk.Actions",
        "DescribeAll",
        None,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        ESPERA_RESPUESTA_MS,
        gio::Cancellable::NONE,
    )
    .is_err()
}

fn carpeta_registros() -> PathBuf {
    std::env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".cache"))
        .join("lumen")
}

fn ahora_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Segundos de reloj monotónico (no cuenta el tiempo en suspensión).
fn mono_s() -> u64 {
    (glib::monotonic_time() / 1_000_000).max(0) as u64
}

/// Estado de cada hilo del proceso (nombre, estado, en qué espera, CPU).
fn hilos() -> String {
    let mut s = String::new();
    let Ok(dir) = std::fs::read_dir("/proc/self/task") else { return s };
    for t in dir.flatten() {
        let p = t.path();
        let leer = |f: &str| std::fs::read_to_string(p.join(f)).unwrap_or_default();
        let stat = leer("stat");
        let resto = stat.rfind(')').map(|i| &stat[i + 2..]).unwrap_or("");
        let campos: Vec<&str> = resto.split_whitespace().collect();
        s.push_str(&format!(
            "{:>8} {:<16} estado={} utime={} stime={} espera={}\n",
            t.file_name().to_string_lossy(),
            leer("comm").trim(),
            campos.first().unwrap_or(&"?"),
            campos.get(11).unwrap_or(&"?"),
            campos.get(12).unwrap_or(&"?"),
            leer("wchan").trim(),
        ));
    }
    s
}

/// Arranca el latido (en el bucle principal) y el hilo que lo vigila.
pub fn vigilar_bucle() {
    let latido = Arc::new(AtomicU64::new(mono_s()));
    {
        let latido = latido.clone();
        glib::timeout_add_local(Duration::from_secs(1), move || {
            latido.store(mono_s(), Ordering::Relaxed);
            glib::ControlFlow::Continue
        });
    }
    let _ = std::thread::Builder::new().name("lumen-guardia".into()).spawn(move || {
        let mut avisado = false;
        loop {
            std::thread::sleep(Duration::from_secs(5));
            let parado = mono_s().saturating_sub(latido.load(Ordering::Relaxed));
            if parado < PLAZO.as_secs() {
                avisado = false;
                continue;
            }
            if avisado {
                continue;
            }
            avisado = true;
            let dir = carpeta_registros();
            let _ = std::fs::create_dir_all(&dir);
            let fecha = glib::DateTime::now_local()
                .ok()
                .and_then(|d| d.format("%Y-%m-%d_%H-%M-%S").ok())
                .map(|g| g.to_string())
                .unwrap_or_else(|| ahora_s().to_string());
            let mut texto = format!(
                "La terminal (PID {}) lleva {parado} s sin atender la ventana.\n\nHilos:\n{}\n",
                std::process::id(),
                hilos()
            );
            // Con gdb a mano, la pila de cada hilo (solo leer; se suelta enseguida).
            if let Ok(salida) = std::process::Command::new("timeout")
                .args(["20", "gdb", "-p", &std::process::id().to_string(), "-batch", "-nx", "-ex", "thread apply all bt 25"])
                .stdin(std::process::Stdio::null())
                .output()
            {
                texto.push_str("Pilas (gdb):\n");
                texto.push_str(&String::from_utf8_lossy(&salida.stdout));
            }
            let ruta = dir.join(format!("terminal-congelada-{fecha}.txt"));
            let _ = std::fs::write(&ruta, texto);
            eprintln!("lumen terminal: bucle principal parado {parado} s; detalles en {}", ruta.display());
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn rutas_y_ids() {
        assert_eq!(ruta_dbus("dev.lumen.Terminal"), "/dev/lumen/Terminal");
        assert_eq!(ruta_dbus("a.b-c.D"), "/a/b_c/D");
        let a = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(id_pedido(&a(&["-d", "/tmp"]), "dev.lumen.Terminal"), "dev.lumen.Terminal");
        assert_eq!(id_pedido(&a(&["--gapplication-app-id=x.Y"]), "n"), "x.Y");
        assert_eq!(id_pedido(&a(&["--gapplication-app-id", "x.Z"]), "n"), "x.Z");
    }
}
