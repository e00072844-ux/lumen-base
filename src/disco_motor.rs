//! Discos, particiones y salud a través de UDisks2 (bus del sistema). Sin interfaz.
//!
//! `Discos::discos()` da los discos enteros, cada uno con sus particiones
//! ordenadas por posición y los huecos libres entre ellas. Un disco está
//! «protegido» si algo suyo sostiene el sistema (/, /boot, /home, intercambio
//! en uso…): se enseña, pero nada de aquí lo toca. Esa comprobación se repite
//! justo antes de cada operación que borra, no solo en la ventana.

use gtk::gio::prelude::*;
use gtk::{gio, glib};
use std::collections::HashMap;
use std::time::Duration;

const BUS: &str = "org.freedesktop.UDisks2";
const RAIZ: &str = "/org/freedesktop/UDisks2";
const GESTOR: &str = "/org/freedesktop/UDisks2/Manager";
const I_BLOQUE: &str = "org.freedesktop.UDisks2.Block";
const I_FS: &str = "org.freedesktop.UDisks2.Filesystem";
const I_PARTE: &str = "org.freedesktop.UDisks2.Partition";
const I_UNIDAD: &str = "org.freedesktop.UDisks2.Drive";
const I_CIFRADO: &str = "org.freedesktop.UDisks2.Encrypted";
const I_TABLA: &str = "org.freedesktop.UDisks2.PartitionTable";
const I_INTERCAMBIO: &str = "org.freedesktop.UDisks2.Swapspace";
const I_ATA: &str = "org.freedesktop.UDisks2.Drive.Ata";
const I_NVME: &str = "org.freedesktop.UDisks2.NVMe.Controller";
const I_LOOP: &str = "org.freedesktop.UDisks2.Loop";
const I_TRABAJO: &str = "org.freedesktop.UDisks2.Job";
const I_GESTOR: &str = "org.freedesktop.UDisks2.Manager";

/// Montar una caja USB lenta puede tardar.
const ESPERA_MS: i32 = 120_000;
/// Formatear escribiendo ceros un USB lento puede tardar horas.
const SIN_LIMITE_MS: i32 = i32::MAX;

pub const MIB: u64 = 1024 * 1024;
/// Un hueco menor que esto es alineación, no espacio útil.
const HUECO_MIN: u64 = 4 * MIB;
const EFI_GPT: &str = "c12a7328-f81f-11d2-ba4b-00a0c93ec93b";
const EFI_MBR: &str = "0xef";
/// Puntos de montaje que hacen intocable a un disco.
const CRITICOS: [&str; 7] = ["/", "/boot", "/boot/efi", "/efi", "/home", "/usr", "/var"];

pub struct Formato {
    pub clave: &'static str,
    /// Tipo que entiende UDisks.
    pub tipo: &'static str,
    pub nombre: &'static str,
    /// Letras que admite la etiqueta.
    pub max_etiqueta: i32,
    pub nota: &'static str,
}

pub const FORMATOS: [Formato; 6] = [
    Formato {
        clave: "vfat",
        tipo: "vfat",
        nombre: "FAT32",
        max_etiqueta: 11,
        nota: "Lo lee todo (Windows, Mac, la tele, el coche). Archivos de 4 GB como máximo.",
    },
    Formato {
        clave: "exfat",
        tipo: "exfat",
        nombre: "exFAT",
        max_etiqueta: 15,
        nota: "Para USB grandes: sin límite de 4 GB; Windows, Mac y móviles.",
    },
    Formato {
        clave: "ntfs",
        tipo: "ntfs",
        nombre: "NTFS",
        max_etiqueta: 32,
        nota: "Formato de Windows.",
    },
    Formato {
        clave: "ext4",
        tipo: "ext4",
        nombre: "ext4",
        max_etiqueta: 16,
        nota: "Linux: permisos y enlaces. Windows no lo lee.",
    },
    Formato {
        clave: "luks",
        tipo: "ext4",
        nombre: "ext4 cifrado (LUKS2)",
        max_etiqueta: 16,
        nota: "Linux, con contraseña al conectarlo. Sin ella no se lee nada.",
    },
    Formato {
        clave: "btrfs",
        tipo: "btrfs",
        nombre: "btrfs",
        max_etiqueta: 256,
        nota: "Linux, con instantáneas y compresión.",
    },
];

pub fn formato(clave: &str) -> Option<&'static Formato> {
    FORMATOS.iter().find(|f| f.clave == clave)
}

/// Tipo de partición que corresponde a un sistema de archivos.
fn tipo_parte(tabla: &str, tipo_fs: &str) -> &'static str {
    match (tabla, tipo_fs) {
        ("gpt", "vfat" | "exfat" | "ntfs") => "ebd0a0a2-b9e5-4433-87c0-68b6b72699c7",
        ("gpt", _) => "0fc63daf-8483-4772-8e79-3d69d8477de4",
        (_, "vfat") => "0x0c",
        (_, "exfat" | "ntfs") => "0x07",
        _ => "0x83",
    }
}

/// Tamaño en unidades decimales, como lo anuncian los fabricantes.
pub fn tam_txt(n: u64) -> String {
    let mut x = n as f64;
    for u in ["B", "kB", "MB", "GB"] {
        if x < 1000.0 {
            return if u == "B" { format!("{x:.0} B") } else { format!("{x:.1} {u}") };
        }
        x /= 1000.0;
    }
    format!("{x:.1} TB")
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Parte {
    pub numero: u32,
    pub inicio: u64,
    pub tam: u64,
    /// Nombre que le da la tabla GPT.
    pub nombre: String,
    /// GUID (GPT) o código (MBR).
    pub tipo: String,
    pub extendida: bool,
    pub logica: bool,
}

/// Lo que hay dentro de un bloque: sistema de archivos, LUKS, intercambio…
#[derive(Clone, Default, PartialEq, Debug)]
pub struct Volumen {
    pub ruta: String,
    pub dev: String,
    pub tipo: String,
    pub version: String,
    pub uso_id: String,
    pub etiqueta: String,
    pub uuid: String,
    pub puntos: Vec<String>,
    pub intercambio: bool,
    pub cifrado: bool,
    /// Si es LUKS y está abierto: el volumen de dentro.
    pub abierto: Option<Box<Volumen>>,
    /// (usado, total) en bytes, si está montado.
    pub uso: Option<(u64, u64)>,
    /// Solo en las particiones.
    pub parte: Option<Parte>,
}

impl Volumen {
    /// El volumen con el que se trabaja: el de dentro si es LUKS abierto.
    pub fn activo(&self) -> &Volumen {
        self.abierto.as_deref().unwrap_or(self)
    }

    pub fn nombre_corto(&self) -> &str {
        self.dev.rsplit('/').next().unwrap_or(&self.dev)
    }

    fn critico(&self) -> bool {
        self.intercambio
            || self.puntos.iter().any(|p| CRITICOS.contains(&p.as_str()))
            || self.abierto.as_ref().is_some_and(|v| v.critico())
    }
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Salud {
    pub bien: bool,
    pub grados: Option<i64>,
    pub horas: Option<u64>,
    pub aviso: String,
}

#[derive(Clone, Default, PartialEq, Debug)]
pub struct Disco {
    pub ruta: String,
    pub dev: String,
    pub tam: u64,
    pub modelo: String,
    pub serie: String,
    /// usb, nvme, ata, sdio, loop…
    pub bus: String,
    pub extraible: bool,
    /// 0 = SSD, >0 = disco giratorio, <0 = no se sabe.
    pub rotacion: i32,
    pub unidad: String,
    pub apagable: bool,
    pub solo_lectura: bool,
    /// gpt, dos o vacío.
    pub tabla: String,
    pub particiones: Vec<Volumen>,
    /// (inicio, tamaño) del espacio sin particionar.
    pub huecos: Vec<(u64, u64)>,
    /// Sin tabla: lo que haya directamente en el disco.
    pub contenido: Option<Volumen>,
    pub salud: Option<Salud>,
    pub protegido: bool,
    pub motivo: String,
    /// Se puede tocar, pero lleva algo delicado (otro sistema operativo).
    pub aviso: String,
}

impl Disco {
    pub fn nombre_corto(&self) -> &str {
        self.dev.rsplit('/').next().unwrap_or(&self.dev)
    }

    pub fn externo(&self) -> bool {
        self.bus == "usb" || self.extraible
    }

    /// MBR solo admite cuatro particiones primarias.
    pub fn tabla_llena(&self) -> bool {
        self.tabla == "dos"
            && self
                .particiones
                .iter()
                .filter(|v| v.parte.as_ref().is_some_and(|p| !p.logica))
                .count()
                >= 4
    }
}

/// Un trozo de la barra de un disco.
#[derive(Clone, PartialEq, Debug)]
pub enum Trozo {
    Volumen(Volumen),
    Libre,
    SinTabla,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Segmento {
    pub trozo: Trozo,
    pub inicio: u64,
    pub tam: u64,
}

/// Los trozos de un disco en orden: particiones (las lógicas, no la extendida
/// que las contiene) y huecos.
pub fn segmentos(d: &Disco) -> Vec<Segmento> {
    if let Some(v) = &d.contenido {
        return vec![Segmento {
            trozo: Trozo::Volumen(v.clone()),
            inicio: 0,
            tam: d.tam,
        }];
    }
    if d.tabla.is_empty() {
        return vec![Segmento {
            trozo: Trozo::SinTabla,
            inicio: 0,
            tam: d.tam,
        }];
    }
    let mut s: Vec<Segmento> = d
        .particiones
        .iter()
        .filter_map(|v| {
            let p = v.parte.as_ref()?;
            (!p.extendida).then(|| Segmento {
                trozo: Trozo::Volumen(v.clone()),
                inicio: p.inicio,
                tam: p.tam,
            })
        })
        .collect();
    s.extend(d.huecos.iter().map(|(inicio, tam)| Segmento {
        trozo: Trozo::Libre,
        inicio: *inicio,
        tam: *tam,
    }));
    s.sort_by_key(|x| x.inicio);
    s
}

/// Espacio sin particionar entre las particiones de primer nivel.
fn huecos(tabla: &str, tam: u64, partes: &[Parte]) -> Vec<(u64, u64)> {
    if tabla.is_empty() {
        return Vec::new();
    }
    // GPT guarda una copia de la tabla al final.
    let fin = tam.saturating_sub(if tabla == "gpt" { MIB } else { 0 });
    // La primera partición suele empezar en 1 MiB.
    let mut pos = MIB;
    let mut libres = Vec::new();
    for p in partes.iter().filter(|p| !p.logica) {
        if p.inicio.saturating_sub(pos) >= HUECO_MIN {
            libres.push((pos, p.inicio - pos));
        }
        pos = pos.max(p.inicio + p.tam);
    }
    if fin.saturating_sub(pos) >= HUECO_MIN {
        libres.push((pos, fin - pos));
    }
    libres
}

// ── Lectura de propiedades ──────────────────────────────────────────────

type Proxy = Option<gio::DBusProxy>;

fn prop(p: &Proxy, nombre: &str) -> Option<glib::Variant> {
    p.as_ref()?.cached_property(nombre)
}

/// Textos y rutas de objeto.
fn texto(p: &Proxy, nombre: &str) -> String {
    prop(p, nombre)
        .and_then(|v| v.str().map(str::to_string))
        .unwrap_or_default()
}

fn ruta_o(p: &Proxy, nombre: &str) -> String {
    let r = texto(p, nombre);
    if r.is_empty() { "/".into() } else { r }
}

fn si(p: &Proxy, nombre: &str) -> bool {
    prop(p, nombre).and_then(|v| v.get::<bool>()).unwrap_or(false)
}

/// Cualquier número (UDisks usa enteros de varios anchos y decimales).
fn numero(p: &Proxy, nombre: &str) -> f64 {
    let Some(v) = prop(p, nombre) else { return 0.0 };
    v.get::<u64>()
        .map(|x| x as f64)
        .or_else(|| v.get::<u32>().map(|x| x as f64))
        .or_else(|| v.get::<i32>().map(|x| x as f64))
        .or_else(|| v.get::<u16>().map(|x| x as f64))
        .or_else(|| v.get::<i64>().map(|x| x as f64))
        .or_else(|| v.get::<f64>())
        .unwrap_or(0.0)
}

/// Rutas del sistema de archivos: UDisks las da como bytes acabados en cero.
fn de_bytes(b: &[u8]) -> String {
    String::from_utf8_lossy(b).trim_end_matches('\0').to_string()
}

fn bytes(p: &Proxy, nombre: &str) -> String {
    prop(p, nombre)
        .and_then(|v| v.get::<Vec<u8>>())
        .map(|b| de_bytes(&b))
        .unwrap_or_default()
}

fn intercambios_activos() -> Vec<String> {
    std::fs::read_to_string("/proc/swaps")
        .unwrap_or_default()
        .lines()
        .skip(1)
        .filter_map(|l| l.split_whitespace().next().map(str::to_string))
        .collect()
}

fn uso(punto: &str) -> Option<(u64, u64)> {
    let ruta = std::ffi::CString::new(punto).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(ruta.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let total = st.f_blocks as u64 * st.f_frsize as u64;
    let libre = st.f_bavail as u64 * st.f_frsize as u64;
    (total > 0).then(|| (total.saturating_sub(libre), total))
}

/// Deja el mensaje de UDisks en algo que se pueda leer.
fn limpio(e: &glib::Error) -> String {
    let m = e.message();
    if m.contains("target is busy") || m.contains("DeviceBusy") {
        return "Ocupado: cierra lo que esté usando el disco (terminal, editor…)".into();
    }
    if m.contains("NotAuthorized") || m.to_lowercase().contains("not authorized") {
        return "Permiso denegado".into();
    }
    let m = match m.split_once(": ") {
        Some((antes, resto)) if antes.starts_with("GDBus.Error:") => resto,
        _ => m,
    };
    m.chars().take(180).collect()
}

type Opciones = HashMap<&'static str, glib::Variant>;

fn opciones() -> Opciones {
    // Si hace falta contraseña, que la pida el agente de polkit.
    HashMap::from([("auth.no_user_interaction", false.to_variant())])
}

/// Opciones de `Format`: etiqueta, dueño, cifrado y borrado con ceros.
fn opciones_formato(f: &Formato, etiqueta: &str, clave: &str, ceros: bool) -> Opciones {
    let mut o = opciones();
    if !etiqueta.is_empty() {
        let e = if f.tipo == "vfat" { etiqueta.to_uppercase() } else { etiqueta.to_string() };
        o.insert("label", e.to_variant());
    }
    if f.tipo == "ext4" || f.tipo == "btrfs" {
        // Que la raíz del disco sea del usuario y no de root.
        o.insert("take-ownership", true.to_variant());
    }
    if f.clave == "luks" {
        o.insert("encrypt.passphrase", clave.to_variant());
        o.insert("encrypt.type", "luks2".to_variant());
    }
    if ceros {
        o.insert("erase", "zero".to_variant());
    }
    o
}

// ── Conexión ────────────────────────────────────────────────────────────

#[derive(Clone)]
pub struct Discos {
    om: gio::DBusObjectManagerClient,
}

impl Discos {
    /// Conecta con UDisks. El receptor recibe un aviso cada vez que algo
    /// cambia (se conecta un disco, se monta algo…).
    pub fn nuevo() -> Result<(Self, async_channel::Receiver<()>), String> {
        let om = gio::DBusObjectManagerClient::for_bus_sync(
            gio::BusType::System,
            gio::DBusObjectManagerClientFlags::NONE,
            BUS,
            RAIZ,
            gio::Cancellable::NONE,
        )
        .map_err(|e| format!("No puedo hablar con UDisks: {}", e.message()))?;
        let (tx, rx) = async_channel::bounded::<()>(1);
        // Con sitio para un solo aviso: los que lleguen mientras tanto sobran.
        om.connect_object_added({
            let tx = tx.clone();
            move |_, _| {
                let _ = tx.try_send(());
            }
        });
        om.connect_object_removed({
            let tx = tx.clone();
            move |_, _| {
                let _ = tx.try_send(());
            }
        });
        om.connect_interface_added({
            let tx = tx.clone();
            move |_, _, _| {
                let _ = tx.try_send(());
            }
        });
        om.connect_interface_removed({
            let tx = tx.clone();
            move |_, _, _| {
                let _ = tx.try_send(());
            }
        });
        om.connect_interface_proxy_properties_changed(move |_, _, _, _, _| {
            let _ = tx.try_send(());
        });
        Ok((Self { om }, rx))
    }

    fn proxy(&self, ruta: &str, interfaz: &str) -> Proxy {
        if ruta.is_empty() || ruta == "/" {
            return None;
        }
        gio::prelude::DBusObjectManagerExt::interface(&self.om, ruta, interfaz).and_downcast::<gio::DBusProxy>()
    }

    fn de(objeto: &gio::DBusObject, interfaz: &str) -> Proxy {
        gio::prelude::DBusObjectExt::interface(objeto, interfaz).and_downcast::<gio::DBusProxy>()
    }

    // ── Lectura ──

    fn volumen(&self, objeto: &gio::DBusObject, intercambios: &[String]) -> Volumen {
        let bloque = Self::de(objeto, I_BLOQUE);
        let fs = Self::de(objeto, I_FS);
        let cifrado = Self::de(objeto, I_CIFRADO);
        let dev = bytes(&bloque, "Device");
        let puntos: Vec<String> = prop(&fs, "MountPoints")
            .and_then(|v| v.get::<Vec<Vec<u8>>>())
            .unwrap_or_default()
            .iter()
            .map(|b| de_bytes(b))
            .collect();
        let abierto = cifrado.as_ref().and_then(|_| {
            let claro = ruta_o(&cifrado, "CleartextDevice");
            let dentro = self.om.object(&claro).filter(|_| claro != "/")?;
            Self::de(&dentro, I_BLOQUE)?;
            Some(Box::new(self.volumen(&dentro, intercambios)))
        });
        Volumen {
            ruta: objeto.object_path().to_string(),
            tipo: texto(&bloque, "IdType"),
            version: texto(&bloque, "IdVersion"),
            uso_id: texto(&bloque, "IdUsage"),
            etiqueta: texto(&bloque, "IdLabel"),
            uuid: texto(&bloque, "IdUUID"),
            intercambio: intercambios.contains(&dev) || si(&Self::de(objeto, I_INTERCAMBIO), "Active"),
            cifrado: cifrado.is_some(),
            abierto,
            uso: puntos.first().and_then(|p| uso(p)),
            puntos,
            dev,
            parte: None,
        }
    }

    fn salud(&self, unidad: &str) -> Option<Salud> {
        let ata = self.proxy(unidad, I_ATA);
        if ata.is_some() && si(&ata, "SmartSupported") {
            let kelvin = numero(&ata, "SmartTemperature");
            let fallando = si(&ata, "SmartFailing");
            let horas = numero(&ata, "SmartPowerOnSeconds") as u64 / 3600;
            return Some(Salud {
                bien: !fallando,
                grados: (kelvin > 0.0).then(|| (kelvin - 273.15).round() as i64),
                horas: (horas > 0).then_some(horas),
                aviso: if fallando { "el disco avisa de un fallo (SMART)".into() } else { String::new() },
            });
        }
        let nvme = self.proxy(unidad, I_NVME);
        nvme.as_ref()?;
        let kelvin = numero(&nvme, "SmartTemperature");
        let avisos: Vec<String> = prop(&nvme, "SmartCriticalWarning")
            .and_then(|v| v.get::<Vec<String>>())
            .unwrap_or_default();
        let horas = numero(&nvme, "SmartPowerOnHours") as u64;
        Some(Salud {
            bien: avisos.is_empty(),
            grados: (kelvin > 0.0).then(|| (kelvin - 273.15).round() as i64),
            horas: (horas > 0).then_some(horas),
            aviso: avisos.join(", "),
        })
    }

    /// Primero los internos, luego los USB y extraíbles.
    pub fn discos(&self) -> Vec<Disco> {
        let intercambios = intercambios_activos();
        let mut enteros: Vec<Disco> = Vec::new();
        let mut partes: Vec<(String, gio::DBusObject)> = Vec::new();

        for objeto in self.om.objects() {
            let bloque = Self::de(&objeto, I_BLOQUE);
            if bloque.is_none() {
                continue;
            }
            let parte = Self::de(&objeto, I_PARTE);
            if parte.is_some() {
                partes.push((ruta_o(&parte, "Table"), objeto));
                continue;
            }
            let ruta_unidad = ruta_o(&bloque, "Drive");
            let es_loop = Self::de(&objeto, I_LOOP).is_some();
            let tam = numero(&bloque, "Size") as u64;
            // Disco entero = tiene unidad, o es un loop con algo dentro. Fuera
            // quedan los dm-*, zram y demás.
            if (ruta_unidad == "/" && !es_loop) || (es_loop && tam == 0) {
                continue;
            }
            let unidad = self.proxy(&ruta_unidad, I_UNIDAD);
            let tabla = Self::de(&objeto, I_TABLA);
            let mut bus = texto(&unidad, "ConnectionBus");
            if bus.is_empty() {
                bus = if es_loop {
                    "loop".into()
                } else if self.proxy(&ruta_unidad, I_NVME).is_some() {
                    "nvme".into()
                } else {
                    String::new()
                };
            }
            let con_algo = !texto(&bloque, "IdType").is_empty() || Self::de(&objeto, I_CIFRADO).is_some();
            enteros.push(Disco {
                ruta: objeto.object_path().to_string(),
                dev: bytes(&bloque, "Device"),
                tam,
                modelo: [texto(&unidad, "Vendor"), texto(&unidad, "Model")]
                    .iter()
                    .filter(|x| !x.is_empty())
                    .cloned()
                    .collect::<Vec<_>>()
                    .join(" ")
                    .trim()
                    .to_string(),
                serie: texto(&unidad, "Serial"),
                bus,
                extraible: si(&unidad, "Removable") || si(&unidad, "MediaRemovable"),
                rotacion: if unidad.is_some() { numero(&unidad, "RotationRate") as i32 } else { -1 },
                apagable: si(&unidad, "CanPowerOff"),
                solo_lectura: si(&bloque, "ReadOnly"),
                tabla: texto(&tabla, "Type"),
                contenido: (tabla.is_none() && con_algo).then(|| self.volumen(&objeto, &intercambios)),
                salud: self.salud(&ruta_unidad),
                unidad: ruta_unidad,
                ..Disco::default()
            });
        }

        for (ruta_tabla, objeto) in partes {
            let Some(d) = enteros.iter_mut().find(|d| d.ruta == ruta_tabla) else {
                continue;
            };
            let p = Self::de(&objeto, I_PARTE);
            let mut v = self.volumen(&objeto, &intercambios);
            v.parte = Some(Parte {
                numero: numero(&p, "Number") as u32,
                inicio: numero(&p, "Offset") as u64,
                tam: numero(&p, "Size") as u64,
                nombre: texto(&p, "Name"),
                tipo: texto(&p, "Type"),
                extendida: si(&p, "IsContainer"),
                logica: si(&p, "IsContained"),
            });
            d.particiones.push(v);
        }

        for d in &mut enteros {
            d.particiones
                .sort_by_key(|v| v.parte.as_ref().map_or(0, |p| p.inicio));
            let partes: Vec<Parte> = d.particiones.iter().filter_map(|v| v.parte.clone()).collect();
            d.huecos = huecos(&d.tabla, d.tam, &partes);
            let criticos: Vec<&str> = d
                .particiones
                .iter()
                .chain(d.contenido.iter())
                .filter(|v| v.critico())
                .map(|v| v.nombre_corto())
                .collect();
            if !criticos.is_empty() {
                d.protegido = true;
                d.motivo = format!("Disco del sistema ({})", criticos.join(", "));
            } else if d.solo_lectura {
                d.protegido = true;
                d.motivo = "Solo lectura".into();
            }
            let efi = partes
                .iter()
                .any(|p| p.tipo.eq_ignore_ascii_case(EFI_GPT) || p.tipo.eq_ignore_ascii_case(EFI_MBR));
            if efi {
                d.aviso = "Tiene partición EFI: probablemente lleva un sistema operativo".into();
            }
        }
        enteros.sort_by(|a, b| (a.externo(), &a.dev).cmp(&(b.externo(), &b.dev)));
        enteros
    }

    /// Claves de `FORMATOS` que este equipo sabe crear (según las
    /// herramientas mkfs instaladas).
    pub fn formatos(&self) -> Vec<&'static str> {
        let gestor = self.proxy(GESTOR, I_GESTOR);
        FORMATOS
            .iter()
            .filter(|f| {
                gestor.as_ref().is_some_and(|g| {
                    g.call_sync(
                        "CanFormat",
                        Some(&(f.tipo,).to_variant()),
                        gio::DBusCallFlags::NONE,
                        5000,
                        gio::Cancellable::NONE,
                    )
                    .ok()
                    .and_then(|r| r.child_value(0).child_value(0).get::<bool>())
                    .unwrap_or(false)
                })
            })
            .map(|f| f.clave)
            .collect()
    }

    /// Avance (0–1) del trabajo de UDisks sobre ese disco o sus particiones,
    /// si lo informa.
    pub fn progreso(&self, ruta_disco: &str) -> Option<f64> {
        let mut rutas = vec![ruta_disco.to_string()];
        if let Some(d) = self.discos().iter().find(|d| d.ruta == ruta_disco) {
            rutas.extend(d.particiones.iter().map(|v| v.ruta.clone()));
        }
        self.om.objects().iter().find_map(|o| {
            let trabajo = Self::de(o, I_TRABAJO);
            let objetos = prop(&trabajo, "Objects")?;
            let suyo = (0..objetos.n_children())
                .any(|i| objetos.child_value(i).str().is_some_and(|r| rutas.iter().any(|x| x == r)));
            (suyo && si(&trabajo, "ProgressValid")).then(|| numero(&trabajo, "Progress"))
        })
    }

    // ── Acciones ──

    async fn llamar(
        &self,
        ruta: &str,
        interfaz: &str,
        metodo: &str,
        parametros: glib::Variant,
        espera: i32,
    ) -> Result<glib::Variant, String> {
        let proxy = self
            .proxy(ruta, interfaz)
            .ok_or_else(|| "El dispositivo ya no está".to_string())?;
        proxy
            .call_future(metodo, Some(&parametros), gio::DBusCallFlags::NONE, espera)
            .await
            .map_err(|e| limpio(&e))
    }

    /// Devuelve dónde quedó montado.
    pub async fn montar(&self, ruta: &str) -> Result<String, String> {
        let r = self
            .llamar(ruta, I_FS, "Mount", (opciones(),).to_variant(), ESPERA_MS)
            .await?;
        Ok(r.child_value(0).str().unwrap_or_default().to_string())
    }

    pub async fn desmontar(&self, ruta: &str) -> Result<(), String> {
        self.llamar(ruta, I_FS, "Unmount", (opciones(),).to_variant(), ESPERA_MS)
            .await
            .map(|_| ())
    }

    /// Desmonta y cierra (LUKS) lo que cumpla `suyo`, en ese orden.
    async fn soltar(&self, suyo: impl Fn(&str, &Proxy) -> bool) -> Result<(), String> {
        let mut pasos: Vec<(u8, String, &str, &str)> = Vec::new();
        for objeto in self.om.objects() {
            let bloque = Self::de(&objeto, I_BLOQUE);
            let ruta = objeto.object_path().to_string();
            if bloque.is_none() || !suyo(&ruta, &bloque) {
                continue;
            }
            let fs = Self::de(&objeto, I_FS);
            if prop(&fs, "MountPoints").is_some_and(|v| v.n_children() > 0) {
                pasos.push((0, ruta.clone(), I_FS, "Unmount"));
            }
            let cifrado = Self::de(&objeto, I_CIFRADO);
            if cifrado.is_some() && ruta_o(&cifrado, "CleartextDevice") != "/" {
                pasos.push((1, ruta, I_CIFRADO, "Lock"));
            }
        }
        pasos.sort();
        for (_, ruta, interfaz, metodo) in pasos {
            self.llamar(&ruta, interfaz, metodo, (opciones(),).to_variant(), ESPERA_MS)
                .await?;
        }
        Ok(())
    }

    /// Suelta esos bloques y los volúmenes abiertos que cuelgan de ellos.
    async fn soltar_rutas(&self, rutas: &[String]) -> Result<(), String> {
        self.soltar(|ruta, bloque| {
            rutas.iter().any(|r| r == ruta) || rutas.contains(&ruta_o(bloque, "CryptoBackingDevice"))
        })
        .await
    }

    /// Desmonta todo lo del disco, cierra sus LUKS y lo apaga (o lo expulsa).
    pub async fn expulsar(&self, unidad: &str) -> Result<(), String> {
        // Sin unidad («/») casarían todos los bloques sin disco físico.
        if unidad.is_empty() || unidad == "/" {
            return Err("Ese disco no se puede expulsar".into());
        }
        let de_la_unidad = |bloque: &Proxy| ruta_o(bloque, "Drive") == unidad;
        self.soltar(|_, bloque| {
            let respaldo = ruta_o(bloque, "CryptoBackingDevice");
            de_la_unidad(bloque) || de_la_unidad(&self.proxy(&respaldo, I_BLOQUE))
        })
        .await?;
        let u = self.proxy(unidad, I_UNIDAD);
        let metodo = if si(&u, "CanPowerOff") {
            "PowerOff"
        } else if si(&u, "Ejectable") {
            "Eject"
        } else {
            return Ok(());
        };
        self.llamar(unidad, I_UNIDAD, metodo, (opciones(),).to_variant(), ESPERA_MS)
            .await
            .map(|_| ())
    }

    /// Último cerrojo: el disco (recién leído) al que pertenece ese bloque,
    /// solo si no está protegido.
    fn seguro(&self, ruta: &str) -> Result<Disco, String> {
        let d = self
            .discos()
            .into_iter()
            .find(|d| d.ruta == ruta || d.particiones.iter().any(|v| v.ruta == ruta))
            .ok_or_else(|| "El disco ya no está".to_string())?;
        if d.protegido {
            return Err(format!("Bloqueado: {}", d.motivo));
        }
        Ok(d)
    }

    /// Borra el disco entero: tabla nueva (`gpt` o `dos`) y, si se pide un
    /// formato, una partición que lo ocupa todo.
    pub async fn formatear_disco(
        &self,
        ruta: &str,
        tabla: &str,
        formato: Option<&Formato>,
        etiqueta: &str,
        clave: &str,
        ceros: bool,
    ) -> Result<(), String> {
        let d = self.seguro(ruta)?;
        if d.ruta != ruta {
            return Err("Eso no es un disco entero".into());
        }
        if tabla != "gpt" && tabla != "dos" {
            return Err("Tabla desconocida".into());
        }
        let mut rutas = vec![ruta.to_string()];
        rutas.extend(d.particiones.iter().map(|v| v.ruta.clone()));
        self.soltar_rutas(&rutas).await?;

        let mut o = opciones();
        if ceros {
            o.insert("erase", "zero".to_variant());
        }
        self.llamar(ruta, I_BLOQUE, "Format", (tabla, o).to_variant(), SIN_LIMITE_MS)
            .await?;
        let Some(f) = formato else { return Ok(()) };

        // La tabla nueva tarda un instante en aparecer en UDisks.
        let mut intentos = 0;
        while self.proxy(ruta, I_TABLA).is_none() {
            intentos += 1;
            if intentos > 40 {
                return Err("La tabla nueva no aparece; desenchufa y vuelve a enchufar el disco".into());
            }
            glib::timeout_future(Duration::from_millis(250)).await;
        }
        // 1 MiB al principio (alineación) y, en GPT, otro al final (copia de la tabla).
        let tam = (d.tam - MIB - if tabla == "gpt" { MIB } else { 0 }) / MIB * MIB;
        let parametros = (
            MIB,
            tam,
            tipo_parte(tabla, f.tipo),
            "",
            opciones(),
            f.tipo,
            opciones_formato(f, etiqueta, clave, false),
        )
            .to_variant();
        self.llamar(ruta, I_TABLA, "CreatePartitionAndFormat", parametros, SIN_LIMITE_MS)
            .await
            .map(|_| ())
    }

    /// Borra una partición y le pone un sistema de archivos nuevo; el resto
    /// del disco no se toca.
    pub async fn formatear_parte(
        &self,
        ruta: &str,
        f: &Formato,
        etiqueta: &str,
        clave: &str,
        ceros: bool,
    ) -> Result<(), String> {
        if self.seguro(ruta)?.ruta == ruta {
            return Err("Eso es un disco entero, no una partición".into());
        }
        self.soltar_rutas(&[ruta.to_string()]).await?;
        let mut o = opciones_formato(f, etiqueta, clave, ceros);
        o.insert("update-partition-type", true.to_variant());
        self.llamar(ruta, I_BLOQUE, "Format", (f.tipo, o).to_variant(), SIN_LIMITE_MS)
            .await
            .map(|_| ())
    }

    /// Partición nueva en un hueco libre. Sin `formato` queda vacía.
    pub async fn crear_parte(
        &self,
        ruta_disco: &str,
        inicio: u64,
        tam: u64,
        formato: Option<&Formato>,
        etiqueta: &str,
        clave: &str,
    ) -> Result<(), String> {
        let d = self.seguro(ruta_disco)?;
        if d.ruta != ruta_disco {
            return Err("Eso no es un disco entero".into());
        }
        if d.tabla.is_empty() {
            return Err("El disco no tiene tabla de particiones".into());
        }
        if d.tabla_llena() {
            return Err("MBR solo admite 4 particiones: formatea el disco en GPT para tener más".into());
        }
        let (h_inicio, h_tam) = d
            .huecos
            .iter()
            .copied()
            .find(|(i, t)| *i <= inicio && inicio < i + t)
            .ok_or_else(|| "Ese espacio ya no está libre".to_string())?;
        // Alineada a 1 MiB y sin salirse del hueco.
        let ini = inicio.div_ceil(MIB) * MIB;
        let tam = tam.min((h_inicio + h_tam).saturating_sub(ini)) / MIB * MIB;
        if tam < MIB {
            return Err("Tamaño demasiado pequeño".into());
        }
        let (metodo, parametros) = match formato {
            None => (
                "CreatePartition",
                (ini, tam, tipo_parte(&d.tabla, "ext4"), "", opciones()).to_variant(),
            ),
            Some(f) => (
                "CreatePartitionAndFormat",
                (
                    ini,
                    tam,
                    tipo_parte(&d.tabla, f.tipo),
                    "",
                    opciones(),
                    f.tipo,
                    opciones_formato(f, etiqueta, clave, false),
                )
                    .to_variant(),
            ),
        };
        self.llamar(ruta_disco, I_TABLA, metodo, parametros, SIN_LIMITE_MS)
            .await
            .map(|_| ())
    }

    pub async fn borrar_parte(&self, ruta: &str) -> Result<(), String> {
        if self.seguro(ruta)?.ruta == ruta {
            return Err("Eso es un disco entero, no una partición".into());
        }
        self.soltar_rutas(&[ruta.to_string()]).await?;
        self.llamar(ruta, I_PARTE, "Delete", (opciones(),).to_variant(), SIN_LIMITE_MS)
            .await
            .map(|_| ())
    }

    /// Cambia la etiqueta del sistema de archivos de una partición (o del de
    /// dentro, si es LUKS y está abierta).
    pub async fn etiquetar(&self, ruta: &str, etiqueta: &str) -> Result<(), String> {
        self.seguro(ruta)?;
        let cifrado = self.proxy(ruta, I_CIFRADO);
        let destino = if cifrado.is_some() {
            let claro = ruta_o(&cifrado, "CleartextDevice");
            if claro == "/" {
                return Err("Está cifrada y cerrada: ábrela primero".into());
            }
            claro
        } else {
            ruta.to_string()
        };
        let fat = texto(&self.proxy(&destino, I_BLOQUE), "IdType") == "vfat";
        let etiqueta = if fat { etiqueta.to_uppercase() } else { etiqueta.to_string() };
        self.llamar(&destino, I_FS, "SetLabel", (etiqueta, opciones()).to_variant(), SIN_LIMITE_MS)
            .await
            .map(|_| ())
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn parte(inicio: u64, tam: u64) -> Parte {
        Parte {
            inicio: inicio * MIB,
            tam: tam * MIB,
            ..Parte::default()
        }
    }

    #[test]
    fn encuentra_los_huecos() {
        // 1000 MiB en GPT: partición de 1 a 101 y otra de 501 a 701.
        let h = huecos("gpt", 1000 * MIB, &[parte(1, 100), parte(501, 200)]);
        assert_eq!(h, vec![(101 * MIB, 400 * MIB), (701 * MIB, 298 * MIB)]);
        // En MBR no se reserva el último MiB.
        assert_eq!(huecos("dos", 1000 * MIB, &[parte(1, 100)]), vec![(101 * MIB, 899 * MIB)]);
        // Lo que sobra por alineación no es un hueco.
        assert!(huecos("gpt", 1000 * MIB, &[parte(1, 997)]).is_empty());
        assert!(huecos("", 1000 * MIB, &[]).is_empty());
        assert_eq!(huecos("gpt", 1000 * MIB, &[]), vec![(MIB, 998 * MIB)]);
    }

    #[test]
    fn ordena_los_trozos() {
        let vol = |inicio, tam| Volumen {
            parte: Some(parte(inicio, tam)),
            ..Volumen::default()
        };
        let d = Disco {
            tam: 1000 * MIB,
            tabla: "gpt".into(),
            particiones: vec![vol(1, 100), vol(501, 200)],
            huecos: vec![(101 * MIB, 400 * MIB), (701 * MIB, 298 * MIB)],
            ..Disco::default()
        };
        let s = segmentos(&d);
        let libres: Vec<bool> = s.iter().map(|x| x.trozo == Trozo::Libre).collect();
        assert_eq!(libres, [false, true, false, true]);
        let sin_tabla = Disco {
            tam: 5,
            ..Disco::default()
        };
        assert_eq!(segmentos(&sin_tabla)[0].trozo, Trozo::SinTabla);
    }

    #[test]
    fn escribe_los_tamanos() {
        assert_eq!(tam_txt(512), "512 B");
        assert_eq!(tam_txt(16_000_000_000), "16.0 GB");
        assert_eq!(tam_txt(2_000_000_000_000), "2.0 TB");
    }

    #[test]
    fn el_sistema_es_intocable() {
        let v = Volumen {
            puntos: vec!["/home".into()],
            ..Volumen::default()
        };
        assert!(v.critico());
        let cifrado = Volumen {
            abierto: Some(Box::new(v)),
            ..Volumen::default()
        };
        assert!(cifrado.critico());
        assert!(!Volumen::default().critico());
    }
}
