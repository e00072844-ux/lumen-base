//! Qué bytes manda cada tecla al programa (las secuencias de xterm).
//!
//! Las letras y los acentos no pasan por aquí: llegan ya compuestos por el
//! método de entrada (teclas muertas, AltGr…). Aquí van las teclas especiales
//! y las combinaciones con Ctrl o Alt.

use alacritty_terminal::term::TermMode;
use gtk::gdk::{Key, ModifierType};

/// El número de modificadores de xterm: 1 + Mayús(1) + Alt(2) + Ctrl(4).
fn numero(m: ModifierType) -> u8 {
    let mut n = 1;
    if m.contains(ModifierType::SHIFT_MASK) {
        n += 1;
    }
    if m.contains(ModifierType::ALT_MASK) {
        n += 2;
    }
    if m.contains(ModifierType::CONTROL_MASK) {
        n += 4;
    }
    n
}

/// Flechas, Inicio y Fin: `ESC [ x` (o `ESC O x` en modo aplicación), y con
/// modificadores `ESC [ 1 ; n x`.
fn cursor(letra: char, m: ModifierType, modo: TermMode) -> Vec<u8> {
    let n = numero(m);
    if n > 1 {
        format!("\x1b[1;{n}{letra}").into_bytes()
    } else if modo.contains(TermMode::APP_CURSOR) {
        format!("\x1bO{letra}").into_bytes()
    } else {
        format!("\x1b[{letra}").into_bytes()
    }
}

/// Teclas con tilde: `ESC [ c ~` y con modificadores `ESC [ c ; n ~`.
fn tilde(codigo: u8, m: ModifierType) -> Vec<u8> {
    let n = numero(m);
    if n > 1 { format!("\x1b[{codigo};{n}~").into_bytes() } else { format!("\x1b[{codigo}~").into_bytes() }
}

/// F1–F4 usan `ESC O P…S`; con modificadores `ESC [ 1 ; n P…S`.
fn funcion_baja(letra: char, m: ModifierType) -> Vec<u8> {
    let n = numero(m);
    if n > 1 { format!("\x1b[1;{n}{letra}").into_bytes() } else { format!("\x1bO{letra}").into_bytes() }
}

/// Ctrl + carácter: el código de control de siempre (Ctrl+A = 1…).
fn control(c: char) -> Option<u8> {
    Some(match c.to_ascii_lowercase() {
        c @ 'a'..='z' => c as u8 - b'a' + 1,
        '@' | ' ' | '2' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '/' | '7' | '-' => 0x1f,
        '8' | '?' => 0x7f,
        _ => return None,
    })
}

/// Los bytes de una pulsación, o `None` si es texto normal (lo pone el
/// método de entrada) o una tecla que no manda nada.
pub fn codificar(tecla: Key, m: ModifierType, modo: TermMode) -> Option<Vec<u8>> {
    let ctrl = m.contains(ModifierType::CONTROL_MASK);
    let alt = m.contains(ModifierType::ALT_MASK);
    let mayus = m.contains(ModifierType::SHIFT_MASK);
    let esc = |mut v: Vec<u8>| {
        if alt {
            v.insert(0, 0x1b);
        }
        v
    };
    let bytes = match tecla {
        Key::Up | Key::KP_Up => cursor('A', m, modo),
        Key::Down | Key::KP_Down => cursor('B', m, modo),
        Key::Right | Key::KP_Right => cursor('C', m, modo),
        Key::Left | Key::KP_Left => cursor('D', m, modo),
        Key::Home | Key::KP_Home => cursor('H', m, modo),
        Key::End | Key::KP_End => cursor('F', m, modo),
        Key::Insert | Key::KP_Insert => tilde(2, m),
        Key::Delete | Key::KP_Delete => tilde(3, m),
        Key::Page_Up | Key::KP_Page_Up => tilde(5, m),
        Key::Page_Down | Key::KP_Page_Down => tilde(6, m),
        Key::F1 => funcion_baja('P', m),
        Key::F2 => funcion_baja('Q', m),
        Key::F3 => funcion_baja('R', m),
        Key::F4 => funcion_baja('S', m),
        Key::F5 => tilde(15, m),
        Key::F6 => tilde(17, m),
        Key::F7 => tilde(18, m),
        Key::F8 => tilde(19, m),
        Key::F9 => tilde(20, m),
        Key::F10 => tilde(21, m),
        Key::F11 => tilde(23, m),
        Key::F12 => tilde(24, m),
        Key::BackSpace => esc(vec![if ctrl { 0x08 } else { 0x7f }]),
        Key::Return | Key::KP_Enter | Key::ISO_Enter => esc(vec![b'\r']),
        Key::ISO_Left_Tab => b"\x1b[Z".to_vec(),
        Key::Tab if mayus => b"\x1b[Z".to_vec(),
        Key::Tab => esc(vec![b'\t']),
        Key::Escape => esc(vec![0x1b]),
        _ => {
            if !ctrl && !alt {
                return None;
            }
            let c = tecla.to_unicode()?;
            if ctrl {
                // Ctrl+ñ y compañía no tienen código: que vayan como texto.
                esc(vec![control(c)?])
            } else {
                let mut texto = [0u8; 4];
                esc(c.encode_utf8(&mut texto).as_bytes().to_vec())
            }
        }
    };
    Some(bytes)
}

/// ¿Es una tecla que solo modifica (Mayús, Ctrl…)? Esas no mandan nada.
pub fn es_modificador(tecla: Key) -> bool {
    matches!(
        tecla,
        Key::Shift_L
            | Key::Shift_R
            | Key::Control_L
            | Key::Control_R
            | Key::Alt_L
            | Key::Alt_R
            | Key::Super_L
            | Key::Super_R
            | Key::Meta_L
            | Key::Meta_R
            | Key::ISO_Level3_Shift
            | Key::Caps_Lock
            | Key::Num_Lock
    )
}

/// El texto de una tecla sin método de entrada (por si este no la quiso).
pub fn texto(tecla: Key) -> Option<char> {
    tecla.to_unicode().filter(|c| !c.is_control())
}

#[cfg(test)]
mod pruebas {
    use super::*;

    const NADA: ModifierType = ModifierType::empty();

    fn c(t: Key, m: ModifierType) -> Option<Vec<u8>> {
        codificar(t, m, TermMode::default())
    }

    #[test]
    fn flechas_normales_y_de_aplicacion() {
        assert_eq!(c(Key::Up, NADA).unwrap(), b"\x1b[A");
        assert_eq!(codificar(Key::Up, NADA, TermMode::APP_CURSOR).unwrap(), b"\x1bOA");
        assert_eq!(c(Key::Left, ModifierType::CONTROL_MASK).unwrap(), b"\x1b[1;5D");
        assert_eq!(c(Key::Right, ModifierType::SHIFT_MASK).unwrap(), b"\x1b[1;2C");
    }

    #[test]
    fn teclas_con_tilde_y_de_funcion() {
        assert_eq!(c(Key::Delete, NADA).unwrap(), b"\x1b[3~");
        assert_eq!(c(Key::Page_Up, ModifierType::CONTROL_MASK).unwrap(), b"\x1b[5;5~");
        assert_eq!(c(Key::F1, NADA).unwrap(), b"\x1bOP");
        assert_eq!(c(Key::F5, NADA).unwrap(), b"\x1b[15~");
        assert_eq!(c(Key::F12, ModifierType::SHIFT_MASK).unwrap(), b"\x1b[24;2~");
    }

    #[test]
    fn control_y_alt() {
        assert_eq!(c(Key::c, ModifierType::CONTROL_MASK).unwrap(), [3]);
        assert_eq!(c(Key::bracketleft, ModifierType::CONTROL_MASK).unwrap(), [0x1b]);
        assert_eq!(c(Key::b, ModifierType::ALT_MASK).unwrap(), b"\x1bb");
        assert_eq!(c(Key::BackSpace, NADA).unwrap(), [0x7f]);
        assert_eq!(c(Key::BackSpace, ModifierType::ALT_MASK).unwrap(), b"\x1b\x7f");
        assert_eq!(c(Key::ISO_Left_Tab, ModifierType::SHIFT_MASK).unwrap(), b"\x1b[Z");
        assert_eq!(c(Key::Return, NADA).unwrap(), b"\r");
    }

    #[test]
    fn el_texto_normal_lo_pone_el_metodo_de_entrada() {
        assert_eq!(c(Key::a, NADA), None);
        assert_eq!(c(Key::ntilde, ModifierType::CONTROL_MASK), None);
        assert!(es_modificador(Key::Shift_L));
        assert_eq!(texto(Key::ntilde), Some('ñ'));
    }
}
