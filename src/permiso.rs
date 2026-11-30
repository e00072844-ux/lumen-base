//! Agente de polkit propio: la ventana que pide la contraseña cuando un
//! programa necesita permisos de administrador (pkexec, UDisks, Escudo…).
//!
//! La interfaz `org.freedesktop.PolicyKit1.AuthenticationAgent` se atiende
//! aquí con gio; la comprobación de la contraseña la hace `PolkitAgentSession`
//! de libpolkit-agent-1 (por FFI), que sabe hablar con el ayudante de polkit
//! (desde polkit 126 va por el socket /run/polkit/agent-helper.socket).
//!
//! Si no se puede registrar porque ya hay otro agente, se deja estar; si falla
//! por otra causa, se arranca polkit-gnome para no quedarse sin ninguno.

use gtk::glib::translate::FromGlibPtrFull;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::RefCell;
use std::collections::{HashMap, VecDeque};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_int, c_void};
use std::rc::Rc;

const RUTA: &str = "/dev/lumen/Permiso";
/// polkit-gnome por si el agente propio no puede registrarse (Arch / Fedora).
const RESPALDO: [&str; 2] = [
    "/usr/lib/polkit-gnome/polkit-gnome-authentication-agent-1",
    "/usr/libexec/polkit-gnome-authentication-agent-1",
];

const XML: &str = r#"<node>
<interface name="org.freedesktop.PolicyKit1.AuthenticationAgent">
  <method name="BeginAuthentication">
    <arg type="s" name="action_id" direction="in"/>
    <arg type="s" name="message" direction="in"/>
    <arg type="s" name="icon_name" direction="in"/>
    <arg type="a{ss}" name="details" direction="in"/>
    <arg type="s" name="cookie" direction="in"/>
    <arg type="a(sa{sv})" name="identities" direction="in"/>
  </method>
  <method name="CancelAuthentication">
    <arg type="s" name="cookie" direction="in"/>
  </method>
</interface>
</node>"#;

mod ffi {
    use super::*;
    #[link(name = "polkit-gobject-1")]
    unsafe extern "C" {
        pub fn polkit_unix_user_new(uid: c_int) -> *mut c_void;
    }
    #[link(name = "polkit-agent-1")]
    unsafe extern "C" {
        pub fn polkit_agent_session_new(identity: *mut c_void, cookie: *const c_char) -> *mut c_void;
        pub fn polkit_agent_session_initiate(sesion: *mut c_void);
        pub fn polkit_agent_session_response(sesion: *mut c_void, respuesta: *const c_char);
        pub fn polkit_agent_session_cancel(sesion: *mut c_void);
    }
}

/// Una sesión de PolkitAgentSession (un intento de contraseña).
struct Sesion(glib::Object);

impl Sesion {
    fn nueva(uid: u32, cookie: &str) -> Option<Self> {
        let cookie = CString::new(cookie).ok()?;
        unsafe {
            let ident = ffi::polkit_unix_user_new(uid as c_int);
            if ident.is_null() {
                return None;
            }
            let ident = glib::Object::from_glib_full(ident as *mut glib::gobject_ffi::GObject);
            let s = ffi::polkit_agent_session_new(ident.as_ptr() as *mut c_void, cookie.as_ptr());
            if s.is_null() {
                return None;
            }
            Some(Self(glib::Object::from_glib_full(s as *mut glib::gobject_ffi::GObject)))
        }
    }
    fn ptr(&self) -> *mut c_void {
        self.0.as_ptr() as *mut c_void
    }
    fn iniciar(&self) {
        unsafe { ffi::polkit_agent_session_initiate(self.ptr()) }
    }
    fn responder(&self, texto: &str) {
        if let Ok(c) = CString::new(texto) {
            unsafe { ffi::polkit_agent_session_response(self.ptr(), c.as_ptr()) }
            // La copia en C se borra antes de liberarla.
            let mut bytes = c.into_bytes_with_nul();
            zeroize::Zeroize::zeroize(&mut bytes);
        }
    }
    fn cancelar(&self) {
        unsafe { ffi::polkit_agent_session_cancel(self.ptr()) }
    }
}

struct Peticion {
    accion: String,
    mensaje: String,
    detalles: HashMap<String, String>,
    cookie: String,
    uid: u32,
    respuesta: gio::DBusMethodInvocation,
}

struct Agente {
    app: gtk::Application,
    cola: RefCell<VecDeque<Peticion>>,
    actual: RefCell<Option<Peticion>>,
    sesion: RefCell<Option<Sesion>>,
    ui: RefCell<Option<Dialogo>>,
}

#[derive(Clone)]
struct Dialogo {
    ventana: gtk::ApplicationWindow,
    mensaje: gtk::Label,
    usuario: gtk::Label,
    inicial: gtk::Label,
    clave: gtk::PasswordEntry,
    pista: gtk::Label,
    error: gtk::Label,
    detalles: gtk::Label,
    aceptar: gtk::Button,
    tarjeta: gtk::Box,
}

thread_local! {
    static AGENTE: RefCell<Option<Rc<Agente>>> = const { RefCell::new(None) };
}

pub fn montar(app: &gtk::Application) {
    let a = Rc::new(Agente {
        app: app.clone(),
        cola: RefCell::default(),
        actual: RefCell::default(),
        sesion: RefCell::default(),
        ui: RefCell::default(),
    });
    AGENTE.with(|g| *g.borrow_mut() = Some(a.clone()));
    glib::spawn_future_local(async move {
        if let Err(e) = a.registrar().await {
            let texto = e.to_string();
            if texto.contains("already exists") || texto.contains("ya existe") {
                eprintln!("lumen: permisos: ya hay otro agente de polkit en la sesión; uso ese");
            } else {
                eprintln!("lumen: permisos: no pude registrarme en polkit ({texto}); arranco polkit-gnome");
                if let Some(r) = RESPALDO.iter().find(|r| std::path::Path::new(r).exists()) {
                    let _ = std::process::Command::new(r).spawn();
                }
            }
        }
    });
}

impl Agente {
    async fn registrar(self: &Rc<Self>) -> Result<(), glib::Error> {
        let bus = gio::bus_get_future(gio::BusType::System).await?;
        let nodo = gio::DBusNodeInfo::for_xml(XML)?;
        let interfaz = nodo
            .lookup_interface("org.freedesktop.PolicyKit1.AuthenticationAgent")
            .expect("interfaz del agente");
        let debil = Rc::downgrade(self);
        bus.register_object(RUTA, &interfaz)
            .method_call(move |_, _, _, _, metodo, datos, respuesta| {
                let Some(a) = debil.upgrade() else { return };
                match metodo {
                    "BeginAuthentication" => a.empezar(&datos, respuesta),
                    "CancelAuthentication" => {
                        let cookie = datos.child_value(0).str().unwrap_or("").to_string();
                        a.cancelar_cookie(&cookie);
                        respuesta.return_value(None);
                    }
                    _ => respuesta.return_dbus_error("org.freedesktop.DBus.Error.UnknownMethod", metodo),
                }
            })
            .build()?;

        let sujeto = sujeto();
        let idioma = std::env::var("LANG").unwrap_or_else(|_| "es_ES.UTF-8".into());
        bus.call_future(
            Some("org.freedesktop.PolicyKit1"),
            "/org/freedesktop/PolicyKit1/Authority",
            "org.freedesktop.PolicyKit1.Authority",
            "RegisterAuthenticationAgent",
            Some(&(sujeto, idioma, RUTA).to_variant()),
            None,
            gio::DBusCallFlags::NONE,
            -1,
        )
        .await?;
        // La conexión al bus del sistema tiene que seguir viva.
        std::mem::forget(bus);
        Ok(())
    }

    fn empezar(self: &Rc<Self>, datos: &glib::Variant, respuesta: gio::DBusMethodInvocation) {
        let texto = |i: usize| datos.child_value(i).str().unwrap_or("").to_string();
        let mut detalles = HashMap::new();
        let mapa = datos.child_value(3);
        for i in 0..mapa.n_children() {
            let par = mapa.child_value(i);
            if let (Some(k), Some(v)) = (par.child_value(0).str(), par.child_value(1).str()) {
                detalles.insert(k.to_string(), v.to_string());
            }
        }
        let uid = elegir_usuario(&datos.child_value(5));
        let p = Peticion {
            accion: texto(0),
            mensaje: texto(1),
            detalles,
            cookie: texto(4),
            uid,
            respuesta,
        };
        self.cola.borrow_mut().push_back(p);
        if self.actual.borrow().is_none() {
            self.siguiente();
        }
    }

    fn siguiente(self: &Rc<Self>) {
        let Some(p) = self.cola.borrow_mut().pop_front() else {
            self.esconder();
            return;
        };
        let ui = self.dialogo();
        ui.mensaje.set_text(&traducir(&p.mensaje));
        let nombre = nombre_usuario(p.uid);
        ui.usuario.set_text(&nombre);
        ui.inicial.set_text(&nombre.chars().next().map(|c| c.to_uppercase().to_string()).unwrap_or_default());
        let mut info = vec![format!("Acción: {}", p.accion)];
        if let Some(prog) = p.detalles.get("polkit.caller-pid").and_then(|pid| programa_de(pid)) {
            info.push(format!("Lo pide: {prog}"));
        }
        if let Some(cmd) = p.detalles.get("command_line").or_else(|| p.detalles.get("program")) {
            info.push(format!("Orden: {cmd}"));
        }
        ui.detalles.set_text(&info.join("\n"));
        ui.error.set_visible(false);
        *self.actual.borrow_mut() = Some(p);
        ui.ventana.present();
        self.intentar();
    }

    /// Abre una sesión de polkit para la petición actual (otra vez tras un fallo).
    fn intentar(self: &Rc<Self>) {
        let Some((uid, cookie)) = self.actual.borrow().as_ref().map(|p| (p.uid, p.cookie.clone())) else { return };
        let ui = self.dialogo();
        ui.clave.set_text("");
        ui.clave.set_sensitive(false);
        ui.aceptar.set_sensitive(false);
        let Some(s) = Sesion::nueva(uid, &cookie) else {
            self.terminar(false, Some("No pude hablar con polkit."));
            return;
        };
        let debil = Rc::downgrade(self);
        s.0.connect_local("request", false, {
            let debil = debil.clone();
            move |v| {
                let pregunta: String = v.get(1).and_then(|x| x.get().ok()).unwrap_or_default();
                let eco: bool = v.get(2).and_then(|x| x.get().ok()).unwrap_or(false);
                if let Some(a) = debil.upgrade() {
                    let ui = a.dialogo();
                    let p = pregunta.trim().trim_end_matches(':').to_string();
                    let es_clave = p.to_lowercase().starts_with("password") || p.to_lowercase().starts_with("contraseña");
                    ui.pista.set_text(if es_clave { "Contraseña" } else { &p });
                    ui.clave.set_show_peek_icon(!eco);
                    ui.clave.set_sensitive(true);
                    ui.aceptar.set_sensitive(true);
                    ui.clave.grab_focus();
                }
                None
            }
        });
        for senal in ["show-error", "show-info"] {
            let debil = debil.clone();
            s.0.connect_local(senal, false, move |v| {
                let texto: String = v.get(1).and_then(|x| x.get().ok()).unwrap_or_default();
                if let Some(a) = debil.upgrade() {
                    let ui = a.dialogo();
                    ui.error.set_text(texto.trim());
                    ui.error.set_visible(!texto.trim().is_empty());
                }
                None
            });
        }
        s.0.connect_local("completed", false, move |v| {
            let ok: bool = v.get(1).and_then(|x| x.get().ok()).unwrap_or(false);
            if let Some(a) = debil.upgrade() {
                // La sesión no se suelta dentro de su propia señal.
                glib::idle_add_local_once(move || {
                    a.sesion.borrow_mut().take();
                    if ok {
                        a.terminar(true, None);
                    } else if a.actual.borrow().is_some() {
                        a.fallo();
                    }
                });
            }
            None
        });
        s.iniciar();
        *self.sesion.borrow_mut() = Some(s);
    }

    fn enviar(self: &Rc<Self>) {
        let ui = self.dialogo();
        let mut texto = ui.clave.text().to_string();
        if let Some(s) = self.sesion.borrow().as_ref() {
            ui.clave.set_sensitive(false);
            ui.aceptar.set_sensitive(false);
            ui.error.set_visible(false);
            s.responder(&texto);
        }
        zeroize::Zeroize::zeroize(&mut texto);
        ui.clave.set_text("");
    }

    fn fallo(self: &Rc<Self>) {
        let ui = self.dialogo();
        ui.error.set_text("Contraseña incorrecta. Inténtalo otra vez.");
        ui.error.set_visible(true);
        // Una sacudida corta, como en el bloqueo.
        ui.tarjeta.add_css_class("sacudir");
        let t = ui.tarjeta.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(450), move || t.remove_css_class("sacudir"));
        self.intentar();
    }

    /// Cierra la petición actual (concedida, cancelada o con error) y pasa a la siguiente.
    fn terminar(self: &Rc<Self>, ok: bool, error: Option<&str>) {
        if let Some(s) = self.sesion.borrow_mut().take() {
            s.cancelar();
        }
        if let Some(p) = self.actual.borrow_mut().take() {
            if ok {
                p.respuesta.return_value(None);
            } else {
                p.respuesta.return_dbus_error(
                    "org.freedesktop.PolicyKit1.Error.Cancelled",
                    error.unwrap_or("El usuario canceló la autorización"),
                );
            }
        }
        self.esconder();
        // Un respiro antes de la siguiente, para que se note el cambio.
        let a = self.clone();
        glib::timeout_add_local_once(std::time::Duration::from_millis(200), move || {
            if a.actual.borrow().is_none() {
                a.siguiente();
            }
        });
    }

    fn cancelar_cookie(self: &Rc<Self>, cookie: &str) {
        let es_actual = self.actual.borrow().as_ref().is_some_and(|p| p.cookie == cookie);
        if es_actual {
            self.terminar(false, Some("Cancelada por quien la pidió"));
            return;
        }
        let mut cola = self.cola.borrow_mut();
        if let Some(i) = cola.iter().position(|p| p.cookie == cookie) {
            let p = cola.remove(i).unwrap();
            p.respuesta.return_dbus_error("org.freedesktop.PolicyKit1.Error.Cancelled", "Cancelada");
        }
    }

    fn esconder(&self) {
        if let Some(ui) = self.ui.borrow().as_ref() {
            ui.clave.set_text("");
            ui.ventana.set_visible(false);
        }
    }

    // ── Ventana ──

    fn dialogo(self: &Rc<Self>) -> Dialogo {
        if let Some(d) = self.ui.borrow().as_ref() {
            return d.clone();
        }
        let ventana = gtk::ApplicationWindow::new(&self.app);
        ventana.init_layer_shell();
        ventana.set_namespace(Some("lumen-permiso"));
        ventana.set_layer(Layer::Overlay);
        for borde in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
            ventana.set_anchor(borde, true);
        }
        ventana.set_exclusive_zone(-1);
        ventana.set_keyboard_mode(KeyboardMode::Exclusive);
        ventana.add_css_class("panel");
        ventana.add_css_class("velo");

        let tarjeta = gtk::Box::new(gtk::Orientation::Vertical, 14);
        tarjeta.add_css_class("tarjeta");
        tarjeta.add_css_class("permiso");
        tarjeta.set_halign(gtk::Align::Center);
        tarjeta.set_valign(gtk::Align::Center);
        tarjeta.set_size_request(420, -1);

        let icono = gtk::Image::from_icon_name("system-lock-screen-symbolic");
        icono.set_pixel_size(40);
        icono.add_css_class("permiso-icono");
        tarjeta.append(&icono);
        let titulo = gtk::Label::new(Some("Se necesita autorización"));
        titulo.add_css_class("subtitulo");
        tarjeta.append(&titulo);
        let mensaje = gtk::Label::new(None);
        mensaje.set_wrap(true);
        mensaje.set_justify(gtk::Justification::Center);
        mensaje.set_max_width_chars(44);
        mensaje.add_css_class("tenue");
        tarjeta.append(&mensaje);

        // Quién se autentica.
        let quien = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        quien.set_halign(gtk::Align::Center);
        quien.set_margin_top(4);
        let inicial = gtk::Label::new(None);
        inicial.add_css_class("permiso-inicial");
        let usuario = gtk::Label::new(None);
        usuario.add_css_class("fuerte");
        quien.append(&inicial);
        quien.append(&usuario);
        tarjeta.append(&quien);

        let pista = gtk::Label::new(Some("Contraseña"));
        pista.add_css_class("tenue");
        pista.set_halign(gtk::Align::Start);
        let clave = gtk::PasswordEntry::new();
        clave.set_show_peek_icon(true);
        clave.add_css_class("dialogo-entrada");
        clave.set_hexpand(true);
        let error = gtk::Label::new(None);
        error.add_css_class("permiso-error");
        error.set_wrap(true);
        error.set_visible(false);
        let campo = gtk::Box::new(gtk::Orientation::Vertical, 6);
        campo.append(&pista);
        campo.append(&clave);
        campo.append(&error);
        tarjeta.append(&campo);

        let detalles = gtk::Label::new(None);
        detalles.add_css_class("tenue");
        detalles.add_css_class("permiso-detalles");
        detalles.set_wrap(true);
        detalles.set_wrap_mode(gtk::pango::WrapMode::WordChar);
        detalles.set_xalign(0.0);
        detalles.set_selectable(true);
        let mas = gtk::Expander::new(Some("Detalles"));
        mas.add_css_class("permiso-mas");
        mas.set_child(Some(&detalles));
        tarjeta.append(&mas);

        let cancelar = gtk::Button::with_label("Cancelar");
        cancelar.add_css_class("ajustes-boton");
        let aceptar = gtk::Button::with_label("Autorizar");
        aceptar.add_css_class("ajustes-boton");
        aceptar.add_css_class("destacado");
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        fila.set_homogeneous(true);
        fila.append(&cancelar);
        fila.append(&aceptar);
        tarjeta.append(&fila);
        ventana.set_child(Some(&tarjeta));

        let debil = Rc::downgrade(self);
        cancelar.connect_clicked({
            let debil = debil.clone();
            move |_| {
                if let Some(a) = debil.upgrade() {
                    a.terminar(false, None);
                }
            }
        });
        aceptar.connect_clicked({
            let debil = debil.clone();
            move |_| {
                if let Some(a) = debil.upgrade() {
                    a.enviar();
                }
            }
        });
        clave.connect_activate({
            let debil = debil.clone();
            move |_| {
                if let Some(a) = debil.upgrade() {
                    a.enviar();
                }
            }
        });
        let teclas = gtk::EventControllerKey::new();
        teclas.set_propagation_phase(gtk::PropagationPhase::Capture);
        teclas.connect_key_pressed(move |_, tecla, _, _| {
            if tecla == gdk::Key::Escape {
                if let Some(a) = debil.upgrade() {
                    a.terminar(false, None);
                }
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        ventana.add_controller(teclas);

        let d = Dialogo {
            ventana,
            mensaje,
            usuario,
            inicial,
            clave,
            pista,
            error,
            detalles,
            aceptar,
            tarjeta,
        };
        *self.ui.borrow_mut() = Some(d.clone());
        d
    }
}

/// A quién se registra el agente: la sesión de logind (o, para pruebas, un
/// proceso concreto con LUMEN_POLKIT_PID).
fn sujeto() -> (String, HashMap<String, glib::Variant>) {
    let mut d: HashMap<String, glib::Variant> = HashMap::new();
    if let Some(pid) = std::env::var("LUMEN_POLKIT_PID").ok().and_then(|p| p.parse::<u32>().ok()) {
        d.insert("pid".into(), pid.to_variant());
        d.insert("start-time".into(), inicio_proceso(pid).to_variant());
        d.insert("uid".into(), (unsafe { libc::getuid() } as i32).to_variant());
        return ("unix-process".into(), d);
    }
    let sesion = std::env::var("XDG_SESSION_ID").unwrap_or_default();
    d.insert("session-id".into(), sesion.to_variant());
    ("unix-session".into(), d)
}

/// Campo 22 de /proc/PID/stat: cuándo arrancó el proceso (en tics).
fn inicio_proceso(pid: u32) -> u64 {
    let stat = std::fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
    // El nombre va entre paréntesis y puede tener espacios: se cuenta desde el último «)».
    stat.rsplit_once(')')
        .and_then(|(_, resto)| resto.split_whitespace().nth(19))
        .and_then(|s| s.parse().ok())
        .unwrap_or(0)
}

/// De las identidades que acepta polkit, el usuario actual si vale (directo o
/// por pertenecer a un grupo de la lista); si no, el primer usuario de la lista.
fn elegir_usuario(lista: &glib::Variant) -> u32 {
    let yo = unsafe { libc::getuid() };
    let mut usuarios = Vec::new();
    let mut grupos = Vec::new();
    for i in 0..lista.n_children() {
        let ident = lista.child_value(i);
        let tipo = ident.child_value(0).str().unwrap_or("").to_string();
        let dic = glib::VariantDict::new(Some(&ident.child_value(1)));
        let num = |k: &str| {
            dic.lookup_value(k, None)
                .and_then(|v| v.get::<u32>().or_else(|| v.get::<i32>().map(|n| n as u32)))
        };
        match tipo.as_str() {
            "unix-user" => usuarios.extend(num("uid")),
            "unix-group" => grupos.extend(num("gid")),
            _ => {}
        }
    }
    if usuarios.contains(&yo) || grupos.iter().any(|g| en_grupo(yo, *g)) {
        return yo;
    }
    usuarios.first().copied().unwrap_or(yo)
}

fn en_grupo(uid: u32, gid: u32) -> bool {
    unsafe {
        let pw = libc::getpwuid(uid);
        if pw.is_null() {
            return false;
        }
        if (*pw).pw_gid == gid {
            return true;
        }
        let mut n: c_int = 64;
        let mut grupos = vec![0 as libc::gid_t; n as usize];
        if libc::getgrouplist((*pw).pw_name, (*pw).pw_gid, grupos.as_mut_ptr(), &mut n) < 0 {
            grupos.resize(n.max(0) as usize, 0);
            libc::getgrouplist((*pw).pw_name, (*pw).pw_gid, grupos.as_mut_ptr(), &mut n);
        }
        grupos.truncate(n.max(0) as usize);
        grupos.contains(&gid)
    }
}

fn nombre_usuario(uid: u32) -> String {
    unsafe {
        let pw = libc::getpwuid(uid);
        if pw.is_null() {
            return format!("uid {uid}");
        }
        // El nombre completo (campo GECOS) si lo hay; si no, el de usuario.
        let gecos = CStr::from_ptr((*pw).pw_gecos).to_string_lossy();
        let completo = gecos.split(',').next().unwrap_or("").trim().to_string();
        if completo.is_empty() {
            CStr::from_ptr((*pw).pw_name).to_string_lossy().into_owned()
        } else {
            completo
        }
    }
}

/// Nombre del programa con ese PID (lo que se ve en /proc/PID/cmdline).
fn programa_de(pid: &str) -> Option<String> {
    let pid = pid.split(',').next()?.trim();
    let linea = std::fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let partes: Vec<String> = linea
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect();
    let primero = partes.first()?;
    let nombre = std::path::Path::new(primero).file_name()?.to_string_lossy().into_owned();
    Some(nombre)
}

/// Algunos mensajes de polkit llegan en inglés aunque el sistema esté en
/// español: los más comunes se traducen aquí.
fn traducir(m: &str) -> String {
    let m = m.trim();
    let tabla = [
        ("Authentication is needed to run", "Hace falta autorización para ejecutar"),
        ("Authentication is required to mount", "Hace falta autorización para montar"),
        ("Authentication is required to unmount", "Hace falta autorización para desmontar"),
        ("Authentication is required to format", "Hace falta autorización para formatear"),
        ("Authentication is required to modify", "Hace falta autorización para modificar"),
        ("Authentication is required to", "Hace falta autorización para"),
        ("Authentication is needed to", "Hace falta autorización para"),
        ("as the super user", "como administrador"),
    ];
    let mut s = m.to_string();
    for (en, es) in tabla {
        s = s.replace(en, es);
    }
    s
}
