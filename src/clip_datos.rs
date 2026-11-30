//! Portapapeles: el historial (SQLite local) y el trato con `wl-paste` /
//! `wl-copy`. Sin interfaz.
//!
//! Usa la misma carpeta y la misma base que NEURAL//CLIP: se conserva el
//! historial que ya había y NEURAL//BÓVEDA sigue pudiendo avisar (archivo
//! `omitir`) de que lo próximo que se copie es una contraseña.

use gtk::gdk_pixbuf::prelude::*;
use gtk::{gdk_pixbuf, glib};
use rusqlite::{Connection, params};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const MAX_TEXTO: usize = 2 * 1024 * 1024;
const MAX_IMAGEN: usize = 32 * 1024 * 1024;
const MAX_ENTRADAS: i64 = 400;
const MAX_IMAGENES: i64 = 256 * 1024 * 1024;
const LIMITE_VISTA: i64 = 150;

/// Los gestores de contraseñas marcan así lo que no debe guardarse.
const SECRETOS: [&str; 4] = [
    "application/x-neural-secret",
    "x-kde-passwordManagerHint",
    "org.nspasteboard.ConcealedType",
    "application/x-nspasteboard-concealed-type",
];
const TEXTOS: [&str; 5] = ["text/plain;charset=utf-8", "UTF8_STRING", "text/plain", "STRING", "TEXT"];
const IMAGENES: [&str; 7] = [
    "image/png",
    "image/webp",
    "image/jpeg",
    "image/avif",
    "image/gif",
    "image/bmp",
    "image/tiff",
];

pub fn base() -> PathBuf {
    if let Some(d) = std::env::var_os("CLIP_HOME") {
        return PathBuf::from(d);
    }
    glib::home_dir().join(".local/state/neural-clip")
}

fn marca(nombre: &str) -> PathBuf {
    base().join(nombre)
}

/// Con el archivo `pausa` no se guarda nada.
pub fn en_pausa() -> bool {
    marca("pausa").exists()
}

/// Sin el archivo `sin_autocopia`, seleccionar texto ya lo copia.
pub fn autocopia() -> bool {
    !marca("sin_autocopia").exists()
}

fn poner_marca(nombre: &str, existe: bool) {
    let ruta = marca(nombre);
    if existe {
        let _ = std::fs::write(ruta, "");
    } else {
        let _ = std::fs::remove_file(ruta);
    }
}

pub fn poner_pausa(si: bool) {
    poner_marca("pausa", si);
}

pub fn poner_autocopia(si: bool) {
    poner_marca("sin_autocopia", !si);
}

fn ahora() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Lo que se copie en los próximos `segundos` no entra al historial
/// (lo usa Bóveda antes de copiar una contraseña).
pub fn marcar_omitir(segundos: f64) {
    let _ = std::fs::create_dir_all(base());
    let tmp = marca("omitir.tmp");
    if std::fs::write(&tmp, (ahora() + segundos).to_string()).is_ok() {
        let _ = std::fs::rename(tmp, marca("omitir"));
    }
}

/// `true` mientras dure el plazo que pidió quien va a copiar un secreto.
fn omitiendo() -> bool {
    std::fs::read_to_string(marca("omitir"))
        .ok()
        .and_then(|t| t.trim().parse::<f64>().ok())
        .is_some_and(|hasta| ahora() < hasta)
}

/// (clase, tipo) de lo que hay que guardar; `None` si no se debe o no se puede.
fn elegir_tipo(tipos: &[&str]) -> Option<(&'static str, &'static str)> {
    if tipos.iter().any(|t| SECRETOS.contains(t)) {
        return None;
    }
    if tipos.contains(&"text/uri-list") {
        return Some(("archivos", "text/uri-list"));
    }
    if let Some(t) = TEXTOS.iter().find(|t| tipos.contains(t)) {
        return Some(("texto", t));
    }
    IMAGENES.iter().find(|t| tipos.contains(t)).map(|t| ("imagen", *t))
}

/// Salida de `wl-paste`. `None` si falla, si tarda demasiado (la aplicación
/// dueña del portapapeles no contesta) o si pasa del límite; en ese caso no
/// se llega a leer entera.
fn wl_paste(args: &[&str], limite: usize) -> Option<Vec<u8>> {
    let mut hijo = Command::new("wl-paste")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let salida = hijo.stdout.take()?;
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut datos = Vec::new();
        let leido = salida.take(limite as u64 + 1).read_to_end(&mut datos);
        let _ = tx.send(leido.map(|_| datos));
    });
    let datos = match rx.recv_timeout(Duration::from_secs(5)) {
        Ok(Ok(d)) if d.len() <= limite => d,
        _ => {
            let _ = hijo.kill();
            let _ = hijo.wait();
            return None;
        }
    };
    hijo.wait().ok()?.success().then_some(datos)
}

fn tipos(primaria: bool) -> Option<Vec<String>> {
    let args: &[&str] = if primaria {
        &["--primary", "--list-types"]
    } else {
        &["--list-types"]
    };
    let salida = wl_paste(args, 64 * 1024)?;
    Some(
        String::from_utf8_lossy(&salida)
            .lines()
            .map(|l| l.trim().to_string())
            .filter(|l| !l.is_empty())
            .collect(),
    )
}

fn en_blanco(datos: &[u8]) -> bool {
    datos.iter().all(u8::is_ascii_whitespace)
}

pub struct Captura {
    pub clase: &'static str,
    pub tipo: &'static str,
    pub datos: Vec<u8>,
    pub miniatura: Option<Vec<u8>>,
}

/// Lo que hay ahora en el portapapeles, si hay que guardarlo.
fn leer_portapapeles() -> Option<Captura> {
    let tipos = tipos(false)?;
    let tipos: Vec<&str> = tipos.iter().map(String::as_str).collect();
    let (clase, tipo) = elegir_tipo(&tipos)?;
    let imagen = clase == "imagen";
    let datos = wl_paste(
        &["--no-newline", "--type", tipo],
        if imagen { MAX_IMAGEN } else { MAX_TEXTO },
    )?;
    if datos.is_empty() || (!imagen && en_blanco(&datos)) {
        return None;
    }
    let miniatura = if imagen { miniatura(&datos) } else { None };
    Some(Captura {
        clase,
        tipo,
        datos,
        miniatura,
    })
}

/// Texto seleccionado ahora mismo (selección primaria).
fn leer_seleccion() -> Option<Vec<u8>> {
    let tipos = tipos(true)?;
    let tipos: Vec<&str> = tipos.iter().map(String::as_str).collect();
    let (clase, tipo) = elegir_tipo(&tipos)?;
    if clase != "texto" {
        return None;
    }
    let datos = wl_paste(&["--primary", "--no-newline", "--type", tipo], MAX_TEXTO)?;
    (!en_blanco(&datos)).then_some(datos)
}

/// Imagen pequeña (PNG) para la lista.
fn miniatura(datos: &[u8]) -> Option<Vec<u8>> {
    let carga = gdk_pixbuf::PixbufLoader::new();
    let escrito = carga.write(datos);
    // Hay que cerrarlo siempre, aunque la escritura haya fallado.
    let cerrado = carga.close();
    escrito.ok()?;
    cerrado.ok()?;
    let p = carga.pixbuf()?;
    let k = (56.0f64 / p.height() as f64).min(96.0 / p.width() as f64).min(1.0);
    let ancho = ((p.width() as f64 * k) as i32).max(1);
    let alto = ((p.height() as f64 * k) as i32).max(1);
    p.scale_simple(ancho, alto, gdk_pixbuf::InterpType::Bilinear)?
        .save_to_bufferv("png", &[])
        .ok()
}

/// Pone algo en el portapapeles. Bloquea hasta que `wl-copy` lo recoge:
/// llamar desde un hilo.
pub fn copiar(tipo: &str, datos: &[u8]) -> bool {
    let mut orden = Command::new("wl-copy");
    if !TEXTOS.contains(&tipo) {
        orden.args(["--type", tipo]);
    }
    let Ok(mut hijo) = orden
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
    else {
        return false;
    };
    let escrito = hijo.stdin.take().is_some_and(|mut e| e.write_all(datos).is_ok());
    hijo.wait().is_ok_and(|s| s.success()) && escrito
}

/// Lanza `wl-paste --watch`, que escribe una línea por cada cambio. Muere con
/// LUMEN (el aviso de muerte del padre va ligado al hilo que lo lanza, que es
/// el mismo que se queda leyendo).
fn vigia(primaria: bool) -> Option<std::process::Child> {
    use std::os::unix::process::CommandExt;
    let mut orden = Command::new("wl-paste");
    if primaria {
        orden.arg("--primary");
    }
    orden
        .args(["--watch", "echo", "x"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    unsafe {
        orden.pre_exec(|| {
            libc::prctl(libc::PR_SET_PDEATHSIG, libc::SIGTERM);
            Ok(())
        });
    }
    orden.spawn().ok()
}

/// Llama a `al_cambiar` cada vez que cambia la selección; si `wl-paste`
/// muere (o no está), lo relanza al rato.
fn seguir(primaria: bool, mut al_cambiar: impl FnMut() -> bool) {
    use std::io::BufRead;
    loop {
        if let Some(mut hijo) = vigia(primaria) {
            if let Some(salida) = hijo.stdout.take() {
                for _ in std::io::BufReader::new(salida).lines().map_while(Result::ok) {
                    if !al_cambiar() {
                        let _ = hijo.kill();
                        let _ = hijo.wait();
                        return;
                    }
                }
            }
            let _ = hijo.kill();
            let _ = hijo.wait();
        }
        std::thread::sleep(Duration::from_secs(3));
    }
}

/// Vigila el portapapeles y entrega lo que haya que guardar. También lleva
/// la copia automática al seleccionar texto.
pub fn vigilar() -> async_channel::Receiver<Captura> {
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        seguir(false, || {
            if en_pausa() || omitiendo() {
                return true;
            }
            match leer_portapapeles() {
                Some(c) => tx.send_blocking(c).is_ok(),
                None => !tx.is_closed(),
            }
        });
    });

    // Mientras se arrastra, la selección cambia sin parar: se espera a que pare.
    let (aviso, cambios) = std::sync::mpsc::channel::<()>();
    std::thread::spawn(move || seguir(true, || aviso.send(()).is_ok()));
    std::thread::spawn(move || {
        let mut ultima: Vec<u8> = Vec::new();
        while cambios.recv().is_ok() {
            while cambios.recv_timeout(Duration::from_millis(350)).is_ok() {}
            if !autocopia() || en_pausa() || omitiendo() {
                continue;
            }
            if let Some(d) = leer_seleccion()
                && d != ultima
            {
                copiar("text/plain", &d);
                ultima = d;
            }
        }
    });
    rx
}

// ── Historial ───────────────────────────────────────────────────────────

pub struct Fila {
    pub id: i64,
    pub clase: String,
    /// Principio del texto (vacío en las imágenes).
    pub texto: String,
    pub miniatura: Option<Vec<u8>>,
    pub tam: i64,
    pub ts: f64,
    pub fijado: bool,
}

pub struct Contenido {
    pub clase: String,
    pub tipo: String,
    pub datos: Vec<u8>,
}

pub struct Historial(Connection);

impl Historial {
    /// Abre (o crea) el historial. Si el disco falla se trabaja en memoria:
    /// el portapapeles sigue sirviendo, solo que no se conserva.
    pub fn abrir() -> Self {
        Self::en_disco().unwrap_or_else(|e| {
            eprintln!("lumen: portapapeles: {e}; el historial no se guardará");
            let db = Connection::open_in_memory().expect("SQLite en memoria");
            let _ = Self::preparar(&db);
            Self(db)
        })
    }

    fn en_disco() -> Result<Self, Box<dyn std::error::Error>> {
        use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
        let base = base();
        std::fs::DirBuilder::new().recursive(true).mode(0o700).create(&base)?;
        std::fs::set_permissions(&base, std::fs::Permissions::from_mode(0o700))?;
        let ruta = base.join("historial.db");
        let db = Connection::open(&ruta)?;
        std::fs::set_permissions(&ruta, std::fs::Permissions::from_mode(0o600))?;
        Self::preparar(&db)?;
        Ok(Self(db))
    }

    fn preparar(db: &Connection) -> rusqlite::Result<()> {
        // Lo borrado no queda en el archivo.
        db.query_row("PRAGMA secure_delete=ON", [], |_| Ok(()))?;
        db.busy_timeout(Duration::from_secs(2))?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS clips(
                id INTEGER PRIMARY KEY, sha TEXT UNIQUE NOT NULL, clase TEXT NOT NULL, mime TEXT NOT NULL,
                texto TEXT NOT NULL DEFAULT '', datos BLOB NOT NULL, miniatura BLOB, tam INTEGER NOT NULL,
                ts REAL NOT NULL, fijado INTEGER NOT NULL DEFAULT 0)",
        )
    }

    /// Lo repetido no se duplica: sube al principio.
    pub fn agregar(&self, c: &Captura) {
        let suma = glib::Checksum::new(glib::ChecksumType::Sha256).map(|mut s| {
            s.update(c.clase.as_bytes());
            s.update(&[0]);
            s.update(&c.datos);
            s.string().unwrap_or_default()
        });
        let Some(sha) = suma.filter(|s| !s.is_empty()) else { return };
        let texto = if c.clase == "imagen" {
            String::new()
        } else {
            String::from_utf8_lossy(&c.datos).into_owned()
        };
        let hecho = self.0.execute(
            "INSERT INTO clips(sha,clase,mime,texto,datos,miniatura,tam,ts) VALUES(?,?,?,?,?,?,?,?)
             ON CONFLICT(sha) DO UPDATE SET ts=excluded.ts, mime=excluded.mime",
            params![sha, c.clase, c.tipo, texto, c.datos, c.miniatura, c.datos.len() as i64, ahora()],
        );
        match hecho {
            Ok(_) => self.podar(),
            Err(e) => eprintln!("lumen: portapapeles: no pude guardar: {e}"),
        }
    }

    fn podar(&self) {
        let _ = self.0.execute(
            "DELETE FROM clips WHERE fijado=0 AND id NOT IN
             (SELECT id FROM clips WHERE fijado=0 ORDER BY ts DESC LIMIT ?)",
            [MAX_ENTRADAS],
        );
        // Las imágenes más viejas se van cuando entre todas pesan demasiado.
        let _ = self.0.execute(
            "DELETE FROM clips WHERE id IN (
                SELECT id FROM (
                    SELECT id, SUM(tam) OVER (ORDER BY ts DESC) AS suma
                    FROM clips WHERE clase='imagen' AND fijado=0)
                WHERE suma > ?)",
            [MAX_IMAGENES],
        );
    }

    /// `filtro`: todo, texto, imagen, archivos o fijados.
    pub fn buscar(&self, consulta: &str, filtro: &str) -> Vec<Fila> {
        let mut donde: Vec<&str> = Vec::new();
        let mut args: Vec<String> = Vec::new();
        for palabra in consulta.split_whitespace() {
            donde.push(r"texto LIKE ? ESCAPE '\'");
            let limpia = palabra.replace('\\', r"\\").replace('%', r"\%").replace('_', r"\_");
            args.push(format!("%{limpia}%"));
        }
        match filtro {
            "fijados" => donde.push("fijado=1"),
            "texto" | "imagen" | "archivos" => {
                donde.push("clase=?");
                args.push(filtro.to_string());
            }
            _ => {}
        }
        let mut sql =
            String::from("SELECT id,clase,substr(texto,1,4000),miniatura,tam,ts,fijado FROM clips");
        if !donde.is_empty() {
            sql += " WHERE ";
            sql += &donde.join(" AND ");
        }
        sql += &format!(" ORDER BY fijado DESC, ts DESC LIMIT {LIMITE_VISTA}");
        let leer = || -> rusqlite::Result<Vec<Fila>> {
            let mut st = self.0.prepare(&sql)?;
            let filas = st.query_map(rusqlite::params_from_iter(args.iter()), |f| {
                Ok(Fila {
                    id: f.get(0)?,
                    clase: f.get(1)?,
                    texto: f.get(2)?,
                    miniatura: f.get(3)?,
                    tam: f.get(4)?,
                    ts: f.get(5)?,
                    fijado: f.get::<_, i64>(6)? != 0,
                })
            })?;
            filas.collect()
        };
        leer().unwrap_or_else(|e| {
            eprintln!("lumen: portapapeles: {e}");
            Vec::new()
        })
    }

    pub fn contenido(&self, id: i64) -> Option<Contenido> {
        self.0
            .query_row("SELECT clase,mime,datos FROM clips WHERE id=?", [id], |f| {
                Ok(Contenido {
                    clase: f.get(0)?,
                    tipo: f.get(1)?,
                    datos: f.get(2)?,
                })
            })
            .ok()
    }

    pub fn fijar(&self, id: i64) {
        let _ = self.0.execute("UPDATE clips SET fijado=1-fijado WHERE id=?", [id]);
    }

    pub fn borrar(&self, id: i64) {
        let _ = self.0.execute("DELETE FROM clips WHERE id=?", [id]);
    }

    /// Borra todo menos lo fijado.
    pub fn vaciar(&self) {
        let _ = self.0.execute_batch("DELETE FROM clips WHERE fijado=0; VACUUM;");
    }
}
