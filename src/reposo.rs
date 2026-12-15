//! Inactividad: bloquear y apagar la pantalla pasado un tiempo, según las
//! preferencias. El contador lo lleva `swayidle`, que LUMEN arranca y rehace.
//!
//! Con «tiempos aparte con batería», al enchufar o desenchufar el cargador se
//! rehace con los tiempos que tocan (UPower avisa del cambio al momento).

use crate::ajustes::{self, Ajustes};
use crate::sistema;
use gtk::{gio, glib};
use std::cell::{Cell, RefCell};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

thread_local! {
    static VIGIA: RefCell<Option<Child>> = const { RefCell::new(None) };
    static ULTIMO: RefCell<Option<(u32, u32, u32, bool, bool)>> = const { RefCell::new(None) };
    /// Si la última vez que se miró iba solo con batería.
    static CON_BATERIA: Cell<bool> = const { Cell::new(false) };
    /// «Mantener despierta» (centro de control): sin tiempos mientras esté puesta.
    /// Dura lo que la sesión; al reiniciar Lumen vuelve a apagarse.
    static DESPIERTA: Cell<bool> = const { Cell::new(false) };
    static UPOWER: RefCell<Option<(gio::DBusConnection, gio::SignalSubscription)>> = const { RefCell::new(None) };
}

pub fn montar() {
    CON_BATERIA.with(|c| c.set(con_bateria()));
    ajustes::oir(aplicar);
    // UPower avisa al instante de enchufar o quitar el cargador.
    if let Ok(bus) = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) {
        let sub = bus.subscribe_to_signal(
            Some("org.freedesktop.UPower"),
            Some("org.freedesktop.DBus.Properties"),
            Some("PropertiesChanged"),
            Some("/org/freedesktop/UPower"),
            Some("org.freedesktop.UPower"),
            gio::DBusSignalFlags::NONE,
            |senal| {
                let cambiadas = senal.parameters.child_value(1);
                if glib::VariantDict::new(Some(&cambiadas)).contains("OnBattery") {
                    repasar_fuente();
                }
            },
        );
        UPOWER.with(|u| *u.borrow_mut() = Some((bus, sub)));
    }
    // Por si UPower no está o se pierde un aviso: se mira también cada medio minuto.
    glib::timeout_add_seconds_local(30, || {
        repasar_fuente();
        glib::ControlFlow::Continue
    });
}

/// Si cambió entre cargador y batería, rehace el contador con los tiempos que tocan.
fn repasar_fuente() {
    let ahora = con_bateria();
    if CON_BATERIA.with(|c| c.replace(ahora)) != ahora {
        aplicar(&ajustes::actual());
    }
}

/// `true` si va solo con batería: hay batería del equipo y ningún cargador
/// (corriente o USB-C) conectado. Un sobremesa, sin batería, da `false`.
pub fn con_bateria() -> bool {
    let Ok(dir) = std::fs::read_dir("/sys/class/power_supply") else {
        return false;
    };
    let mut bateria = false;
    for e in dir.flatten() {
        let p = e.path();
        let leer = |f: &str| std::fs::read_to_string(p.join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
        // Las pilas del ratón o de los auriculares no cuentan.
        if leer("scope") == "Device" {
            continue;
        }
        if leer("type") == "Battery" {
            bateria = true;
        } else if leer("online") == "1" {
            return false;
        }
    }
    bateria
}

pub fn despierta() -> bool {
    DESPIERTA.with(Cell::get)
}

/// Encender o apagar «Mantener despierta»: no apaga la pantalla, ni bloquea, ni
/// suspende por inactividad. Cerrar la tapa sigue suspendiendo (y bloqueando).
pub fn poner_despierta(si: bool) {
    if DESPIERTA.with(|d| d.replace(si)) != si {
        aplicar(&ajustes::actual());
    }
}

/// Minutos (bloquear, apagar pantalla, suspender) que tocan ahora.
pub fn tiempos(a: &Ajustes, con_bateria: bool) -> (u32, u32, u32) {
    if a.bateria_aparte && con_bateria {
        (a.bat_bloquear_min, a.bat_pantalla_min, a.bat_suspender_min)
    } else {
        (a.bloquear_min, a.pantalla_min, a.suspender_min)
    }
}

fn aplicar(a: &Ajustes) {
    let (bloquear_min, pantalla_min, suspender_min) = if despierta() {
        (0, 0, 0)
    } else {
        tiempos(a, CON_BATERIA.with(Cell::get))
    };
    let clave = (bloquear_min, pantalla_min, suspender_min, a.atenuar, a.bloquear_al_suspender);
    if ULTIMO.with(|u| u.replace(Some(clave)) == Some(clave)) {
        return;
    }
    VIGIA.with(|v| {
        if let Some(mut viejo) = v.borrow_mut().take() {
            let _ = viejo.kill();
            let _ = viejo.wait();
        }
    });

    let yo = std::env::current_exe()
        .map(|p| p.to_string_lossy().trim_end_matches(" (deleted)").to_string())
        .unwrap_or_else(|_| "lumen".into());
    let bloquear = format!("'{yo}' msg bloquear");
    let mut args: Vec<String> = vec!["-w".into()];
    if bloquear_min > 0 {
        args.extend(["timeout".into(), (bloquear_min * 60).to_string(), bloquear.clone()]);
    }
    // Medio minuto antes de apagar la pantalla, se atenúa: un aviso de que va a apagarse.
    if a.atenuar && pantalla_min > 0 && sistema::hay_brillo() {
        args.extend([
            "timeout".into(),
            (pantalla_min * 60).saturating_sub(30).max(10).to_string(),
            "brightnessctl -q -s set 10%-".into(),
            "resume".into(),
            "brightnessctl -q -r".into(),
        ]);
    }
    if pantalla_min > 0 {
        args.extend([
            "timeout".into(),
            (pantalla_min * 60).to_string(),
            "niri msg action power-off-monitors".into(),
            "resume".into(),
            "niri msg action power-on-monitors".into(),
        ]);
    }
    if suspender_min > 0 {
        args.extend([
            "timeout".into(),
            (suspender_min * 60).to_string(),
            crate::sistema::orden_energia("suspend"),
        ]);
    }
    if a.bloquear_al_suspender {
        args.extend(["before-sleep".into(), bloquear]);
    }
    if args.len() == 1 {
        return;
    }

    let mut orden = Command::new("swayidle");
    orden.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    // Si LUMEN muere, el vigía se va con él: no quedan contadores huérfanos.
    unsafe {
        orden.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    match orden.spawn() {
        Ok(hijo) => VIGIA.with(|v| *v.borrow_mut() = Some(hijo)),
        Err(e) => eprintln!("lumen: no pude arrancar swayidle: {e}"),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn tiempos_segun_cargador() {
        let mut a = Ajustes::default();
        (a.bloquear_min, a.pantalla_min, a.suspender_min) = (0, 0, 0);
        (a.bat_bloquear_min, a.bat_pantalla_min, a.bat_suspender_min) = (5, 2, 15);
        // Sin el interruptor, la batería no cambia nada.
        assert_eq!(tiempos(&a, true), (0, 0, 0));
        a.bateria_aparte = true;
        assert_eq!(tiempos(&a, false), (0, 0, 0));
        assert_eq!(tiempos(&a, true), (5, 2, 15));
    }
}
