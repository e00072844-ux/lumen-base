//! LUMEN — interfaz de escritorio para niri.
//!
//! `lumen`            arranca la interfaz (barra, fondo, paneles, avisos).
//! `lumen vigilar`    la arranca y la vuelve a arrancar si se cae (lo usa niri).
//! `lumen msg <cmd>`  envía una orden a la interfaz en marcha.

mod accesos;
mod anotar;
mod bandeja;
mod biacodigo;
mod ajustes;
mod ajustes_pantalla;
mod ajustes_red;
mod ajustes_ui;
mod atajos;
mod analizador;
mod archivos;
mod archivos_ops;
mod barra;
mod bluetooth;
mod calculo;
mod captura;
mod bloqueo;
mod centro;
mod clip;
mod clip_datos;
mod distro;
mod dialogo;
mod documento;
mod disco;
mod disco_motor;
mod dock;
mod emojis;
mod fondo;
mod fondos;
mod grupos;
mod huella;
mod lanzador;
mod medir;
mod menu;
mod musica;
mod niri;
mod niri_conf;
mod notif;
mod osd;
mod pam;
mod permiso;
mod panel;
mod pulso;
mod pulso_datos;
mod recetas;
mod recursos;
mod redes;
mod reposo;
mod rotulos;
mod saludo;
mod sesion;
mod sistema;
mod terminal;
mod texto;
mod visor;
mod vista;
mod usb_avisos;
mod vigilante;

use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::io::{Read, Write};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::rc::Rc;

const AYUDA: &str = "\
lumen                 arranca la interfaz
lumen msg <orden>     envía una orden
lumen ajustes [PÁGINA]   preferencias (red, pantalla, vista, apariencia, barra, accesos, dock, ventanas, entrada, sonido, energia)
lumen terminal [-d CARPETA] [-e ORDEN…]   terminal
lumen texto [ARCHIVO…]                    editor de texto
lumen biacodigo [CARPETA|ARCHIVO…]        editor de proyectos (código, git, terminal, tareas)
lumen archivos [CARPETA]                  gestor de archivos
lumen visor [ARCHIVO…]                    visor de imágenes y PDF
lumen pulso [resumen|procesos|red]        monitor del sistema
lumen disco                               discos y particiones
lumen anotar ARCHIVO                      anotar una imagen (flechas, recuadros, texto, pixelar, recortar)
lumen saludo          pantalla de inicio de sesión (la lanza greetd)";

const AYUDA_ORDENES: &str = "\
órdenes:
  lanzador | centro | sesion | calendario | fondos     abre o cierra un panel
  fondo-recargar                                       vuelve a leer el fondo elegido
  portapapeles                                         historial de lo copiado
  emojis                                               selector de emojis
  captura | captura-pantalla | captura-ventana         captura de pantalla (zona, pantalla, ventana)
  grabar | grabar-zona                                 empieza o para una grabación de pantalla
  dock                                                 fija el dock a la vista o lo deja esconderse
  volumen-subir | volumen-bajar | volumen-mudo | micro-mudo
  brillo-subir | brillo-bajar
  tono | tono-frio | tono-neutro | tono-calido          tono de la pantalla (tono: pasa al siguiente)
  media-alternar | media-siguiente | media-anterior
  bloquear | no-molestar | ajustes | recargar | reiniciar | salir";

/// La ayuda de `lumen` sin argumentos.
fn ayuda() -> String {
    let mut a = AYUDA.to_string();
    a.push_str("\n\n");
    a.push_str(AYUDA_ORDENES);
    a
}

fn ruta_socket() -> PathBuf {
    let base = std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| "/tmp".into());
    let pantalla = std::env::var("WAYLAND_DISPLAY").unwrap_or_else(|_| "wayland-0".into());
    PathBuf::from(base).join(format!("lumen-{pantalla}.sock"))
}

/// Lista de oyentes: quien cambia un dato avisa a todos los que lo pintan.
pub struct Difusor<T>(RefCell<Vec<Box<dyn Fn(&T)>>>);

impl<T> Difusor<T> {
    pub fn nuevo() -> Rc<Self> {
        Rc::new(Self(RefCell::new(Vec::new())))
    }
    pub fn oir(&self, f: impl Fn(&T) + 'static) {
        self.0.borrow_mut().push(Box::new(f));
    }
    pub fn emitir(&self, v: &T) {
        for f in self.0.borrow().iter() {
            f(v);
        }
    }
}

fn main() -> glib::ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    medir::preparar();
    match args.first().map(String::as_str) {
        None => {
            // Una sola interfaz por sesión: una segunda se quedaría con el socket
            // de órdenes y, al cerrarse, dejaría sin atajos ni bloqueo a la buena.
            if UnixStream::connect(ruta_socket()).is_ok() {
                eprintln!("lumen: ya hay una interfaz en marcha en esta sesión (para reiniciarla: lumen msg reiniciar)");
                return glib::ExitCode::FAILURE;
            }
        }
        Some("vigilar") => return vigilante::ejecutar(),
        Some("msg") if args.len() == 2 => return enviar(&args[1]),
        Some("saludo") => return saludo::ejecutar(),
        // Interna: la lanza el bloqueo para esperar la huella (ver huella.rs).
        Some(huella::ORDEN) => return huella::ayudante(&args[1..]),
        Some("ajustes") => return ajustes_ui::ejecutar(&args[1..]),
        // Escribe ~/.config/lumen/ajustes.kdl (lo usa el instalador).
        Some("niri-conf") => {
            niri_conf::escribir(&ajustes::actual());
            return glib::ExitCode::SUCCESS;
        }
        Some("terminal") => return terminal::ejecutar(&args[1..]),
        Some("archivos") => return archivos::ejecutar(&args[1..]),
        Some("texto") => return texto::ejecutar(&args[1..]),
        Some("biacodigo") => return biacodigo::ejecutar(&args[1..]),
        Some("visor") => return visor::ejecutar(&args[1..]),
        Some("pulso") => return pulso::ejecutar(&args[1..]),
        Some("disco") => return disco::ejecutar(&args[1..]),
        Some("anotar") => return anotar::ejecutar(&args[1..]),
        _ => {
            println!("{}", ayuda());
            return glib::ExitCode::SUCCESS;
        }
    }

    let app = gtk::Application::builder()
        .application_id("dev.lumen.Interfaz")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(montar);
    let salida = app.run_with_args::<&str>(&[]);
    if REINICIO.with(|r| r.get()) {
        return glib::ExitCode::from(vigilante::REINICIAR as u8);
    }
    salida
}

thread_local! {
    /// `lumen msg reiniciar`: al salir se devuelve el código que relanza el vigilante.
    static REINICIO: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// Lanza otro modo de este mismo programa (`ajustes`, `terminal`, `archivos`…).
pub fn abrir_modo(args: &[&str]) {
    let Ok(yo) = std::env::current_exe() else { return };
    // Si el programa se actualizó estando en marcha, Linux añade « (deleted)»
    // a la ruta; el archivo nuevo está en la ruta sin ese añadido.
    let yo = yo.to_string_lossy().trim_end_matches(" (deleted)").to_string();
    match std::process::Command::new(yo).args(args).spawn() {
        // Se espera en un hilo para no dejar el proceso como zombi al terminar.
        Ok(mut hijo) => {
            grupos::mover(hijo.id(), &format!("lumen-{}", args.first().copied().unwrap_or("modo")));
            std::thread::spawn(move || {
                let _ = hijo.wait();
            });
        }
        Err(e) => eprintln!("lumen: no pude abrir «{}»: {e}", args.join(" ")),
    }
}

pub fn abrir_ajustes() {
    abrir_modo(&["ajustes"]);
}

/// Manda una orden a la interfaz en marcha; `false` si no hay ninguna.
pub fn orden(texto: &str) -> bool {
    UnixStream::connect(ruta_socket())
        .and_then(|mut s| s.write_all(texto.as_bytes()))
        .is_ok()
}

fn enviar(orden: &str) -> glib::ExitCode {
    match UnixStream::connect(ruta_socket()) {
        Ok(mut s) => {
            let _ = s.write_all(orden.as_bytes());
            if orden == "bloquear" {
                // Se espera a que el bloqueo esté puesto de verdad: swayidle
                // (before-sleep) no suelta la suspensión hasta que volvemos.
                let _ = s.shutdown(std::net::Shutdown::Write);
                let _ = s.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut resp = String::new();
                let _ = s.take(64).read_to_string(&mut resp);
                if resp.trim() != "ok" {
                    eprintln!("lumen: el bloqueo no confirmó a tiempo");
                    return glib::ExitCode::FAILURE;
                }
            }
            glib::ExitCode::SUCCESS
        }
        Err(_) => {
            eprintln!("lumen no está en marcha");
            glib::ExitCode::FAILURE
        }
    }
}

fn montar(app: &gtk::Application) {
    // La interfaz vive aunque no haya ninguna ventana visible.
    std::mem::forget(app.hold());

    let pantalla = estilo();
    // El archivo de niri se pone al día con los ajustes (o se crea la primera vez).
    niri_conf::escribir(&ajustes::actual());
    // Las demás apps (GTK, Qt, Flatpak) siguen el estilo y el acento de Lumen.
    ajustes::oir(ajustes::sincronizar_apps);
    reposo::montar();
    vista::montar();

    let sis = Difusor::<sistema::Sis>::nuevo();
    let ventanas = Difusor::<niri::Estado>::nuevo();

    bloqueo::montar(app);
    // Si la interfaz anterior se cayó con la pantalla bloqueada, se vuelve a bloquear.
    bloqueo::retomar();
    permiso::montar(app);
    let lanzador = lanzador::Lanzador::nuevo(app);
    let sesion = sesion::Sesion::nuevo(app);
    let avisos = notif::Avisos::nuevo(app);
    usb_avisos::montar(&avisos);
    captura::montar(&avisos);
    let selector = fondos::Fondos::nuevo(app);
    let centro = centro::Centro::nuevo(app, &sis, &avisos, &sesion, &selector);
    let osd = osd::Osd::nuevo(app);
    let portapapeles = clip::Clip::nuevo(app);
    let emojis = emojis::Emojis::nuevo(app);
    let abrir = {
        let (l, c, s) = (lanzador.clone(), centro.clone(), sesion.clone());
        move |que: &str| match que {
            "lanzador" => l.alternar(),
            "centro" => c.alternar(),
            "sesion" => s.alternar(),
            _ => {}
        }
    };

    let dock = dock::Dock::nuevo(app, &ventanas, abrir.clone());

    // Una barra y un fondo por monitor; se ajustan al conectar o quitar pantallas.
    type Puesto = (gdk::Monitor, Rc<barra::Barra>, gtk::ApplicationWindow);
    let puestos: Rc<RefCell<Vec<Puesto>>> = Rc::default();
    let bandeja = bandeja::Bandeja::nuevo();
    let monitores = pantalla.monitors();
    let repartir = {
        let (app, sis, ventanas, avisos, puestos, monitores) = (
            app.clone(),
            sis.clone(),
            ventanas.clone(),
            avisos.clone(),
            puestos.clone(),
            monitores.clone(),
        );
        move || {
            let actuales: Vec<gdk::Monitor> = (0..monitores.n_items())
                .filter_map(|i| monitores.item(i).and_downcast::<gdk::Monitor>())
                .collect();
            let mut puestos = puestos.borrow_mut();
            puestos.retain(|(monitor, barra, fondo)| {
                let sigue = actuales.contains(monitor);
                if !sigue {
                    barra.cerrar();
                    fondo::desmontar(fondo);
                }
                sigue
            });
            for monitor in actuales {
                if puestos.iter().any(|(m, _, _)| *m == monitor) {
                    continue;
                }
                let fondo = fondo::montar(&app, &monitor);
                let barra =
                    barra::Barra::nuevo(&app, &monitor, &sis, &ventanas, &avisos, &bandeja, abrir.clone());
                puestos.push((monitor, barra, fondo));
            }
        }
    };
    repartir();
    monitores.connect_items_changed(move |_, _, _, _| repartir());

    // Estado de niri (escritorios y ventanas).
    let rx = niri::escuchar();
    glib::spawn_future_local({
        let ventanas = ventanas.clone();
        async move {
            let mut estado = niri::Estado::default();
            let aplicar = |estado: &mut niri::Estado, ev: niri_ipc::Event| {
                if let niri_ipc::Event::ScreenshotCaptured { path } = &ev {
                    captura::capturada(path.as_deref());
                }
                niri::aplicar(estado, ev);
            };
            while let Ok(ev) = rx.recv().await {
                aplicar(&mut estado, ev);
                // Varios eventos seguidos se pintan una sola vez.
                while let Ok(ev) = rx.try_recv() {
                    aplicar(&mut estado, ev);
                }
                ventanas.emitir(&estado);
            }
        }
    });

    // Estado del equipo (volumen, brillo, batería, red).
    let rx = sistema::vigilar();
    glib::spawn_future_local({
        let (sis, osd, centro) = (sis.clone(), osd.clone(), centro.clone());
        async move {
            let mut antes: Option<sistema::Sis> = None;
            while let Ok(s) = rx.recv().await {
                if let Some(a) = &antes
                    && !centro.visible()
                {
                    if a.vol != s.vol || a.mudo != s.mudo {
                        osd.mostrar(sistema::icono_volumen(&s), s.vol);
                    } else if a.brillo != s.brillo {
                        osd.mostrar("display-brightness-symbolic", s.brillo);
                    }
                }
                sis.emitir(&s);
                antes = Some(s);
            }
        }
    });

    // Órdenes por socket (`lumen msg ...`).
    let ruta = ruta_socket();
    let _ = std::fs::remove_file(&ruta);
    let (tx, rx) = async_channel::unbounded::<(String, UnixStream)>();
    match UnixListener::bind(&ruta) {
        Ok(oyente) => {
            // Al salir se borra el socket (solo si sigue siendo el nuestro).
            use std::os::unix::fs::MetadataExt;
            let inodo = std::fs::metadata(&ruta).map(|m| m.ino()).ok();
            let r = ruta.clone();
            app.connect_shutdown(move |_| {
                if std::fs::metadata(&r).map(|m| m.ino()).ok() == inodo {
                    let _ = std::fs::remove_file(&r);
                }
            });
            std::thread::spawn(move || {
                for con in oyente.incoming().flatten() {
                    // Un cliente que conecta y no cierra no debe bloquear las demás órdenes.
                    let _ = con.set_read_timeout(Some(std::time::Duration::from_secs(2)));
                    let mut txt = String::new();
                    if (&con).take(256).read_to_string(&mut txt).is_ok() {
                        // La conexión viaja con la orden: «bloquear» contesta por ella.
                        let _ = tx.send_blocking((txt.trim().to_string(), con));
                    }
                }
            });
        }
        Err(e) => eprintln!("lumen: no pude abrir {}: {e}", ruta.display()),
    }
    let app = app.clone();
    glib::spawn_future_local(async move {
        while let Ok((orden, con)) = rx.recv().await {
            match orden.as_str() {
                "lanzador" => lanzador.alternar(),
                "centro" => centro.alternar(),
                "sesion" => sesion.alternar(),
                "calendario" => {
                    if let Some((_, barra, _)) = puestos.borrow().first() {
                        barra.calendario();
                    }
                }
                "fondos" => selector.alternar(),
                "fondo-recargar" => fondo::repintar(),
                "portapapeles" => portapapeles.alternar(),
                "emojis" => emojis.alternar(),
                "dock" => dock.alternar(),
                "captura" => captura::capturar("zona", 0),
                "captura-pantalla" => captura::capturar("pantalla", 0),
                "captura-ventana" => captura::capturar("ventana", 0),
                "grabar" => captura::alternar_grabacion(false),
                "grabar-zona" => captura::alternar_grabacion(true),
                "volumen-subir" => sistema::volumen_paso(5),
                "volumen-bajar" => sistema::volumen_paso(-5),
                "volumen-mudo" => sistema::volumen_mudo(),
                "micro-mudo" => sistema::micro_mudo(),
                "brillo-subir" => sistema::brillo_paso(5),
                "brillo-bajar" => sistema::brillo_paso(-5),
                "media-alternar" => sistema::media("play-pause"),
                "media-siguiente" => sistema::media("next"),
                "media-anterior" => sistema::media("previous"),
                "bloquear" => bloqueo::bloquear_y_avisar(con),
                "no-molestar" => avisos.alternar_silencio(),
                "no-molestar-si" => avisos.poner_silencio(true),
                "no-molestar-no" => avisos.poner_silencio(false),
                "ajustes" => abrir_ajustes(),
                "recargar" => ajustes::recargar(),
                "tono" => vista::siguiente_tono(),
                t if t.starts_with("tono-") => vista::poner_tono(&t[5..]),
                "salir" => app.quit(),
                "reiniciar" => {
                    REINICIO.with(|r| r.set(true));
                    app.quit();
                }
                otra => eprintln!("lumen: orden desconocida «{otra}»"),
            }
        }
    });
}

/// Carga la hoja de estilos y fija los ajustes de GTK propios de LUMEN.
pub fn estilo() -> gdk::Display {
    let pantalla = gdk::Display::default().expect("sin pantalla Wayland");
    // La hoja de estilos se carga (y se recarga al cambiar el acento) aquí.
    ajustes::oir(ajustes::aplicar_estilo);
    if let Some(aj) = gtk::Settings::default() {
        aj.set_gtk_theme_name(Some("Default"));
        aj.set_gtk_icon_theme_name(Some("Adwaita"));
        // Un clic en el carril de un deslizador lleva el tirador allí.
        aj.set_gtk_primary_button_warps_slider(true);
    }
    pantalla
}
