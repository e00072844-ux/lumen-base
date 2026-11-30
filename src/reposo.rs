//! Inactividad: bloquear y apagar la pantalla pasado un tiempo, según las
//! preferencias. El contador lo lleva `swayidle`, que LUMEN arranca y rehace.

use crate::ajustes::{self, Ajustes};
use crate::sistema;
use std::cell::RefCell;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

thread_local! {
    static VIGIA: RefCell<Option<Child>> = const { RefCell::new(None) };
    static ULTIMO: RefCell<Option<(u32, u32, u32, bool, bool)>> = const { RefCell::new(None) };
}

pub fn montar() {
    ajustes::oir(aplicar);
}

fn aplicar(a: &Ajustes) {
    let clave = (a.bloquear_min, a.pantalla_min, a.suspender_min, a.atenuar, a.bloquear_al_suspender);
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
    if a.bloquear_min > 0 {
        args.extend(["timeout".into(), (a.bloquear_min * 60).to_string(), bloquear.clone()]);
    }
    // Medio minuto antes de apagar la pantalla, se atenúa: un aviso de que va a apagarse.
    if a.atenuar && a.pantalla_min > 0 && sistema::hay_brillo() {
        args.extend([
            "timeout".into(),
            (a.pantalla_min * 60).saturating_sub(30).max(10).to_string(),
            "brightnessctl -q -s set 10%-".into(),
            "resume".into(),
            "brightnessctl -q -r".into(),
        ]);
    }
    if a.pantalla_min > 0 {
        args.extend([
            "timeout".into(),
            (a.pantalla_min * 60).to_string(),
            "niri msg action power-off-monitors".into(),
            "resume".into(),
            "niri msg action power-on-monitors".into(),
        ]);
    }
    if a.suspender_min > 0 {
        args.extend([
            "timeout".into(),
            (a.suspender_min * 60).to_string(),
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
