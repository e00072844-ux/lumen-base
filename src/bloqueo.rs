//! Pantalla de bloqueo propia (protocolo ext-session-lock): mientras está
//! puesta, el compositor no enseña ni deja tocar nada más.

use crate::{fondo, huella, pam, sistema};
use gtk::prelude::*;
use gtk::glib;
use gtk4_session_lock::Instance;
use std::cell::{Cell, RefCell};
use std::io::Write;
use std::os::unix::net::UnixStream;
use std::rc::Rc;
use std::time::Duration;

/// Rondas de toques fallidos que se admiten en un bloqueo (PAM da tres toques
/// por ronda); después, solo contraseña hasta el siguiente bloqueo.
const RONDAS_HUELLA: u32 = 2;
/// Arranques seguidos del lector que pueden acabar en error antes de dejarlo
/// (sin lector o sin dedo registrado falla siempre; al volver de suspender,
/// solo un momento).
const TROPIEZOS_HUELLA: u32 = 6;

thread_local! {
    static ACTUAL: RefCell<Option<Rc<Bloqueo>>> = const { RefCell::new(None) };
}

pub struct Bloqueo {
    app: gtk::Application,
    instancia: RefCell<Option<Instance>>,
    ventanas: RefCell<Vec<gtk::ApplicationWindow>>,
    /// El compositor ya confirmó el bloqueo (señal «locked»).
    puesto: Cell<bool>,
    /// Clientes de `lumen msg bloquear` que esperan esa confirmación.
    esperando: RefCell<Vec<UnixStream>>,
    /// El lector de huella esperando el dedo mientras dura el bloqueo.
    escucha: RefCell<Option<Rc<huella::Escucha>>>,
    /// El lector está esperando ahora mismo (para rotular el campo).
    escuchando: Cell<bool>,
    rondas: Cell<u32>,
    tropiezos: Cell<u32>,
    /// Cambia en cada desbloqueo: un reintento pendiente de otro bloqueo no vale.
    turno: Cell<u32>,
    /// Campo de contraseña y aviso de cada pantalla.
    campos: RefCell<Vec<(gtk::PasswordEntry, gtk::Label)>>,
}

pub fn montar(app: &gtk::Application) {
    let b = Rc::new(Bloqueo {
        app: app.clone(),
        instancia: RefCell::default(),
        ventanas: RefCell::default(),
        puesto: Cell::new(false),
        esperando: RefCell::default(),
        escucha: RefCell::default(),
        escuchando: Cell::new(false),
        rondas: Cell::new(0),
        tropiezos: Cell::new(0),
        turno: Cell::new(0),
        campos: RefCell::default(),
    });
    ACTUAL.with(|a| *a.borrow_mut() = Some(b));
}

/// Marca de «pantalla bloqueada», en la carpeta de la sesión (se borra al cerrarla).
/// Sirve para volver a bloquear si la interfaz se cae y la relanza el vigilante.
fn marca() -> std::path::PathBuf {
    let base = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let pantalla = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    std::path::PathBuf::from(base).join(format!("lumen-{pantalla}.bloqueado"))
}

pub fn retomar() {
    if marca().exists() {
        bloquear();
    }
}

pub fn bloquear() {
    ACTUAL.with(|a| {
        if let Some(b) = a.borrow().as_ref() {
            b.bloquear();
        }
    });
}

/// Bloquea y contesta «ok» por `con` cuando el bloqueo está puesto de verdad
/// (o «fallo» si el compositor lo rechaza). Así `before-sleep` no deja
/// suspender con el escritorio a la vista.
pub fn bloquear_y_avisar(mut con: UnixStream) {
    ACTUAL.with(|a| {
        let Some(b) = a.borrow().as_ref().cloned() else {
            let _ = con.write_all(b"fallo");
            return;
        };
        if !gtk4_session_lock::is_supported() {
            // swaylock -f solo vuelve (se va al fondo) cuando ya ha bloqueado.
            std::thread::spawn(move || {
                let ok = std::process::Command::new("swaylock")
                    .arg("-f")
                    .stdin(std::process::Stdio::null())
                    .status()
                    .is_ok_and(|e| e.success());
                let _ = con.write_all(if ok { b"ok" } else { b"fallo" });
            });
            return;
        }
        if b.puesto.get() {
            let _ = con.write_all(b"ok");
            return;
        }
        b.esperando.borrow_mut().push(con);
        b.bloquear();
    });
}

impl Bloqueo {
    fn contestar(&self, resp: &[u8]) {
        for mut con in self.esperando.borrow_mut().drain(..) {
            let _ = con.write_all(resp);
        }
    }

    fn bloquear(self: &Rc<Self>) {
        if self.instancia.borrow().is_some() {
            return;
        }
        if !gtk4_session_lock::is_supported() {
            sistema::lanzar("swaylock -f");
            return;
        }
        let instancia = Instance::new();
        instancia.connect_monitor({
            let yo = Rc::downgrade(self);
            move |instancia, monitor| {
                let Some(yo) = yo.upgrade() else { return };
                let ventana = yo.ventana();
                instancia.assign_window_to_monitor(&ventana, monitor);
                yo.ventanas.borrow_mut().push(ventana);
            }
        });
        let soltar = {
            let yo = Rc::downgrade(self);
            move |_: &Instance| {
                if let Some(yo) = yo.upgrade() {
                    yo.puesto.set(false);
                    yo.parar_huella();
                    yo.instancia.borrow_mut().take();
                    for v in yo.ventanas.borrow_mut().drain(..) {
                        v.destroy();
                    }
                }
            }
        };
        instancia.connect_failed({
            let soltar = soltar.clone();
            let yo = Rc::downgrade(self);
            move |i| {
                if let Some(yo) = yo.upgrade() {
                    yo.contestar(b"fallo");
                }
                soltar(i);
            }
        });
        instancia.connect_locked({
            let yo = Rc::downgrade(self);
            move |_| {
                let _ = std::fs::write(marca(), b"");
                if let Some(yo) = yo.upgrade() {
                    yo.puesto.set(true);
                    yo.contestar(b"ok");
                    yo.escuchar_huella();
                }
            }
        });
        instancia.connect_unlocked(move |i| {
            let _ = std::fs::remove_file(marca());
            soltar(i);
        });
        *self.instancia.borrow_mut() = Some(instancia.clone());
        instancia.lock();
    }

    fn desbloquear(&self) {
        // Se clona antes de llamar: «unlocked» vuelve a tocar `instancia`.
        let instancia = self.instancia.borrow().clone();
        if let Some(i) = instancia {
            i.unlock();
        }
    }

    /// Pone el lector de huella a esperar, si está el servicio PAM para ello.
    /// La contraseña sigue valiendo igual: lo que llegue primero desbloquea.
    fn escuchar_huella(self: &Rc<Self>) {
        if !self.puesto.get() || self.escucha.borrow().is_some() {
            return;
        }
        let yo = Rc::downgrade(self);
        let escucha = huella::Escucha::lanzar(move |suceso| {
            if let Some(yo) = yo.upgrade() {
                yo.suceso_huella(suceso);
            }
        });
        *self.escucha.borrow_mut() = escucha;
    }

    fn suceso_huella(self: &Rc<Self>, suceso: huella::Suceso) {
        use huella::{Final, Suceso};
        match suceso {
            Suceso::Escuchando => {
                self.tropiezos.set(0);
                self.pintar_huella(true, None);
            }
            Suceso::Fallo => self.pintar_huella(true, Some("Huella no reconocida, prueba otra vez")),
            Suceso::Fin(fin) => {
                self.escucha.borrow_mut().take();
                match fin {
                    Final::Coincide => self.desbloquear(),
                    Final::Demasiados => {
                        self.rondas.set(self.rondas.get() + 1);
                        if self.rondas.get() < RONDAS_HUELLA {
                            self.pintar_huella(false, Some("Huella no reconocida"));
                            self.reintentar_huella(1500);
                        } else {
                            self.pintar_huella(false, Some("Huella no reconocida: escribe la contraseña"));
                        }
                    }
                    Final::Error => {
                        self.pintar_huella(false, None);
                        let n = self.tropiezos.get() + 1;
                        self.tropiezos.set(n);
                        if n <= TROPIEZOS_HUELLA {
                            self.reintentar_huella(500 * u64::from(n.min(4)));
                        }
                    }
                }
            }
        }
    }

    fn reintentar_huella(self: &Rc<Self>, ms: u64) {
        let yo = Rc::downgrade(self);
        let turno = self.turno.get();
        glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            if let Some(yo) = yo.upgrade().filter(|yo| yo.turno.get() == turno) {
                yo.escuchar_huella();
            }
        });
    }

    fn parar_huella(&self) {
        self.turno.set(self.turno.get().wrapping_add(1));
        // Al soltarla se mata al proceso que espera y fprintd libera el lector.
        self.escucha.borrow_mut().take();
        self.escuchando.set(false);
        self.rondas.set(0);
        self.tropiezos.set(0);
        self.campos.borrow_mut().clear();
    }

    fn pintar_huella(&self, escuchando: bool, aviso: Option<&str>) {
        self.escuchando.set(escuchando);
        for (clave, rotulo) in self.campos.borrow().iter() {
            clave.set_placeholder_text(Some(rotulo_clave(escuchando)));
            if let Some(texto) = aviso {
                rotulo.set_text(texto);
            }
        }
    }

    fn ventana(self: &Rc<Self>) -> gtk::ApplicationWindow {
        let ventana = gtk::ApplicationWindow::new(&self.app);
        ventana.add_css_class("fondo");
        ventana.add_css_class("bloqueo");

        let capas = gtk::Overlay::new();
        if let Some(ruta) = fondo::imagen() {
            let foto = gtk::Picture::for_filename(ruta);
            foto.set_content_fit(gtk::ContentFit::Cover);
            foto.set_can_shrink(true);
            capas.set_child(Some(&foto));
        }
        let velo = gtk::Box::new(gtk::Orientation::Vertical, 0);
        velo.add_css_class("bloqueo-velo");
        capas.add_overlay(&velo);

        let centro = gtk::Box::new(gtk::Orientation::Vertical, 6);
        centro.set_halign(gtk::Align::Center);
        centro.set_valign(gtk::Align::Center);
        let hora = gtk::Label::new(None);
        hora.add_css_class("bloqueo-hora");
        let fecha = gtk::Label::new(None);
        fecha.add_css_class("bloqueo-fecha");
        centro.append(&hora);
        centro.append(&fecha);

        let usuario = pam::usuario();
        let inicial = gtk::Label::new(Some(
            &usuario.chars().next().unwrap_or('?').to_uppercase().to_string(),
        ));
        inicial.add_css_class("avatar");
        inicial.add_css_class("grande");
        inicial.set_halign(gtk::Align::Center);
        inicial.set_margin_top(44);
        centro.append(&inicial);
        let nombre = gtk::Label::new(Some(&usuario));
        nombre.add_css_class("bloqueo-nombre");
        centro.append(&nombre);

        let clave = gtk::PasswordEntry::new();
        clave.add_css_class("bloqueo-clave");
        clave.set_placeholder_text(Some(rotulo_clave(self.escuchando.get())));
        // Sin el «ojo»: con el equipo bloqueado, alguien podría pegar el portapapeles
        // en el campo y leerlo.
        clave.set_show_peek_icon(false);
        clave.set_size_request(280, -1);
        clave.set_halign(gtk::Align::Center);
        clave.set_margin_top(10);
        centro.append(&clave);
        let aviso = gtk::Label::new(None);
        aviso.add_css_class("bloqueo-aviso");
        aviso.set_wrap(true);
        aviso.set_max_width_chars(44);
        aviso.set_justify(gtk::Justification::Center);
        centro.append(&aviso);
        self.campos.borrow_mut().push((clave.clone(), aviso.clone()));
        capas.add_overlay(&centro);
        ventana.set_child(Some(&capas));

        let tic = {
            let (hora, fecha) = (hora.downgrade(), fecha.downgrade());
            move || {
                let (Some(hora), Some(fecha)) = (hora.upgrade(), fecha.upgrade()) else {
                    return glib::ControlFlow::Break;
                };
                if let Ok(ahora) = glib::DateTime::now_local() {
                    let f = |s| ahora.format(s).map(|t| t.to_string()).unwrap_or_default();
                    hora.set_text(&f("%H:%M"));
                    fecha.set_text(&f("%A, %-d de %B"));
                }
                glib::ControlFlow::Continue
            }
        };
        tic();
        glib::timeout_add_seconds_local(1, tic);

        clave.connect_activate({
            let yo = Rc::downgrade(self);
            let aviso = aviso.clone();
            move |clave| {
                let texto = zeroize::Zeroizing::new(clave.text().to_string());
                if texto.is_empty() {
                    return;
                }
                clave.set_sensitive(false);
                aviso.set_text("Comprobando…");
                // PAM tarda (y se demora a propósito si falla): va en un hilo.
                let (tx, rx) = async_channel::bounded(1);
                std::thread::spawn(move || {
                    let _ = tx.send_blocking(pam::comprobar(&texto));
                });
                let (yo, clave, aviso) = (yo.clone(), clave.clone(), aviso.clone());
                glib::spawn_future_local(async move {
                    let r = rx.recv().await.unwrap_or_else(|_| Err("Contraseña incorrecta".into()));
                    match r {
                        Ok(()) => {
                            if let Some(yo) = yo.upgrade() {
                                yo.desbloquear();
                            }
                        }
                        Err(motivo) => {
                            clave.set_text("");
                            clave.set_sensitive(true);
                            clave.grab_focus();
                            // Con faillock, PAM explica que la cuenta está
                            // bloqueada y cuántos minutos faltan.
                            aviso.set_text(&motivo);
                        }
                    }
                });
            }
        });
        ventana.connect_map({
            let clave = clave.clone();
            move |_| {
                clave.grab_focus();
            }
        });
        ventana
    }
}

fn rotulo_clave(con_huella: bool) -> &'static str {
    if con_huella { "Contraseña o huella" } else { "Contraseña" }
}
