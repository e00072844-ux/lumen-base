//! Cada app o ventana que abre LUMEN va a su propio grupo de systemd («scope»),
//! como hace GNOME. Sin esto heredan el grupo de la interfaz, y si systemd-oomd
//! mata ese grupo por falta de memoria se lleva la interfaz junto con la app.
//! También permite reiniciar la interfaz sin cerrar lo que el usuario tiene abierto.

use gtk::prelude::*;
use gtk::{gdk, gio, glib};

/// Contexto para `AppInfo::launch*`: al abrirse la app, la pasa a su propio grupo.
pub fn contexto() -> Option<gdk::AppLaunchContext> {
    let ctx = gdk::Display::default()?.app_launch_context();
    ctx.connect_launched(|_, info, datos| {
        let Ok(Some(pid)) = glib::VariantDict::new(Some(datos)).lookup::<i32>("pid") else {
            return;
        };
        let nombre = info
            .id()
            .map(|s| s.trim_end_matches(".desktop").to_string())
            .unwrap_or_else(|| info.name().to_string());
        mover(pid as u32, &nombre);
    });
    Some(ctx)
}

/// Si el equipo arranca con systemd. Sin él (Void, Alpine…) no hay grupos
/// que pedir: las apps se quedan en el de la interfaz, como siempre.
pub fn hay_systemd() -> bool {
    std::path::Path::new("/run/systemd/system").exists()
}

/// Pide a systemd (por D-Bus, sin bloquear) un scope nuevo con este proceso dentro.
pub fn mover(pid: u32, nombre: &str) {
    if pid == 0 || !hay_systemd() {
        return;
    }
    let limpio: String = nombre
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, ':' | '_' | '.') { c } else { '_' })
        .take(80)
        .collect();
    let unidad = format!("app-lumen-{limpio}-{pid}.scope");
    let propiedades: Vec<(String, glib::Variant)> = vec![
        ("PIDs".into(), vec![pid].to_variant()),
        ("CollectMode".into(), "inactive-or-failed".to_variant()),
    ];
    let auxiliares: Vec<(String, Vec<(String, glib::Variant)>)> = Vec::new();
    let args = (unidad, "fail".to_string(), propiedades, auxiliares).to_variant();
    gio::bus_get(gio::BusType::Session, gio::Cancellable::NONE, move |con| {
        let Ok(con) = con else { return };
        con.call(
            Some("org.freedesktop.systemd1"),
            "/org/freedesktop/systemd1",
            "org.freedesktop.systemd1.Manager",
            "StartTransientUnit",
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            3000,
            gio::Cancellable::NONE,
            |r| {
                if let Err(e) = r {
                    eprintln!("lumen: no pude pasar la app a su propio grupo: {e}");
                }
            },
        );
    });
}

/// Pide a systemd un scope `unidad` con estos procesos dentro y la
/// descripción que se verá en systemd. Espera la respuesta: llamarla en un hilo.
pub fn crear_scope_con(unidad: &str, pids: &[i32], descripcion: &str) -> Result<(), String> {
    if !hay_systemd() {
        return Err("sin systemd".into());
    }
    let bus = gio::bus_get_sync(gio::BusType::Session, gio::Cancellable::NONE).map_err(|e| e.to_string())?;
    let lista: Vec<u32> = pids.iter().map(|p| *p as u32).collect();
    let propiedades: Vec<(String, glib::Variant)> = vec![
        ("PIDs".into(), lista.to_variant()),
        ("Slice".into(), "app.slice".to_variant()),
        ("CollectMode".into(), "inactive-or-failed".to_variant()),
        ("Description".into(), descripcion.to_variant()),
    ];
    let aux: Vec<(String, Vec<(String, glib::Variant)>)> = Vec::new();
    let args = (unidad.to_string(), "fail".to_string(), propiedades, aux).to_variant();
    bus.call_sync(
        Some("org.freedesktop.systemd1"),
        "/org/freedesktop/systemd1",
        "org.freedesktop.systemd1.Manager",
        "StartTransientUnit",
        Some(&args),
        None,
        gio::DBusCallFlags::NONE,
        5000,
        gio::Cancellable::NONE,
    )
    .map(|_| ())
    .map_err(|e| e.to_string())
}
