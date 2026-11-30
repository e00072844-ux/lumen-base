//! Operaciones con archivos (copiar, mover, papelera, borrar) fuera del hilo
//! de la interfaz, con avance, cancelación y preguntas cuando hay conflicto.

use gtk::gio;
use gtk::gio::prelude::*;
use std::collections::VecDeque;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::time::{Duration, Instant};

/// Copia a otro disco: se confirma por tramos de este tamaño…
const TRAMO: u64 = 8 * 1024 * 1024;
/// …con como mucho estos tramos en vuelo (el disco nunca se queda parado).
const VENTANA: usize = 4;
/// La velocidad se calcula con los últimos segundos, no con la media.
const VENTANA_VELOCIDAD: Duration = Duration::from_secs(6);

pub enum Trabajo {
    Copiar { origenes: Vec<gio::File>, destino: gio::File },
    Mover { origenes: Vec<gio::File>, destino: gio::File },
    Papelera(Vec<gio::File>),
    Borrar(Vec<gio::File>),
    VaciarPapelera,
    /// (elemento dentro de la papelera, ruta donde estaba)
    Restaurar(Vec<(gio::File, String)>),
    /// Saca de la papelera lo que estaba en estas rutas (deshacer un borrado).
    RestaurarRutas(Vec<gio::File>),
    /// Devuelve cada cosa a su sitio: (dónde está ahora, dónde estaba).
    Devolver(Vec<(gio::File, gio::File)>),
    /// Cada archivo comprimido se extrae en una carpeta nueva dentro de `destino`.
    Extraer { archivos: Vec<gio::File>, destino: gio::File },
    /// Mete `origenes` (todos de la misma carpeta) en el archivo `destino`;
    /// el formato sale de su extensión.
    Comprimir { origenes: Vec<gio::File>, destino: gio::File },
}

/// Lo que hizo una operación, para poder deshacerla.
pub enum Deshacer {
    /// Cosas nuevas (copias, carpetas extraídas…): deshacer es mandarlas a la papelera.
    Creados(Vec<gio::File>),
    /// (dónde está ahora, dónde estaba)
    Movidos(Vec<(gio::File, gio::File)>),
    /// Rutas de lo que se mandó a la papelera.
    Tirados(Vec<gio::File>),
}

#[derive(Clone, Copy, PartialEq)]
pub enum Decision {
    Reemplazar,
    Omitir,
    /// Conservar los dos: el nuevo se guarda con otro nombre.
    Renombrar,
    Cancelar,
}

pub enum Aviso {
    /// Texto de lo que se está haciendo y avance de 0 a 1 (negativo: no se sabe).
    Progreso(String, f64),
    /// Ya existe algo con ese nombre: se espera (decisión, aplicar a todos).
    Conflicto(String, mpsc::Sender<(Decision, bool)>),
    /// Terminó: lo que no se pudo hacer y cómo deshacer lo que sí.
    Fin(Vec<String>, Option<Deshacer>),
}

struct Tarea {
    avisos: async_channel::Sender<Aviso>,
    cancelar: gio::Cancellable,
    errores: Vec<String>,
    /// Decisión tomada «para todos» en un conflicto anterior.
    norma: Option<Decision>,
    total: u64,
    hecho: u64,
    ultimo_aviso: std::time::Instant,
    /// Copiar/mover: el avance son bytes y se enseña velocidad y tiempo restante.
    en_bytes: bool,
    muestras: VecDeque<(Instant, u64)>,
    /// Sistemas de archivos de destino que hay que vaciar a disco al terminar.
    destinos: Vec<PathBuf>,
    creados: Vec<gio::File>,
    movidos: Vec<(gio::File, gio::File)>,
    tirados: Vec<gio::File>,
}

const ATRIBUTOS: &str = "standard::name,standard::type,standard::size";

pub fn lanzar(trabajo: Trabajo, cancelar: gio::Cancellable) -> async_channel::Receiver<Aviso> {
    let (tx, rx) = async_channel::unbounded();
    std::thread::spawn(move || {
        let mut t = Tarea {
            avisos: tx,
            cancelar,
            errores: Vec::new(),
            norma: None,
            total: 0,
            hecho: 0,
            ultimo_aviso: std::time::Instant::now(),
            en_bytes: false,
            muestras: VecDeque::new(),
            destinos: Vec::new(),
            creados: Vec::new(),
            movidos: Vec::new(),
            tirados: Vec::new(),
        };
        t.hacer(trabajo);
        let errores = std::mem::take(&mut t.errores);
        let deshacer = if !t.movidos.is_empty() {
            Some(Deshacer::Movidos(std::mem::take(&mut t.movidos)))
        } else if !t.tirados.is_empty() {
            Some(Deshacer::Tirados(std::mem::take(&mut t.tirados)))
        } else if !t.creados.is_empty() {
            Some(Deshacer::Creados(std::mem::take(&mut t.creados)))
        } else {
            None
        };
        let _ = t.avisos.send_blocking(Aviso::Fin(errores, deshacer));
    });
    rx
}

fn nombre(f: &gio::File) -> String {
    f.basename()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| f.uri().to_string())
}

fn es_carpeta(f: &gio::File) -> bool {
    f.query_file_type(gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, gio::Cancellable::NONE)
        == gio::FileType::Directory
}

/// Extensiones con las que se puede crear un archivo comprimido.
pub const FORMATOS: [&str; 6] = [".zip", ".tar.gz", ".tar.zst", ".tar.xz", ".tar", ".7z"];

/// «fotos.tar.gz» → «fotos»: el nombre sin la extensión de archivo comprimido.
pub fn raiz_del_nombre(nombre: &str) -> &str {
    let minus = nombre.to_lowercase();
    for doble in [".tar.gz", ".tar.zst", ".tar.xz", ".tar.bz2", ".tar.lz4", ".tar.lz"] {
        if minus.ends_with(doble) && nombre.len() > doble.len() {
            return &nombre[..nombre.len() - doble.len()];
        }
    }
    match nombre.rfind('.') {
        Some(i) if i > 0 => &nombre[..i],
        _ => nombre,
    }
}

/// Qué clase de programa es un archivo.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Programa {
    /// Ejecutable ELF (programas compilados, AppImage).
    Binario,
    /// Guion con «#!» al principio.
    Guion,
}

/// Mira los primeros bytes: el permiso de ejecución solo no basta, porque en
/// los discos FAT/NTFS todo lo tiene (fotos incluidas).
pub fn tipo_programa(ruta: &std::path::Path) -> Option<Programa> {
    use std::io::Read;
    if !std::fs::metadata(ruta).ok()?.is_file() {
        return None;
    }
    let mut cabeza = [0u8; 4];
    let n = std::fs::File::open(ruta).ok()?.read(&mut cabeza).ok()?;
    match &cabeza[..n] {
        [0x7f, b'E', b'L', b'F'] => Some(Programa::Binario),
        [b'#', b'!', ..] => Some(Programa::Guion),
        _ => None,
    }
}

pub fn se_puede_ejecutar(ruta: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(ruta).is_ok_and(|m| m.permissions().mode() & 0o111 != 0)
}

/// Como `chmod +x`, pero solo para quien ya puede leerlo.
pub fn permitir_ejecutar(ruta: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let modo = std::fs::metadata(ruta)?.permissions().mode();
    std::fs::set_permissions(ruta, std::fs::Permissions::from_mode(modo | ((modo & 0o444) >> 2)))
}

/// «informe.pdf» → «informe (2).pdf», el primero que no exista.
pub fn nombre_libre(carpeta: &gio::File, original: &str) -> gio::File {
    let (base, ext) = match original.rfind('.') {
        Some(i) if i > 0 && !original.ends_with('.') => (&original[..i], &original[i..]),
        _ => (original, ""),
    };
    for n in 2.. {
        let candidato = carpeta.child(format!("{base} ({n}){ext}"));
        if !candidato.query_exists(gio::Cancellable::NONE) {
            return candidato;
        }
    }
    unreachable!()
}

impl Tarea {
    fn cancelada(&self) -> bool {
        self.cancelar.is_cancelled()
    }

    fn fallo(&mut self, que: &str, e: &gtk::glib::Error) {
        if !e.matches(gio::IOErrorEnum::Cancelled) {
            self.errores.push(format!("{que}: {}", e.message()));
        }
    }

    fn avance(&mut self, texto: &str, extra: u64) {
        // No más de unos avisos por segundo: copiar muchos archivos pequeños no debe ahogar la interfaz.
        if self.ultimo_aviso.elapsed().as_millis() < 80 {
            return;
        }
        self.ultimo_aviso = std::time::Instant::now();
        let fraccion = if self.total == 0 {
            0.0
        } else {
            ((self.hecho + extra) as f64 / self.total as f64).min(1.0)
        };
        let texto = if self.en_bytes {
            format!("{texto}{}", self.ritmo(self.hecho + extra))
        } else {
            texto.to_string()
        };
        let _ = self.avisos.send_blocking(Aviso::Progreso(texto, fraccion));
    }

    /// « · 12,3 MB/s · quedan 3 min 05 s», con lo hecho en los últimos segundos.
    fn ritmo(&mut self, hecho: u64) -> String {
        let ahora = Instant::now();
        self.muestras.push_back((ahora, hecho));
        while self.muestras.len() > 2
            && self.muestras.front().is_some_and(|(t, _)| ahora.duration_since(*t) > VENTANA_VELOCIDAD)
        {
            self.muestras.pop_front();
        }
        let (Some(&(t0, b0)), Some(&(t1, b1))) = (self.muestras.front(), self.muestras.back()) else {
            return String::new();
        };
        let seg = t1.duration_since(t0).as_secs_f64();
        if seg < 1.0 || b1 <= b0 {
            return String::new();
        }
        let vel = (b1 - b0) as f64 / seg;
        let resta = self.total.saturating_sub(hecho) as f64 / vel;
        let quedan = if resta >= 60.0 {
            format!("{} min {:02} s", (resta / 60.0) as u64, resta as u64 % 60)
        } else {
            format!("{} s", resta.ceil() as u64)
        };
        format!(" · {}/s · quedan {quedan}", tamano(vel))
    }

    /// Vacía a disco lo que quede de los destinos, para que «terminado» sea verdad
    /// y se pueda desconectar el pendrive.
    fn vaciar_destinos(&mut self) {
        use std::os::unix::io::AsRawFd;
        let destinos = std::mem::take(&mut self.destinos);
        for d in destinos {
            let _ = self
                .avisos
                .send_blocking(Aviso::Progreso("Terminando de escribir en el disco…".into(), -1.0));
            if let Ok(f) = std::fs::File::open(&d) {
                unsafe { libc::syncfs(f.as_raw_fd()) };
            }
        }
    }

    /// Bytes que hay en un archivo o en todo un árbol (para medir el avance).
    fn medir(&self, f: &gio::File) -> u64 {
        let Ok(info) = f.query_info(ATRIBUTOS, gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, Some(&self.cancelar)) else {
            return 0;
        };
        if info.file_type() != gio::FileType::Directory {
            return info.size().max(0) as u64 + 1;
        }
        let mut suma = 1;
        if let Ok(hijos) = f.enumerate_children(ATRIBUTOS, gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, Some(&self.cancelar)) {
            for hijo in hijos.flatten() {
                if self.cancelada() {
                    break;
                }
                suma += self.medir(&f.child(hijo.name()));
            }
        }
        suma
    }

    fn hacer(&mut self, trabajo: Trabajo) {
        match trabajo {
            Trabajo::Copiar { origenes, destino } => {
                self.en_bytes = true;
                self.total = origenes.iter().map(|o| self.medir(o)).sum();
                for o in origenes {
                    if self.cancelada() {
                        break;
                    }
                    self.traer(&o, &destino, false);
                }
                self.vaciar_destinos();
            }
            Trabajo::Mover { origenes, destino } => {
                self.en_bytes = true;
                self.total = origenes.iter().map(|o| self.medir(o)).sum();
                for o in origenes {
                    if self.cancelada() {
                        break;
                    }
                    self.traer(&o, &destino, true);
                }
                self.vaciar_destinos();
            }
            Trabajo::Papelera(archivos) => {
                self.total = archivos.len() as u64;
                for f in archivos {
                    if self.cancelada() {
                        break;
                    }
                    self.avance(&format!("A la papelera: {}", nombre(&f)), 0);
                    match f.trash(Some(&self.cancelar)) {
                        Ok(()) => self.tirados.push(f),
                        Err(e) => self.fallo(&nombre(&f), &e),
                    }
                    self.hecho += 1;
                }
            }
            Trabajo::Borrar(archivos) => {
                self.total = archivos.iter().map(|f| self.medir(f)).sum();
                for f in archivos {
                    if self.cancelada() {
                        break;
                    }
                    self.borrar(&f);
                }
            }
            Trabajo::VaciarPapelera => {
                let papelera = gio::File::for_uri("trash:///");
                let hijos: Vec<gio::File> = papelera
                    .enumerate_children("standard::name", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, Some(&self.cancelar))
                    .map(|e| e.flatten().map(|i| papelera.child(i.name())).collect())
                    .unwrap_or_default();
                self.total = hijos.len() as u64;
                for f in hijos {
                    if self.cancelada() {
                        break;
                    }
                    self.avance("Vaciando la papelera…", 0);
                    // Dentro de la papelera, borrar un elemento se lleva todo su contenido.
                    if let Err(e) = f.delete(Some(&self.cancelar)) {
                        self.fallo(&nombre(&f), &e);
                    }
                    self.hecho += 1;
                }
            }
            Trabajo::Restaurar(elementos) => {
                self.total = elementos.len() as u64;
                for (f, ruta) in elementos {
                    if self.cancelada() {
                        break;
                    }
                    let destino = gio::File::for_path(&ruta);
                    self.avance(&format!("Restaurando {}", nombre(&destino)), 0);
                    if let Some(carpeta) = destino.parent() {
                        let _ = carpeta.make_directory_with_parents(Some(&self.cancelar));
                    }
                    let destino = if destino.query_exists(gio::Cancellable::NONE) {
                        match destino.parent() {
                            Some(c) => nombre_libre(&c, &nombre(&destino)),
                            None => destino,
                        }
                    } else {
                        destino
                    };
                    if let Err(e) = f.move_(&destino, gio::FileCopyFlags::NOFOLLOW_SYMLINKS, Some(&self.cancelar), None) {
                        self.fallo(&nombre(&destino), &e);
                    }
                    self.hecho += 1;
                }
            }
            Trabajo::RestaurarRutas(rutas) => {
                // Si hay varios con la misma ruta de origen, vale el último que se tiró.
                let papelera = gio::File::for_uri("trash:///");
                let mut hallados: Vec<Option<(String, gio::File)>> = rutas.iter().map(|_| None).collect();
                if let Ok(hijos) = papelera.enumerate_children(
                    "standard::name,trash::orig-path,trash::deletion-date",
                    gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                    Some(&self.cancelar),
                ) {
                    for info in hijos.flatten() {
                        let Some(original) = info.attribute_byte_string("trash::orig-path") else { continue };
                        let cuando = info.attribute_string("trash::deletion-date").unwrap_or_default().to_string();
                        for (i, ruta) in rutas.iter().enumerate() {
                            if ruta.path().is_some_and(|p| p.as_os_str() == original.as_str())
                                && hallados[i].as_ref().is_none_or(|(c, _)| *c < cuando)
                            {
                                hallados[i] = Some((cuando.clone(), papelera.child(info.name())));
                            }
                        }
                    }
                }
                self.total = rutas.len() as u64;
                for (ruta, hallado) in rutas.into_iter().zip(hallados) {
                    if self.cancelada() {
                        break;
                    }
                    self.avance(&format!("Restaurando {}", nombre(&ruta)), 0);
                    match hallado {
                        Some((_, f)) if !ruta.query_exists(gio::Cancellable::NONE) => {
                            if let Err(e) = f.move_(&ruta, gio::FileCopyFlags::NOFOLLOW_SYMLINKS, Some(&self.cancelar), None) {
                                self.fallo(&nombre(&ruta), &e);
                            }
                        }
                        Some(_) => self.errores.push(format!("{}: ya hay otro con ese nombre", nombre(&ruta))),
                        None => self.errores.push(format!("{}: ya no está en la papelera", nombre(&ruta))),
                    }
                    self.hecho += 1;
                }
            }
            Trabajo::Devolver(pares) => {
                self.total = pares.len() as u64;
                for (ahora, antes) in pares {
                    if self.cancelada() {
                        break;
                    }
                    self.avance(&format!("Devolviendo {}", nombre(&antes)), 0);
                    if antes.query_exists(gio::Cancellable::NONE) {
                        self.errores.push(format!("{}: ya hay otro con ese nombre", nombre(&antes)));
                    } else {
                        let antes_err = self.errores.len();
                        self.transferir(&ahora, &antes, false, true);
                        if self.errores.len() == antes_err && !self.cancelada() {
                            self.movidos.push((antes, ahora));
                        }
                    }
                    self.hecho += 1;
                }
            }
            Trabajo::Extraer { archivos, destino } => {
                for f in archivos {
                    if self.cancelada() {
                        break;
                    }
                    self.extraer(&f, &destino);
                }
            }
            Trabajo::Comprimir { origenes, destino } => self.comprimir(&origenes, &destino),
        }
    }

    /// Ejecuta un programa externo hasta que acabe o se cancele. Devuelve su
    /// salida de error si falló.
    fn ejecutar(&mut self, texto: &str, orden: &mut std::process::Command) -> Result<(), String> {
        use std::io::Read;
        use std::process::Stdio;
        let mut hijo = orden
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|e| e.to_string())?;
        // La salida de error se lee aparte: si se llenara, el programa se quedaría parado.
        let mut tubo = hijo.stderr.take();
        let lector = std::thread::spawn(move || {
            let mut salida = String::new();
            if let Some(t) = tubo.as_mut() {
                let _ = t.read_to_string(&mut salida);
            }
            salida
        });
        let estado = loop {
            if self.cancelada() {
                let _ = hijo.kill();
                let _ = hijo.wait();
                return Err("cancelado".into());
            }
            match hijo.try_wait() {
                Ok(Some(estado)) => break estado,
                Ok(None) => {
                    let _ = self.avisos.send_blocking(Aviso::Progreso(texto.to_string(), -1.0));
                    std::thread::sleep(std::time::Duration::from_millis(120));
                }
                Err(e) => return Err(e.to_string()),
            }
        };
        let salida = lector.join().unwrap_or_default();
        if estado.success() {
            Ok(())
        } else {
            Err(salida.lines().last().unwrap_or("falló").trim().to_string())
        }
    }

    fn extraer(&mut self, archivo: &gio::File, destino: &gio::File) {
        let nom = nombre(archivo);
        let (Some(ruta), Some(_)) = (archivo.path(), destino.path()) else {
            self.errores.push(format!("{nom}: solo se puede extraer en carpetas de este equipo"));
            return;
        };
        // «fotos.tar.gz» → carpeta «fotos».
        let base = raiz_del_nombre(&nom);
        let mut carpeta = destino.child(base);
        if carpeta.query_exists(gio::Cancellable::NONE) {
            carpeta = nombre_libre(destino, base);
        }
        if let Err(e) = carpeta.make_directory(Some(&self.cancelar)) {
            self.fallo(&nom, &e);
            return;
        }
        let Some(dentro) = carpeta.path() else { return };
        let texto = format!("Extrayendo {nom}");
        // bsdtar entiende casi todo (zip, tar.*, 7z, rar, iso…) y no deja que un
        // archivo escriba fuera de la carpeta. 7z queda de reserva.
        let mut resultado = self.ejecutar(
            &texto,
            std::process::Command::new("bsdtar").arg("-xf").arg(&ruta).arg("-C").arg(&dentro),
        );
        if resultado.is_err() && !self.cancelada() {
            let mut salida = std::ffi::OsString::from("-o");
            salida.push(&dentro);
            let con_7z = self.ejecutar(
                &texto,
                std::process::Command::new("7z").arg("x").arg("-y").arg("-snl-").arg(salida).arg("--").arg(&ruta),
            );
            if con_7z.is_ok() {
                resultado = Ok(());
            }
        }
        match resultado {
            Ok(()) => self.creados.push(carpeta),
            Err(e) => {
                // Lo que quedara a medias no sirve.
                self.borrar(&carpeta);
                if !self.cancelada() {
                    self.errores.push(format!("{nom}: {e}"));
                }
            }
        }
    }

    fn comprimir(&mut self, origenes: &[gio::File], destino: &gio::File) {
        let nom = nombre(destino);
        let carpeta = origenes.first().and_then(|o| o.parent()).and_then(|p| p.path());
        let (Some(carpeta), Some(salida)) = (carpeta, destino.path()) else {
            self.errores.push(format!("{nom}: solo se puede comprimir en carpetas de este equipo"));
            return;
        };
        let mut orden = std::process::Command::new("bsdtar");
        // Cada nombre va como «./nombre»: bsdtar lee «@algo» como otro archivo
        // que incluir y «-C…» como cambio de carpeta, aun detrás de «--».
        // Con -s se quita ese «./» de los nombres guardados dentro.
        orden.arg("-a").arg("-cf").arg(&salida).arg("-s").arg(",^\\./,,").arg("-C").arg(&carpeta).arg("--");
        for o in origenes {
            if let Some(n) = o.basename() {
                orden.arg(std::path::Path::new(".").join(n));
            }
        }
        match self.ejecutar(&format!("Comprimiendo en {nom}"), &mut orden) {
            Ok(()) => self.creados.push(destino.clone()),
            Err(e) => {
                let _ = destino.delete(gio::Cancellable::NONE);
                if !self.cancelada() {
                    self.errores.push(format!("{nom}: {e}"));
                }
            }
        }
    }

    /// Qué hacer si `destino` ya existe. `None` = no tocar este elemento.
    fn resolver(&mut self, origen: &gio::File, carpeta: &gio::File, destino: gio::File) -> Option<(gio::File, bool)> {
        if !destino.query_exists(gio::Cancellable::NONE) {
            return Some((destino, false));
        }
        // Copiar algo sobre sí mismo (pegar en la misma carpeta) es hacer un duplicado.
        if origen.equal(&destino) {
            return Some((nombre_libre(carpeta, &nombre(origen)), false));
        }
        let decision = match self.norma {
            Some(d) => d,
            None => {
                let (tx, rx) = mpsc::channel();
                let _ = self.avisos.send_blocking(Aviso::Conflicto(nombre(&destino), tx));
                let (d, para_todos) = rx.recv().unwrap_or((Decision::Cancelar, false));
                if para_todos && d != Decision::Cancelar {
                    self.norma = Some(d);
                }
                d
            }
        };
        match decision {
            Decision::Reemplazar => Some((destino, true)),
            Decision::Renombrar => Some((nombre_libre(carpeta, &nombre(origen)), false)),
            Decision::Omitir => None,
            Decision::Cancelar => {
                self.cancelar.cancel();
                None
            }
        }
    }

    /// Copia o mueve `origen` dentro de `carpeta`.
    fn traer(&mut self, origen: &gio::File, carpeta: &gio::File, mover: bool) {
        let nom = nombre(origen);
        // Meter una carpeta dentro de sí misma no acabaría nunca.
        if carpeta.equal(origen) || carpeta.has_prefix(origen) {
            self.errores.push(format!("{nom}: no se puede meter una carpeta dentro de sí misma"));
            return;
        }
        if mover && origen.parent().is_some_and(|p| p.equal(carpeta)) {
            return; // ya está ahí
        }
        let Some((destino, reemplazar)) = self.resolver(origen, carpeta, carpeta.child(&nom)) else {
            self.hecho += self.medir(origen);
            return;
        };
        let antes = self.errores.len();
        self.transferir(origen, &destino, reemplazar, mover);
        // Solo se puede deshacer lo que salió entero y no pisó nada.
        if self.errores.len() == antes && !self.cancelada() && !reemplazar {
            if mover {
                self.movidos.push((destino, origen.clone()));
            } else {
                self.creados.push(destino);
            }
        }
    }

    fn transferir(&mut self, origen: &gio::File, destino: &gio::File, reemplazar: bool, mover: bool) {
        if self.cancelada() {
            return;
        }
        let nom = nombre(origen);
        let mut opciones = gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA;
        if reemplazar {
            opciones |= gio::FileCopyFlags::OVERWRITE;
        }
        let texto = format!("{} {nom}", if mover { "Moviendo" } else { "Copiando" });

        if mover {
            // En el mismo disco, mover es instantáneo. Si no se puede (otro
            // disco, o una carpeta sobre otra), se copia y luego se borra.
            // Sin el respaldo de gio: entre discos distintos su copia interna no
            // da avance. Así cae en NotSupported y se copia aquí con la barra real.
            let tam = self.medir(origen);
            match origen.move_(
                destino,
                opciones | gio::FileCopyFlags::NO_FALLBACK_FOR_MOVE,
                Some(&self.cancelar),
                None,
            ) {
                Ok(()) => {
                    self.hecho += tam;
                    self.avance(&texto, 0);
                    return;
                }
                Err(e)
                    if e.matches(gio::IOErrorEnum::WouldRecurse)
                        || e.matches(gio::IOErrorEnum::WouldMerge)
                        || e.matches(gio::IOErrorEnum::NotSupported) => {}
                Err(e) => {
                    self.fallo(&nom, &e);
                    self.hecho += tam;
                    return;
                }
            }
        }

        if es_carpeta(origen) {
            // Sobre una carpeta que ya existe se mezcla el contenido.
            let creada = match destino.make_directory(Some(&self.cancelar)) {
                Ok(()) => true,
                Err(e) if e.matches(gio::IOErrorEnum::Exists) => false,
                Err(e) => {
                    self.fallo(&nom, &e);
                    return;
                }
            };
            self.hecho += 1;
            // Si no se puede leer (permisos), decirlo: si no, la copia saldría
            // vacía sin ningún aviso.
            let hijos: Vec<String> = match origen.enumerate_children(
                "standard::name",
                gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS,
                Some(&self.cancelar),
            ) {
                Ok(e) => e.flatten().map(|i| i.name().to_string_lossy().into_owned()).collect(),
                Err(e) => {
                    self.fallo(&nom, &e);
                    return;
                }
            };
            let antes = self.errores.len();
            for hijo in hijos {
                if self.cancelada() {
                    return;
                }
                let (o, d) = (origen.child(&hijo), destino.child(&hijo));
                // Dentro de una carpeta mezclada, lo que coincide se pregunta igual.
                match self.resolver(&o, destino, d) {
                    Some((d, r)) => self.transferir(&o, &d, r, mover),
                    None => self.hecho += self.medir(&o),
                }
            }
            // Permisos (y fechas) de la carpeta de origen: una carpeta 700 no
            // debe quedar 755. Se ponen al final por si no dejan escribir dentro.
            // Una carpeta que ya existía (mezcla) se queda como estaba.
            if creada && !self.cancelada() {
                let _ = origen.copy_attributes(
                    destino,
                    gio::FileCopyFlags::NOFOLLOW_SYMLINKS | gio::FileCopyFlags::ALL_METADATA,
                    Some(&self.cancelar),
                );
            }
            // La carpeta de origen solo se quita si todo su contenido se movió.
            if mover && !self.cancelada() && self.errores.len() == antes {
                let _ = origen.delete(Some(&self.cancelar));
            }
            return;
        }

        // A otro disco (pendrive…): copia propia que solo cuenta lo que el disco
        // ya confirmó. Dentro del mismo disco, gio (en btrfs es instantáneo).
        if let Some((de, a)) = a_otro_disco(origen, destino) {
            let base = self.hecho;
            let resultado = self.copiar_real(&de, &a, reemplazar, &texto);
            self.hecho = base + self.medir(origen).max(1);
            match resultado {
                Ok(()) => {
                    let _ = origen.copy_attributes(destino, opciones, Some(&self.cancelar));
                    if let Some(c) = a.parent() && !self.destinos.iter().any(|d| d == c) {
                        self.destinos.push(c.to_path_buf());
                    }
                    if mover && let Err(e) = origen.delete(Some(&self.cancelar)) {
                        self.fallo(&nom, &e);
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => self.errores.push(format!("{nom}: {e}")),
            }
            return;
        }

        let base = self.hecho;
        let cancelar = self.cancelar.clone();
        let resultado = {
            let mut ultimo = 0u64;
            let mut al_avanzar = |copiado: i64, _total: i64| {
                ultimo = copiado.max(0) as u64;
                self.hecho = base + ultimo;
                self.avance(&texto, 0);
            };
            origen.copy(destino, opciones, Some(&cancelar), Some(&mut al_avanzar))
        };
        self.hecho = base + self.medir(origen).max(1);
        match resultado {
            Ok(()) => {
                if mover && let Err(e) = origen.delete(Some(&self.cancelar)) {
                    self.fallo(&nom, &e);
                }
            }
            Err(e) => self.fallo(&nom, &e),
        }
    }

    /// Copia un archivo normal contando solo lo que el disco de destino confirmó:
    /// cada tramo se manda a escribir (sync_file_range, sin esperar) y antes de
    /// seguir se espera al de VENTANA tramos atrás. Si se cancela, se borra lo copiado.
    fn copiar_real(&mut self, de: &Path, a: &Path, reemplazar: bool, texto: &str) -> std::io::Result<()> {
        use std::io::{Read, Write};
        use std::os::unix::fs::OpenOptionsExt;
        use std::os::unix::io::AsRawFd;
        let mut fi = std::fs::File::open(de)?;
        let modo = fi.metadata()?.mode() & 0o7777;
        let mut opciones = std::fs::OpenOptions::new();
        opciones.write(true).mode(modo);
        if reemplazar {
            opciones.create(true).truncate(true);
        } else {
            opciones.create_new(true);
        }
        let mut fo = opciones.open(a)?;
        let base = self.hecho;
        let resultado = (|| -> std::io::Result<()> {
            let fd = fo.as_raw_fd();
            let mut buf = vec![0u8; 1024 * 1024];
            let (mut escrito, mut inicio) = (0u64, 0u64);
            let mut en_vuelo: VecDeque<(u64, u64)> = VecDeque::new();
            let mut solo_fdatasync = false;
            loop {
                if self.cancelada() {
                    return Err(std::io::ErrorKind::Interrupted.into());
                }
                let n = fi.read(&mut buf)?;
                fo.write_all(&buf[..n])?;
                escrito += n as u64;
                let fin = n == 0;
                if escrito - inicio >= TRAMO || (fin && escrito > inicio) {
                    if !solo_fdatasync && !rango(fd, inicio, escrito - inicio, libc::SYNC_FILE_RANGE_WRITE) {
                        solo_fdatasync = true; // sistema de archivos que no lo admite
                    }
                    en_vuelo.push_back((inicio, escrito - inicio));
                    inicio = escrito;
                }
                while en_vuelo.len() > VENTANA || (fin && !en_vuelo.is_empty()) {
                    let Some((desde, cuanto)) = en_vuelo.pop_front() else { break };
                    let esperar = libc::SYNC_FILE_RANGE_WAIT_BEFORE
                        | libc::SYNC_FILE_RANGE_WRITE
                        | libc::SYNC_FILE_RANGE_WAIT_AFTER;
                    if solo_fdatasync || !rango(fd, desde, cuanto, esperar) {
                        fo.sync_data()?;
                    }
                    self.hecho = base + desde + cuanto;
                    self.avance(texto, 0);
                }
                if fin {
                    break;
                }
            }
            fo.sync_all()
        })();
        if resultado.is_err() {
            drop(fo);
            let _ = std::fs::remove_file(a);
        }
        resultado
    }

    fn borrar(&mut self, f: &gio::File) {
        if self.cancelada() {
            return;
        }
        if es_carpeta(f) {
            let hijos: Vec<gio::File> = f
                .enumerate_children("standard::name", gio::FileQueryInfoFlags::NOFOLLOW_SYMLINKS, Some(&self.cancelar))
                .map(|e| e.flatten().map(|i| f.child(i.name())).collect())
                .unwrap_or_default();
            for hijo in hijos {
                self.borrar(&hijo);
            }
        }
        self.avance(&format!("Eliminando {}", nombre(f)), 0);
        if let Err(e) = f.delete(Some(&self.cancelar)) {
            self.fallo(&nombre(f), &e);
        }
        self.hecho += 1;
    }
}

/// sync_file_range; false si falló (p. ej. el sistema de archivos no lo admite).
fn rango(fd: i32, desde: u64, cuanto: u64, banderas: libc::c_uint) -> bool {
    unsafe { libc::sync_file_range(fd, desde as libc::off64_t, cuanto as libc::off64_t, banderas) == 0 }
}

/// Si es un archivo normal que va a OTRO disco (local), sus rutas.
fn a_otro_disco(origen: &gio::File, destino: &gio::File) -> Option<(PathBuf, PathBuf)> {
    let (de, a) = (origen.path()?, destino.path()?);
    let meta = std::fs::symlink_metadata(&de).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let carpeta = std::fs::metadata(a.parent()?).ok()?;
    (meta.dev() != carpeta.dev()).then_some((de, a))
}

/// 1234567 → «1,2 MB».
fn tamano(b: f64) -> String {
    let mut n = b;
    for u in ["B", "KB", "MB", "GB"] {
        if n < 1000.0 {
            return if u == "B" { format!("{n:.0} {u}") } else { format!("{n:.1} {u}").replace('.', ",") };
        }
        n /= 1000.0;
    }
    format!("{n:.1} TB").replace('.', ",")
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use std::os::unix::fs::PermissionsExt;
    use std::path::{Path, PathBuf};

    fn carpeta(n: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("lumen-ops-{}-{n}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// Lanza el trabajo y espera al final; devuelve los errores.
    fn hacer(t: Trabajo) -> Vec<String> {
        let rx = lanzar(t, gio::Cancellable::new());
        while let Ok(a) = rx.recv_blocking() {
            if let Aviso::Fin(errores, _) = a {
                return errores;
            }
        }
        panic!("sin aviso de fin");
    }

    fn modo(p: &Path) -> u32 {
        std::fs::metadata(p).unwrap().permissions().mode() & 0o777
    }

    #[test]
    fn copiar_carpeta_conserva_permisos() {
        let d = carpeta("permisos");
        let (orig, dest) = (d.join("orig"), d.join("dest"));
        std::fs::create_dir_all(orig.join("privada/dentro")).unwrap();
        std::fs::write(orig.join("privada/dentro/a"), "x").unwrap();
        std::fs::create_dir(&dest).unwrap();
        std::fs::set_permissions(orig.join("privada"), PermissionsExt::from_mode(0o700)).unwrap();
        // Sin permiso de escritura: los atributos van al final para poder llenarla.
        std::fs::set_permissions(orig.join("privada/dentro"), PermissionsExt::from_mode(0o555)).unwrap();
        let errores = hacer(Trabajo::Copiar {
            origenes: vec![gio::File::for_path(orig.join("privada"))],
            destino: gio::File::for_path(&dest),
        });
        assert!(errores.is_empty(), "{errores:?}");
        assert_eq!(modo(&dest.join("privada")), 0o700);
        assert_eq!(modo(&dest.join("privada/dentro")), 0o555);
        assert!(dest.join("privada/dentro/a").exists());
        for p in [orig.join("privada/dentro"), dest.join("privada/dentro")] {
            std::fs::set_permissions(p, PermissionsExt::from_mode(0o755)).unwrap();
        }
        let _ = std::fs::remove_dir_all(&d);
    }

    /// /tmp (tmpfs) y ~/.cache (otro sistema de archivos): pasa por copiar_real.
    #[test]
    fn copiar_y_mover_a_otro_disco() {
        let home = PathBuf::from(std::env::var("HOME").unwrap()).join(".cache/lumen-prueba-otro-disco");
        let tmp = carpeta("otro-disco");
        let _ = std::fs::remove_dir_all(&home);
        std::fs::create_dir_all(&home).unwrap();
        if std::fs::metadata(&home).unwrap().dev() == std::fs::metadata(&tmp).unwrap().dev() {
            return; // aquí no hay dos discos distintos
        }
        // 20 MB y pico: varios tramos y un trozo final que no llena tramo.
        let datos: Vec<u8> = (0..20 * 1024 * 1024 + 12345u32).map(|i| (i * 7 % 251) as u8).collect();
        let grande = home.join("grande.bin");
        std::fs::write(&grande, &datos).unwrap();
        std::fs::set_permissions(&grande, PermissionsExt::from_mode(0o640)).unwrap();
        let fino = gio::File::for_path(&grande);
        assert!(a_otro_disco(&fino, &gio::File::for_path(tmp.join("grande.bin"))).is_some());

        let errores = hacer(Trabajo::Copiar { origenes: vec![fino.clone()], destino: gio::File::for_path(&tmp) });
        assert!(errores.is_empty(), "{errores:?}");
        assert_eq!(std::fs::read(tmp.join("grande.bin")).unwrap(), datos);
        assert_eq!(modo(&tmp.join("grande.bin")), 0o640);
        assert!(grande.exists(), "copiar no borra el original");

        // Mover entre discos: copia con avance y borra el original.
        let movido = home.join("movido.bin");
        std::fs::write(&movido, b"hola").unwrap();
        let errores = hacer(Trabajo::Mover {
            origenes: vec![gio::File::for_path(&movido)],
            destino: gio::File::for_path(&tmp),
        });
        assert!(errores.is_empty(), "{errores:?}");
        assert_eq!(std::fs::read(tmp.join("movido.bin")).unwrap(), b"hola");
        assert!(!movido.exists(), "mover quita el original");

        // create_new: nunca pisa algo que ya está (el conflicto lo resuelve resolver()).
        let mut t = Tarea {
            avisos: async_channel::unbounded().0,
            cancelar: gio::Cancellable::new(),
            errores: vec![],
            norma: None,
            total: 0,
            hecho: 0,
            ultimo_aviso: Instant::now(),
            en_bytes: true,
            muestras: VecDeque::new(),
            destinos: vec![],
            creados: vec![],
            movidos: vec![],
            tirados: vec![],
        };
        assert!(t.copiar_real(&grande, &tmp.join("movido.bin"), false, "x").is_err());
        assert_eq!(std::fs::read(tmp.join("movido.bin")).unwrap(), b"hola");
        // Cancelada: no deja medio archivo.
        t.cancelar.cancel();
        let e = t.copiar_real(&grande, &tmp.join("cancelado.bin"), false, "x").unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::Interrupted);
        assert!(!tmp.join("cancelado.bin").exists());

        let _ = std::fs::remove_dir_all(&home);
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn ritmo_y_tamano() {
        assert_eq!(tamano(512.0), "512 B");
        assert_eq!(tamano(12_345_678.0), "12,3 MB");
    }

    #[test]
    fn comprimir_nombres_raros() {
        if std::process::Command::new("bsdtar").arg("--version").output().is_err() {
            return;
        }
        let d = carpeta("comprimir");
        for n in ["@raro", "-Cfoo", "normal"] {
            std::fs::write(d.join(n), n).unwrap();
        }
        let salida = d.join("todo.zip");
        let errores = hacer(Trabajo::Comprimir {
            origenes: ["@raro", "-Cfoo", "normal"].iter().map(|n| gio::File::for_path(d.join(n))).collect(),
            destino: gio::File::for_path(&salida),
        });
        assert!(errores.is_empty(), "{errores:?}");
        let lista = std::process::Command::new("bsdtar").arg("-tf").arg(&salida).output().unwrap();
        let mut nombres: Vec<String> = String::from_utf8_lossy(&lista.stdout).lines().map(str::to_string).collect();
        nombres.sort();
        assert_eq!(nombres, ["-Cfoo", "@raro", "normal"]);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn reconoce_programas() {
        let d = carpeta("programas");
        let (foto, guion, binario) = (d.join("foto.jpg"), d.join("hola.sh"), d.join("prog"));
        std::fs::write(&foto, [0xff, 0xd8, 0xff, 0xe0]).unwrap();
        std::fs::write(&guion, "#!/bin/sh\necho hola\n").unwrap();
        std::fs::write(&binario, [0x7f, b'E', b'L', b'F', 2, 1]).unwrap();
        // Una foto con permiso de ejecución (disco FAT) sigue sin ser un programa.
        std::fs::set_permissions(&foto, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(tipo_programa(&foto), None);
        assert_eq!(tipo_programa(&guion), Some(Programa::Guion));
        assert_eq!(tipo_programa(&binario), Some(Programa::Binario));
        assert_eq!(tipo_programa(&d), None);
        std::fs::set_permissions(&guion, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(!se_puede_ejecutar(&guion));
        permitir_ejecutar(&guion).unwrap();
        assert_eq!(std::fs::metadata(&guion).unwrap().permissions().mode() & 0o777, 0o750);
        assert!(se_puede_ejecutar(&guion));
        let _ = std::fs::remove_dir_all(&d);
    }
}
