//! Página «Red» de los ajustes: estado de cada tarjeta (Wi-Fi y cable), redes
//! Wi-Fi, conexiones guardadas con sus opciones avanzadas (IP manual, DNS,
//! IPv6, MAC, conexión medida) y punto de acceso. Todo por NetworkManager
//! (`nmcli`), sin root.
//!
//! Las contraseñas nunca van en la línea de órdenes (se verían en la lista de
//! procesos): se le pasan a nmcli por su entrada con `passwd-file /dev/stdin`.

use crate::ajustes_ui::{boton, dato, desplegable, fila, grupo, nota, pagina as nueva_pagina, ventana};
use crate::barra::clase;
use crate::formulario::Dialogo;
use crate::sistema::{self, en_hilo};
use gtk::glib;
use gtk::prelude::*;
use std::cell::RefCell;
use std::io::Write;
use std::process::{Command, Stdio};
use std::rc::Rc;
use std::time::Duration;

// ── nmcli ──────────────────────────────────────────────────────────────────

/// Ejecuta nmcli; devuelve su salida o el mensaje de error, ya legible.
fn nm(args: &[&str], entrada: Option<&str>) -> Result<String, String> {
    let mut orden = Command::new("nmcli");
    orden
        .args(args)
        .stdin(if entrada.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut hijo = orden.spawn().map_err(|e| format!("nmcli: {e}"))?;
    if let (Some(texto), Some(mut tubo)) = (entrada, hijo.stdin.take()) {
        let _ = tubo.write_all(texto.as_bytes());
    }
    let o = hijo.wait_with_output().map_err(|e| format!("nmcli: {e}"))?;
    if o.status.success() {
        return Ok(String::from_utf8_lossy(&o.stdout).into_owned());
    }
    let err = String::from_utf8_lossy(&o.stderr);
    let linea = err.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("falló").trim();
    Err(traducir(linea.trim_start_matches("Error: ")))
}

/// Guarda una contraseña en la conexión pasándola por la entrada de `nmcli
/// connection edit`, para que no se vea en la lista de procesos. `edit` recorta
/// los espacios de los extremos: solo en ese caso raro se usa `modify`.
fn guardar_clave(uuid: &str, campo: &str, clave: &str) -> Result<String, String> {
    if clave.contains(['\n', '\r']) {
        return Err("La contraseña no puede tener saltos de línea".into());
    }
    if clave.trim() != clave {
        return nm(&["connection", "modify", "uuid", uuid, campo, clave], None);
    }
    nm(&["connection", "edit", "uuid", uuid], Some(&format!("set {campo} {clave}\nsave\nquit\n")))
}

/// Mensajes típicos de nmcli en castellano.
fn traducir(e: &str) -> String {
    let m = e.to_lowercase();
    if m.contains("secrets were required") || m.contains("802-1x supplicant") || m.contains("psk: property is invalid")
    {
        "Contraseña incorrecta".into()
    } else if m.contains("no network with ssid") {
        "No se encuentra esa red".into()
    } else if m.contains("timeout") || m.contains("timed out") {
        "No contestó a tiempo".into()
    } else if m.contains("not authorized") || m.contains("insufficient privileges") {
        "No tienes permiso para cambiar esta conexión".into()
    } else {
        e.to_string()
    }
}

/// Separa una línea de `nmcli -t` por los «:» no escapados.
fn campos(linea: &str) -> Vec<String> {
    let mut out = vec![String::new()];
    let mut escape = false;
    for c in linea.chars() {
        match (escape, c) {
            (true, _) => {
                out.last_mut().unwrap().push(c);
                escape = false;
            }
            (false, '\\') => escape = true,
            (false, ':') => out.push(String::new()),
            (false, _) => out.last_mut().unwrap().push(c),
        }
    }
    out
}

/// Salida «CLAVE:valor» de `nmcli -t … show` como pares (las listas se juntan con «, »).
fn clave_valor(texto: &str) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for l in texto.lines() {
        let Some((k, v)) = l.split_once(':') else { continue };
        let k = k.split('[').next().unwrap_or(k).to_string();
        let v = v.trim().to_string();
        match out.iter_mut().find(|(c, _)| *c == k) {
            Some((_, viejo)) if !v.is_empty() => {
                if !viejo.is_empty() {
                    viejo.push_str(", ");
                }
                viejo.push_str(&v);
            }
            Some(_) => {}
            None => out.push((k, v)),
        }
    }
    out
}

fn valor<'a>(pares: &'a [(String, String)], k: &str) -> &'a str {
    pares.iter().find(|(c, _)| c == k).map_or("", |(_, v)| v.as_str())
}

#[derive(Clone, PartialEq, Debug)]
struct Tarjeta {
    dev: String,
    wifi: bool,
    estado: String,
    conectada: bool,
    conexion: String,
    ip: String,
    puerta: String,
    dns: String,
    ip6: String,
    mac: String,
    velocidad: String,
}

fn tarjetas() -> Vec<Tarjeta> {
    let Ok(lista) = nm(&["-t", "-f", "DEVICE,TYPE,STATE,CONNECTION", "device"], None) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for l in lista.lines() {
        let c = campos(l);
        if c.len() < 4 || !(c[1] == "wifi" || c[1] == "ethernet") {
            continue;
        }
        let d = nm(&["-t", "-f", "GENERAL,IP4,IP6", "device", "show", &c[0]], None).unwrap_or_default();
        let d = clave_valor(&d);
        let estado = match c[2].as_str() {
            "connected" => "Conectada",
            "disconnected" => "Desconectada",
            "unavailable" => "No disponible",
            "unmanaged" => "Sin gestionar",
            s if s.starts_with("connecting") => "Conectando…",
            s => s,
        };
        let vel = std::fs::read_to_string(format!("/sys/class/net/{}/speed", c[0])).unwrap_or_default();
        let vel = vel.trim().parse::<i64>().ok().filter(|v| *v > 0);
        let ip6: Vec<&str> = valor(&d, "IP6.ADDRESS")
            .split(", ")
            .filter(|a| !a.is_empty() && !a.starts_with("fe80"))
            .collect();
        out.push(Tarjeta {
            dev: c[0].clone(),
            wifi: c[1] == "wifi",
            estado: estado.to_string(),
            conectada: c[2] == "connected",
            conexion: if c[3] == "--" { String::new() } else { c[3].clone() },
            ip: valor(&d, "IP4.ADDRESS").to_string(),
            puerta: valor(&d, "IP4.GATEWAY").replace("--", ""),
            dns: valor(&d, "IP4.DNS").to_string(),
            ip6: ip6.join(", "),
            mac: valor(&d, "GENERAL.HWADDR").to_string(),
            velocidad: vel.map(|v| format!("{v} Mb/s")).unwrap_or_default(),
        });
    }
    out
}

#[derive(Clone, PartialEq, Debug)]
struct RedWifi {
    ssid: String,
    senal: u32,
    seguridad: String,
    activa: bool,
}

fn redes(buscar: bool) -> Vec<RedWifi> {
    let modo = if buscar { "yes" } else { "no" };
    let Ok(t) = nm(
        &["-t", "-f", "IN-USE,SIGNAL,SECURITY,SSID", "device", "wifi", "list", "--rescan", modo],
        None,
    ) else {
        return Vec::new();
    };
    let mut out: Vec<RedWifi> = Vec::new();
    for l in t.lines() {
        let c = campos(l);
        if c.len() < 4 || c[3].is_empty() {
            continue;
        }
        let r = RedWifi {
            activa: c[0] == "*",
            senal: c[1].parse().unwrap_or(0),
            seguridad: if c[2] == "--" { String::new() } else { c[2].clone() },
            ssid: c[3].clone(),
        };
        match out.iter_mut().find(|x| x.ssid == r.ssid) {
            Some(x) if r.activa || (r.senal > x.senal && !x.activa) => *x = r,
            Some(_) => {}
            None => out.push(r),
        }
    }
    out.sort_by_key(|r| (!r.activa, std::cmp::Reverse(r.senal)));
    out
}

#[derive(Clone, PartialEq, Debug)]
struct Guardada {
    nombre: String,
    uuid: String,
    wifi: bool,
    /// Tarjeta en la que está activa (vacío = inactiva).
    dev: String,
}

fn guardadas() -> Vec<Guardada> {
    let Ok(t) = nm(&["-t", "-f", "NAME,UUID,TYPE,DEVICE", "connection", "show"], None) else {
        return Vec::new();
    };
    let mut out: Vec<Guardada> = t
        .lines()
        .map(campos)
        .filter(|c| c.len() >= 4 && (c[2] == "802-11-wireless" || c[2] == "802-3-ethernet"))
        .map(|c| Guardada {
            nombre: c[0].clone(),
            uuid: c[1].clone(),
            wifi: c[2] == "802-11-wireless",
            dev: c[3].clone(),
        })
        .collect();
    out.sort_by_key(|g| (g.dev.is_empty(), !g.wifi, g.nombre.to_lowercase()));
    out
}

fn tarjeta_wifi() -> Option<String> {
    nm(&["-t", "-f", "DEVICE,TYPE", "device"], None)
        .ok()?
        .lines()
        .map(campos)
        .find(|c| c.len() >= 2 && c[1] == "wifi")
        .map(|c| c[0].clone())
}

fn gestion_clave(seguridad: &str) -> Option<&'static str> {
    let s = seguridad.to_uppercase();
    if s.is_empty() {
        None
    } else if s.contains("SAE") && !s.contains("WPA2") {
        Some("sae")
    } else if s.contains("WEP") {
        Some("none")
    } else {
        Some("wpa-psk")
    }
}

/// Conecta a una red nueva con contraseña. Si no conecta, la conexión creada
/// se borra: no se quedan guardadas redes con la contraseña mal.
pub(crate) fn conectar_nueva(ssid: &str, seguridad: &str, clave: Option<&str>, oculta: bool) -> Result<(), String> {
    let dev = tarjeta_wifi().ok_or("No hay tarjeta Wi-Fi")?;
    let gestion = gestion_clave(seguridad);
    let mut args = vec![
        "connection", "add", "type", "wifi", "ifname", &dev, "con-name", ssid, "ssid", ssid,
    ];
    if oculta {
        args.extend(["802-11-wireless.hidden", "yes"]);
    }
    if let Some(g) = gestion {
        args.extend(["wifi-sec.key-mgmt", g]);
    }
    let salida = nm(&args, None)?;
    let uuid = salida
        .split(['(', ')'])
        .find(|t| t.len() == 36 && t.chars().filter(|c| *c == '-').count() == 4)
        .ok_or("No se pudo crear la conexión")?
        .to_string();
    let r = match (gestion, clave) {
        (Some(g), Some(c)) => {
            let campo = if g == "none" {
                "802-11-wireless-security.wep-key0"
            } else {
                "802-11-wireless-security.psk"
            };
            nm(
                &["--wait", "30", "connection", "up", "uuid", &uuid, "passwd-file", "/dev/stdin"],
                Some(&format!("{campo}:{c}\n")),
            )
        }
        _ => nm(&["--wait", "30", "connection", "up", "uuid", &uuid], None),
    };
    if let Err(e) = r {
        let _ = nm(&["connection", "delete", "uuid", &uuid], None);
        return Err(e);
    }
    // nmcli no guarda la contraseña dada por passwd-file: se guarda aparte.
    if let (Some(g), Some(c)) = (gestion, clave)
        && g != "none"
    {
        let _ = guardar_clave(&uuid, "802-11-wireless-security.psk", c);
    }
    Ok(())
}

// ── Opciones avanzadas de una conexión ─────────────────────────────────────

const DNS: [(&str, &str, &str, &str); 5] = [
    ("cloudflare", "Cloudflare", "1.1.1.1 1.0.0.1", "2606:4700:4700::1111 2606:4700:4700::1001"),
    ("quad9", "Quad9 (bloquea dominios maliciosos)", "9.9.9.9 149.112.112.112", "2620:fe::fe 2620:fe::9"),
    ("google", "Google", "8.8.8.8 8.8.4.4", "2001:4860:4860::8888 2001:4860:4860::8844"),
    ("adguard", "AdGuard (bloquea publicidad)", "94.140.14.14 94.140.15.15", "2a10:50c0::ad1:ff 2a10:50c0::ad2:ff"),
    ("cloudflare-familia", "Cloudflare para familias", "1.1.1.3 1.0.0.3", "2606:4700:4700::1113 2606:4700:4700::1003"),
];

#[derive(Clone, Debug, Default)]
struct Opciones {
    uuid: String,
    nombre: String,
    wifi: bool,
    auto: bool,
    /// auto | si | no
    medida: String,
    manual: bool,
    direccion: String,
    puerta: String,
    /// auto | propio | id de `DNS`
    dns: String,
    dns_propio: String,
    ipv6: bool,
    /// permanente | stable | random
    mac: String,
    prioridad: i32,
}

fn leer_opciones(uuid: &str) -> Result<Opciones, String> {
    let campos_pedidos = "connection.id,connection.type,connection.autoconnect,connection.metered,\
        connection.autoconnect-priority,ipv4.method,ipv4.addresses,ipv4.gateway,ipv4.dns,\
        ipv4.ignore-auto-dns,ipv6.method,802-11-wireless.cloned-mac-address,802-3-ethernet.cloned-mac-address";
    let t = nm(&["-t", "-f", campos_pedidos, "connection", "show", "uuid", uuid], None)?;
    let d = clave_valor(&t);
    let wifi = valor(&d, "connection.type") == "802-11-wireless";
    let dns4 = valor(&d, "ipv4.dns").replace(',', " ");
    let dns4 = dns4.split_whitespace().collect::<Vec<_>>().join(" ");
    let dns = if valor(&d, "ipv4.ignore-auto-dns") != "yes" && dns4.is_empty() {
        "auto".to_string()
    } else {
        DNS.iter()
            .find(|x| x.2 == dns4)
            .map_or("propio".to_string(), |x| x.0.to_string())
    };
    let mac = valor(
        &d,
        if wifi {
            "802-11-wireless.cloned-mac-address"
        } else {
            "802-3-ethernet.cloned-mac-address"
        },
    );
    Ok(Opciones {
        uuid: uuid.to_string(),
        nombre: valor(&d, "connection.id").to_string(),
        wifi,
        auto: valor(&d, "connection.autoconnect") != "no",
        medida: match valor(&d, "connection.metered") {
            "yes" => "si",
            "no" => "no",
            _ => "auto",
        }
        .into(),
        manual: valor(&d, "ipv4.method") == "manual",
        direccion: valor(&d, "ipv4.addresses").split(',').next().unwrap_or("").trim().to_string(),
        puerta: valor(&d, "ipv4.gateway").replace("--", ""),
        dns_propio: if dns == "propio" { dns4 } else { String::new() },
        dns,
        ipv6: !matches!(valor(&d, "ipv6.method"), "disabled" | "ignore"),
        mac: match mac {
            "random" | "stable" => mac.to_string(),
            _ => "permanente".into(),
        },
        prioridad: valor(&d, "connection.autoconnect-priority").parse().unwrap_or(0),
    })
}

fn ip_valida(ip: &str) -> bool {
    ip.parse::<std::net::Ipv4Addr>().is_ok()
}

/// Comprueba el formulario; `Err` con el motivo si algo no vale.
fn validar(o: &Opciones) -> Result<(), String> {
    if o.manual {
        let (ip, pref) = o.direccion.split_once('/').unwrap_or((&o.direccion, "24"));
        if !ip_valida(ip) || !pref.parse::<u8>().is_ok_and(|p| (1..=32).contains(&p)) {
            return Err("Dirección IPv4 no válida (ej.: 192.168.1.50/24)".into());
        }
        if !o.puerta.is_empty() && !ip_valida(&o.puerta) {
            return Err("Puerta de enlace no válida (ej.: 192.168.1.1)".into());
        }
    }
    if o.dns == "propio" && (o.dns_propio.is_empty() || !o.dns_propio.split_whitespace().all(ip_valida)) {
        return Err("DNS propio no válido (ej.: 1.1.1.1 9.9.9.9)".into());
    }
    Ok(())
}

/// Escribe las opciones y, si la conexión está activa, la reactiva para aplicarlas.
fn guardar_opciones(o: &Opciones, clave_nueva: Option<&str>, activa: bool) -> Result<String, String> {
    validar(o)?;
    let si_no = |b: bool| if b { "yes" } else { "no" };
    let mut args: Vec<String> = ["connection", "modify", "uuid", &o.uuid]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let mut poner = |k: &str, v: &str| {
        args.push(k.into());
        args.push(v.into());
    };
    poner("connection.autoconnect", si_no(o.auto));
    poner("connection.autoconnect-priority", &o.prioridad.to_string());
    poner(
        "connection.metered",
        match o.medida.as_str() {
            "si" => "yes",
            "no" => "no",
            _ => "unknown",
        },
    );
    if o.manual {
        let dir = if o.direccion.contains('/') {
            o.direccion.clone()
        } else {
            format!("{}/24", o.direccion)
        };
        poner("ipv4.method", "manual");
        poner("ipv4.addresses", &dir);
        poner("ipv4.gateway", &o.puerta);
    } else {
        poner("ipv4.method", "auto");
        poner("ipv4.addresses", "");
        poner("ipv4.gateway", "");
    }
    let (v4, v6) = match o.dns.as_str() {
        "auto" => (String::new(), String::new()),
        "propio" => (o.dns_propio.clone(), String::new()),
        id => DNS
            .iter()
            .find(|x| x.0 == id)
            .map_or((String::new(), String::new()), |x| (x.2.to_string(), x.3.to_string())),
    };
    let propio = o.dns != "auto";
    poner("ipv4.dns", &v4);
    poner("ipv4.ignore-auto-dns", si_no(propio));
    // Con IPv6 apagado NetworkManager no admite DNS de IPv6.
    poner("ipv6.method", if o.ipv6 { "auto" } else { "disabled" });
    poner("ipv6.dns", if o.ipv6 { &v6 } else { "" });
    poner("ipv6.ignore-auto-dns", si_no(propio && o.ipv6 && !v6.is_empty()));
    let campo_mac = if o.wifi {
        "802-11-wireless.cloned-mac-address"
    } else {
        "802-3-ethernet.cloned-mac-address"
    };
    poner(campo_mac, if o.mac == "permanente" { "" } else { &o.mac });
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    nm(&refs, None)?;
    if let Some(c) = clave_nueva.filter(|c| !c.is_empty()) {
        guardar_clave(&o.uuid, "802-11-wireless-security.psk", c)?;
    }
    if activa {
        nm(&["--wait", "30", "connection", "up", "uuid", &o.uuid], None)?;
        Ok("Guardado y aplicado".into())
    } else {
        Ok("Guardado: se aplica la próxima vez que conecte".into())
    }
}

// ── Página ─────────────────────────────────────────────────────────────────

struct Red {
    estado: gtk::Box,
    wifi_sw: gtk::Switch,
    avion_sw: gtk::Switch,
    lista_wifi: gtk::Box,
    msg_wifi: gtk::Label,
    lista_guardadas: gtk::Box,
    msg_guardadas: gtk::Label,
    msg_punto: gtk::Label,
    pintado_estado: RefCell<Vec<Tarjeta>>,
    pintado_guardadas: RefCell<Vec<Guardada>>,
    ocupado: std::cell::Cell<bool>,
}

fn icono_senal(s: u32) -> &'static str {
    sistema::icono_senal(s)
}

fn vaciar(c: &gtk::Box) {
    while let Some(h) = c.first_child() {
        c.remove(&h);
    }
}

pub fn pagina() -> gtk::Widget {
    let p = nueva_pagina();

    let estado = gtk::Box::new(gtk::Orientation::Vertical, 10);
    p.append(&estado);

    let t = grupo(&p, "Wi-Fi");
    let wifi_sw = gtk::Switch::new();
    fila(&t, "Wi-Fi", "", &wifi_sw);
    let avion_sw = gtk::Switch::new();
    fila(&t, "Modo avión", "Apaga todas las radios: Wi-Fi y Bluetooth.", &avion_sw);
    let acciones = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let buscar = gtk::Button::with_label("Buscar redes");
    buscar.add_css_class("ajustes-boton");
    let oculta = gtk::Button::with_label("Red oculta…");
    oculta.add_css_class("ajustes-boton");
    acciones.append(&oculta);
    acciones.append(&buscar);
    let msg_wifi = gtk::Label::new(None);
    msg_wifi.add_css_class("tenue");
    msg_wifi.set_wrap(true);
    msg_wifi.set_xalign(0.0);
    let f = fila(&t, "Redes a la vista", "", &acciones);
    if let Some(textos) = f.first_child().and_downcast::<gtk::Box>() {
        textos.append(&msg_wifi);
    }
    let lista_wifi = gtk::Box::new(gtk::Orientation::Vertical, 0);
    t.append(&lista_wifi);

    let t = grupo(&p, "Conexiones guardadas");
    let msg_guardadas = nota(&p, "«Opciones» cambia la IP, el DNS, la MAC y más de cada conexión.");
    let lista_guardadas = gtk::Box::new(gtk::Orientation::Vertical, 0);
    t.append(&lista_guardadas);

    let t = grupo(&p, "Punto de acceso");
    let nombre = gtk::Entry::new();
    nombre.add_css_class("ajustes-entrada");
    nombre.set_text(&format!("Lumen-{}", glib::host_name()));
    let clave = gtk::PasswordEntry::new();
    clave.add_css_class("ajustes-entrada");
    clave.set_show_peek_icon(true);
    clave.set_width_request(200);
    fila(&t, "Nombre de la red", "", &nombre);
    fila(&t, "Contraseña", "8 caracteres como mínimo.", &clave);
    let botones = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let empezar = gtk::Button::with_label("Compartir");
    empezar.add_css_class("ajustes-boton");
    empezar.add_css_class("destacado");
    let parar = gtk::Button::with_label("Detener");
    parar.add_css_class("ajustes-boton");
    botones.append(&parar);
    botones.append(&empezar);
    fila(
        &t,
        "Compartir la conexión",
        "Otros equipos se conectan a esta red. Mientras esté activo, el Wi-Fi de este equipo no puede usarse para otra red: comparte el cable.",
        &botones,
    );
    let msg_punto = nota(&p, "");

    let yo = Rc::new(Red {
        estado,
        wifi_sw,
        avion_sw,
        lista_wifi,
        msg_wifi,
        lista_guardadas,
        msg_guardadas,
        msg_punto,
        pintado_estado: RefCell::default(),
        pintado_guardadas: RefCell::default(),
        ocupado: std::cell::Cell::new(false),
    });

    yo.wifi_sw.connect_state_set({
        let yo = Rc::downgrade(&yo);
        move |_, encender| {
            if let Some(yo) = yo.upgrade() {
                yo.accion(
                    move || nm(&["radio", "wifi", if encender { "on" } else { "off" }], None).map(|_| String::new()),
                    &yo.msg_wifi,
                );
            }
            glib::Propagation::Proceed
        }
    });
    yo.avion_sw.connect_state_set({
        let yo = Rc::downgrade(&yo);
        move |_, activar| {
            if let Some(yo) = yo.upgrade()
                && sistema::modo_avion() != activar
            {
                sistema::poner_modo_avion(activar);
                yo.recargar_pronto(false);
            }
            glib::Propagation::Proceed
        }
    });
    buscar.connect_clicked({
        let yo = Rc::downgrade(&yo);
        move |_| {
            if let Some(yo) = yo.upgrade() {
                yo.msg_wifi.set_text("Buscando…");
                yo.cargar_wifi(true);
            }
        }
    });
    oculta.connect_clicked({
        let yo = Rc::downgrade(&yo);
        move |_| {
            if let Some(yo) = yo.upgrade() {
                yo.red_oculta();
            }
        }
    });
    empezar.connect_clicked({
        let (yo, nombre, clave) = (Rc::downgrade(&yo), nombre.clone(), clave.clone());
        move |_| {
            let Some(yo) = yo.upgrade() else { return };
            let (ssid, pass) = (nombre.text().trim().to_string(), clave.text().to_string());
            if ssid.is_empty() || pass.chars().count() < 8 {
                yo.msg_punto.set_text("Pon un nombre y una contraseña de 8 caracteres o más.");
                return;
            }
            yo.msg_punto.set_text("Creando el punto de acceso…");
            yo.accion(move || punto_de_acceso(&ssid, &pass), &yo.msg_punto);
        }
    });
    parar.connect_clicked({
        let yo = Rc::downgrade(&yo);
        move |_| {
            if let Some(yo) = yo.upgrade() {
                yo.accion(
                    || nm(&["connection", "down", "id", "Lumen-punto"], None).map(|_| "Detenido".into()),
                    &yo.msg_punto,
                );
            }
        }
    });

    yo.recargar(false);
    // Se vuelve a mirar el estado mientras la página está a la vista.
    let debil = Rc::downgrade(&yo);
    let pagina_debil = p.downgrade();
    glib::timeout_add_seconds_local(4, move || {
        let (Some(yo), Some(p)) = (debil.upgrade(), pagina_debil.upgrade()) else {
            return glib::ControlFlow::Break;
        };
        if p.is_mapped() && !yo.ocupado.get() {
            yo.recargar(false);
        }
        glib::ControlFlow::Continue
    });
    // Algo tiene que guardar la referencia fuerte mientras la página exista.
    p.connect_destroy(move |_| {
        let _ = &yo;
    });
    p.upcast()
}

/// Crea (o reutiliza) la conexión «Lumen-punto» en modo AP y la levanta.
fn punto_de_acceso(ssid: &str, clave: &str) -> Result<String, String> {
    let dev = tarjeta_wifi().ok_or("No hay tarjeta Wi-Fi")?;
    let existe = guardadas().iter().any(|g| g.nombre == "Lumen-punto");
    if !existe {
        nm(
            &[
                "connection", "add", "type", "wifi", "ifname", &dev, "con-name", "Lumen-punto", "autoconnect", "no",
                "ssid", ssid, "802-11-wireless.mode", "ap", "802-11-wireless.band", "bg", "ipv4.method", "shared",
                "ipv6.method", "shared", "wifi-sec.key-mgmt", "wpa-psk",
            ],
            None,
        )?;
    } else {
        nm(&["connection", "modify", "id", "Lumen-punto", "802-11-wireless.ssid", ssid], None)?;
    }
    nm(
        &["--wait", "30", "connection", "up", "id", "Lumen-punto", "passwd-file", "/dev/stdin"],
        Some(&format!("802-11-wireless-security.psk:{clave}\n")),
    )?;
    Ok(format!("Compartiendo como «{ssid}»"))
}

impl Red {
    /// Hace algo con nmcli en un hilo y enseña el resultado en `msg`.
    fn accion(self: &Rc<Self>, trabajo: impl FnOnce() -> Result<String, String> + Send + 'static, msg: &gtk::Label) {
        self.ocupado.set(true);
        let (yo, msg) = (Rc::downgrade(self), msg.clone());
        en_hilo(trabajo, move |r| {
            match r {
                Ok(t) => {
                    msg.remove_css_class("aviso-texto");
                    msg.set_text(&t);
                }
                Err(e) => {
                    msg.add_css_class("aviso-texto");
                    msg.set_text(&e);
                }
            }
            if let Some(yo) = yo.upgrade() {
                yo.ocupado.set(false);
                yo.recargar_pronto(true);
            }
            sistema::refrescar();
        });
    }

    fn recargar_pronto(self: &Rc<Self>, con_wifi: bool) {
        let yo = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(700), move || {
            if let Some(yo) = yo.upgrade() {
                yo.recargar(con_wifi);
            }
        });
    }

    fn recargar(self: &Rc<Self>, buscar: bool) {
        let yo = Rc::downgrade(self);
        en_hilo(
            || {
                let radio = nm(&["radio", "wifi"], None).map(|t| t.trim() == "enabled").unwrap_or(false);
                (tarjetas(), guardadas(), radio, sistema::modo_avion())
            },
            move |(tarjetas, guardadas, radio, avion)| {
                let Some(yo) = yo.upgrade() else { return };
                if yo.wifi_sw.is_active() != radio {
                    yo.wifi_sw.set_active(radio);
                }
                if yo.avion_sw.is_active() != avion {
                    yo.avion_sw.set_active(avion);
                }
                yo.pintar_estado(tarjetas);
                yo.pintar_guardadas(guardadas);
            },
        );
        if buscar || self.lista_wifi.first_child().is_none() {
            self.cargar_wifi(false);
        }
    }

    fn cargar_wifi(self: &Rc<Self>, buscar: bool) {
        let yo = Rc::downgrade(self);
        en_hilo(
            move || redes(buscar),
            move |redes| {
                if let Some(yo) = yo.upgrade() {
                    if buscar {
                        yo.msg_wifi.set_text(&format!("{} redes", redes.len()));
                    }
                    yo.pintar_wifi(redes);
                }
            },
        );
    }

    fn pintar_estado(self: &Rc<Self>, tarjetas: Vec<Tarjeta>) {
        if *self.pintado_estado.borrow() == tarjetas {
            return;
        }
        vaciar(&self.estado);
        if tarjetas.is_empty() {
            let t = gtk::Label::new(Some("No encuentro NetworkManager ni tarjetas de red."));
            t.add_css_class("tenue");
            self.estado.append(&t);
        }
        for t in &tarjetas {
            let caja = nueva_pagina();
            let titulo = format!("{} · {}", if t.wifi { "Wi-Fi" } else { "Cable" }, t.dev);
            let g = grupo(&caja, &titulo);
            let estado = if t.conexion.is_empty() {
                t.estado.clone()
            } else {
                format!("{} a «{}»", t.estado, t.conexion)
            };
            let b = if t.conectada {
                let dev = t.dev.clone();
                let yo = Rc::downgrade(self);
                boton("Desconectar", move |_| {
                    let dev = dev.clone();
                    if let Some(yo) = yo.upgrade() {
                        yo.accion(move || nm(&["device", "disconnect", &dev], None).map(|_| String::new()), &yo.msg_guardadas);
                    }
                })
            } else {
                let dev = t.dev.clone();
                let yo = Rc::downgrade(self);
                boton("Conectar", move |_| {
                    let dev = dev.clone();
                    if let Some(yo) = yo.upgrade() {
                        yo.accion(
                            move || nm(&["--wait", "20", "device", "connect", &dev], None).map(|_| String::new()),
                            &yo.msg_guardadas,
                        );
                    }
                })
            };
            b.set_sensitive(t.estado != "No disponible");
            let f = fila(&g, &estado, "", &b);
            f.prepend(&gtk::Image::from_icon_name(if t.wifi {
                "network-wireless-symbolic"
            } else {
                "network-wired-symbolic"
            }));
            for (n, v) in [
                ("Dirección IPv4", &t.ip),
                ("Puerta de enlace", &t.puerta),
                ("DNS", &t.dns),
                ("IPv6", &t.ip6),
                ("Velocidad", &t.velocidad),
                ("Dirección MAC", &t.mac),
            ] {
                if !v.is_empty() {
                    dato(&g, n, v);
                }
            }
            self.estado.append(&caja);
        }
        *self.pintado_estado.borrow_mut() = tarjetas;
    }

    fn pintar_wifi(self: &Rc<Self>, redes: Vec<RedWifi>) {
        vaciar(&self.lista_wifi);
        let conocidas: Vec<String> = self
            .pintado_guardadas
            .borrow()
            .iter()
            .filter(|g| g.wifi)
            .map(|g| g.nombre.clone())
            .collect();
        for r in redes.into_iter().take(14) {
            let b = gtk::Button::new();
            b.add_css_class("ajustes-eleccion");
            let caja = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            caja.append(&gtk::Image::from_icon_name(icono_senal(r.senal)));
            let nombre = gtk::Label::new(Some(&r.ssid));
            nombre.set_hexpand(true);
            nombre.set_halign(gtk::Align::Start);
            nombre.set_ellipsize(gtk::pango::EllipsizeMode::End);
            caja.append(&nombre);
            let conocida = conocidas.contains(&r.ssid);
            let detalle = if r.activa {
                "Conectada"
            } else if conocida {
                "Guardada"
            } else {
                ""
            };
            if !detalle.is_empty() {
                let d = gtk::Label::new(Some(detalle));
                d.add_css_class("tenue");
                caja.append(&d);
            }
            if !r.seguridad.is_empty() {
                let candado = gtk::Image::from_icon_name("system-lock-screen-symbolic");
                candado.add_css_class("tenue");
                candado.set_tooltip_text(Some(&r.seguridad));
                caja.append(&candado);
            }
            b.set_child(Some(&caja));
            clase(&b, "elegida", r.activa);
            b.connect_clicked({
                let yo = Rc::downgrade(self);
                move |_| {
                    if let Some(yo) = yo.upgrade()
                        && !r.activa
                    {
                        yo.conectar(r.clone(), conocida);
                    }
                }
            });
            self.lista_wifi.append(&b);
        }
    }

    fn conectar(self: &Rc<Self>, r: RedWifi, conocida: bool) {
        if conocida || r.seguridad.is_empty() {
            self.msg_wifi.set_text(&format!("Conectando a «{}»…", r.ssid));
            let ssid = r.ssid.clone();
            self.accion(
                move || {
                    if conocida {
                        nm(&["--wait", "30", "connection", "up", "id", &ssid], None)?;
                    } else {
                        conectar_nueva(&ssid, "", None, false)?;
                    }
                    Ok(format!("Conectado a «{ssid}»"))
                },
                &self.msg_wifi,
            );
            return;
        }
        let Some(v) = ventana() else { return };
        let yo = self.clone();
        glib::spawn_future_local(async move {
            let d = Dialogo::nuevo(&v, &format!("Conectar a «{}»", r.ssid), "Esta red pide contraseña.", "Conectar", false);
            let clave = gtk::PasswordEntry::new();
            clave.set_show_peek_icon(true);
            clave.set_activates_default(true);
            clave.set_hexpand(true);
            clave.add_css_class("dialogo-entrada");
            d.fila("Contraseña", &clave);
            d.validar(None, false);
            clave.connect_changed({
                let aceptar = d.aceptar.clone();
                move |c| aceptar.set_sensitive(c.text().chars().count() >= 8 || c.text().chars().count() == 5)
            });
            if !d.esperar().await {
                return;
            }
            let (ssid, seg, pass) = (r.ssid.clone(), r.seguridad.clone(), clave.text().to_string());
            yo.msg_wifi.set_text(&format!("Conectando a «{ssid}»…"));
            yo.accion(
                move || conectar_nueva(&ssid, &seg, Some(&pass), false).map(|_| format!("Conectado a «{ssid}»")),
                &yo.msg_wifi,
            );
        });
    }

    fn red_oculta(self: &Rc<Self>) {
        let Some(v) = ventana() else { return };
        let yo = self.clone();
        glib::spawn_future_local(async move {
            let d = Dialogo::nuevo(
                &v,
                "Conectar a una red oculta",
                "Una red que no anuncia su nombre: escríbelo tal cual.",
                "Conectar",
                false,
            );
            let nombre = Dialogo::entrada("Nombre de la red");
            d.fila("Nombre", &nombre);
            let seg = desplegable(
                vec![
                    ("wpa".into(), "WPA/WPA2 personal".into()),
                    ("sae".into(), "WPA3 personal".into()),
                    ("".into(), "Abierta, sin contraseña".into()),
                ],
                "wpa",
                |_| {},
            );
            d.fila("Seguridad", &seg);
            let clave = gtk::PasswordEntry::new();
            clave.set_show_peek_icon(true);
            clave.set_hexpand(true);
            clave.add_css_class("dialogo-entrada");
            d.fila("Contraseña", &clave);
            d.validar(None, false);
            nombre.connect_changed({
                let aceptar = d.aceptar.clone();
                move |e| aceptar.set_sensitive(!e.text().trim().is_empty())
            });
            if !d.esperar().await {
                return;
            }
            let ssid = nombre.text().trim().to_string();
            let tipo = match seg.selected() {
                0 => "WPA2",
                1 => "SAE",
                _ => "",
            };
            let pass = clave.text().to_string();
            yo.msg_wifi.set_text(&format!("Conectando a «{ssid}»…"));
            yo.accion(
                move || {
                    let pass = (!tipo.is_empty()).then_some(pass.as_str());
                    conectar_nueva(&ssid, tipo, pass, true).map(|_| format!("Conectado a «{ssid}»"))
                },
                &yo.msg_wifi,
            );
        });
    }

    fn pintar_guardadas(self: &Rc<Self>, lista: Vec<Guardada>) {
        if *self.pintado_guardadas.borrow() == lista {
            return;
        }
        vaciar(&self.lista_guardadas);
        if lista.is_empty() {
            let v = gtk::Label::new(Some("Ninguna"));
            v.add_css_class("tenue");
            v.add_css_class("ajustes-fila");
            v.set_halign(gtk::Align::Start);
            self.lista_guardadas.append(&v);
        }
        for g in &lista {
            let controles = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            let activa = !g.dev.is_empty();
            let (uuid, nombre) = (g.uuid.clone(), g.nombre.clone());
            let yo = Rc::downgrade(self);
            let alternar = boton(if activa { "Desconectar" } else { "Conectar" }, move |_| {
                let Some(yo) = yo.upgrade() else { return };
                let uuid = uuid.clone();
                yo.msg_guardadas.set_text(if activa { "Desconectando…" } else { "Conectando…" });
                yo.accion(
                    move || {
                        let orden = if activa { "down" } else { "up" };
                        nm(&["--wait", "30", "connection", orden, "uuid", &uuid], None).map(|_| String::new())
                    },
                    &yo.msg_guardadas,
                );
            });
            controles.append(&alternar);
            let (uuid, yo) = (g.uuid.clone(), Rc::downgrade(self));
            controles.append(&boton("Opciones…", move |_| {
                if let Some(yo) = yo.upgrade() {
                    yo.opciones(uuid.clone(), activa);
                }
            }));
            let (uuid, yo, n) = (g.uuid.clone(), Rc::downgrade(self), nombre.clone());
            let olvidar = boton("Olvidar", move |_| {
                let (Some(yo), Some(v)) = (yo.upgrade(), ventana()) else { return };
                let (uuid, n) = (uuid.clone(), n.clone());
                glib::spawn_future_local(async move {
                    let (r, _) = crate::dialogo::preguntar(
                        &v,
                        &format!("¿Olvidar «{n}»?"),
                        "Se borra la conexión con su contraseña. Para volver a usarla habrá que escribirla otra vez.",
                        &[("Cancelar", crate::dialogo::Tono::Normal), ("Olvidar", crate::dialogo::Tono::Peligro)],
                        None,
                    )
                    .await;
                    if r == Some(1) {
                        yo.accion(
                            move || nm(&["connection", "delete", "uuid", &uuid], None).map(|_| format!("«{n}» olvidada")),
                            &yo.msg_guardadas,
                        );
                    }
                });
            });
            olvidar.add_css_class("peligroso");
            controles.append(&olvidar);
            let detalle = match (g.wifi, activa) {
                (true, true) => format!("Wi-Fi · activa en {}", g.dev),
                (true, false) => "Wi-Fi".into(),
                (false, true) => format!("Cable · activa en {}", g.dev),
                (false, false) => "Cable".into(),
            };
            let f = fila(&self.lista_guardadas, &g.nombre, &detalle, &controles);
            f.prepend(&gtk::Image::from_icon_name(if g.wifi {
                "network-wireless-symbolic"
            } else {
                "network-wired-symbolic"
            }));
        }
        *self.pintado_guardadas.borrow_mut() = lista;
    }

    fn opciones(self: &Rc<Self>, uuid: String, activa: bool) {
        let Some(v) = ventana() else { return };
        let yo = self.clone();
        en_hilo(
            move || leer_opciones(&uuid),
            move |r| {
                let o = match r {
                    Ok(o) => o,
                    Err(e) => {
                        yo.msg_guardadas.set_text(&e);
                        return;
                    }
                };
                glib::spawn_future_local(async move { yo.formulario(&v, o, activa).await });
            },
        );
    }

    async fn formulario(self: Rc<Self>, v: &gtk::ApplicationWindow, o: Opciones, activa: bool) {
        let explicacion = if activa {
            "Al guardar, la conexión se reconecta para aplicar los cambios (corte de uno o dos segundos)."
        } else {
            ""
        };
        let d = Dialogo::nuevo(v, &format!("Opciones de «{}»", o.nombre), explicacion, "Guardar", false);
        let o = Rc::new(RefCell::new(o));
        let actual = o.borrow().clone();

        let auto = gtk::Switch::new();
        auto.set_active(actual.auto);
        auto.set_halign(gtk::Align::Start);
        d.fila("Conectar sola", &auto);
        let prioridad = desplegable(
            vec![
                ("10".into(), "Alta".into()),
                ("0".into(), "Normal".into()),
                ("-10".into(), "Baja".into()),
            ],
            &match actual.prioridad {
                p if p > 0 => "10".to_string(),
                p if p < 0 => "-10".to_string(),
                _ => "0".to_string(),
            },
            {
                let o = o.clone();
                move |p| o.borrow_mut().prioridad = p.parse().unwrap_or(0)
            },
        );
        d.fila("Preferencia", &prioridad);
        d.caja.append(&Dialogo::texto(
            "Con varias redes conocidas a la vista, se conecta primero a la de preferencia más alta.",
            "",
        ));
        let medida = desplegable(
            vec![
                ("auto".into(), "Que lo decida el sistema".into()),
                ("si".into(), "Sí: datos limitados".into()),
                ("no".into(), "No".into()),
            ],
            &actual.medida,
            {
                let o = o.clone();
                move |v| o.borrow_mut().medida = v
            },
        );
        d.fila("Conexión medida", &medida);
        d.caja.append(&Dialogo::texto(
            "Medida = datos limitados (el móvil compartido): las apps evitan descargas grandes.",
            "",
        ));

        d.caja.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let direccion = Dialogo::entrada("192.168.1.50/24");
        direccion.set_text(&actual.direccion);
        let puerta = Dialogo::entrada("192.168.1.1");
        puerta.set_text(&actual.puerta);
        let ipv4 = desplegable(
            vec![
                ("auto".into(), "Automática (DHCP)".into()),
                ("manual".into(), "Manual".into()),
            ],
            if actual.manual { "manual" } else { "auto" },
            {
                let (o, direccion, puerta) = (o.clone(), direccion.clone(), puerta.clone());
                move |v| {
                    let manual = v == "manual";
                    o.borrow_mut().manual = manual;
                    direccion.set_sensitive(manual);
                    puerta.set_sensitive(manual);
                }
            },
        );
        direccion.set_sensitive(actual.manual);
        puerta.set_sensitive(actual.manual);
        d.fila("IPv4", &ipv4);
        d.fila("Dirección", &direccion);
        d.fila("Puerta", &puerta);

        let mut dns_lista: Vec<(String, String)> = vec![("auto".into(), "Los del router".into())];
        dns_lista.extend(DNS.iter().map(|x| (x.0.to_string(), x.1.to_string())));
        dns_lista.push(("propio".into(), "Otros…".into()));
        let dns_propio = Dialogo::entrada("1.1.1.1 9.9.9.9");
        dns_propio.set_text(&actual.dns_propio);
        dns_propio.set_sensitive(actual.dns == "propio");
        let dns = desplegable(dns_lista, &actual.dns, {
            let (o, dns_propio) = (o.clone(), dns_propio.clone());
            move |v| {
                dns_propio.set_sensitive(v == "propio");
                o.borrow_mut().dns = v;
            }
        });
        d.fila("DNS", &dns);
        d.fila("DNS propio", &dns_propio);
        let ipv6 = gtk::Switch::new();
        ipv6.set_active(actual.ipv6);
        ipv6.set_halign(gtk::Align::Start);
        d.fila("IPv6", &ipv6);

        d.caja.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
        let mac = desplegable(
            vec![
                ("permanente".into(), "La real del equipo".into()),
                ("stable".into(), "Inventada, fija para esta red".into()),
                ("random".into(), "Inventada, nueva cada vez".into()),
            ],
            &actual.mac,
            {
                let o = o.clone();
                move |v| o.borrow_mut().mac = v
            },
        );
        d.fila("Dirección MAC", &mac);
        d.caja.append(&Dialogo::texto(
            "Una MAC inventada impide que las redes públicas te reconozcan entre visitas.",
            "",
        ));

        let clave = gtk::PasswordEntry::new();
        clave.set_show_peek_icon(true);
        clave.set_hexpand(true);
        clave.add_css_class("dialogo-entrada");
        if actual.wifi {
            clave.set_placeholder_text(Some("Sin cambios"));
            let ver = gtk::Button::with_label("Ver la actual");
            ver.add_css_class("ajustes-boton");
            ver.connect_clicked({
                let (clave, uuid) = (clave.clone(), actual.uuid.clone());
                move |b| {
                    let (clave, uuid, b) = (clave.clone(), uuid.clone(), b.clone());
                    en_hilo(
                        move || nm(&["-s", "-g", "802-11-wireless-security.psk", "connection", "show", "uuid", &uuid], None),
                        move |r| match r {
                            Ok(t) if !t.trim().is_empty() => {
                                clave.set_text(t.trim());
                                clave.set_show_peek_icon(true);
                            }
                            _ => b.set_label("No disponible"),
                        },
                    );
                }
            });
            let c = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            c.append(&clave);
            c.append(&ver);
            c.set_hexpand(true);
            d.fila("Contraseña", &c);
        }

        // Se valida al escribir.
        let comprobar = {
            let (o, d_err, d_ok) = (o.clone(), d.error.clone(), d.aceptar.clone());
            let (direccion, puerta, dns_propio) = (direccion.clone(), puerta.clone(), dns_propio.clone());
            move || {
                {
                    let mut o = o.borrow_mut();
                    o.direccion = direccion.text().trim().to_string();
                    o.puerta = puerta.text().trim().to_string();
                    o.dns_propio = dns_propio.text().split_whitespace().collect::<Vec<_>>().join(" ");
                }
                let r = validar(&o.borrow());
                d_err.set_text(r.as_ref().err().map_or("", |e| e.as_str()));
                d_ok.set_sensitive(r.is_ok());
            }
        };
        for e in [&direccion, &puerta, &dns_propio] {
            let c = comprobar.clone();
            e.connect_changed(move |_| c());
        }
        let c = comprobar.clone();
        ipv4.connect_selected_notify(move |_| c());
        let c = comprobar.clone();
        dns.connect_selected_notify(move |_| c());
        comprobar();

        if !d.esperar().await {
            return;
        }
        comprobar();
        {
            let mut o = o.borrow_mut();
            o.auto = auto.is_active();
            o.ipv6 = ipv6.is_active();
        }
        let o = o.borrow().clone();
        let clave = clave.text().to_string();
        let original = actual;
        // Solo se manda la contraseña si se escribió una distinta.
        let nueva = if o.wifi && !clave.is_empty() { Some(clave) } else { None };
        self.msg_guardadas.set_text("Guardando…");
        let nombre = original.nombre.clone();
        self.accion(
            move || {
                let mensaje = guardar_opciones(&o, nueva.as_deref(), activa)?;
                Ok(format!("«{nombre}»: {mensaje}"))
            },
            &self.msg_guardadas,
        );
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn separa_campos_escapados() {
        assert_eq!(campos(r"*:80:WPA2:Mi\:Red"), vec!["*", "80", "WPA2", "Mi:Red"]);
    }

    #[test]
    fn junta_listas() {
        let d = clave_valor("IP4.DNS[1]:1.1.1.1\nIP4.DNS[2]:9.9.9.9\nGENERAL.HWADDR:AA:BB\n");
        assert_eq!(valor(&d, "IP4.DNS"), "1.1.1.1, 9.9.9.9");
        assert_eq!(valor(&d, "GENERAL.HWADDR"), "AA:BB");
    }

    #[test]
    fn valida_formulario() {
        let mut o = Opciones {
            manual: true,
            direccion: "192.168.1.50/24".into(),
            puerta: "192.168.1.1".into(),
            dns: "auto".into(),
            ..Default::default()
        };
        assert!(validar(&o).is_ok());
        o.direccion = "192.168.1.300".into();
        assert!(validar(&o).is_err());
        o.direccion = "10.0.0.2".into();
        o.dns = "propio".into();
        o.dns_propio = "1.1.1.1 nada".into();
        assert!(validar(&o).is_err());
    }
}
