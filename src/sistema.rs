//! Estado del equipo: volumen, brillo, batería y red.
//! Un hilo lo consulta cada segundo y solo avisa cuando algo cambia.

use gtk::prelude::*;
use gtk::{gio, glib};
use std::process::{Command, Stdio};
use std::sync::OnceLock;
use std::sync::mpsc;
use std::time::Duration;

#[derive(Clone, PartialEq, Debug, Default)]
pub enum Red {
    #[default]
    Nada,
    Cable,
    Wifi {
        nombre: String,
        senal: u32,
    },
}

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Sis {
    pub vol: u32,
    pub mudo: bool,
    pub brillo: u32,
    /// (porcentaje, enchufada)
    pub bateria: Option<(u32, bool)>,
    pub red: Red,
    pub wifi_activo: bool,
    pub bluetooth: bool,
    /// Nombres de los aparatos Bluetooth conectados.
    pub bt_conectados: Vec<String>,
    /// Si el sonido sale por un aparato Bluetooth, su nombre.
    pub salida_bt: Option<String>,
    /// power-saver | balanced | performance ("" si no hay power-profiles-daemon)
    pub perfil: String,
    /// `Some(silenciado)` del micrófono por defecto; `None` si no hay micrófono.
    pub micro: Option<bool>,
}

static AVISO: OnceLock<mpsc::Sender<()>> = OnceLock::new();

/// Pide una lectura inmediata (tras cambiar algo nosotros mismos).
pub fn refrescar() {
    if let Some(tx) = AVISO.get() {
        let _ = tx.send(());
    }
}

pub fn vigilar() -> async_channel::Receiver<Sis> {
    let (tx, rx) = async_channel::unbounded();
    let (aviso_tx, aviso_rx) = mpsc::channel();
    let _ = AVISO.set(aviso_tx);
    // Conectar o desconectar unos audífonos se ve al momento, no a los 4 s.
    crate::bluetooth::al_cambiar_conexion(refrescar);
    std::thread::spawn(move || {
        let mut ultimo: Option<Sis> = None;
        let mut lento = Sis::default();
        let mut vuelta = 0u32;
        loop {
            // Red, bluetooth y perfil cambian poco: cada 4 s o cuando nos avisan.
            let pedido = aviso_rx.recv_timeout(Duration::from_secs(1)).is_ok();
            while aviso_rx.try_recv().is_ok() {}
            if pedido || vuelta % 4 == 0 {
                let (red, wifi_activo) = leer_red();
                lento.red = red;
                lento.wifi_activo = wifi_activo;
                lento.bluetooth = leer_bluetooth();
                lento.bt_conectados = if lento.bluetooth {
                    crate::bluetooth::conectados()
                } else {
                    Vec::new()
                };
                lento.perfil = perfil_actual();
                lento.micro = leer_micro();
            }
            vuelta = vuelta.wrapping_add(1);
            let (vol, mudo) = leer_volumen();
            let s = Sis {
                vol,
                mudo,
                brillo: leer_brillo(),
                bateria: leer_bateria(),
                // La salida cambia sola un par de segundos después de conectar:
                // se mira cada segundo, pero solo si hay algo conectado.
                salida_bt: if lento.bt_conectados.is_empty() { None } else { leer_salida_bt() },
                ..lento.clone()
            };
            if ultimo.as_ref() != Some(&s) {
                if tx.send_blocking(s.clone()).is_err() {
                    return;
                }
                ultimo = Some(s);
            }
        }
    });
    rx
}

fn salida(prog: &str, args: &[&str]) -> String {
    Command::new(prog)
        .args(args)
        .stderr(Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default()
}

/// Ejecuta una orden sin bloquear la interfaz y relee el estado al terminar.
pub fn ejecutar(prog: &str, args: &[&str]) {
    let prog = prog.to_string();
    let args: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    std::thread::spawn(move || {
        let _ = Command::new(&prog)
            .args(&args)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        refrescar();
    });
}

/// Orden de shell para suspender, reiniciar o apagar (`suspend`, `reboot`,
/// `poweroff`): con systemd, `systemctl`; sin él (Void, Alpine…), `loginctl`
/// de elogind. Se decide al ejecutarla, así sirve en cualquier distro.
pub fn orden_energia(accion: &str) -> String {
    format!(
        "if [ -d /run/systemd/system ]; then systemctl {accion}; \
         elif command -v loginctl >/dev/null 2>&1; then loginctl {accion}; fi"
    )
}

/// Lanza un programa suelto (no esperamos a que termine).
pub fn lanzar(orden: &str) {
    let orden = orden.to_string();
    std::thread::spawn(move || {
        let _ = Command::new("sh")
            .args(["-c", &orden])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    });
}

fn leer(ruta: &str) -> Option<String> {
    std::fs::read_to_string(ruta).ok().map(|s| s.trim().to_string())
}

// ── Volumen ────────────────────────────────────────────────────────────────

fn leer_volumen() -> (u32, bool) {
    // "Volume: 0.45 [MUTED]"
    let txt = salida("wpctl", &["get-volume", "@DEFAULT_AUDIO_SINK@"]);
    let vol = txt
        .split_whitespace()
        .nth(1)
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(0.0);
    ((vol * 100.0).round() as u32, txt.contains("MUTED"))
}

fn leer_micro() -> Option<bool> {
    let txt = salida("wpctl", &["get-volume", "@DEFAULT_AUDIO_SOURCE@"]);
    txt.starts_with("Volume:").then(|| txt.contains("MUTED"))
}

/// El nombre del aparato si la salida de sonido por defecto es Bluetooth.
fn leer_salida_bt() -> Option<String> {
    salida_bt_de(&salida("wpctl", &["inspect", "@DEFAULT_AUDIO_SINK@"]))
}

fn salida_bt_de(inspeccion: &str) -> Option<String> {
    // Líneas como «  * node.description = "JBL TUNE510BT"».
    let valor = |clave: &str| {
        inspeccion.lines().find_map(|l| {
            let (k, v) = l.trim_start_matches([' ', '*']).split_once(" = ")?;
            (k == clave).then(|| v.trim().trim_matches('"').to_string())
        })
    };
    if valor("device.api").as_deref() != Some("bluez5") {
        return None;
    }
    Some(valor("node.description").filter(|n| !n.is_empty()).unwrap_or_else(|| "Bluetooth".into()))
}

pub fn volumen(pct: u32) {
    let v = format!("{}%", pct.min(100));
    ejecutar("wpctl", &["set-volume", "@DEFAULT_AUDIO_SINK@", &v]);
}

pub fn volumen_paso(paso: i32) {
    let v = format!("{}%{}", paso.abs(), if paso < 0 { "-" } else { "+" });
    // En otro hilo y en orden (quitar el silencio y luego subir): si PipeWire
    // se cuelga, no se cuelga la interfaz con él.
    std::thread::spawn(move || {
        if paso > 0 {
            let _ = Command::new("wpctl")
                .args(["set-mute", "@DEFAULT_AUDIO_SINK@", "0"])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
        let _ = Command::new("wpctl")
            .args(["set-volume", "-l", "1.0", "@DEFAULT_AUDIO_SINK@", &v])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        refrescar();
    });
}

pub fn volumen_mudo() {
    ejecutar("wpctl", &["set-mute", "@DEFAULT_AUDIO_SINK@", "toggle"]);
}

pub fn micro_mudo() {
    // Se espera a wpctl y se relee: el panel enseña el estado nuevo al momento.
    std::thread::spawn(|| {
        let _ = Command::new("wpctl")
            .args(["set-mute", "@DEFAULT_AUDIO_SOURCE@", "toggle"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
        refrescar();
    });
}

pub fn icono_volumen(s: &Sis) -> &'static str {
    match (s.mudo, s.vol) {
        (true, _) | (_, 0) => "audio-volume-muted-symbolic",
        (_, 1..=33) => "audio-volume-low-symbolic",
        (_, 34..=66) => "audio-volume-medium-symbolic",
        _ => "audio-volume-high-symbolic",
    }
}

// ── Brillo ─────────────────────────────────────────────────────────────────

fn dir_brillo() -> Option<&'static str> {
    static DIR: OnceLock<Option<String>> = OnceLock::new();
    DIR.get_or_init(|| {
        std::fs::read_dir("/sys/class/backlight")
            .ok()?
            .flatten()
            .next()
            .map(|e| e.path().to_string_lossy().into_owned())
    })
    .as_deref()
}

fn leer_brillo() -> u32 {
    let Some(dir) = dir_brillo() else { return 0 };
    let num = |f: &str| {
        leer(&format!("{dir}/{f}"))
            .and_then(|v| v.parse::<f64>().ok())
            .unwrap_or(0.0)
    };
    let max = num("max_brightness");
    if max <= 0.0 {
        return 0;
    }
    (num("brightness") * 100.0 / max).round() as u32
}

pub fn hay_brillo() -> bool {
    dir_brillo().is_some()
}

pub fn brillo(pct: u32) {
    let v = format!("{}%", pct.clamp(1, 100));
    ejecutar("brightnessctl", &["-q", "set", &v]);
}

pub fn brillo_paso(paso: i32) {
    brillo((leer_brillo() as i32 + paso).clamp(1, 100) as u32);
}

// ── Batería ────────────────────────────────────────────────────────────────

fn leer_bateria() -> Option<(u32, bool)> {
    let dir = std::fs::read_dir("/sys/class/power_supply").ok()?;
    for e in dir.flatten() {
        let p = e.path();
        let p = p.to_string_lossy();
        if leer(&format!("{p}/type")).as_deref() == Some("Battery")
            && let Some(cap) = leer(&format!("{p}/capacity")).and_then(|c| c.parse().ok())
        {
            let estado = leer(&format!("{p}/status")).unwrap_or_default();
            return Some((cap, estado != "Discharging"));
        }
    }
    None
}

/// Batería que admite límite de carga según UPower:
/// (ruta D-Bus, límite activado, % donde para de cargar).
pub fn limite_carga() -> Option<(String, bool, u32)> {
    let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok()?;
    let llamar = |ruta: &str, interfaz: &str, metodo: &str, args: glib::Variant| {
        bus.call_sync(
            Some("org.freedesktop.UPower"),
            ruta,
            interfaz,
            metodo,
            Some(&args),
            None,
            gio::DBusCallFlags::NONE,
            2000,
            gio::Cancellable::NONE,
        )
        .ok()
    };
    let lista = llamar("/org/freedesktop/UPower", "org.freedesktop.UPower", "EnumerateDevices", ().to_variant())?;
    let rutas = lista.child_value(0);
    let prop = |ruta: &str, nombre: &str| {
        llamar(
            ruta,
            "org.freedesktop.DBus.Properties",
            "Get",
            ("org.freedesktop.UPower.Device", nombre).to_variant(),
        )
        .and_then(|v| v.child_value(0).as_variant())
    };
    (0..rutas.n_children()).find_map(|i| {
        let ruta = rutas.child_value(i).str()?.to_string();
        if prop(&ruta, "ChargeThresholdSupported")?.get::<bool>() != Some(true) {
            return None;
        }
        let activo = prop(&ruta, "ChargeThresholdEnabled").and_then(|v| v.get::<bool>()).unwrap_or(false);
        let fin = prop(&ruta, "ChargeEndThreshold").and_then(|v| v.get::<u32>()).filter(|f| *f > 0 && *f <= 100);
        Some((ruta, activo, fin.unwrap_or(80)))
    })
}

/// Enciende o apaga el límite de carga (polkit lo deja a la sesión activa sin
/// contraseña). `luego` recibe el error, si lo hubo.
pub fn poner_limite_carga(ruta: &str, activar: bool, luego: impl FnOnce(Result<(), String>) + 'static) {
    let Ok(bus) = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) else {
        luego(Err("No se pudo hablar con UPower.".into()));
        return;
    };
    bus.call(
        Some("org.freedesktop.UPower"),
        ruta,
        "org.freedesktop.UPower.Device",
        "EnableChargeThreshold",
        Some(&(activar,).to_variant()),
        None,
        gio::DBusCallFlags::ALLOW_INTERACTIVE_AUTHORIZATION,
        -1,
        gio::Cancellable::NONE,
        move |r| luego(r.map(|_| ()).map_err(|e| e.message().to_string())),
    );
}

pub fn icono_bateria(pct: u32, enchufada: bool) -> String {
    let nivel = (pct.min(100) + 5) / 10 * 10;
    if enchufada {
        format!("battery-level-{nivel}-charging-symbolic")
    } else {
        format!("battery-level-{nivel}-symbolic")
    }
}

// ── Red ────────────────────────────────────────────────────────────────────

fn leer_red() -> (Red, bool) {
    let wifi_activo = salida("nmcli", &["-t", "radio", "wifi"]).trim() == "enabled";
    let mut red = Red::Nada;
    // TIPO:ESTADO:CONEXIÓN
    for linea in salida("nmcli", &["-t", "-f", "TYPE,STATE,CONNECTION", "device"]).lines() {
        let mut c = linea.splitn(3, ':');
        let (tipo, estado, nombre) = (
            c.next().unwrap_or(""),
            c.next().unwrap_or(""),
            c.next().unwrap_or(""),
        );
        if estado != "connected" {
            continue;
        }
        match tipo {
            "ethernet" => return (Red::Cable, wifi_activo),
            "wifi" => {
                red = Red::Wifi {
                    nombre: nombre.to_string(),
                    senal: senal_wifi(),
                }
            }
            _ => {}
        }
    }
    (red, wifi_activo)
}

fn senal_wifi() -> u32 {
    salida(
        "nmcli",
        &["-t", "-f", "IN-USE,SIGNAL", "device", "wifi", "list", "--rescan", "no"],
    )
    .lines()
    .find_map(|l| l.strip_prefix("*:").and_then(|s| s.parse().ok()))
    .unwrap_or(0)
}

pub fn icono_red(red: &Red, wifi_activo: bool) -> &'static str {
    match red {
        Red::Cable => "network-wired-symbolic",
        Red::Wifi { senal, .. } => match senal {
            0..=20 => "network-wireless-signal-none-symbolic",
            21..=40 => "network-wireless-signal-weak-symbolic",
            41..=60 => "network-wireless-signal-ok-symbolic",
            61..=80 => "network-wireless-signal-good-symbolic",
            _ => "network-wireless-signal-excellent-symbolic",
        },
        Red::Nada if wifi_activo => "network-wireless-offline-symbolic",
        Red::Nada => "network-wireless-disabled-symbolic",
    }
}

pub fn wifi(activo: bool) {
    ejecutar("nmcli", &["radio", "wifi", if activo { "on" } else { "off" }]);
}

/// Todas las radios (Wi-Fi, Bluetooth…) bloqueadas por software.
pub fn modo_avion() -> bool {
    let Ok(dir) = std::fs::read_dir("/sys/class/rfkill") else {
        return false;
    };
    let mut alguna = false;
    for e in dir.flatten() {
        alguna = true;
        if leer(&format!("{}/soft", e.path().display())).as_deref() != Some("1") {
            return false;
        }
    }
    alguna
}

/// Bloquea o desbloquea todas las radios escribiendo en /dev/rfkill
/// (la sesión activa tiene permiso por uaccess; no hace falta root).
pub fn poner_modo_avion(activar: bool) {
    use std::io::Write;
    // struct rfkill_event { u32 idx; u8 type; u8 op; u8 soft; u8 hard; }
    // type 0 = todas, op 3 = cambiar todas.
    let mut ev = [0u8; 8];
    ev[4] = 0;
    ev[5] = 3;
    ev[6] = activar as u8;
    let r = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/rfkill")
        .and_then(|mut f| f.write_all(&ev));
    if let Err(e) = r {
        eprintln!("lumen: /dev/rfkill: {e}");
    }
    // NetworkManager recuerda su propio interruptor del Wi-Fi.
    if !activar {
        wifi(true);
    }
    refrescar();
}

// ── Radios que tiene el equipo ─────────────────────────────────────────────

/// ¿Tiene el equipo Wi-Fi? Cuenta aunque esté apagado o bloqueado.
pub fn hay_wifi() -> bool {
    hay_algo_en("/sys/class/ieee80211") || hay_rfkill("wlan")
}

/// ¿Tiene el equipo Bluetooth? Cuenta aunque esté apagado o bloqueado.
pub fn hay_bluetooth() -> bool {
    hay_algo_en("/sys/class/bluetooth") || hay_rfkill("bluetooth")
}

fn hay_algo_en(dir: &str) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut d| d.next().is_some())
}

fn hay_rfkill(tipo: &str) -> bool {
    std::fs::read_dir("/sys/class/rfkill").is_ok_and(|dir| {
        dir.flatten()
            .any(|e| leer(&format!("{}/type", e.path().display())).as_deref() == Some(tipo))
    })
}

// ── Bluetooth ──────────────────────────────────────────────────────────────

fn leer_bluetooth() -> bool {
    // rfkill no necesita que bluetoothd esté despierto.
    let Ok(dir) = std::fs::read_dir("/sys/class/rfkill") else {
        return false;
    };
    dir.flatten().any(|e| {
        let p = e.path();
        let p = p.to_string_lossy();
        leer(&format!("{p}/type")).as_deref() == Some("bluetooth")
            && leer(&format!("{p}/soft")).as_deref() == Some("0")
    })
}

pub fn bluetooth(activo: bool) {
    ejecutar("rfkill", &[if activo { "unblock" } else { "block" }, "bluetooth"]);
}

// ── Energía y multimedia ───────────────────────────────────────────────────

// Perfil de energía por D-Bus (power-profiles-daemon o tuned-ppd). Con tuned-ppd
// (Fedora) no hay `powerprofilesctl`: se habla con el servicio por busctl.
const PPD: [&str; 4] = [
    "org.freedesktop.UPower.PowerProfiles",
    "/org/freedesktop/UPower/PowerProfiles",
    "org.freedesktop.UPower.PowerProfiles",
    "ActiveProfile",
];

fn hay_powerprofilesctl() -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("powerprofilesctl").is_file()))
}

pub fn perfil(nombre: &str) {
    if hay_powerprofilesctl() {
        ejecutar("powerprofilesctl", &["set", nombre]);
    } else {
        ejecutar("busctl", &["--system", "set-property", PPD[0], PPD[1], PPD[2], PPD[3], "s", nombre]);
    }
}

pub fn media(orden: &str) {
    ejecutar("playerctl", &[orden]);
}

/// (título, artista, sonando) del reproductor activo, si hay alguno.
pub fn media_actual() -> Option<(String, String, bool)> {
    let txt = salida(
        "playerctl",
        &["metadata", "--format", "{{status}}\n{{title}}\n{{artist}}"],
    );
    let mut l = txt.lines();
    let estado = l.next()?;
    let titulo = l.next().unwrap_or("").to_string();
    if titulo.is_empty() {
        return None;
    }
    Some((titulo, l.next().unwrap_or("").to_string(), estado == "Playing"))
}

// ── Trabajo en segundo plano ───────────────────────────────────────────────

/// Ejecuta `trabajo` en un hilo y entrega el resultado a `luego` en el hilo de la interfaz.
pub fn en_hilo<T: Send + 'static>(
    trabajo: impl FnOnce() -> T + Send + 'static,
    luego: impl FnOnce(T) + 'static,
) {
    let (tx, rx) = async_channel::bounded(1);
    std::thread::spawn(move || {
        let _ = tx.send_blocking(trabajo());
    });
    gtk::glib::spawn_future_local(async move {
        if let Ok(v) = rx.recv().await {
            luego(v);
        }
    });
}

/// Como `salida`, pero distingue el fallo y devuelve su mensaje.
fn resultado(prog: &str, args: &[&str]) -> Result<(), String> {
    let o = Command::new(prog)
        .args(args)
        .output()
        .map_err(|e| format!("{prog}: {e}"))?;
    if o.status.success() {
        return Ok(());
    }
    let texto = String::from_utf8_lossy(if o.stderr.is_empty() { &o.stdout } else { &o.stderr });
    Err(texto.lines().last().unwrap_or("falló").trim().to_string())
}

// ── Redes Wi-Fi ────────────────────────────────────────────────────────────

#[derive(Clone, Debug)]
pub struct RedWifi {
    pub nombre: String,
    pub senal: u32,
    pub segura: bool,
    /// Tal como la da nmcli («WPA2», «WPA3», «WEP»…), para crear la conexión.
    pub seguridad: String,
    pub activa: bool,
    /// Ya hay una conexión guardada con su contraseña.
    pub conocida: bool,
}

/// Redes a la vista, la activa primero y luego por señal. Bloquea: usar con `en_hilo`.
pub fn redes_wifi(buscar: bool) -> Vec<RedWifi> {
    let guardadas: Vec<String> = salida("nmcli", &["-t", "-f", "TYPE,NAME", "connection", "show"])
        .lines()
        .filter_map(|l| l.strip_prefix("802-11-wireless:"))
        .map(|n| n.replace("\\:", ":"))
        .collect();
    let modo = if buscar { "yes" } else { "no" };
    let mut redes: Vec<RedWifi> = Vec::new();
    // EN-USO:SEÑAL:SEGURIDAD:NOMBRE (nmcli escapa los «:» del nombre como «\:»)
    for linea in salida(
        "nmcli",
        &["-t", "-f", "IN-USE,SIGNAL,SECURITY,SSID", "device", "wifi", "list", "--rescan", modo],
    )
    .lines()
    {
        let mut c = linea.splitn(4, ':');
        let (uso, senal, seguridad, nombre) = (
            c.next().unwrap_or(""),
            c.next().unwrap_or(""),
            c.next().unwrap_or(""),
            c.next().unwrap_or("").replace("\\:", ":"),
        );
        if nombre.is_empty() {
            continue;
        }
        let red = RedWifi {
            conocida: guardadas.contains(&nombre),
            nombre,
            senal: senal.parse().unwrap_or(0),
            segura: !seguridad.is_empty() && seguridad != "--",
            seguridad: seguridad.to_string(),
            activa: uso == "*",
        };
        // Un mismo nombre puede salir por varios puntos de acceso: queda el mejor.
        match redes.iter_mut().find(|r| r.nombre == red.nombre) {
            Some(r) if red.activa || (red.senal > r.senal && !r.activa) => *r = red,
            Some(_) => {}
            None => redes.push(red),
        }
    }
    redes.sort_by_key(|r| (!r.activa, std::cmp::Reverse(r.senal)));
    redes
}

/// Bloquea hasta conectar o fallar: usar con `en_hilo`.
pub fn wifi_conectar(red: &RedWifi, clave: Option<&str>) -> Result<(), String> {
    let r = match clave {
        // La clave va por la entrada estándar, nunca en la línea de órdenes.
        Some(c) => crate::ajustes_red::conectar_nueva(&red.nombre, &red.seguridad, Some(c), false),
        None if red.conocida => resultado("nmcli", &["connection", "up", "id", &red.nombre]),
        None => resultado("nmcli", &["device", "wifi", "connect", &red.nombre]),
    };
    refrescar();
    r
}

pub fn icono_senal(senal: u32) -> &'static str {
    icono_red(
        &Red::Wifi {
            nombre: String::new(),
            senal,
        },
        true,
    )
}

// ── Dispositivos de sonido (para la ventana de ajustes) ────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct Audio {
    /// Nombre interno, el que entiende `pactl`.
    pub id: String,
    pub nombre: String,
    pub volumen: u32,
    pub mudo: bool,
    pub elegido: bool,
}

/// Salidas (`entrada = false`) o micrófonos (`true`). Bloquea: usar con `en_hilo`.
pub fn audios(entrada: bool) -> Vec<Audio> {
    let (lista, defecto) = if entrada {
        ("sources", "get-default-source")
    } else {
        ("sinks", "get-default-sink")
    };
    let elegido = salida("pactl", &[defecto]).trim().to_string();
    let datos: serde_json::Value =
        serde_json::from_str(&salida("pactl", &["-f", "json", "list", lista])).unwrap_or_default();
    // El JSON de pactl estropea los textos con acentos («(null)»): los nombres
    // se sacan de la salida en texto, que sí los trae bien.
    let nombres = Command::new("pactl")
        .args(["list", lista])
        .env("LC_ALL", "C")
        .output()
        .map(|o| nombres_pactl(&String::from_utf8_lossy(&o.stdout)))
        .unwrap_or_default();
    datos
        .as_array()
        .map(|v| v.as_slice())
        .unwrap_or_default()
        .iter()
        .filter_map(|d| {
            let id = d["name"].as_str()?.to_string();
            // Los «monitor» son la propia salida vista como entrada: no son micrófonos.
            if entrada && d["monitor_source"].as_str().is_some_and(|m| !m.is_empty()) {
                return None;
            }
            let volumen = d["volume"]
                .as_object()
                .and_then(|canales| canales.values().next())
                .and_then(|c| c["value_percent"].as_str())
                .and_then(|p| p.trim_end_matches('%').trim().parse().ok())
                .unwrap_or(0);
            Some(Audio {
                elegido: id == elegido,
                nombre: nombres
                    .iter()
                    .find(|(n, _)| *n == id)
                    .map(|(_, d)| d.clone())
                    .or_else(|| d["description"].as_str().filter(|t| *t != "(null)").map(String::from))
                    .or_else(|| d["properties"]["device.description"].as_str().map(String::from))
                    .unwrap_or_else(|| id.clone()),
                volumen,
                mudo: d["mute"].as_bool().unwrap_or(false),
                id,
            })
        })
        .collect()
}

/// Pares (Name, Description) de `LC_ALL=C pactl list sinks|sources`.
fn nombres_pactl(texto: &str) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let mut nombre = None;
    for l in texto.lines() {
        let l = l.trim();
        if let Some(n) = l.strip_prefix("Name: ") {
            nombre = Some(n.to_string());
        } else if let Some(d) = l.strip_prefix("Description: ")
            && let Some(n) = nombre.take()
        {
            v.push((n, d.to_string()));
        }
    }
    v
}

pub fn audio_elegir(entrada: bool, id: &str) {
    let orden = if entrada { "set-default-source" } else { "set-default-sink" };
    ejecutar("pactl", &[orden, id]);
}

pub fn audio_volumen(entrada: bool, pct: u32) {
    let (orden, destino) = if entrada {
        ("set-source-volume", "@DEFAULT_SOURCE@")
    } else {
        ("set-sink-volume", "@DEFAULT_SINK@")
    };
    ejecutar("pactl", &[orden, destino, &format!("{}%", pct.min(100))]);
}

pub fn audio_mudo(entrada: bool) {
    let (orden, destino) = if entrada {
        ("set-source-mute", "@DEFAULT_SOURCE@")
    } else {
        ("set-sink-mute", "@DEFAULT_SINK@")
    };
    ejecutar("pactl", &[orden, destino, "toggle"]);
}

/// Perfil de energía actual ("" si no hay power-profiles-daemon). Bloquea.
pub fn perfil_actual() -> String {
    if hay_powerprofilesctl() {
        return salida("powerprofilesctl", &["get"]).trim().to_string();
    }
    // busctl responde: s "balanced"
    salida("busctl", &["--system", "get-property", PPD[0], PPD[1], PPD[2], PPD[3]])
        .trim()
        .trim_start_matches('s')
        .trim()
        .trim_matches('"')
        .to_string()
}

pub fn brillo_actual() -> u32 {
    leer_brillo()
}

/// Datos fijos del equipo para «Acerca de». Bloquea (lanza `niri --version`).
pub fn equipo() -> Vec<(&'static str, String)> {
    let linea = |archivo: &str, clave: &str| {
        std::fs::read_to_string(archivo)
            .unwrap_or_default()
            .lines()
            .find_map(|l| l.strip_prefix(clave).map(|v| v.trim_matches([' ', '\t', ':', '=', '"']).to_string()))
            .unwrap_or_default()
    };
    let memoria = linea("/proc/meminfo", "MemTotal")
        .split_whitespace()
        .next()
        .and_then(|kb| kb.parse::<f64>().ok())
        .map(|kb| format!("{:.1} GB", kb / 1_048_576.0))
        .unwrap_or_default();
    vec![
        ("Equipo", leer("/etc/hostname").unwrap_or_default()),
        ("Modelo", leer("/sys/devices/virtual/dmi/id/product_family").unwrap_or_default()),
        ("Sistema", linea("/etc/os-release", "PRETTY_NAME")),
        ("Núcleo", leer("/proc/sys/kernel/osrelease").unwrap_or_default()),
        ("Procesador", linea("/proc/cpuinfo", "model name")),
        ("Memoria", memoria),
        ("Compositor", salida("niri", &["--version"]).trim().to_string()),
    ]
}

#[cfg(test)]
mod pruebas {
    use super::salida_bt_de;

    #[test]
    fn salida_bt_desde_wpctl() {
        let bt = "id 75, type PipeWire:Interface:Node\n    api.bluez5.address = \"00:11:22:33:44:55\"\n    device.api = \"bluez5\"\n  * node.description = \"JBL TUNE510BT\"\n";
        assert_eq!(salida_bt_de(bt).as_deref(), Some("JBL TUNE510BT"));
        let altavoz = "id 59\n    device.api = \"alsa\"\n  * node.description = \"Ryzen HD Audio Controller Estéreo analógico\"\n";
        assert_eq!(salida_bt_de(altavoz), None);
        assert_eq!(salida_bt_de(""), None);
        assert_eq!(salida_bt_de("    device.api = \"bluez5\"\n").as_deref(), Some("Bluetooth"));
    }
}
