//! Motor de la terminal nueva: el programa en su PTY y el estado de la
//! pantalla (`alacritty_terminal`, escrito en Rust).
//!
//! La lectura va en un hilo propio: lee del PTY, lo pasa por el intérprete y
//! avisa a la interfaz de que hay cambios (un solo aviso hasta que dibuje).
//! La escritura va en otro hilo para que pegar mucho texto no congele nada.
//! Leer nosotros, en vez de usar el bucle de alacritty, deja sitio para lo
//! que viene después: marcar dónde empieza y acaba cada orden (los bloques).

use super::marcas::{Escaner, Evento, Marca, Ordenes};
use alacritty_terminal::event::{Event, EventListener, OnResize, WindowSize};
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::{ClipboardType, Config, Term};
use alacritty_terminal::tty::{self, Options, Pty, Shell};
use alacritty_terminal::vte::ansi::{Processor, Rgb};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::time::Instant;

/// Líneas de historial que se guardan.
pub const LINEAS: usize = 20_000;

type Formato<T> = Arc<dyn Fn(T) -> String + Sync + Send + 'static>;

/// Lo que el motor le cuenta a la interfaz.
pub enum Aviso {
    /// Hay contenido nuevo que dibujar.
    Cambio,
    /// El programa cambió el título (o lo quitó).
    Titulo(Option<String>),
    /// Respuesta que el intérprete quiere mandar al programa.
    Escribir(String),
    /// OSC 52: el programa quiere copiar algo (`true` = selección primaria).
    Copiar(bool, String),
    /// El programa pregunta por un color de la paleta.
    PedirColor(usize, Formato<Rgb>),
    /// El programa pregunta el tamaño en píxeles.
    PedirTamano(Formato<WindowSize>),
    Campana,
    /// Una orden del shell empezó o terminó (integración con el shell).
    Orden(Evento),
    /// El programa terminó.
    Fin,
}

#[derive(Clone)]
pub struct Oyente(async_channel::Sender<Aviso>);

impl EventListener for Oyente {
    fn send_event(&self, e: Event) {
        let aviso = match e {
            Event::Title(t) => Aviso::Titulo(Some(t)),
            Event::ResetTitle => Aviso::Titulo(None),
            Event::PtyWrite(t) => Aviso::Escribir(t),
            Event::ClipboardStore(tipo, t) => Aviso::Copiar(matches!(tipo, ClipboardType::Selection), t),
            Event::ColorRequest(i, f) => Aviso::PedirColor(i, f),
            Event::TextAreaSizeRequest(f) => Aviso::PedirTamano(f),
            Event::Bell => Aviso::Campana,
            _ => return,
        };
        let _ = self.0.try_send(aviso);
    }
}

/// Tamaño de la rejilla en celdas, y de cada celda en píxeles.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Tamano {
    pub columnas: usize,
    pub filas: usize,
    pub ancho_celda: f64,
    pub alto_celda: f64,
}

impl Dimensions for Tamano {
    fn total_lines(&self) -> usize {
        self.filas
    }
    fn screen_lines(&self) -> usize {
        self.filas
    }
    fn columns(&self) -> usize {
        self.columnas
    }
}

impl Tamano {
    pub fn ventana(&self) -> WindowSize {
        WindowSize {
            num_lines: self.filas as u16,
            num_cols: self.columnas as u16,
            cell_width: self.ancho_celda.round() as u16,
            cell_height: self.alto_celda.round() as u16,
        }
    }
}

pub struct Motor {
    pub term: Arc<FairMutex<Term<Oyente>>>,
    /// Las órdenes del shell (se toca siempre después de `term`, nunca antes).
    pub ordenes: Arc<Mutex<Ordenes>>,
    /// Siempre `Some` salvo al soltarlo (ver `Drop`).
    pty: RefCell<Option<Pty>>,
    escritor: mpsc::Sender<Vec<u8>>,
    pendiente: Arc<AtomicBool>,
    pub pid: i32,
}

/// Un descriptor que se pone «listo» cuando `pid` termina (pidfd).
fn aviso_de_fin(pid: i32) -> Option<OwnedFd> {
    if pid <= 0 {
        return None;
    }
    let fd = unsafe { libc::syscall(libc::SYS_pidfd_open, pid, 0) } as i32;
    (fd >= 0).then(|| unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Espera datos en el PTY (`fd`) o el fin del shell (`fin`).
/// Devuelve (el PTY tiene algo, el shell terminó); los dos `false`: se agotó el tiempo.
fn esperar_lectura(fd: i32, fin: Option<i32>, ms: i32) -> io::Result<(bool, bool)> {
    let mut p = [
        libc::pollfd { fd, events: libc::POLLIN, revents: 0 },
        // Con -1, poll no lo mira.
        libc::pollfd { fd: fin.unwrap_or(-1), events: libc::POLLIN, revents: 0 },
    ];
    loop {
        let r = unsafe { libc::poll(p.as_mut_ptr(), 2, ms) };
        if r >= 0 {
            return Ok((p[0].revents != 0, p[1].revents != 0));
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

/// Lee lo que haya en el PTY y lo pasa al intérprete, apuntando las marcas
/// del shell. `Ok(false)`: no había nada; `Err`: el PTY se cerró.
fn leer_y_pasar(
    lector: &mut std::fs::File,
    buf: &mut [u8],
    parser: &mut Processor,
    escaner: &mut Escaner,
    term: &FairMutex<Term<Oyente>>,
    ordenes: &Mutex<Ordenes>,
    tx: &async_channel::Sender<Aviso>,
    pid: i32,
) -> io::Result<bool> {
    let n = match lector.read(buf) {
        Ok(0) => return Err(io::ErrorKind::UnexpectedEof.into()),
        Ok(n) => n,
        Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => return Ok(false),
        // EIO: ya nadie tiene abierta la terminal (el programa terminó).
        Err(e) => return Err(e),
    };
    let datos = &buf[..n];
    let marcas = escaner.pasar(datos);
    let mut t = term.lock();
    if marcas.is_empty() {
        parser.advance(&mut *t, datos);
    } else {
        // Hasta cada marca, y apuntarla donde quedó el cursor.
        let mut ini = 0;
        for (fin, marca) in marcas {
            parser.advance(&mut *t, &datos[ini..fin]);
            ini = fin;
            let de_prompt = matches!(marca, Marca::Prompt | Marca::Entrada);
            let evento = ordenes.lock().map(|mut o| o.registrar(&*t, marca)).ok().flatten();
            if de_prompt {
                // Mientras el prompt espera, el shell está quieto en la carpeta
                // donde se escribirá la orden (al empezar ya sería tarde: un
                // `cd` rápido ya se habría movido cuando esto se lee). Si delante
                // hay otro programa (ssh), el prompt es de otro shell: no vale.
                let s = super::situacion::de(pid);
                let carpeta = if s.programa.is_none() { s.carpeta } else { None };
                if let Ok(mut o) = ordenes.lock() {
                    o.apuntar_carpeta(carpeta);
                }
            }
            if let Some(e) = evento {
                let _ = tx.try_send(Aviso::Orden(e));
            }
        }
        parser.advance(&mut *t, &datos[ini..]);
    }
    Ok(true)
}

/// Lo que se sigue leyendo tras irse el shell (lo último que escribió).
const ULTIMA_LECTURA: std::time::Duration = std::time::Duration::from_millis(100);

/// Espera a que el descriptor esté listo; `false` si se agotó el tiempo.
fn esperar(fd: i32, eventos: i16, ms: i32) -> io::Result<bool> {
    let mut p = libc::pollfd { fd, events: eventos, revents: 0 };
    loop {
        let r = unsafe { libc::poll(&mut p, 1, ms) };
        if r >= 0 {
            return Ok(r > 0);
        }
        let e = io::Error::last_os_error();
        if e.kind() != io::ErrorKind::Interrupted {
            return Err(e);
        }
    }
}

impl Motor {
    /// Arranca `orden` (o el shell si va vacía) en `carpeta`, con las
    /// variables de `entorno` además de las de siempre.
    pub fn nuevo(
        orden: &[String],
        carpeta: Option<&str>,
        tam: Tamano,
        entorno: &[(&str, &str)],
    ) -> io::Result<(Motor, async_channel::Receiver<Aviso>)> {
        let (tx, rx) = async_channel::unbounded();
        let oyente = Oyente(tx.clone());
        let config = Config {
            scrolling_history: LINEAS,
            ..Config::default()
        };
        let term = Arc::new(FairMutex::new(Term::new(config, &tam, oyente)));

        let mut env = HashMap::new();
        env.insert("TERM".into(), "xterm-256color".into());
        env.insert("COLORTERM".into(), "truecolor".into());
        env.insert("TERM_PROGRAM".into(), "lumen".into());
        for (k, v) in entorno {
            env.insert((*k).into(), (*v).into());
        }
        let shell = orden.split_first().map(|(p, args)| Shell::new(p.clone(), args.to_vec()));
        let opciones = Options {
            shell,
            working_directory: carpeta.map(Into::into),
            drain_on_exit: false,
            env,
        };
        let pty = tty::new(&opciones, tam.ventana(), 0)?;
        let pid = pty.child().id() as i32;
        en_su_grupo(pid);
        let pendiente = Arc::new(AtomicBool::new(false));
        let ordenes: Arc<Mutex<Ordenes>> = Arc::default();

        // ── Lectura ──
        let mut lector = pty.file().try_clone()?;
        let fd = lector.as_raw_fd();
        // El fin del shell se mira aparte: si dejó algo de fondo (`programa &`
        // y luego `exit`), ese programa sigue con la terminal abierta y el PTY
        // no se cierra; antes el panel se quedaba muerto, sin prompt, hasta
        // que ese programa terminaba (2026-11-25).
        let fin_shell = aviso_de_fin(pid);
        {
            let term = term.clone();
            let pendiente = pendiente.clone();
            let ordenes = ordenes.clone();
            let tx = tx.clone();
            std::thread::Builder::new().name("lumen-pty-lee".into()).spawn(move || {
                let avisar = || {
                    if !pendiente.swap(true, Ordering::AcqRel) {
                        let _ = tx.try_send(Aviso::Cambio);
                    }
                };
                let mut parser: Processor = Processor::new();
                let mut escaner = Escaner::default();
                let mut buf = vec![0u8; 1 << 16];
                let fd_fin = fin_shell.as_ref().map(|f| f.as_raw_fd());
                loop {
                    // Una actualización «sincronizada» (modo 2026) a medias se
                    // da por terminada si el programa tarda demasiado.
                    let espera = parser
                        .sync_timeout()
                        .sync_timeout()
                        .map_or(-1, |t| t.saturating_duration_since(Instant::now()).as_millis() as i32);
                    let (datos, termino) = match esperar_lectura(fd, fd_fin, espera) {
                        Ok(x) => x,
                        Err(_) => break,
                    };
                    if !datos && !termino {
                        parser.stop_sync(&mut *term.lock());
                        avisar();
                        continue;
                    }
                    if datos {
                        match leer_y_pasar(&mut lector, &mut buf, &mut parser, &mut escaner, &term, &ordenes, &tx, pid) {
                            Ok(true) => avisar(),
                            Ok(false) => {}
                            Err(_) => break,
                        }
                    }
                    if termino {
                        // Lo último que escribió, con un tope de tiempo: lo que
                        // quedó de fondo podría no parar de escribir.
                        let limite = Instant::now() + ULTIMA_LECTURA;
                        while Instant::now() < limite
                            && matches!(leer_y_pasar(&mut lector, &mut buf, &mut parser, &mut escaner, &term, &ordenes, &tx, pid), Ok(true))
                        {}
                        avisar();
                        break;
                    }
                }
                let _ = tx.send_blocking(Aviso::Fin);
            })?;
        }

        // ── Escritura ──
        let (escritor, cola) = mpsc::channel::<Vec<u8>>();
        let mut salida = pty.file().try_clone()?;
        let fd_salida = salida.as_raw_fd();
        std::thread::Builder::new().name("lumen-pty-escribe".into()).spawn(move || {
            for datos in cola {
                let mut resto = &datos[..];
                while !resto.is_empty() {
                    match salida.write(resto) {
                        Ok(n) => resto = &resto[n..],
                        Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                            if esperar(fd_salida, libc::POLLOUT, 1000).is_err() {
                                return;
                            }
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(_) => return,
                    }
                }
            }
        })?;

        Ok((
            Motor {
                term,
                ordenes,
                pty: RefCell::new(Some(pty)),
                escritor,
                pendiente,
                pid,
            },
            rx,
        ))
    }

    pub fn escribir(&self, datos: impl Into<Vec<u8>>) {
        let datos = datos.into();
        if !datos.is_empty() {
            let _ = self.escritor.send(datos);
        }
    }

    pub fn redimensionar(&self, tam: Tamano) {
        if let Some(pty) = self.pty.borrow_mut().as_mut() {
            pty.on_resize(tam.ventana());
        }
        let mut t = self.term.lock();
        let mut o = self.ordenes.lock().unwrap_or_else(|e| e.into_inner());
        let anclas = o.anclar(&*t);
        t.resize(tam);
        if let Some(a) = anclas {
            o.reanclar(&*t, a);
        }
    }

    /// La interfaz va a dibujar: el próximo cambio vuelve a avisar.
    pub fn visto(&self) {
        self.pendiente.store(false, Ordering::Release);
    }
}

/// ¿Sigue vivo `pid`? Sin recogerlo (WNOWAIT): así el `Drop` de alacritty aún
/// lo encuentra y nadie manda señales a un PID que ya podría ser de otro.
fn vivo(pid: i32) -> bool {
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    let r = unsafe { libc::waitid(libc::P_PID, pid as libc::id_t, &mut info, libc::WEXITED | libc::WNOHANG | libc::WNOWAIT) };
    // r == 0 y si_pid == 0: aún no ha terminado. Error (ECHILD): ya no es nuestro.
    r == 0 && unsafe { info.si_pid() } == 0
}

/// Cada pestaña (cada shell) en su propio grupo de systemd
/// (`lumen-pestana-<pid>.scope`): así se puede pausar o cerrar solo esa
/// pestaña con todo lo que lanzó, sin tocar la terminal ni las demás.
/// En un hilo: hablar con systemd no debe frenar la ventana.
fn en_su_grupo(pid: i32) {
    if pid <= 0 || cfg!(test) || !crate::grupos::hay_systemd() {
        return;
    }
    let _ = std::thread::Builder::new().name("lumen-pty-grupo".into()).spawn(move || {
        let unidad = format!("lumen-pestana-{pid}.scope");
        if let Err(e) = crate::grupos::crear_scope_con(&unidad, &[pid], "Pestaña de la terminal de Lumen") {
            eprintln!("terminal: no pude poner la pestaña {pid} en su grupo ({e})");
        }
    });
}

/// Segundos que se le dan al shell para irse por las buenas.
const PLAZO_CIERRE: std::time::Duration = std::time::Duration::from_secs(2);

impl Drop for Motor {
    /// El `Drop` del PTY de alacritty manda SIGHUP y luego espera al shell
    /// SIN LÍMITE. Hecho en el hilo de la interfaz, un shell que no se iba
    /// congelaba la terminal entera, con todas sus ventanas (pasó el
    /// 2026-11-25 al cerrar una ventana). Ahora se hace en un hilo aparte y,
    /// si el shell no se va en `PLAZO_CIERRE`, se le cierra a la fuerza.
    fn drop(&mut self) {
        let Some(pty) = self.pty.get_mut().take() else { return };
        let pid = self.pid;
        let cerrar = move || {
            if pid > 0 && vivo(pid) {
                // El programa que esté delante (otro grupo) también se entera.
                let grupo = unsafe { libc::tcgetpgrp(pty.file().as_raw_fd()) };
                unsafe { libc::kill(pid, libc::SIGHUP) };
                if grupo > 0 && grupo != pid {
                    unsafe { libc::kill(-grupo, libc::SIGHUP) };
                }
                let limite = Instant::now() + PLAZO_CIERRE;
                while vivo(pid) && Instant::now() < limite {
                    std::thread::sleep(std::time::Duration::from_millis(20));
                }
                if vivo(pid) {
                    eprintln!("terminal: el shell {pid} no se fue con SIGHUP en {PLAZO_CIERRE:?}; se cierra a la fuerza");
                    unsafe { libc::kill(pid, libc::SIGKILL) };
                }
            }
            drop(pty); // SIGHUP + esperar: ya no tarda.
        };
        if std::thread::Builder::new().name("lumen-pty-cierra".into()).spawn(cerrar).is_err() {
            // Sin hilo no se espera: mejor un proceso sin recoger que colgarse.
            if pid > 0 {
                unsafe { libc::kill(pid, libc::SIGKILL) };
            }
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use alacritty_terminal::index::{Column, Line};

    fn texto_de(term: &Term<Oyente>, fila: i32) -> String {
        let fila = &term.grid()[Line(fila)];
        (0..term.columns()).map(|c| fila[Column(c)].c).collect::<String>().trim_end().to_string()
    }

    #[test]
    fn soltar_un_shell_que_ignora_sighup_no_congela() {
        let tam = Tamano { columnas: 40, filas: 5, ancho_celda: 8.0, alto_celda: 16.0 };
        let orden: Vec<String> = ["sh", "-c", "trap '' HUP; while :; do sleep 1; done"].iter().map(|s| s.to_string()).collect();
        let (motor, _rx) = Motor::nuevo(&orden, Some("/"), tam, &[]).unwrap();
        let pid = motor.pid;
        std::thread::sleep(std::time::Duration::from_millis(300));
        let t0 = Instant::now();
        drop(motor);
        assert!(t0.elapsed() < std::time::Duration::from_millis(200), "soltar tardó {:?}", t0.elapsed());
        // Ya no existe (o es un zombi a punto de recogerse) tras el plazo.
        let limite = Instant::now() + PLAZO_CIERRE + std::time::Duration::from_secs(3);
        loop {
            let estado = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
            if estado.is_empty() || estado.contains(") Z ") {
                break;
            }
            assert!(Instant::now() < limite, "el shell {pid} sigue vivo");
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }

    /// `programa &` y luego `exit`: lo de fondo sigue con la terminal abierta,
    /// pero el panel debe enterarse de que el shell se fue (y leer lo último).
    #[test]
    fn el_fin_del_shell_llega_aunque_quede_algo_de_fondo() {
        let tam = Tamano { columnas: 40, filas: 5, ancho_celda: 8.0, alto_celda: 16.0 };
        let orden: Vec<String> = ["sh", "-c", "sleep 4 & echo adios"].iter().map(|s| s.to_string()).collect();
        let (motor, rx) = Motor::nuevo(&orden, Some("/"), tam, &[]).unwrap();
        let t0 = Instant::now();
        loop {
            match rx.try_recv() {
                Ok(Aviso::Fin) => break,
                Ok(_) => {}
                Err(_) => {
                    assert!(t0.elapsed() < std::time::Duration::from_secs(2), "el fin no llegó (se esperaba al de fondo)");
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            }
        }
        let term = motor.term.lock();
        let todo: String = (0..5).map(|f| texto_de(&term, f)).collect::<Vec<_>>().join("\n");
        assert!(todo.contains("adios"), "{todo}");
    }

    #[test]
    fn ejecuta_un_programa_y_lee_su_salida() {
        let tam = Tamano { columnas: 40, filas: 5, ancho_celda: 8.0, alto_celda: 16.0 };
        let orden: Vec<String> = ["sh", "-c", "printf 'hola\\r\\n\\033[31mrojo\\033[0m ñandú'"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        let (motor, rx) = Motor::nuevo(&orden, Some("/"), tam, &[]).unwrap();
        // Esperar al final del programa (con un límite por si acaso).
        let limite = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match rx.try_recv() {
                Ok(Aviso::Fin) => break,
                Ok(_) => {}
                Err(_) if Instant::now() > limite => panic!("el programa no terminó"),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        }
        let term = motor.term.lock();
        assert_eq!(texto_de(&term, 0), "hola");
        assert_eq!(texto_de(&term, 1), "rojo ñandú");
    }

    #[test]
    fn escribe_al_programa() {
        let tam = Tamano { columnas: 40, filas: 5, ancho_celda: 8.0, alto_celda: 16.0 };
        let orden: Vec<String> = ["sh", "-c", "read x; echo \"leí:$x\""].iter().map(|s| s.to_string()).collect();
        let (motor, rx) = Motor::nuevo(&orden, None, tam, &[]).unwrap();
        motor.escribir(b"abc\r".to_vec());
        let limite = Instant::now() + std::time::Duration::from_secs(5);
        loop {
            match rx.try_recv() {
                Ok(Aviso::Fin) => break,
                Ok(_) => {}
                Err(_) if Instant::now() > limite => panic!("el programa no terminó"),
                Err(_) => std::thread::sleep(std::time::Duration::from_millis(10)),
            }
        }
        let term = motor.term.lock();
        let todo: String = (0..5).map(|f| texto_de(&term, f)).collect::<Vec<_>>().join("\n");
        assert!(todo.contains("leí:abc"), "{todo}");
    }
}
