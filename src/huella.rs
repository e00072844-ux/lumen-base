//! Huella dactilar en el bloqueo de pantalla, a la vez que la contraseña.
//!
//! PAM comprueba una cosa detrás de otra: con la huella en la misma pila que
//! la contraseña habría que esperar a que una termine para probar la otra. Por
//! eso va aparte: un proceso hijo (`lumen huella-pam`) pasa por el servicio PAM
//! «lumen-huella» (solo pam_fprintd) y espera el dedo mientras el campo de la
//! contraseña sigue atendiendo. Es un proceso y no un hilo porque a PAM no se
//! le puede interrumpir: al hijo se le mata y fprintd suelta el lector.
//!
//! El servicio PAM lo pone `saludo/huella.sh`; sin él, aquí no se hace nada.

use crate::pam;
use gtk::glib;
use std::cell::RefCell;
use std::io::{Read, Write};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;

/// Orden interna con la que el programa se relanza a sí mismo.
pub const ORDEN: &str = "huella-pam";

/// Códigos de salida del hijo (0 = la huella coincide).
const SALE_DEMASIADOS: u8 = 3;
const SALE_ERROR: u8 = 4;

pub enum Suceso {
    /// El lector ya espera el dedo.
    Escuchando,
    /// Un toque que no valió (no coincide o se leyó mal); se puede repetir.
    Fallo,
    /// El hijo terminó por su cuenta.
    Fin(Final),
}

pub enum Final {
    Coincide,
    /// Demasiados toques que no coinciden.
    Demasiados,
    /// No hay lector, no hay dedo registrado, el lector está ocupado, se cortó…
    Error,
}

// ── El proceso hijo ────────────────────────────────────────────────────────

/// `lumen huella-pam <pid de quien lo lanza>`: espera la huella por PAM. Por la
/// salida va una letra por aviso («i»: lector esperando, «e»: toque fallido) y
/// el resultado es el código de salida.
pub fn ayudante(args: &[String]) -> glib::ExitCode {
    // Si la interfaz muere, este proceso no debe quedarse con el lector cogido.
    let padre = args.first().and_then(|p| p.parse::<i32>().ok());
    unsafe {
        libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
        // Por si murió justo antes de pedir la señal.
        if padre.is_some_and(|p| libc::getppid() != p) {
            return glib::ExitCode::from(SALE_ERROR);
        }
    }
    let mut salida = std::io::stdout();
    let estado = pam::esperar_huella(&mut |error| {
        let _ = salida.write_all(if error { b"e" } else { b"i" });
        let _ = salida.flush();
    });
    glib::ExitCode::from(match estado {
        0 => 0,
        pam::PAM_MAXTRIES => SALE_DEMASIADOS,
        _ => SALE_ERROR,
    })
}

// ── Quien lo lanza ─────────────────────────────────────────────────────────

/// Una espera de huella en marcha. Al soltarla se mata al hijo.
pub struct Escucha {
    hijo: RefCell<Option<Child>>,
}

impl Escucha {
    /// Pone el lector a esperar. `al_suceso` se llama en el hilo de la interfaz.
    /// `None` si no hay servicio PAM de huella o no se pudo lanzar el hijo.
    /// Hay que llamarla desde el hilo principal: el hijo pide morir cuando
    /// termina el hilo que lo lanzó.
    pub fn lanzar(al_suceso: impl Fn(Suceso) + 'static) -> Option<Rc<Self>> {
        if !pam::hay_huella() {
            return None;
        }
        let yo = std::env::current_exe().ok()?;
        // Igual que en `abrir_modo`: tras actualizarse en marcha, la ruta lleva « (deleted)».
        let yo = yo.to_string_lossy().trim_end_matches(" (deleted)").to_string();
        let mut hijo = Command::new(yo)
            .arg(ORDEN)
            .arg(std::process::id().to_string())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .ok()?;
        let mut tubo = hijo.stdout.take()?;
        let (tx, rx) = async_channel::unbounded::<u8>();
        std::thread::spawn(move || {
            let mut letra = [0u8; 1];
            while matches!(tubo.read(&mut letra), Ok(1)) {
                if tx.send_blocking(letra[0]).is_err() {
                    break;
                }
            }
        });
        let escucha = Rc::new(Self {
            hijo: RefCell::new(Some(hijo)),
        });
        let debil = Rc::downgrade(&escucha);
        glib::spawn_future_local(async move {
            while let Ok(letra) = rx.recv().await {
                // Parada o soltada: lo que quedara por leer ya no cuenta.
                if debil.upgrade().is_none_or(|e| e.hijo.borrow().is_none()) {
                    return;
                }
                al_suceso(if letra == b'e' { Suceso::Fallo } else { Suceso::Escuchando });
            }
            // Se cerró la salida: el hijo terminó. Si lo pararon, ya no hay nada que contar.
            let Some(escucha) = debil.upgrade() else { return };
            let Some(mut hijo) = escucha.hijo.borrow_mut().take() else { return };
            // Solo vale un final limpio con código 0: muerto por una señal no desbloquea.
            let codigo = hijo.wait().ok().and_then(|estado| estado.code());
            al_suceso(Suceso::Fin(match codigo {
                Some(0) => Final::Coincide,
                Some(c) if c == i32::from(SALE_DEMASIADOS) => Final::Demasiados,
                _ => Final::Error,
            }));
        });
        Some(escucha)
    }

    fn parar(&self) {
        if let Some(mut hijo) = self.hijo.borrow_mut().take() {
            let _ = hijo.kill();
            let _ = hijo.wait();
        }
    }
}

impl Drop for Escucha {
    fn drop(&mut self) {
        self.parar();
    }
}
