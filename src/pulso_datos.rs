//! Monitor del sistema: lectura de CPU, memoria, GPU, batería, discos, red y
//! procesos directamente de /proc y /sys. Sin interfaz.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Instant;

/// Programas de los que depende la sesión: no se cierran desde aquí.
const PROTEGIDOS: [&str; 15] = [
    "niri",
    "systemd",
    "systemd-logind",
    "dbus-daemon",
    "dbus-broker",
    "Xwayland",
    "xwayland-satelli",
    "greetd",
    "pipewire",
    "wireplumber",
    "NetworkManager",
    "bluetoothd",
    "udisksd",
    "polkitd",
    "wayfire",
];
/// Interfaces de red que no son conexiones del equipo con el exterior.
const IFACES_NO: [&str; 5] = ["lo", "docker", "virbr", "veth", "neuralvm"];
const DISCOS_NO: [&str; 4] = ["loop", "ram", "zram", "dm-"];

fn leer(ruta: impl AsRef<Path>) -> Option<String> {
    std::fs::read_to_string(ruta).ok().map(|t| t.trim().to_string())
}

fn leer_num(ruta: impl AsRef<Path>) -> Option<u64> {
    leer(ruta)?.parse().ok()
}

pub struct Bateria {
    pub pct: f64,
    pub enchufada: bool,
    pub vatios: f64,
    /// Segundos que faltan para agotarse o para llenarse.
    pub segundos: Option<u64>,
    pub salud: Option<f64>,
    pub ciclos: Option<u64>,
}

#[derive(Default)]
pub struct Temperaturas {
    pub cpu: Option<f64>,
    pub gpu: Option<f64>,
    pub disco: Option<f64>,
    pub ventilador: Option<u64>,
}

pub struct Gpu {
    pub uso: f64,
    pub vram: u64,
    pub vram_total: u64,
    pub gtt: u64,
}

pub struct Interfaz {
    pub nombre: String,
    pub baja: f64,
    pub sube: f64,
}

pub struct Sistema {
    pub cpu: f64,
    pub nucleos: Vec<f64>,
    pub ghz: f64,
    pub carga: f64,
    pub ram: u64,
    pub ram_total: u64,
    pub swap: u64,
    pub swap_total: u64,
    /// Bytes por segundo leídos y escritos en los discos.
    pub lee: f64,
    pub escribe: f64,
    pub interfaces: Vec<Interfaz>,
    pub temp: Temperaturas,
    pub bateria: Option<Bateria>,
    pub gpu: Option<Gpu>,
    pub procesos: usize,
}

#[derive(Clone)]
pub struct Proceso {
    pub pid: i32,
    pub nombre: String,
    /// Nombre que le da el núcleo (el que se compara con los protegidos).
    pub real: String,
    pub usuario: String,
    /// Porcentaje de un núcleo: puede pasar de 100 si usa varios.
    pub cpu: f64,
    pub mem: u64,
    pub orden: String,
}

pub struct AppRed {
    pub app: String,
    pub conexiones: usize,
    pub baja: f64,
    pub sube: f64,
    /// Bytes movidos por sus conexiones abiertas desde que se abrieron.
    pub total: u64,
    pub destinos: Vec<String>,
}

type Conexion = (String, String, String);

pub struct Muestreo {
    t: Instant,
    /// (total, parado) de cada línea «cpu» de /proc/stat; la primera es la suma.
    cpu: Vec<(u64, u64)>,
    disco: (u64, u64),
    red: HashMap<String, (u64, u64)>,
    t_procesos: Instant,
    tics: HashMap<i32, u64>,
    t_red: Option<Instant>,
    conexiones: HashMap<Conexion, (u64, u64)>,
    usuarios: HashMap<u32, String>,
    sensores: HashMap<String, PathBuf>,
    bateria: Option<PathBuf>,
    gpu: Option<PathBuf>,
    tics_por_segundo: f64,
    pagina: u64,
}

impl Muestreo {
    pub fn nuevo() -> Self {
        let mut sensores = HashMap::new();
        for d in entradas("/sys/class/hwmon") {
            if let Some(nombre) = leer(d.join("name")) {
                sensores.entry(nombre).or_insert(d);
            }
        }
        let usuarios = leer("/etc/passwd")
            .unwrap_or_default()
            .lines()
            .filter_map(|l| {
                let mut c = l.split(':');
                let nombre = c.next()?;
                Some((c.nth(1)?.parse().ok()?, nombre.to_string()))
            })
            .collect();
        let bateria = entradas("/sys/class/power_supply")
            .into_iter()
            .find(|d| leer(d.join("type")).as_deref() == Some("Battery") && d.join("capacity").exists());
        let gpu = entradas("/sys/class/drm")
            .into_iter()
            .map(|d| d.join("device"))
            .find(|d| d.join("gpu_busy_percent").exists());
        Self {
            t: Instant::now(),
            cpu: leer_cpu(),
            disco: leer_disco(),
            red: leer_red(),
            t_procesos: Instant::now(),
            tics: HashMap::new(),
            t_red: None,
            conexiones: HashMap::new(),
            usuarios,
            sensores,
            bateria,
            gpu,
            tics_por_segundo: (unsafe { libc::sysconf(libc::_SC_CLK_TCK) }).max(1) as f64,
            pagina: (unsafe { libc::sysconf(libc::_SC_PAGESIZE) }).max(1) as u64,
        }
    }

    pub fn sistema(&mut self) -> Sistema {
        let ahora = Instant::now();
        let dt = ahora.duration_since(self.t).as_secs_f64().max(0.001);
        self.t = ahora;

        let cpu = leer_cpu();
        let mut usos: Vec<f64> = cpu
            .iter()
            .zip(&self.cpu)
            .map(|((total, parado), (total0, parado0))| {
                let d = total.saturating_sub(*total0);
                if d == 0 {
                    0.0
                } else {
                    100.0 * (1.0 - parado.saturating_sub(*parado0) as f64 / d as f64).clamp(0.0, 1.0)
                }
            })
            .collect();
        self.cpu = cpu;
        let uso = if usos.is_empty() { 0.0 } else { usos.remove(0) };

        let mem = leer("/proc/meminfo").unwrap_or_default();
        let campo = |nombre: &str| {
            mem.lines()
                .find_map(|l| l.strip_prefix(nombre)?.strip_prefix(':'))
                .and_then(|v| v.split_whitespace().next()?.parse::<u64>().ok())
                .unwrap_or(0)
                * 1024
        };
        let (ram_total, swap_total) = (campo("MemTotal"), campo("SwapTotal"));

        let disco = leer_disco();
        let lee = disco.0.saturating_sub(self.disco.0) as f64 / dt;
        let escribe = disco.1.saturating_sub(self.disco.1) as f64 / dt;
        self.disco = disco;

        let red = leer_red();
        let mut interfaces: Vec<Interfaz> = red
            .iter()
            .filter_map(|(nombre, (rx, tx))| {
                let (rx0, tx0) = self.red.get(nombre)?;
                let estado = leer(format!("/sys/class/net/{nombre}/operstate")).unwrap_or_default();
                if IFACES_NO.iter().any(|p| nombre.starts_with(p)) || estado == "down" {
                    return None;
                }
                Some(Interfaz {
                    nombre: nombre.clone(),
                    baja: rx.saturating_sub(*rx0) as f64 / dt,
                    sube: tx.saturating_sub(*tx0) as f64 / dt,
                })
            })
            .collect();
        interfaces.sort_by(|a, b| a.nombre.cmp(&b.nombre));
        self.red = red;

        Sistema {
            cpu: uso,
            nucleos: usos,
            ghz: frecuencia(),
            carga: leer("/proc/loadavg")
                .and_then(|t| t.split_whitespace().next()?.parse().ok())
                .unwrap_or(0.0),
            ram: ram_total.saturating_sub(campo("MemAvailable")),
            ram_total,
            swap: swap_total.saturating_sub(campo("SwapFree")),
            swap_total,
            lee,
            escribe,
            interfaces,
            temp: self.temperaturas(),
            bateria: self.leer_bateria(),
            gpu: self.leer_gpu(),
            procesos: pids().len(),
        }
    }

    fn temperaturas(&self) -> Temperaturas {
        let grados = |chips: &[&str]| {
            chips
                .iter()
                .filter_map(|c| leer_num(self.sensores.get(*c)?.join("temp1_input")))
                .map(|m| m as f64 / 1000.0)
                .find(|g| *g > 0.0)
        };
        Temperaturas {
            cpu: grados(&["k10temp", "zenpower", "coretemp", "acpitz"]),
            gpu: grados(&["amdgpu", "nouveau", "i915", "xe"]),
            disco: grados(&["nvme"]),
            ventilador: self
                .sensores
                .values()
                .find_map(|d| leer_num(d.join("fan1_input"))),
        }
    }

    fn leer_bateria(&self) -> Option<Bateria> {
        let d = self.bateria.as_ref()?;
        let n = |nombre: &str| leer_num(d.join(nombre));
        let estado = leer(d.join("status")).unwrap_or_default();
        // Unas baterías cuentan energía (µWh) y otras carga (µAh).
        let (ahora, llena, diseno) = match n("energy_full") {
            Some(_) => (n("energy_now"), n("energy_full"), n("energy_full_design")),
            None => (n("charge_now"), n("charge_full"), n("charge_full_design")),
        };
        let potencia = n("power_now").or_else(|| n("current_now")).unwrap_or(0);
        let falta = match (estado.as_str(), ahora, llena) {
            ("Discharging", Some(a), _) => Some(a),
            ("Charging", Some(a), Some(l)) => Some(l.saturating_sub(a)),
            _ => None,
        };
        Some(Bateria {
            pct: n("capacity")? as f64,
            enchufada: estado != "Discharging",
            vatios: n("power_now").unwrap_or(0) as f64 / 1e6,
            segundos: falta
                .filter(|_| potencia > 0)
                .map(|f| f * 3600 / potencia)
                .filter(|s| *s > 0),
            salud: match (llena, diseno) {
                (Some(l), Some(d)) if d > 0 => Some(100.0 * l as f64 / d as f64),
                _ => None,
            },
            ciclos: n("cycle_count").filter(|c| *c > 0),
        })
    }

    fn leer_gpu(&self) -> Option<Gpu> {
        let d = self.gpu.as_ref()?;
        let n = |nombre: &str| leer_num(d.join(nombre)).unwrap_or(0);
        Some(Gpu {
            uso: leer_num(d.join("gpu_busy_percent"))? as f64,
            vram: n("mem_info_vram_used"),
            vram_total: n("mem_info_vram_total"),
            gtt: n("mem_info_gtt_used"),
        })
    }

    /// Todos los procesos. El uso de CPU es el habido desde la llamada
    /// anterior; en la primera sale a cero.
    pub fn procesos(&mut self) -> Vec<Proceso> {
        use std::os::unix::fs::MetadataExt;
        let ahora = Instant::now();
        let dt = ahora.duration_since(self.t_procesos).as_secs_f64().max(0.001);
        self.t_procesos = ahora;
        let mut tics = HashMap::new();
        let mut lista = Vec::new();
        for pid in pids() {
            let base = format!("/proc/{pid}");
            let Some(stat) = leer(format!("{base}/stat")) else { continue };
            // El nombre va entre paréntesis y puede llevar espacios y paréntesis.
            let (Some(abre), Some(cierra)) = (stat.find('('), stat.rfind(')')) else {
                continue;
            };
            let real = stat[abre + 1..cierra].to_string();
            let campos: Vec<&str> = stat[cierra + 1..].split_whitespace().collect();
            let num = |i: usize| campos.get(i).and_then(|c| c.parse::<u64>().ok()).unwrap_or(0);
            let gastado = num(11) + num(12);
            let cpu = match self.tics.get(&pid) {
                Some(antes) => gastado.saturating_sub(*antes) as f64 / self.tics_por_segundo / dt * 100.0,
                None => 0.0,
            };
            tics.insert(pid, gastado);

            let args: Vec<String> = std::fs::read(format!("{base}/cmdline"))
                .map(|b| {
                    b.split(|c| *c == 0)
                        .filter(|a| !a.is_empty())
                        .map(|a| String::from_utf8_lossy(a).into_owned())
                        .collect()
                })
                .unwrap_or_default();
            let usuario = std::fs::metadata(&base)
                .map(|m| m.uid())
                .ok()
                .map(|uid| self.usuarios.get(&uid).cloned().unwrap_or_else(|| uid.to_string()))
                .unwrap_or_default();
            lista.push(Proceso {
                pid,
                nombre: nombre_visible(&real, &args),
                real,
                usuario,
                cpu,
                mem: num(21) * self.pagina,
                orden: args.join(" ").chars().take(300).collect(),
            });
        }
        self.tics = tics;
        lista
    }

    /// Tráfico TCP por aplicación. Sin ser root solo se ven las del usuario.
    pub fn apps_red(&mut self) -> Vec<AppRed> {
        let salida = std::process::Command::new("ss")
            .args(["-tinpH", "state", "established"])
            .stderr(std::process::Stdio::null())
            .output()
            .map(|s| String::from_utf8_lossy(&s.stdout).into_owned())
            .unwrap_or_default();
        let ahora = Instant::now();
        let dt = self.t_red.map(|t| ahora.duration_since(t).as_secs_f64().max(0.001));
        self.t_red = Some(ahora);
        self.calcular(&salida, dt.unwrap_or(1.0))
    }

    fn calcular(&mut self, salida: &str, dt: f64) -> Vec<AppRed> {
        let mut apps: HashMap<String, AppRed> = HashMap::new();
        let mut nuevas = HashMap::new();
        let lineas: Vec<&str> = salida.lines().collect();
        // Cada conexión son dos líneas: la cabecera y, sangrada, el detalle.
        for par in lineas.chunks(2) {
            let [cabecera, detalle] = par else { continue };
            let mut campos = cabecera.split_whitespace().skip(2);
            let (Some(local), Some(remoto)) = (campos.next(), campos.next()) else {
                continue;
            };
            let Some((app, pid)) = entre(cabecera, "users:((\"", "\"").zip(entre(cabecera, ",pid=", ",")) else {
                continue;
            };
            if remoto.starts_with("127.") || remoto.starts_with("[::1]") {
                continue;
            }
            let dato = |clave: &str| {
                detalle
                    .split_whitespace()
                    .find_map(|c| c.strip_prefix(clave)?.parse::<u64>().ok())
                    .unwrap_or(0)
            };
            let (rx, tx) = (dato("bytes_received:"), dato("bytes_acked:"));
            let clave = (local.to_string(), remoto.to_string(), pid.to_string());
            let a = apps.entry(app.to_string()).or_insert_with(|| AppRed {
                app: app.to_string(),
                conexiones: 0,
                baja: 0.0,
                sube: 0.0,
                total: 0,
                destinos: Vec::new(),
            });
            a.conexiones += 1;
            a.total += rx + tx;
            let destino = remoto.rsplit_once(':').map_or(remoto, |(ip, _)| ip).to_string();
            if !a.destinos.contains(&destino) {
                a.destinos.push(destino);
            }
            // Lo primero que se ve de una conexión no cuenta como velocidad.
            if let Some((rx0, tx0)) = self.conexiones.get(&clave) {
                a.baja += rx.saturating_sub(*rx0) as f64 / dt;
                a.sube += tx.saturating_sub(*tx0) as f64 / dt;
            }
            nuevas.insert(clave, (rx, tx));
        }
        self.conexiones = nuevas;
        let mut lista: Vec<AppRed> = apps.into_values().collect();
        for a in &mut lista {
            a.destinos.sort();
            a.destinos.truncate(3);
        }
        lista.sort_by(|a, b| {
            (b.baja + b.sube)
                .total_cmp(&(a.baja + a.sube))
                .then(b.conexiones.cmp(&a.conexiones))
                .then(a.app.cmp(&b.app))
        });
        lista
    }
}

/// Texto entre `antes` y el siguiente `despues`.
fn entre<'a>(texto: &'a str, antes: &str, despues: &str) -> Option<&'a str> {
    let resto = &texto[texto.find(antes)? + antes.len()..];
    Some(&resto[..resto.find(despues)?])
}

fn entradas(dir: &str) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(dir)
        .map(|d| d.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();
    v.sort();
    v
}

fn pids() -> Vec<i32> {
    std::fs::read_dir("/proc")
        .map(|d| {
            d.flatten()
                .filter_map(|e| e.file_name().to_str()?.parse().ok())
                .collect()
        })
        .unwrap_or_default()
}

fn leer_cpu() -> Vec<(u64, u64)> {
    leer("/proc/stat")
        .unwrap_or_default()
        .lines()
        .take_while(|l| l.starts_with("cpu"))
        .map(|l| {
            let n: Vec<u64> = l.split_whitespace().skip(1).take(8).filter_map(|c| c.parse().ok()).collect();
            // Parado = sin hacer nada + esperando al disco.
            (n.iter().sum(), n.get(3).unwrap_or(&0) + n.get(4).unwrap_or(&0))
        })
        .collect()
}

fn frecuencia() -> f64 {
    let khz: Vec<u64> = entradas("/sys/devices/system/cpu")
        .iter()
        .filter_map(|d| leer_num(d.join("cpufreq/scaling_cur_freq")))
        .collect();
    if khz.is_empty() {
        0.0
    } else {
        khz.iter().sum::<u64>() as f64 / khz.len() as f64 / 1e6
    }
}

/// Bytes leídos y escritos por los discos enteros (sin contar dos veces las particiones).
fn leer_disco() -> (u64, u64) {
    let mut suma = (0, 0);
    for l in leer("/proc/diskstats").unwrap_or_default().lines() {
        let c: Vec<&str> = l.split_whitespace().collect();
        let Some(nombre) = c.get(2) else { continue };
        if DISCOS_NO.iter().any(|p| nombre.starts_with(p)) || !Path::new("/sys/block").join(nombre).exists() {
            continue;
        }
        let sectores = |i: usize| c.get(i).and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
        suma.0 += sectores(5) * 512;
        suma.1 += sectores(9) * 512;
    }
    suma
}

/// Bytes recibidos y enviados por cada interfaz.
fn leer_red() -> HashMap<String, (u64, u64)> {
    leer("/proc/net/dev")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let (nombre, resto) = l.split_once(':')?;
            let n: Vec<u64> = resto.split_whitespace().filter_map(|c| c.parse().ok()).collect();
            Some((nombre.trim().to_string(), (*n.first()?, *n.get(8)?)))
        })
        .collect()
}

/// Que se vea el programa y no su intérprete, ni el nombre cortado a 15 letras.
fn nombre_visible(real: &str, args: &[String]) -> String {
    let base = |ruta: &str| ruta.rsplit('/').next().unwrap_or(ruta).to_string();
    if real.starts_with("python")
        && let Some(guion) = args.iter().skip(1).find(|a| !a.starts_with('-'))
    {
        return base(guion);
    }
    // Las aplicaciones de LUMEN son modos de un mismo programa.
    if real == "lumen"
        && let Some(modo) = args.get(1)
    {
        return format!("lumen {modo}");
    }
    match args.first().map(|a| base(a)) {
        Some(completo) if real.len() >= 15 && completo.starts_with(real) => completo,
        _ => real.to_string(),
    }
}

/// `orden`: cpu, mem o nombre.
pub fn filtrar(lista: &[Proceso], consulta: &str, orden: &str, limite: usize) -> Vec<Proceso> {
    let q = consulta.trim().to_lowercase();
    let mut v: Vec<Proceso> = lista
        .iter()
        .filter(|p| {
            q.is_empty()
                || p.nombre.to_lowercase().contains(&q)
                || p.orden.to_lowercase().contains(&q)
                || p.pid.to_string() == q
        })
        .cloned()
        .collect();
    match orden {
        "nombre" => v.sort_by_key(|p| p.nombre.to_lowercase()),
        "mem" => v.sort_by(|a, b| b.mem.cmp(&a.mem)),
        _ => v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.mem.cmp(&a.mem))),
    }
    v.truncate(limite);
    v
}

/// Pide a un proceso que se cierre, o lo mata si `forzar`. El error viene
/// en palabras, listo para enseñarlo.
pub fn senal(p: &Proceso, forzar: bool) -> Result<(), String> {
    let interfaz = p.real == "lumen" && p.nombre == "lumen";
    if p.pid <= 2 || p.pid == std::process::id() as i32 || interfaz || PROTEGIDOS.contains(&p.real.as_str()) {
        return Err(format!("{} es parte de tu sesión: no se cierra desde aquí", p.nombre));
    }
    // Que el número no haya pasado a otro programa mientras tanto.
    let sigue = leer(format!("/proc/{}/stat", p.pid)).is_some_and(|s| s.contains(&format!("({})", p.real)));
    if !sigue {
        return Err("Ese proceso ya terminó".into());
    }
    let hecho = unsafe { libc::kill(p.pid, if forzar { libc::SIGKILL } else { libc::SIGTERM }) };
    if hecho == 0 {
        return Ok(());
    }
    Err(match std::io::Error::last_os_error().raw_os_error() {
        Some(libc::EPERM) => format!("{} es del sistema: necesita permisos de administrador", p.nombre),
        _ => "Ese proceso ya terminó".into(),
    })
}
