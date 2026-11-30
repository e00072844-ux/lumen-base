//! Traduce los ajustes de LUMEN que dependen de niri (ventanas, animaciones,
//! teclado, ratón, touchpad, puntero y pantallas) a ~/.config/lumen/ajustes.kdl.
//!
//! El niri.kdl de LUMEN lo incluye al final (`include optional=true "ajustes.kdl"`)
//! y niri relee la configuración solo cuando el archivo cambia. Este archivo
//! define los bloques enteros (`input`, `layout`, …): en niri un indicador como
//! `tap` no se puede apagar desde un archivo incluido, así que el niri.kdl
//! principal ya no los trae.

use crate::ajustes::{self, Ajustes};
use std::fmt::Write;

/// Configuración de una pantalla, tal como se guarda en `Ajustes::pantallas`.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct Salida {
    pub nombre: String,
    /// «1920x1080@60.001»; vacío = el preferido.
    pub modo: String,
    /// «1.25»; vacío = automática.
    pub escala: String,
    /// normal | 90 | 180 | 270 | flipped | flipped-90 | flipped-180 | flipped-270
    pub giro: String,
    pub vrr: bool,
    pub encendida: bool,
    /// Dónde queda respecto a la pantalla base: base | derecha | izquierda |
    /// arriba | abajo; vacío = la coloca niri.
    pub lado: String,
    /// Posición calculada «x,y» (puntos lógicos); vacío = la coloca niri.
    pub pos: String,
}

/// Lados que se pueden elegir para una pantalla que no es la base.
pub const LADOS: [&str; 4] = ["derecha", "izquierda", "arriba", "abajo"];

/// Posición (x, y) de una pantalla de tamaño lógico `tam` puesta en `lado`
/// de una base de tamaño `base` colocada en (0, 0). Centrada en el otro eje.
pub fn posicion_en(lado: &str, base: (i32, i32), tam: (i32, i32)) -> Option<(i32, i32)> {
    let cx = (base.0 - tam.0) / 2;
    let cy = (base.1 - tam.1) / 2;
    match lado {
        "derecha" => Some((base.0, cy)),
        "izquierda" => Some((-tam.0, cy)),
        "arriba" => Some((cx, -tam.1)),
        "abajo" => Some((cx, base.1)),
        _ => None,
    }
}

fn seguro(s: &str, extra: &str) -> bool {
    s.chars().all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
}

pub fn salidas(a: &Ajustes) -> Vec<Salida> {
    a.pantallas
        .split(';')
        .filter_map(|t| {
            let c: Vec<&str> = t.split('|').collect();
            if c.len() < 6 || c[0].is_empty() {
                return None;
            }
            let s = Salida {
                nombre: c[0].into(),
                modo: c[1].into(),
                escala: c[2].into(),
                giro: c[3].into(),
                vrr: c[4] == "1",
                encendida: c[5] != "0",
                lado: c.get(6).copied().unwrap_or("").into(),
                pos: c.get(7).copied().unwrap_or("").into(),
            };
            // Nada que pueda romper el kdl.
            (seguro(&s.nombre, "-_")
                && seguro(&s.modo, "x@.")
                && seguro(&s.escala, ".")
                && seguro(&s.giro, "-")
                && seguro(&s.lado, "")
                && seguro(&s.pos, ",-")
                && (s.pos.is_empty() || pos_xy(&s.pos).is_some()))
            .then_some(s)
        })
        .collect()
}

pub fn poner_salidas(a: &mut Ajustes, lista: &[Salida]) {
    a.pantallas = lista
        .iter()
        .map(|s| {
            format!(
                "{}|{}|{}|{}|{}|{}|{}|{}",
                s.nombre,
                s.modo,
                s.escala,
                s.giro,
                if s.vrr { 1 } else { 0 },
                if s.encendida { 1 } else { 0 },
                s.lado,
                s.pos
            )
        })
        .collect::<Vec<_>>()
        .join(";");
}

pub fn pos_xy(t: &str) -> Option<(i32, i32)> {
    let (x, y) = t.split_once(',')?;
    Some((x.parse().ok()?, y.parse().ok()?))
}

/// Velocidad de -100…100 a la de libinput (-1…1).
fn velocidad(v: i32) -> String {
    format!("{:.2}", v as f64 / 100.0)
}

pub fn texto(a: &Ajustes) -> String {
    let mut t = String::new();
    let acento = ajustes::color_acento(&a.acento);
    let claro = ajustes::mezclar(acento, 0.38);
    let _ = writeln!(
        t,
        "// Lo genera «lumen ajustes» a partir de ~/.config/lumen/ajustes.conf.\n\
         // No lo edites a mano: se reescribe al cambiar cualquier ajuste.\n"
    );

    // ── Entrada ──
    t.push_str("input {\n    keyboard {\n");
    if !a.kb_distribucion.is_empty() || !a.kb_opciones.is_empty() {
        t.push_str("        xkb {\n");
        if !a.kb_distribucion.is_empty() {
            let (dist, var) = a.kb_distribucion.split_once(':').unwrap_or((&a.kb_distribucion, ""));
            let _ = writeln!(t, "            layout \"{dist}\"");
            if !var.is_empty() {
                let _ = writeln!(t, "            variant \"{var}\"");
            }
        }
        if !a.kb_opciones.is_empty() {
            let _ = writeln!(t, "            options \"{}\"", a.kb_opciones);
        }
        t.push_str("        }\n");
    }
    let _ = writeln!(t, "        repeat-delay {}", a.kb_retardo);
    let _ = writeln!(t, "        repeat-rate {}", a.kb_velocidad);
    if a.kb_numlock {
        t.push_str("        numlock\n");
    }
    t.push_str("    }\n");

    t.push_str("    touchpad {\n");
    for (si, nombre) in [
        (a.tp_tocar, "tap"),
        (a.tp_natural, "natural-scroll"),
        (a.tp_dwt, "dwt"),
        (a.tp_sin_raton, "disabled-on-external-mouse"),
        (a.raton_zurdo, "left-handed"),
    ] {
        if si {
            let _ = writeln!(t, "        {nombre}");
        }
    }
    let _ = writeln!(t, "        drag {}", a.tp_arrastrar);
    let _ = writeln!(t, "        accel-speed {}", velocidad(a.tp_vel));
    if a.tp_plano {
        t.push_str("        accel-profile \"flat\"\n");
    }
    let _ = writeln!(t, "        scroll-method \"{}\"", a.tp_desplazar);
    if a.tp_clic != "auto" {
        let _ = writeln!(t, "        click-method \"{}\"", a.tp_clic);
    }
    t.push_str("    }\n");

    t.push_str("    mouse {\n");
    for (si, nombre) in [
        (a.raton_natural, "natural-scroll"),
        (a.raton_zurdo, "left-handed"),
        (a.raton_central, "middle-emulation"),
    ] {
        if si {
            let _ = writeln!(t, "        {nombre}");
        }
    }
    let _ = writeln!(t, "        accel-speed {}", velocidad(a.raton_vel));
    if a.raton_plano {
        t.push_str("        accel-profile \"flat\"\n");
    }
    t.push_str("    }\n");
    if a.ven_foco_raton {
        t.push_str("    focus-follows-mouse max-scroll-amount=\"0%\"\n");
    }
    if a.ven_mover_raton {
        t.push_str("    warp-mouse-to-focus\n");
    }
    t.push_str("}\n\n");

    // ── Puntero ──
    let tema = if a.cursor_tema.is_empty() { "Adwaita" } else { &a.cursor_tema };
    let _ = writeln!(
        t,
        "cursor {{\n    xcursor-theme \"{tema}\"\n    xcursor-size {}\n}}\n",
        a.cursor_tam
    );

    // ── Ventanas ──
    let _ = writeln!(
        t,
        "layout {{\n    gaps {}\n    center-focused-column \"{}\"",
        a.ven_huecos, a.ven_centrar
    );
    if a.ven_centrar_unica {
        t.push_str("    always-center-single-column\n");
    }
    t.push_str(
        "    background-color \"transparent\"\n    preset-column-widths {\n        \
         proportion 0.33333\n        proportion 0.5\n        proportion 0.66667\n    }\n",
    );
    let _ = writeln!(t, "    default-column-width {{ proportion {}; }}", a.ven_ancho);
    if a.ven_anillo {
        let _ = writeln!(
            t,
            "    focus-ring {{\n        on\n        width {}\n        active-color \"{claro}\"\n        \
             inactive-color \"#3a3a40\"\n    }}",
            a.ven_anillo_ancho
        );
    } else {
        t.push_str("    focus-ring { off; }\n");
    }
    if a.ven_borde {
        let _ = writeln!(
            t,
            "    border {{\n        on\n        width 2\n        active-color \"{acento}\"\n        \
             inactive-color \"#3a3a40\"\n    }}"
        );
    } else {
        t.push_str("    border { off; }\n");
    }
    if a.ven_sombra {
        t.push_str(
            "    shadow {\n        on\n        softness 30\n        spread 4\n        \
             offset x=0 y=6\n        color \"#0007\"\n    }\n",
        );
    } else {
        t.push_str("    shadow { off; }\n");
    }
    t.push_str("}\n\n");

    let _ = writeln!(
        t,
        "window-rule {{\n    geometry-corner-radius {}\n    clip-to-geometry true\n}}\n",
        a.ven_esquinas
    );
    let radio_barra = if a.barra_estilo == "pegada" { 0 } else { 16 };
    let _ = writeln!(
        t,
        "layer-rule {{\n    match namespace=\"^lumen-barra$\"\n    geometry-corner-radius {radio_barra}\n}}\n"
    );

    // ── Animaciones ──
    if a.ven_animaciones {
        let lentitud = match a.ven_anim_vel.as_str() {
            "lenta" => "1.6",
            "rapida" => "0.6",
            _ => "1.0",
        };
        let _ = writeln!(t, "animations {{\n    slowdown {lentitud}\n}}\n");
    } else {
        t.push_str("animations { off; }\n\n");
    }

    // ── Alt+Tab (el selector de ventanas de niri, con vistas previas) ──
    if a.ven_alttab {
        let ambito = match a.ven_alttab_ambito.as_str() {
            "pantalla" => "output",
            "escritorio" => "workspace",
            _ => "all",
        };
        let alto = match a.ven_alttab_vista.as_str() {
            "pequena" => 240,
            "grande" => 520,
            _ => 360,
        };
        let _ = writeln!(
            t,
            "recent-windows {{\n    open-delay-ms 120\n    highlight {{\n        active-color \"{acento}\"\n        \
             urgent-color \"#ff7b72\"\n        padding 18\n        corner-radius {}\n    }}\n    \
             previews {{\n        max-height {alto}\n        max-scale 0.5\n    }}\n    binds {{\n        \
             Alt+Tab {{ next-window scope=\"{ambito}\"; }}\n        \
             Alt+Shift+Tab {{ previous-window scope=\"{ambito}\"; }}\n        \
             Alt+grave {{ next-window scope=\"{ambito}\" filter=\"app-id\"; }}\n        \
             Alt+Shift+grave {{ previous-window scope=\"{ambito}\" filter=\"app-id\"; }}\n    }}\n}}\n",
            a.ven_esquinas + 8
        );
    } else {
        t.push_str("recent-windows { off; }\n\n");
    }

    if !a.ven_atajos_inicio {
        t.push_str("hotkey-overlay { skip-at-startup; }\n\n");
    }

    // ── Pantallas ──
    for s in salidas(a) {
        let _ = writeln!(t, "output \"{}\" {{", s.nombre);
        if !s.encendida {
            t.push_str("    off\n");
        } else {
            if !s.modo.is_empty() {
                let _ = writeln!(t, "    mode \"{}\"", s.modo);
            }
            if !s.escala.is_empty() {
                let _ = writeln!(t, "    scale {}", s.escala);
            }
            if !s.giro.is_empty() {
                let _ = writeln!(t, "    transform \"{}\"", s.giro);
            }
            if s.vrr {
                t.push_str("    variable-refresh-rate\n");
            }
            if let Some((x, y)) = pos_xy(&s.pos) {
                let _ = writeln!(t, "    position x={x} y={y}");
            }
        }
        t.push_str("}\n\n");
    }
    t
}

pub fn ruta() -> std::path::PathBuf {
    crate::fondo::dir_config().join("ajustes.kdl")
}

/// Escribe el archivo si su contenido cambia (niri lo relee en cuanto cambia).
pub fn escribir(a: &Ajustes) {
    let nuevo = texto(a);
    let archivo = ruta();
    if std::fs::read_to_string(&archivo).ok().as_deref() == Some(nuevo.as_str()) {
        return;
    }
    if let Some(dir) = archivo.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Se escribe aparte y se renombra: niri nunca ve un archivo a medias.
    let temporal = archivo.with_extension("kdl.nuevo");
    if let Err(e) = std::fs::write(&temporal, &nuevo).and_then(|_| std::fs::rename(&temporal, &archivo)) {
        eprintln!("lumen: no pude escribir {}: {e}", archivo.display());
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn salidas_ida_y_vuelta() {
        let mut a = Ajustes::default();
        let lista = vec![
            Salida {
                nombre: "eDP-1".into(),
                modo: "1920x1080@60.001".into(),
                escala: "1.25".into(),
                giro: "normal".into(),
                vrr: false,
                encendida: true,
                ..Default::default()
            },
            Salida {
                nombre: "HDMI-A-1".into(),
                encendida: false,
                ..Default::default()
            },
        ];
        poner_salidas(&mut a, &lista);
        assert_eq!(salidas(&a), lista);
        let t = texto(&a);
        assert!(t.contains("output \"eDP-1\" {\n    mode \"1920x1080@60.001\"\n    scale 1.25"));
        assert!(t.contains("output \"HDMI-A-1\" {\n    off"));
    }

    #[test]
    fn lados_y_posicion() {
        assert_eq!(posicion_en("derecha", (1920, 1080), (2560, 1440)), Some((1920, -180)));
        assert_eq!(posicion_en("izquierda", (1920, 1080), (1920, 1080)), Some((-1920, 0)));
        assert_eq!(posicion_en("arriba", (1536, 864), (1920, 1080)), Some((-192, -1080)));
        assert_eq!(posicion_en("abajo", (1920, 1080), (1280, 720)), Some((320, 1080)));
        assert_eq!(posicion_en("base", (1, 1), (1, 1)), None);
        // Formato antiguo (6 campos) sigue valiendo.
        let mut a = Ajustes::default();
        a.pantallas = "HDMI-A-1|||normal|0|1".into();
        assert_eq!(salidas(&a)[0].pos, "");
        a.pantallas = "HDMI-A-1|||normal|0|1|derecha|1920,0".into();
        assert!(texto(&a).contains("    position x=1920 y=0\n"));
        a.pantallas = "HDMI-A-1|||normal|0|1|derecha|1920,0 }".into();
        assert!(salidas(&a).is_empty());
    }

    #[test]
    fn rechaza_nombres_raros() {
        let mut a = Ajustes::default();
        a.pantallas = "eDP-1\" { off }|||normal|0|1".into();
        assert!(salidas(&a).is_empty());
    }

    /// Comprueba con el propio niri que el archivo generado es válido.
    #[test]
    fn niri_lo_acepta() {
        if std::process::Command::new("niri").arg("--version").output().is_err() {
            return;
        }
        let dir = std::env::temp_dir().join(format!("lumen-prueba-kdl-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut variantes = vec![Ajustes::default()];
        let mut b = Ajustes::default();
        b.ven_anillo = false;
        b.ven_borde = true;
        b.ven_sombra = false;
        b.ven_animaciones = false;
        b.ven_centrar_unica = true;
        b.ven_mover_raton = true;
        b.kb_distribucion = "us:intl".into();
        b.kb_opciones = "caps:escape,compose:ralt".into();
        b.kb_numlock = true;
        b.tp_clic = "clickfinger".into();
        b.tp_plano = true;
        b.raton_plano = true;
        b.raton_vel = -35;
        b.raton_zurdo = true;
        b.raton_central = true;
        b.tp_sin_raton = true;
        b.cursor_tema = "capitaine-cursors".into();
        b.pantallas = "eDP-1|1920x1080@60.001|1.5|90|1|1;HDMI-A-1|||normal|0|0".into();
        variantes.push(b);
        let mut c = Ajustes::default();
        c.pantallas = "eDP-1||||0|1|base|0,0;HDMI-A-1||||0|1|izquierda|-2560,-180".into();
        variantes.push(c);
        for (i, a) in variantes.iter().enumerate() {
            let archivo = dir.join(format!("p{i}.kdl"));
            std::fs::write(&archivo, texto(a)).unwrap();
            let r = std::process::Command::new("niri")
                .args(["validate", "-c"])
                .arg(&archivo)
                .output()
                .unwrap();
            assert!(
                r.status.success(),
                "variante {i}:\n{}\n{}",
                texto(a),
                String::from_utf8_lossy(&r.stderr)
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
