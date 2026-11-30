//! Comprobación de contraseña con PAM (libpam directa, sin crates de por medio).

use std::ffi::{CStr, CString, c_char, c_int, c_void};

#[repr(C)]
struct Mensaje {
    estilo: c_int,
    texto: *const c_char,
}

#[repr(C)]
struct Respuesta {
    texto: *mut c_char,
    codigo: c_int,
}

#[repr(C)]
struct Conversacion {
    funcion: extern "C" fn(c_int, *mut *const Mensaje, *mut *mut Respuesta, *mut c_void) -> c_int,
    datos: *mut c_void,
}

#[link(name = "pam")]
unsafe extern "C" {
    fn pam_start(
        servicio: *const c_char,
        usuario: *const c_char,
        conv: *const Conversacion,
        pam: *mut *mut c_void,
    ) -> c_int;
    fn pam_authenticate(pam: *mut c_void, opciones: c_int) -> c_int;
    fn pam_end(pam: *mut c_void, estado: c_int) -> c_int;
}

const PAM_SUCCESS: c_int = 0;
const PAM_BUF_ERR: c_int = 5;
const PAM_PROMPT_ECHO_OFF: c_int = 1;
const PAM_PROMPT_ECHO_ON: c_int = 2;
const PAM_ERROR_MSG: c_int = 3;
const PAM_TEXT_INFO: c_int = 4;
/// Se agotaron los intentos (pam_fprintd: tres toques que no coinciden).
pub const PAM_MAXTRIES: c_int = 11;

/// Servicio PAM de la huella en el bloqueo: solo pam_fprintd. Lo pone
/// `saludo/huella.sh`; la contraseña sigue yendo por el servicio de siempre.
const SERVICIO_HUELLA: &str = "lumen-huella";

/// Lo que la conversación necesita: la clave que contestar y dónde apuntar
/// los avisos de PAM (p. ej. faillock: «la cuenta está bloqueada…»).
struct Datos {
    clave: *const c_char,
    avisos: Vec<String>,
}

/// PAM pregunta y aquí se le contesta siempre con la contraseña tecleada.
extern "C" fn conversar(
    n: c_int,
    mensajes: *mut *const Mensaje,
    respuestas: *mut *mut Respuesta,
    datos: *mut c_void,
) -> c_int {
    if n <= 0 || mensajes.is_null() || respuestas.is_null() {
        return PAM_BUF_ERR;
    }
    unsafe {
        // PAM libera esta memoria con free(): tiene que venir de calloc/strdup.
        let lista = libc::calloc(n as usize, size_of::<Respuesta>()) as *mut Respuesta;
        if lista.is_null() {
            return PAM_BUF_ERR;
        }
        let datos = &mut *(datos as *mut Datos);
        for i in 0..n as usize {
            let m = *mensajes.add(i);
            if m.is_null() {
                continue;
            }
            match (*m).estilo {
                PAM_PROMPT_ECHO_OFF | PAM_PROMPT_ECHO_ON => {
                    (*lista.add(i)).texto = libc::strdup(datos.clave);
                }
                PAM_ERROR_MSG | PAM_TEXT_INFO if !(*m).texto.is_null() => {
                    let t = CStr::from_ptr((*m).texto).to_string_lossy().trim().to_string();
                    if !t.is_empty() {
                        datos.avisos.push(t);
                    }
                }
                _ => {}
            }
        }
        *respuestas = lista;
    }
    PAM_SUCCESS
}

/// Nombre del usuario que ejecuta el programa.
pub fn usuario() -> String {
    unsafe {
        let pw = libc::getpwuid(libc::getuid());
        if !pw.is_null() && !(*pw).pw_name.is_null() {
            return CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned();
        }
    }
    std::env::var("USER").unwrap_or_default()
}

/// El primer servicio PAM disponible; sin archivo propio PAM caería en «other», que niega todo.
fn servicio() -> &'static str {
    ["lumen", "swaylock", "login"]
        .into_iter()
        .find(|s| std::path::Path::new("/etc/pam.d").join(s).exists())
        .unwrap_or("login")
}

/// `Ok` solo si PAM acepta la contraseña del usuario actual; si no, el motivo
/// para enseñar (lo que diga PAM, o «Contraseña incorrecta»). Bloquea: llamar
/// desde un hilo. La copia de la clave que se hace aquí se borra al terminar.
pub fn comprobar(clave: &str) -> Result<(), String> {
    let mal = || "Contraseña incorrecta".to_string();
    if clave.as_bytes().contains(&0) {
        return Err(mal());
    }
    let mut con_nulo = zeroize::Zeroizing::new(Vec::with_capacity(clave.len() + 1));
    con_nulo.extend_from_slice(clave.as_bytes());
    con_nulo.push(0);
    let (Ok(servicio), Ok(usuario)) = (CString::new(servicio()), CString::new(usuario())) else {
        return Err(mal());
    };
    let mut datos = Datos {
        clave: con_nulo.as_ptr() as *const c_char,
        avisos: Vec::new(),
    };
    let conv = Conversacion {
        funcion: conversar,
        datos: &mut datos as *mut Datos as *mut c_void,
    };
    let mut pam: *mut c_void = std::ptr::null_mut();
    let estado = unsafe {
        if pam_start(servicio.as_ptr(), usuario.as_ptr(), &conv, &mut pam) != PAM_SUCCESS
            || pam.is_null()
        {
            return Err(mal());
        }
        // Solo se autentica: la sesión ya está abierta, y servicios como
        // «swaylock» no definen la fase de cuenta (PAM la negaría siempre).
        let estado = pam_authenticate(pam, 0);
        pam_end(pam, estado);
        estado
    };
    if estado == PAM_SUCCESS {
        Ok(())
    } else if datos.avisos.is_empty() {
        Err(mal())
    } else {
        Err(datos.avisos.join(" "))
    }
}

/// ¿Está puesto el servicio PAM de la huella? Sin él no se intenta nada.
pub fn hay_huella() -> bool {
    std::path::Path::new("/etc/pam.d").join(SERVICIO_HUELLA).exists()
}

/// Conversación del servicio de huella: PAM no pregunta nada, solo avisa
/// (lector esperando, toque que no valió). Cada aviso se pasa a quien llama.
extern "C" fn conversar_huella(
    n: c_int,
    mensajes: *mut *const Mensaje,
    respuestas: *mut *mut Respuesta,
    datos: *mut c_void,
) -> c_int {
    if n <= 0 || mensajes.is_null() || respuestas.is_null() || datos.is_null() {
        return PAM_BUF_ERR;
    }
    unsafe {
        let lista = libc::calloc(n as usize, size_of::<Respuesta>()) as *mut Respuesta;
        if lista.is_null() {
            return PAM_BUF_ERR;
        }
        let aviso = &mut *(datos as *mut &mut dyn FnMut(bool));
        for i in 0..n as usize {
            let m = *mensajes.add(i);
            if m.is_null() {
                continue;
            }
            match (*m).estilo {
                PAM_ERROR_MSG => aviso(true),
                PAM_TEXT_INFO => aviso(false),
                _ => {}
            }
        }
        *respuestas = lista;
    }
    PAM_SUCCESS
}

/// Espera la huella del usuario actual y devuelve el código de PAM
/// (`0` = coincide, `PAM_MAXTRIES` = demasiados toques fallidos). `aviso(error)`
/// se llama con cada mensaje: `false` cuando el lector se pone a esperar,
/// `true` cuando un toque no valió. Bloquea hasta que termina, y a PAM no se le
/// puede interrumpir: por eso se llama desde un proceso aparte (ver huella.rs).
pub fn esperar_huella(mut aviso: &mut dyn FnMut(bool)) -> c_int {
    let (Ok(servicio), Ok(usuario)) = (CString::new(SERVICIO_HUELLA), CString::new(usuario())) else {
        return PAM_BUF_ERR;
    };
    let conv = Conversacion {
        funcion: conversar_huella,
        datos: &mut aviso as *mut &mut dyn FnMut(bool) as *mut c_void,
    };
    let mut pam: *mut c_void = std::ptr::null_mut();
    unsafe {
        let inicio = pam_start(servicio.as_ptr(), usuario.as_ptr(), &conv, &mut pam);
        if inicio != PAM_SUCCESS || pam.is_null() {
            return if inicio != PAM_SUCCESS { inicio } else { PAM_BUF_ERR };
        }
        let estado = pam_authenticate(pam, 0);
        pam_end(pam, estado);
        estado
    }
}

#[cfg(test)]
mod pruebas {
    /// Pasa por PAM de verdad con una clave falsa (cuenta un fallo en faillock;
    /// la prueba lo pone a cero después). Solo con LUMEN_PRUEBA_PAM=1.
    #[test]
    fn clave_falsa_se_rechaza() {
        if std::env::var("LUMEN_PRUEBA_PAM").is_err() {
            return;
        }
        let r = super::comprobar("esto-no-es-la-clave-de-nadie");
        eprintln!("PAM contestó: {r:?}");
        assert!(r.is_err());
        assert!(super::comprobar("con\0nulo").is_err());
        let _ = std::process::Command::new("faillock").args(["--user", &super::usuario(), "--reset"]).status();
    }
}
