//! Protector de la vista y tono de la pantalla: LUMEN arranca y rehace
//! `wlsunset` según los ajustes. wlsunset no tiene un modo «siempre»: se le
//! da día y noche casi iguales.
//!
//! El tono (frío / neutro / cálido) es la temperatura «de día»: niri solo deja
//! a un programa a la vez tocar los colores de cada pantalla, así que tono y
//! protector van en el mismo wlsunset (de noche manda el protector).

use crate::ajustes::{self, Ajustes};
use std::cell::RefCell;
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};

thread_local! {
    static PROCESO: RefCell<Option<Child>> = const { RefCell::new(None) };
    static ULTIMO: RefCell<Option<Vec<String>>> = const { RefCell::new(None) };
}

pub fn montar() {
    // Un wlsunset que haya quedado de otra sesión pelearía con el nuestro.
    let _ = Command::new("pkill")
        .args(["-x", "-U", &unsafe { libc::getuid() }.to_string(), "wlsunset"])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    ajustes::oir(aplicar);
}

/// Los tonos, en el orden de los botones: (clave, nombre).
pub const TONOS: [(&str, &str); 3] = [("frio", "Frío"), ("neutro", "Neutro"), ("calido", "Cálido")];

/// Temperatura de color de cada tono. 6500 K es la pantalla sin filtro; por
/// encima se ve azulada, por debajo amarillenta. En esta pantalla, sin filtro
/// ya se ve algo cálido: el usuario eligió 8000 K como su «neutro».
pub fn temperatura_tono(tono: &str) -> u32 {
    match tono {
        "frio" => 11000,
        "calido" => 5000,
        _ => 8000,
    }
}

pub fn nombre_tono(tono: &str) -> &'static str {
    TONOS.iter().find(|t| t.0 == tono).map_or("Neutro", |t| t.1)
}

/// Orden `tono-<clave>` (atajos, BIA, `lumen msg`).
pub fn poner_tono(tono: &str) {
    if TONOS.iter().any(|t| t.0 == tono) {
        ajustes::modificar(|a| a.tono = tono.into());
    } else {
        eprintln!("lumen: tono desconocido «{tono}» (frio, neutro o calido)");
    }
}

/// Orden `tono`: Neutro → Frío → Cálido → Neutro.
pub fn siguiente_tono() {
    ajustes::modificar(|a| {
        a.tono = match a.tono.as_str() {
            "neutro" => "frio",
            "frio" => "calido",
            _ => "neutro",
        }
        .into()
    });
}

/// Argumentos de wlsunset para estos ajustes; `None` = no hace falta.
pub fn argumentos(a: &Ajustes) -> Option<Vec<String>> {
    let noche = a.vista_noche;
    let dia = temperatura_tono(&a.tono);
    // Con el protector apagado, el tono se aplica siempre (como «siempre»,
    // pero con la temperatura del tono). Solo a 6500 K no hace falta wlsunset.
    let (modo, noche) = match a.vista_modo.as_str() {
        "apagado" if dia != 6500 => ("siempre", dia),
        m => (m, noche),
    };
    let mut args: Vec<String> = match modo {
        "siempre" => vec![
            "-t".into(),
            noche.to_string(),
            "-T".into(),
            (noche + 1).to_string(),
            "-S".into(),
            "00:00".into(),
            "-s".into(),
            "00:01".into(),
            "-d".into(),
            "60".into(),
        ],
        "horario" => vec![
            "-t".into(),
            noche.to_string(),
            "-T".into(),
            dia.max(noche + 1).to_string(),
            "-S".into(),
            a.vista_hasta.clone(),
            "-s".into(),
            a.vista_desde.clone(),
            "-d".into(),
            (a.vista_transicion * 60).to_string(),
        ],
        _ => return None,
    };
    if a.vista_gamma != 100 {
        args.extend(["-g".into(), format!("{:.2}", a.vista_gamma as f64 / 100.0)]);
    }
    Some(args)
}

fn aplicar(a: &Ajustes) {
    let args = argumentos(a);
    let clave = args.clone().unwrap_or_default();
    if ULTIMO.with(|u| u.replace(Some(clave.clone())) == Some(clave)) {
        return;
    }
    PROCESO.with(|p| {
        if let Some(mut viejo) = p.borrow_mut().take() {
            let _ = viejo.kill();
            let _ = viejo.wait();
        }
    });
    let Some(args) = args else { return };
    let mut orden = Command::new("wlsunset");
    orden.args(&args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    unsafe {
        orden.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    match orden.spawn() {
        Ok(hijo) => PROCESO.with(|p| *p.borrow_mut() = Some(hijo)),
        Err(e) => eprintln!("lumen: no pude arrancar wlsunset: {e}"),
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn modos() {
        let mut a = Ajustes::default();
        a.vista_modo = "horario".into();
        a.vista_gamma = 90;
        let args = argumentos(&a).unwrap().join(" ");
        assert_eq!(args, "-t 4000 -T 8000 -S 07:00 -s 19:00 -d 1800 -g 0.90");
        a.vista_modo = "siempre".into();
        a.vista_gamma = 100;
        assert!(argumentos(&a).unwrap().join(" ").starts_with("-t 4000 -T 4001"));
    }

    #[test]
    fn tonos() {
        let mut a = Ajustes::default();
        // Solo el tono: se aplica siempre (también el neutro, a 8000 K).
        assert_eq!(a.tono, "neutro");
        assert!(argumentos(&a).unwrap().join(" ").starts_with("-t 8000 -T 8001"));
        a.tono = "frio".into();
        assert!(argumentos(&a).unwrap().join(" ").starts_with("-t 11000 -T 11001"));
        a.tono = "calido".into();
        assert!(argumentos(&a).unwrap().join(" ").starts_with("-t 5000 -T 5001"));
        // Con horario: el tono de día, el protector de noche.
        a.tono = "frio".into();
        a.vista_modo = "horario".into();
        assert!(argumentos(&a).unwrap().join(" ").starts_with("-t 4000 -T 11000 "));
        // Protector siempre: manda el protector.
        a.vista_modo = "siempre".into();
        assert!(argumentos(&a).unwrap().join(" ").starts_with("-t 4000 -T 4001"));
    }
}
