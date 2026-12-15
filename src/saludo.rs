//! Pantalla de inicio de sesión para greetd (`lumen saludo`).
//!
//! greetd la lanza como el usuario del greeter («greeter» en Arch, «greetd» en Fedora) dentro de un niri mínimo; aquí se
//! pide la contraseña, se habla con greetd por su socket y, si la acepta,
//! se le dice qué sesión arrancar.
//!
//! Huella: greetd pasa por una sola pila de PAM y no deja cortar una espera,
//! así que no puede escuchar el lector mientras se escribe (como hace el
//! bloqueo). Aquí la huella se pide con Enter y el campo vacío: PAM recibe una
//! contraseña vacía y la rama que pone `saludo/huella.sh` en /etc/pam.d/greetd
//! la manda al lector en vez de a la contraseña.

use crate::sistema;
use gtk::prelude::*;
use gtk::{gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use serde_json::{Value, json};
use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const DIR: &str = "/etc/greetd/lumen";
const SESIONES: &str = "/usr/share/wayland-sessions";
const PAM_GREETD: &str = "/etc/pam.d/greetd";

const PISTA_HUELLA: &str = "Enter sin contraseña: entrar con la huella";
const HUELLA_NO_RECONOCIDA: &str = "Huella no reconocida";
/// Entradas con huella fallidas (tres toques cada una) antes de dejar solo la contraseña.
const HUELLAS_FALLIDAS: u32 = 3;

// ── Sesiones y usuarios ────────────────────────────────────────────────────

#[derive(Clone, Debug)]
struct Sesion {
    id: String,
    nombre: String,
    /// Orden completa, tal como la quiere greetd (una sola cadena para `sh -c`).
    orden: String,
    entorno: Vec<String>,
}

/// Comillas simples de shell: lo de dentro llega intacto.
fn citar(texto: &str) -> String {
    format!("'{}'", texto.replace('\'', "'\\''"))
}

fn sesiones() -> Vec<Sesion> {
    // Sesiones que no se quieren ver (una por línea), p. ej. duplicadas.
    let ocultas = std::fs::read_to_string(format!("{DIR}/ocultar")).unwrap_or_default();
    let ocultas: Vec<&str> = ocultas.lines().map(str::trim).collect();
    let Ok(dir) = std::fs::read_dir(SESIONES) else {
        return Vec::new();
    };
    let mut archivos: Vec<PathBuf> = dir.flatten().map(|e| e.path()).collect();
    archivos.sort();
    let mut lista = Vec::new();
    for ruta in archivos {
        let id = ruta.file_stem().unwrap_or_default().to_string_lossy().into_owned();
        if ruta.extension().and_then(|e| e.to_str()) != Some("desktop") || ocultas.contains(&id.as_str()) {
            continue;
        }
        let k = glib::KeyFile::new();
        if k.load_from_file(&ruta, glib::KeyFileFlags::NONE).is_err() {
            continue;
        }
        let g = "Desktop Entry";
        if k.boolean(g, "Hidden").unwrap_or(false) || k.boolean(g, "NoDisplay").unwrap_or(false) {
            continue;
        }
        let Ok(ejecutar) = k.string(g, "Exec") else { continue };
        // Fuera los códigos de campo (%f, %U…): aquí no significan nada.
        let ejecutar = ejecutar
            .split_whitespace()
            .filter(|t| !(t.len() == 2 && t.starts_with('%')))
            .collect::<Vec<_>>()
            .join(" ");
        if ejecutar.is_empty() {
            continue;
        }
        let nombre = k
            .locale_string(g, "Name", None)
            .map(|n| n.to_string())
            .unwrap_or_else(|_| id.clone());
        let escritorios: Vec<String> = k
            .string(g, "DesktopNames")
            .map(|d| d.split(';').filter(|x| !x.is_empty()).map(str::to_string).collect())
            .unwrap_or_default();
        let escritorios = if escritorios.is_empty() { vec![id.clone()] } else { escritorios };
        lista.push(Sesion {
            // La sesión corre en un shell de login para que cargue el perfil del usuario.
            orden: format!("/bin/bash -l -c {}", citar(&format!("exec {ejecutar}"))),
            entorno: vec![
                "XDG_SESSION_TYPE=wayland".into(),
                format!("XDG_SESSION_DESKTOP={}", escritorios[0].to_lowercase()),
                format!("XDG_CURRENT_DESKTOP={}", escritorios.join(":")),
            ],
            id,
            nombre,
        });
    }
    lista
}

/// Personas del equipo: cuentas normales con un shell de verdad.
fn usuarios() -> Vec<String> {
    std::fs::read_to_string("/etc/passwd")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let c: Vec<&str> = l.split(':').collect();
            let uid: u32 = c.get(2)?.parse().ok()?;
            let shell = c.get(6)?;
            ((1000..60000).contains(&uid) && !shell.ends_with("nologin") && !shell.ends_with("false"))
                .then(|| c[0].to_string())
        })
        .collect()
}

// ── Recuerdo de la última elección ─────────────────────────────────────────

fn archivo_recuerdo() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/var/lib/greetd".into())).join("lumen-saludo.ultimo")
}

fn recordar(usuario: &str, sesion: &str) {
    let _ = std::fs::write(archivo_recuerdo(), format!("{usuario}\n{sesion}\n"));
}

fn recordado() -> (String, String) {
    let texto = std::fs::read_to_string(archivo_recuerdo()).unwrap_or_default();
    let mut l = texto.lines();
    (
        l.next().unwrap_or("").to_string(),
        l.next().unwrap_or("").to_string(),
    )
}

// ── Protocolo de greetd ────────────────────────────────────────────────────

struct Greetd(UnixStream);

impl Greetd {
    fn conectar() -> Result<Self, String> {
        let ruta = std::env::var("GREETD_SOCK").map_err(|_| "No hay greetd (falta GREETD_SOCK)".to_string())?;
        UnixStream::connect(ruta).map(Self).map_err(|e| format!("greetd: {e}"))
    }

    /// Cada mensaje es su tamaño (4 bytes, orden nativo) seguido de JSON.
    fn pedir(&mut self, mensaje: Value) -> Result<Value, String> {
        // Puede llevar la contraseña: las copias propias se borran al soltarlas.
        let cuerpo = zeroize::Zeroizing::new(mensaje.to_string());
        let mut envio = zeroize::Zeroizing::new((cuerpo.len() as u32).to_ne_bytes().to_vec());
        envio.extend_from_slice(cuerpo.as_bytes());
        self.0.write_all(&envio).map_err(|e| format!("greetd: {e}"))?;
        let mut largo = [0u8; 4];
        self.0.read_exact(&mut largo).map_err(|e| format!("greetd: {e}"))?;
        let mut datos = vec![0u8; u32::from_ne_bytes(largo) as usize];
        self.0.read_exact(&mut datos).map_err(|e| format!("greetd: {e}"))?;
        serde_json::from_slice(&datos).map_err(|e| format!("greetd: {e}"))
    }
}

/// ¿Tiene el PAM de greetd la rama de huella? Sin ella no se manda nunca una
/// contraseña vacía: contaría como intento fallido y, a la tercera, faillock
/// bloquearía la cuenta.
fn pam_con_huella() -> bool {
    std::fs::read_to_string(PAM_GREETD).is_ok_and(|texto| tiene_rama_huella(&texto))
}

fn tiene_rama_huella(pam: &str) -> bool {
    pam.contains(">>> lumen-huella")
        && pam
            .lines()
            .any(|l| !l.trim_start().starts_with('#') && l.contains("pam_fprintd.so"))
}

/// Autentica y deja la sesión lista para arrancar. Bloquea: usar con `en_hilo`.
/// Con `lector` se entra con la huella: `clave` va vacía y por `lector` se va
/// contando cuántos toques han fallido cada vez que el lector vuelve a esperar.
fn entrar(
    usuario: &str,
    clave: &str,
    sesion: &Sesion,
    lector: Option<&async_channel::Sender<u32>>,
) -> Result<(), String> {
    autenticar(&mut Greetd::conectar()?, usuario, clave, sesion, lector)
}

fn autenticar(
    g: &mut Greetd,
    usuario: &str,
    clave: &str,
    sesion: &Sesion,
    lector: Option<&async_channel::Sender<u32>>,
) -> Result<(), String> {
    let mut r = g.pedir(json!({"type": "create_session", "username": usuario}))?;
    let mut notas: Vec<String> = Vec::new();
    // Con huella, pam_fprintd avisa cada vez que el lector se pone a esperar (y
    // al acabarse el tiempo) y da un error por cada toque que no vale.
    let (mut esperas, mut toques_malos) = (0u32, 0u32);
    while r["type"] == "auth_message" {
        r = match r["auth_message_type"].as_str() {
            Some("secret" | "visible") => {
                g.pedir(json!({"type": "post_auth_message_response", "response": clave}))?
            }
            tipo => {
                if let Some(lector) = lector {
                    if tipo == Some("error") {
                        toques_malos += 1;
                    } else {
                        esperas += 1;
                        let _ = lector.send_blocking(toques_malos);
                    }
                } else if let Some(t) = r["auth_message"].as_str() {
                    // Aviso informativo de PAM: se anota y se sigue.
                    notas.push(t.trim().to_string());
                }
                g.pedir(json!({"type": "post_auth_message_response"}))?
            }
        };
    }
    if r["type"] != "success" {
        let _ = g.pedir(json!({"type": "cancel_session"}));
        if lector.is_some() && r["error_type"] == "auth_error" {
            return Err(match (esperas, toques_malos) {
                // El lector ni llegó a esperar: sin lector, o sin dedo registrado.
                (0, _) => "La huella no está disponible para esta cuenta",
                (_, 0) => "No se detectó ninguna huella",
                _ => HUELLA_NO_RECONOCIDA,
            }
            .into());
        }
        if r["error_type"] == "auth_error" {
            // Con faillock, PAM ya dijo por qué (cuenta bloqueada, minutos que faltan).
            return Err(if notas.is_empty() { "Contraseña incorrecta".into() } else { notas.join(" ") });
        }
        return Err(r["description"]
            .as_str()
            .map(str::to_string)
            .or_else(|| (!notas.is_empty()).then(|| notas.join(" · ")))
            .unwrap_or_else(|| "No se pudo iniciar sesión".into()));
    }
    r = g.pedir(json!({"type": "start_session", "cmd": [sesion.orden], "env": sesion.entorno}))?;
    if r["type"] != "success" {
        let _ = g.pedir(json!({"type": "cancel_session"}));
        return Err(r["description"].as_str().unwrap_or("No se pudo arrancar la sesión").to_string());
    }
    Ok(())
}

// ── Interfaz ───────────────────────────────────────────────────────────────

struct Saludo {
    app: gtk::Application,
    usuarios: Vec<String>,
    sesiones: Vec<Sesion>,
    usuario: Cell<usize>,
    sesion: Cell<usize>,
    inicial: gtk::Label,
    nombre: gtk::Label,
    rotulo_sesion: gtk::Label,
    clave: gtk::PasswordEntry,
    aviso: gtk::Label,
    ocupado: RefCell<bool>,
    /// Se puede entrar con la huella (Enter con el campo vacío).
    huella: Cell<bool>,
    huellas_fallidas: Cell<u32>,
}

pub fn ejecutar() -> glib::ExitCode {
    let app = gtk::Application::builder()
        .application_id("dev.lumen.Saludo")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();
    app.connect_activate(|app| {
        crate::estilo();
        montar(app);
    });
    app.run_with_args::<&str>(&[])
}

fn fondo() -> Option<PathBuf> {
    crate::fondo::EXTENSIONES
        .iter()
        .map(|ext| Path::new(DIR).join(format!("fondo.{ext}")))
        .find(|p| p.exists())
}

fn montar(app: &gtk::Application) {
    let ventana = gtk::ApplicationWindow::new(app);
    ventana.init_layer_shell();
    ventana.set_namespace(Some("lumen-saludo"));
    ventana.set_layer(Layer::Overlay);
    for borde in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
        ventana.set_anchor(borde, true);
    }
    ventana.set_exclusive_zone(-1);
    ventana.set_keyboard_mode(KeyboardMode::Exclusive);
    ventana.add_css_class("fondo");
    ventana.add_css_class("bloqueo");

    let capas = gtk::Overlay::new();
    if let Some(ruta) = fondo() {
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

    let inicial = gtk::Label::new(None);
    inicial.add_css_class("avatar");
    inicial.add_css_class("grande");
    inicial.set_halign(gtk::Align::Center);
    inicial.set_margin_top(44);
    centro.append(&inicial);

    // Con más de una persona, el nombre es un botón que pasa a la siguiente.
    let nombre = gtk::Label::new(None);
    nombre.add_css_class("bloqueo-nombre");
    let boton_nombre = gtk::Button::new();
    boton_nombre.set_child(Some(&nombre));
    boton_nombre.add_css_class("plano");
    boton_nombre.set_halign(gtk::Align::Center);
    centro.append(&boton_nombre);

    let clave = gtk::PasswordEntry::new();
    clave.add_css_class("bloqueo-clave");
    clave.set_placeholder_text(Some("Contraseña"));
    clave.set_show_peek_icon(true);
    clave.set_size_request(280, -1);
    clave.set_halign(gtk::Align::Center);
    clave.set_margin_top(4);
    centro.append(&clave);
    let aviso = gtk::Label::new(None);
    aviso.add_css_class("bloqueo-aviso");
    centro.append(&aviso);

    let rotulo_sesion = gtk::Label::new(None);
    let boton_sesion = gtk::Button::new();
    let fila = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    fila.append(&gtk::Image::from_icon_name("computer-symbolic"));
    fila.append(&rotulo_sesion);
    fila.append(&gtk::Image::from_icon_name("pan-down-symbolic"));
    boton_sesion.set_child(Some(&fila));
    boton_sesion.add_css_class("plano");
    boton_sesion.add_css_class("relleno");
    boton_sesion.add_css_class("saludo-sesion");
    boton_sesion.set_halign(gtk::Align::Center);
    boton_sesion.set_margin_top(18);
    boton_sesion.set_tooltip_text(Some("Cambiar de sesión"));
    centro.append(&boton_sesion);
    capas.add_overlay(&centro);

    // Energía, abajo a la derecha.
    let energia = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    energia.set_halign(gtk::Align::End);
    energia.set_valign(gtk::Align::End);
    energia.set_margin_end(28);
    energia.set_margin_bottom(24);
    for (icono, ayuda, orden) in [
        ("weather-clear-night-symbolic", "Suspender", "suspend"),
        ("view-refresh-symbolic", "Reiniciar", "reboot"),
        ("system-shutdown-symbolic", "Apagar", "poweroff"),
    ] {
        let orden = sistema::orden_energia(orden);
        let b = crate::barra::boton_icono(icono, ayuda);
        b.add_css_class("relleno");
        b.add_css_class("saludo-energia");
        b.connect_clicked(move |_| sistema::lanzar(&orden));
        energia.append(&b);
    }
    capas.add_overlay(&energia);
    ventana.set_child(Some(&capas));

    let (ultimo_usuario, ultima_sesion) = recordado();
    let usuarios = usuarios();
    let sesiones = sesiones();
    let yo = Rc::new(Saludo {
        app: app.clone(),
        usuario: Cell::new(usuarios.iter().position(|u| *u == ultimo_usuario).unwrap_or(0)),
        sesion: Cell::new(sesiones.iter().position(|s| s.id == ultima_sesion).unwrap_or(0)),
        usuarios,
        sesiones,
        inicial,
        nombre,
        rotulo_sesion,
        clave,
        aviso,
        ocupado: RefCell::new(false),
        huella: Cell::new(pam_con_huella()),
        huellas_fallidas: Cell::new(0),
    });
    boton_nombre.set_can_target(yo.usuarios.len() > 1);
    boton_nombre.set_focusable(yo.usuarios.len() > 1);
    boton_sesion.set_sensitive(yo.sesiones.len() > 1);
    yo.pintar();
    yo.pista();
    if yo.sesiones.is_empty() {
        yo.aviso.set_text("No hay sesiones instaladas");
    }

    boton_nombre.connect_clicked({
        let yo = yo.clone();
        move |_| {
            // Con una comprobación en marcha (la huella puede tardar) no se cambia nada.
            if *yo.ocupado.borrow() {
                return;
            }
            yo.usuario.set((yo.usuario.get() + 1) % yo.usuarios.len().max(1));
            yo.pintar();
            yo.pista();
            yo.clave.set_text("");
            yo.clave.grab_focus();
        }
    });
    boton_sesion.connect_clicked({
        let yo = yo.clone();
        move |_| {
            if *yo.ocupado.borrow() {
                return;
            }
            yo.sesion.set((yo.sesion.get() + 1) % yo.sesiones.len().max(1));
            yo.pintar();
            yo.clave.grab_focus();
        }
    });
    yo.clave.connect_activate({
        let yo = yo.clone();
        move |_| yo.intentar()
    });

    let tic = move || {
        if let Ok(ahora) = glib::DateTime::now_local() {
            let f = |s| ahora.format(s).map(|t| t.to_string()).unwrap_or_default();
            hora.set_text(&f("%H:%M"));
            fecha.set_text(&f("%A, %-d de %B"));
        }
        glib::ControlFlow::Continue
    };
    tic();
    glib::timeout_add_seconds_local(1, tic);

    ventana.connect_map({
        let yo = yo.clone();
        move |_| {
            yo.clave.grab_focus();
        }
    });
    ventana.present();
}

impl Saludo {
    fn pintar(&self) {
        let usuario = self.usuarios.get(self.usuario.get()).cloned().unwrap_or_default();
        self.inicial
            .set_text(&usuario.chars().next().unwrap_or('?').to_uppercase().to_string());
        self.nombre.set_text(&usuario);
        self.rotulo_sesion.set_text(
            self.sesiones
                .get(self.sesion.get())
                .map_or("Sin sesiones", |s| s.nombre.as_str()),
        );
    }

    /// Con el campo en reposo, recuerda que se puede entrar con la huella.
    fn pista(&self) {
        self.aviso.set_text(if self.huella.get() { PISTA_HUELLA } else { "" });
    }

    fn intentar(self: &Rc<Self>) {
        let clave = zeroize::Zeroizing::new(self.clave.text().to_string());
        let (Some(usuario), Some(sesion)) = (
            self.usuarios.get(self.usuario.get()).cloned(),
            self.sesiones.get(self.sesion.get()).cloned(),
        ) else {
            return;
        };
        // Enter sin contraseña es «entrar con la huella», si PAM lo admite.
        let con_huella = clave.is_empty();
        if (con_huella && !self.huella.get()) || self.ocupado.replace(true) {
            return;
        }
        self.clave.set_sensitive(false);
        self.aviso.set_text(if con_huella { "Toca el lector de huella…" } else { "Comprobando…" });
        // Lo que va pasando en el lector, mientras no haya terminado el intento.
        let (tx, rx) = async_channel::unbounded::<u32>();
        let terminado = Rc::new(Cell::new(false));
        if con_huella {
            let (aviso, terminado) = (self.aviso.clone(), terminado.clone());
            glib::spawn_future_local(async move {
                while let Ok(toques_malos) = rx.recv().await {
                    if terminado.get() {
                        break;
                    }
                    aviso.set_text(if toques_malos == 0 {
                        "Toca el lector de huella…"
                    } else {
                        "No se reconoció. Prueba otra vez…"
                    });
                }
            });
        }
        let yo = self.clone();
        let (u, s) = (usuario.clone(), sesion.clone());
        sistema::en_hilo(
            move || entrar(&u, &clave, &s, con_huella.then_some(&tx)),
            move |resultado| match resultado {
                Ok(()) => {
                    terminado.set(true);
                    recordar(&usuario, &sesion.id);
                    // Señal para el lanzador: hubo sesión, no hace falta el modo texto.
                    if let Ok(marca) = std::env::var("LUMEN_SALUDO_MARCA") {
                        let _ = std::fs::write(marca, "");
                    }
                    yo.aviso.set_text("Entrando…");
                    // greetd arranca la sesión cuando este programa termina.
                    yo.app.quit();
                }
                Err(mut e) => {
                    terminado.set(true);
                    if e == HUELLA_NO_RECONOCIDA {
                        yo.huellas_fallidas.set(yo.huellas_fallidas.get() + 1);
                        if yo.huellas_fallidas.get() >= HUELLAS_FALLIDAS {
                            yo.huella.set(false);
                            e = "Demasiados intentos con la huella: usa la contraseña".into();
                        }
                    }
                    *yo.ocupado.borrow_mut() = false;
                    yo.clave.set_text("");
                    yo.clave.set_sensitive(true);
                    yo.clave.grab_focus();
                    yo.aviso.set_text(&e);
                }
            },
        );
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn leer(s: &mut UnixStream) -> Option<Value> {
        let mut largo = [0u8; 4];
        s.read_exact(&mut largo).ok()?;
        let mut datos = vec![0u8; u32::from_ne_bytes(largo) as usize];
        s.read_exact(&mut datos).ok()?;
        serde_json::from_slice(&datos).ok()
    }

    fn escribir(s: &mut UnixStream, v: Value) {
        let cuerpo = v.to_string();
        s.write_all(&(cuerpo.len() as u32).to_ne_bytes()).unwrap();
        s.write_all(cuerpo.as_bytes()).unwrap();
    }

    fn mensaje(tipo: &str) -> Value {
        json!({"type": "auth_message", "auth_message_type": tipo, "auth_message": "…"})
    }

    /// Un greetd de mentira: contesta por orden con `guion` y devuelve lo que le pidieron.
    fn falso_greetd(guion: Vec<Value>) -> (Greetd, std::thread::JoinHandle<Vec<Value>>) {
        let (aqui, mut alli) = UnixStream::pair().unwrap();
        let hilo = std::thread::spawn(move || {
            let mut pedidos = Vec::new();
            let mut guion = guion.into_iter();
            while let Some(p) = leer(&mut alli) {
                pedidos.push(p);
                escribir(&mut alli, guion.next().unwrap_or_else(|| json!({"type": "success"})));
            }
            pedidos
        });
        (Greetd(aqui), hilo)
    }

    fn sesion() -> Sesion {
        Sesion {
            id: "lumen".into(),
            nombre: "Lumen".into(),
            orden: "lumen-sesion".into(),
            entorno: Vec::new(),
        }
    }

    fn error_pam() -> Value {
        json!({"type": "error", "error_type": "auth_error", "description": "pam_authenticate: AUTH_ERR"})
    }

    #[test]
    fn con_clave_se_contesta_la_clave() {
        let (mut g, hilo) = falso_greetd(vec![mensaje("secret"), json!({"type": "success"})]);
        assert!(autenticar(&mut g, "ana", "secreta", &sesion(), None).is_ok());
        drop(g);
        let pedidos = hilo.join().unwrap();
        assert_eq!(pedidos[0]["type"], "create_session");
        assert_eq!(pedidos[0]["username"], "ana");
        assert_eq!(pedidos[1]["response"], "secreta");
        assert_eq!(pedidos[2]["type"], "start_session");
        assert_eq!(pedidos.len(), 3);
    }

    #[test]
    fn clave_mala_no_arranca_sesion() {
        let (mut g, hilo) = falso_greetd(vec![mensaje("secret"), error_pam()]);
        assert_eq!(autenticar(&mut g, "ana", "mala", &sesion(), None).unwrap_err(), "Contraseña incorrecta");
        drop(g);
        let pedidos = hilo.join().unwrap();
        assert_eq!(pedidos.last().unwrap()["type"], "cancel_session");
        assert!(pedidos.iter().all(|p| p["type"] != "start_session"));
    }

    #[test]
    fn con_huella_va_la_clave_vacia_y_entra() {
        // PAM pide la contraseña (va vacía), el lector espera, el dedo coincide.
        let (mut g, hilo) = falso_greetd(vec![mensaje("secret"), mensaje("info"), json!({"type": "success"})]);
        let (tx, rx) = async_channel::unbounded();
        assert!(autenticar(&mut g, "ana", "", &sesion(), Some(&tx)).is_ok());
        drop(g);
        let pedidos = hilo.join().unwrap();
        assert_eq!(pedidos[1]["response"], "");
        // A un aviso se contesta sin «response» (greetd lo exige así).
        assert!(pedidos[2].get("response").is_none());
        assert_eq!(pedidos[3]["type"], "start_session");
        assert_eq!(rx.try_recv(), Ok(0));
    }

    #[test]
    fn huella_que_no_coincide() {
        let (mut g, hilo) = falso_greetd(vec![
            mensaje("secret"),
            mensaje("info"),
            mensaje("error"),
            mensaje("info"),
            mensaje("error"),
            mensaje("info"),
            mensaje("error"),
            error_pam(),
        ]);
        let (tx, rx) = async_channel::unbounded();
        assert_eq!(autenticar(&mut g, "ana", "", &sesion(), Some(&tx)).unwrap_err(), HUELLA_NO_RECONOCIDA);
        drop(g);
        let pedidos = hilo.join().unwrap();
        assert!(pedidos.iter().all(|p| p["type"] != "start_session"));
        // Cada vez que el lector vuelve a esperar se cuenta cuántos toques van fallados.
        assert_eq!([rx.try_recv(), rx.try_recv(), rx.try_recv()], [Ok(0), Ok(1), Ok(2)]);
    }

    #[test]
    fn huella_sin_tocar_o_sin_lector() {
        // Se acaba el tiempo: el lector esperó, avisó del final y nadie tocó.
        let (mut g, hilo) = falso_greetd(vec![mensaje("secret"), mensaje("info"), mensaje("info"), error_pam()]);
        let (tx, _rx) = async_channel::unbounded();
        assert_eq!(
            autenticar(&mut g, "ana", "", &sesion(), Some(&tx)).unwrap_err(),
            "No se detectó ninguna huella"
        );
        drop(g);
        hilo.join().unwrap();
        // Sin lector o sin dedo registrado: PAM falla sin llegar a esperar.
        let (mut g, hilo) = falso_greetd(vec![mensaje("secret"), error_pam()]);
        assert_eq!(
            autenticar(&mut g, "ana", "", &sesion(), Some(&tx)).unwrap_err(),
            "La huella no está disponible para esta cuenta"
        );
        drop(g);
        hilo.join().unwrap();
    }

    #[test]
    fn la_rama_de_huella_se_reconoce() {
        let con = "auth requisite pam_nologin.so\n# >>> lumen-huella (…)\nauth [success=done default=die] pam_fprintd.so\n# <<< lumen-huella\nauth include system-local-login\n";
        assert!(tiene_rama_huella(con));
        // Sin la marca, o con la línea comentada, no se manda nunca la clave vacía.
        assert!(!tiene_rama_huella("auth sufficient pam_fprintd.so\nauth include system-local-login\n"));
        assert!(!tiene_rama_huella("# >>> lumen-huella\n# auth sufficient pam_fprintd.so\n# <<< lumen-huella\n"));
        assert!(!tiene_rama_huella("auth include system-local-login\n"));
    }
}
