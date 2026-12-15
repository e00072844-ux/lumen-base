//! Capturas y grabación de pantalla.
//!
//! Las capturas las hace niri (su selector de zona ya congela la imagen y
//! respeta la escala); aquí se escucha el aviso `ScreenshotCaptured` para
//! ofrecer Abrir, Anotar y Carpeta. La grabación va con wf-recorder: la
//! interfaz guarda el proceso, enseña un indicador en la barra y lo para con
//! SIGINT, que es como wf-recorder cierra bien el vídeo.

use crate::notif::{Avisos, Nuevo};
use crate::{Difusor, niri};
use gtk::prelude::*;
use gtk::{gio, glib};
use niri_ipc::Action;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Instant;

/// Segundos de grabación, o `None` si no se graba.
pub type Estado = Option<u64>;

struct Grabacion {
    pid: i32,
    desde: Instant,
}

struct Captura {
    avisos: Rc<Avisos>,
    grabacion: RefCell<Option<Grabacion>>,
    /// Mientras se elige la zona con slurp: evita lanzar dos grabaciones.
    eligiendo: std::cell::Cell<bool>,
    estado: Rc<Difusor<Estado>>,
}

thread_local! {
    static YO: RefCell<Option<Rc<Captura>>> = const { RefCell::new(None) };
}

fn yo() -> Option<Rc<Captura>> {
    YO.with(|y| y.borrow().clone())
}

pub fn montar(avisos: &Rc<Avisos>) {
    let c = Rc::new(Captura {
        avisos: avisos.clone(),
        grabacion: RefCell::default(),
        eligiendo: Default::default(),
        estado: Difusor::nuevo(),
    });
    // Un tic por segundo para el contador de la barra.
    glib::timeout_add_seconds_local(1, {
        let c = Rc::downgrade(&c);
        move || {
            let Some(c) = c.upgrade() else { return glib::ControlFlow::Break };
            let segundos = c.grabacion.borrow().as_ref().map(|g| g.desde.elapsed().as_secs());
            if segundos.is_some() {
                c.estado.emitir(&segundos);
            }
            glib::ControlFlow::Continue
        }
    });
    YO.with(|y| *y.borrow_mut() = Some(c));
}

/// Avisa a `f` cada vez que empieza, avanza o termina una grabación.
pub fn oir(f: impl Fn(&Estado) + 'static) {
    if let Some(c) = yo() {
        let ahora = c.grabacion.borrow().as_ref().map(|g| g.desde.elapsed().as_secs());
        f(&ahora);
        c.estado.oir(f);
    }
}

pub fn tiempo(s: u64) -> String {
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

// ── Capturas ────────────────────────────────────────────────────────────────

/// `zona`, `pantalla` o `ventana`; con `espera` > 0, la pantalla se captura
/// pasados esos segundos.
pub fn capturar(que: &str, espera: u32) {
    let que = que.to_string();
    let hacer = move || {
        niri::accion(match que.as_str() {
            "pantalla" => Action::ScreenshotScreen {
                write_to_disk: true,
                show_pointer: false,
                path: None,
            },
            "ventana" => Action::ScreenshotWindow {
                id: None,
                write_to_disk: true,
                show_pointer: false,
                path: None,
            },
            _ => Action::Screenshot {
                show_pointer: false,
                path: None,
            },
        })
    };
    // Aunque no haya espera, se deja un instante para que el panel que
    // lanzó la captura termine de esconderse y no salga en la imagen.
    let ms = if espera > 0 { espera as u64 * 1000 } else { 250 };
    glib::timeout_add_local_once(std::time::Duration::from_millis(ms), hacer);
}

/// Lo llama la interfaz cuando niri avisa de una captura nueva.
pub fn capturada(ruta: Option<&str>) {
    let Some(c) = yo() else { return };
    let Some(ruta) = ruta.filter(|r| Path::new(r).is_file()) else {
        c.avisos.avisar(
            Nuevo {
                app: "Capturas",
                icono: "camera-photo-symbolic",
                titulo: "Captura copiada",
                cuerpo: "Está en el portapapeles.",
                botones: &[],
                pasajero: true,
                urgente: false,
                caduca: 3000,
            },
            None,
        );
        return;
    };
    let nombre = Path::new(ruta).file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let ruta = ruta.to_string();
    let icono = ruta.clone();
    let cuerpo = format!("{nombre}\nTambién está en el portapapeles.");
    c.avisos.avisar(
        Nuevo {
            app: "Capturas",
            icono: &icono,
            titulo: "Captura guardada",
            cuerpo: &cuerpo,
            botones: &[("default", ""), ("anotar", "Anotar"), ("carpeta", "Carpeta")],
            pasajero: false,
            urgente: false,
            caduca: -1,
        },
        Some(Rc::new(move |clave: &str| match clave {
            "anotar" => crate::abrir_modo(&["anotar", &ruta]),
            "carpeta" => abrir_carpeta(&ruta),
            _ => crate::abrir_modo(&["visor", &ruta]),
        })),
    );
}

fn abrir_carpeta(archivo: &str) {
    if let Some(dir) = Path::new(archivo).parent() {
        crate::abrir_modo(&["archivos", &dir.to_string_lossy()]);
    }
}

// ── Grabación ───────────────────────────────────────────────────────────────

fn carpeta_videos() -> PathBuf {
    let base = glib::user_special_dir(glib::UserDirectory::Videos)
        .unwrap_or_else(|| glib::home_dir().join("Vídeos"));
    base.join("Grabaciones")
}

/// Empieza a grabar (la pantalla con el foco, o una zona elegida con el
/// ratón) o, si ya se graba, para.
pub fn alternar_grabacion(zona: bool) {
    let Some(c) = yo() else { return };
    if c.grabacion.borrow().is_some() {
        parar();
        return;
    }
    if c.eligiendo.get() {
        return;
    }
    c.eligiendo.set(true);

    enum Msg {
        Empezo(i32),
        Fin(PathBuf, bool, String),
        Nada,
        Fallo(String),
    }
    let (tx, rx) = async_channel::unbounded::<Msg>();
    let audio = crate::ajustes::actual().grabar_audio;
    std::thread::spawn(move || {
        // ¿Qué se graba?
        let donde: Vec<String> = if zona {
            match Command::new("slurp").args(["-d"]).stderr(Stdio::null()).output() {
                Ok(o) if o.status.success() => {
                    let g = String::from_utf8_lossy(&o.stdout).trim().to_string();
                    vec!["-g".into(), g]
                }
                // Escape o clic fuera: no se graba nada.
                Ok(_) => {
                    let _ = tx.send_blocking(Msg::Nada);
                    return;
                }
                Err(e) => {
                    let _ = tx.send_blocking(Msg::Fallo(format!("No pude abrir slurp: {e}")));
                    return;
                }
            }
        } else {
            match pantalla_con_foco() {
                Some(nombre) => vec!["-o".into(), nombre],
                None => vec![],
            }
        };
        let dir = carpeta_videos();
        let _ = std::fs::create_dir_all(&dir);
        let nombre = glib::DateTime::now_local()
            .and_then(|t| t.format("%Y-%m-%d %H-%M-%S"))
            .map(|s| s.to_string())
            .unwrap_or_else(|_| "grabacion".into());
        let ruta = dir.join(format!("{nombre}.mp4"));

        let mut orden = Command::new("wf-recorder");
        orden.args(&donde);
        orden.arg("-f").arg(&ruta);
        // x264 rápido: graba fluido sin depender del codificador de la GPU.
        orden.args(["-c", "libx264", "-p", "preset=veryfast", "-p", "crf=23", "-x", "yuv420p"]);
        match audio.as_str() {
            "equipo" => match salida_de_sonido() {
                Some(s) => {
                    orden.arg(format!("--audio={s}.monitor"));
                }
                None => {
                    orden.arg("--audio");
                }
            },
            "micro" => {
                orden.arg("--audio");
            }
            _ => {}
        }
        let registro = glib::user_cache_dir().join("lumen").join("grabar.log");
        let _ = std::fs::create_dir_all(registro.parent().unwrap());
        let err = std::fs::File::create(&registro).map(Stdio::from).unwrap_or(Stdio::null());
        orden.stdin(Stdio::null()).stdout(Stdio::null()).stderr(err);
        // Si la interfaz muere grabando, wf-recorder no debe seguir sin
        // indicador hasta llenar el disco: recibe SIGINT (cierra bien el
        // vídeo). La señal la dispara la muerte de este hilo, que vive
        // esperando a wf-recorder (el `wait` de abajo).
        let padre = unsafe { libc::getpid() };
        unsafe {
            std::os::unix::process::CommandExt::pre_exec(&mut orden, move || {
                libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGINT);
                if libc::getppid() != padre {
                    libc::raise(libc::SIGINT);
                }
                Ok(())
            });
        }
        let mut hijo = match orden.spawn() {
            Ok(h) => h,
            Err(e) => {
                let _ = tx.send_blocking(Msg::Fallo(format!("No pude abrir wf-recorder: {e}")));
                return;
            }
        };
        let _ = tx.send_blocking(Msg::Empezo(hijo.id() as i32));
        let ok = hijo.wait().map(|s| s.success()).unwrap_or(false);
        let log = std::fs::read_to_string(&registro).unwrap_or_default();
        let ultimas: Vec<&str> = log.lines().filter(|l| !l.trim().is_empty()).collect();
        let cola = ultimas[ultimas.len().saturating_sub(2)..].join("\n");
        let _ = tx.send_blocking(Msg::Fin(ruta, ok, cola));
    });

    glib::spawn_future_local(async move {
        while let Ok(m) = rx.recv().await {
            let Some(c) = yo() else { return };
            match m {
                Msg::Nada => c.eligiendo.set(false),
                Msg::Fallo(e) => {
                    c.eligiendo.set(false);
                    aviso_error(&c, &e);
                }
                Msg::Empezo(pid) => {
                    c.eligiendo.set(false);
                    *c.grabacion.borrow_mut() = Some(Grabacion {
                        pid,
                        desde: Instant::now(),
                    });
                    c.estado.emitir(&Some(0));
                }
                Msg::Fin(ruta, ok, cola) => {
                    let duro = c.grabacion.borrow().as_ref().map(|g| g.desde.elapsed().as_secs()).unwrap_or(0);
                    *c.grabacion.borrow_mut() = None;
                    c.estado.emitir(&None);
                    terminada(&c, &ruta, ok, duro, &cola);
                }
            }
        }
    });
}

pub fn parar() {
    let Some(c) = yo() else { return };
    if let Some(g) = c.grabacion.borrow().as_ref() {
        // SIGINT: wf-recorder termina de escribir el vídeo y sale.
        unsafe {
            libc::kill(g.pid, libc::SIGINT);
        }
    }
}

fn terminada(c: &Rc<Captura>, ruta: &Path, ok: bool, segundos: u64, cola: &str) {
    let pesa = std::fs::metadata(ruta).map(|m| m.len()).unwrap_or(0);
    if pesa == 0 {
        let _ = std::fs::remove_file(ruta);
        let texto = if cola.is_empty() { "wf-recorder se cerró sin grabar nada.".to_string() } else { cola.to_string() };
        aviso_error(c, &texto);
        return;
    }
    let nombre = ruta.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
    let cuerpo = format!("{nombre} · {} · {}", tiempo(segundos), glib::format_size(pesa));
    let titulo = if ok { "Grabación guardada" } else { "Grabación guardada (con avisos)" };
    let r = ruta.to_string_lossy().to_string();
    c.avisos.avisar(
        Nuevo {
            app: "Capturas",
            icono: "camera-video-symbolic",
            titulo,
            cuerpo: &cuerpo,
            botones: &[("default", ""), ("abrir", "Abrir"), ("carpeta", "Carpeta")],
            pasajero: false,
            urgente: false,
            caduca: -1,
        },
        Some(Rc::new(move |clave: &str| match clave {
            "carpeta" => abrir_carpeta(&r),
            _ => {
                let ctx = crate::grupos::contexto();
                let _ = gio::AppInfo::launch_default_for_uri(&gio::File::for_path(&r).uri(), ctx.as_ref());
            }
        })),
    );
}

fn aviso_error(c: &Rc<Captura>, texto: &str) {
    c.avisos.avisar(
        Nuevo {
            app: "Capturas",
            icono: "dialog-error-symbolic",
            titulo: "No se pudo grabar",
            cuerpo: texto,
            botones: &[],
            pasajero: false,
            urgente: false,
            caduca: -1,
        },
        None,
    );
}

/// Nombre de la pantalla con el foco, según niri.
fn pantalla_con_foco() -> Option<String> {
    let mut s = niri_ipc::socket::Socket::connect().ok()?;
    match s.send(niri_ipc::Request::FocusedOutput).ok()? {
        Ok(niri_ipc::Response::FocusedOutput(Some(o))) => Some(o.name),
        _ => None,
    }
}

/// La salida de sonido predeterminada (su «.monitor» es lo que suena).
fn salida_de_sonido() -> Option<String> {
    let o = Command::new("pactl").arg("get-default-sink").output().ok()?;
    let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
    (!s.is_empty()).then_some(s)
}

// ── Piezas para la barra y el centro de control ─────────────────────────────

/// Punto rojo con el tiempo de grabación; un clic la para. Solo se ve mientras
/// se graba.
pub fn indicador() -> gtk::Button {
    let b = gtk::Button::new();
    b.add_css_class("plano");
    b.add_css_class("grabando");
    b.set_valign(gtk::Align::Center);
    b.set_tooltip_text(Some("Parar la grabación"));
    let fila = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let punto = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    punto.add_css_class("grabando-punto");
    punto.set_valign(gtk::Align::Center);
    let t = gtk::Label::new(None);
    t.add_css_class("cifra");
    fila.append(&punto);
    fila.append(&t);
    b.set_child(Some(&fila));
    b.set_visible(false);
    b.connect_clicked(|_| parar());
    oir({
        let b = b.downgrade();
        move |e| {
            if let Some(b) = b.upgrade() {
                b.set_visible(e.is_some());
                if let Some(s) = e {
                    t.set_text(&tiempo(*s));
                }
            }
        }
    });
    b
}

/// Página «Capturas» del centro de control. `cerrar` esconde el panel antes
/// de capturar.
pub fn pagina(volver: impl Fn() + 'static, cerrar: impl Fn() + Clone + 'static) -> crate::redes::Pagina {
    let piezas = crate::redes::armazon("Capturas", volver, None);
    let lista = piezas.lista.clone();
    let poner = |icono: &str, texto: &str, detalle: &str, f: Box<dyn Fn()>| {
        let fila = crate::redes::fila(icono, texto, detalle, false);
        let cerrar = cerrar.clone();
        fila.connect_clicked(move |_| {
            cerrar();
            f();
        });
        lista.append(&fila);
    };
    poner("selection-mode-symbolic", "Zona", "Impr", Box::new(|| capturar("zona", 0)));
    poner("video-display-symbolic", "Pantalla", "Ctrl+Impr", Box::new(|| capturar("pantalla", 0)));
    poner("window-new-symbolic", "Ventana", "Alt+Impr", Box::new(|| capturar("ventana", 0)));
    poner("alarm-symbolic", "Pantalla en 5 segundos", "", Box::new(|| capturar("pantalla", 5)));
    poner("camera-video-symbolic", "Grabar la pantalla", "Mayús+Impr", Box::new(|| alternar_grabacion(false)));
    poner("camera-video-symbolic", "Grabar una zona", "Ctrl+Mayús+Impr", Box::new(|| alternar_grabacion(true)));

    // Sonido de las grabaciones.
    let sonido = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    sonido.add_css_class("opciones");
    sonido.set_margin_start(4);
    sonido.set_margin_end(4);
    sonido.set_homogeneous(true);
    let opciones = [("no", "Sin sonido"), ("equipo", "Sonido del equipo"), ("micro", "Micrófono")];
    let mut grupo: Option<gtk::ToggleButton> = None;
    let botones: Vec<(String, gtk::ToggleButton)> = opciones
        .iter()
        .map(|(clave, texto)| {
            let b = gtk::ToggleButton::with_label(texto);
            if let Some(g) = &grupo {
                b.set_group(Some(g));
            } else {
                grupo = Some(b.clone());
            }
            let clave = clave.to_string();
            b.connect_toggled({
                let clave = clave.clone();
                move |b| {
                    if b.is_active() && crate::ajustes::actual().grabar_audio != clave {
                        crate::ajustes::modificar(|a| a.grabar_audio = clave.clone());
                    }
                }
            });
            sonido.append(&b);
            (clave, b)
        })
        .collect();
    let rotulo = gtk::Label::new(Some("Sonido de las grabaciones"));
    rotulo.add_css_class("tenue");
    rotulo.set_halign(gtk::Align::Start);
    rotulo.set_margin_start(6);
    rotulo.set_margin_top(4);
    let estado = piezas.estado.clone();
    piezas.caja.remove(&estado);
    piezas.caja.append(&rotulo);
    piezas.caja.append(&sonido);
    piezas.caja.append(&estado);
    piezas.estado.set_text("Las capturas van a Imágenes/Capturas y las grabaciones a Vídeos/Grabaciones.");

    let cargar = Rc::new(move || {
        let a = crate::ajustes::actual();
        for (clave, b) in &botones {
            if *clave == a.grabar_audio {
                b.set_active(true);
            }
        }
    });
    crate::redes::Pagina {
        caja: piezas.caja,
        cargar,
    }
}
