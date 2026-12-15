//! Proyecto nuevo (Ctrl+Mayús+N): una ventana para empezar un proyecto de
//! cero en Python, Rust, C o C++, con lo justo para compilar, ejecutar y
//! probar desde Código de Lumen (F5, Ctrl+Mayús+B) y con el servidor del lenguaje
//! contento (Cargo.toml, compile_flags.txt…).
//!
//! Las plantillas son pequeñas a propósito: un programa que funciona, una
//! prueba que pasa y un README que dice cómo seguir. Nada de generadores.

use super::Ventana;
use crate::dialogo::Tono;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

// ── Plantillas (sin interfaz: se prueban solas) ─────────────────────────────

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lenguaje {
    Python,
    Rust,
    C,
    Cpp,
}

pub const LENGUAJES: [Lenguaje; 4] = [Lenguaje::Python, Lenguaje::Rust, Lenguaje::C, Lenguaje::Cpp];

impl Lenguaje {
    pub fn nombre(self) -> &'static str {
        match self {
            Lenguaje::Python => "Python",
            Lenguaje::Rust => "Rust",
            Lenguaje::C => "C",
            Lenguaje::Cpp => "C++",
        }
    }

    fn id(self) -> &'static str {
        match self {
            Lenguaje::Python => "python",
            Lenguaje::Rust => "rust",
            Lenguaje::C => "c",
            Lenguaje::Cpp => "cpp",
        }
    }

    fn de_id(id: &str) -> Option<Lenguaje> {
        LENGUAJES.into_iter().find(|l| l.id() == id)
    }
}

pub struct Tipo {
    pub id: &'static str,
    pub nombre: &'static str,
    pub descripcion: &'static str,
}

const fn tipo(id: &'static str, nombre: &'static str, descripcion: &'static str) -> Tipo {
    Tipo { id, nombre, descripcion }
}

const TIPOS_PY: &[Tipo] = &[
    tipo("programa", "Programa de terminal", "main.py y una carpeta tests/ con una prueba."),
    tipo("paquete", "Paquete", "Con pyproject.toml: se ejecuta con python3 -m <nombre> y se puede instalar."),
    tipo("gtk", "Programa con ventana (GTK 4)", "Una ventana con un botón, como los programas de Lumen."),
];
const TIPOS_RS: &[Tipo] = &[
    tipo("programa", "Programa", "Con cargo: src/main.rs y una prueba."),
    tipo("biblioteca", "Biblioteca", "src/lib.rs con una función y sus pruebas."),
    tipo("gtk", "Programa con ventana (GTK 4)", "gtk4-rs, como Lumen. La primera compilación tarda un poco."),
];
const TIPOS_C: &[Tipo] = &[
    tipo("programa", "Programa", "src/main.c con un Makefile (make, make run, make clean)."),
    tipo("gtk", "Programa con ventana (GTK 4)", "src/main.c con GTK 4 y un Makefile con pkg-config."),
];
const TIPOS_CPP: &[Tipo] = &[tipo("programa", "Programa", "src/main.cpp (C++20) con un Makefile.")];

pub fn tipos(l: Lenguaje) -> &'static [Tipo] {
    match l {
        Lenguaje::Python => TIPOS_PY,
        Lenguaje::Rust => TIPOS_RS,
        Lenguaje::C => TIPOS_C,
        Lenguaje::Cpp => TIPOS_CPP,
    }
}

#[derive(Clone, Debug)]
pub struct Pedido {
    pub lenguaje: Lenguaje,
    pub tipo: &'static str,
    pub nombre: String,
    pub padre: PathBuf,
    pub git: bool,
    pub venv: bool,
}

/// La carpeta que se va a crear, o por qué no se puede.
pub fn destino(nombre: &str, padre: &Path) -> Result<PathBuf, String> {
    let n = nombre.trim();
    if n.is_empty() {
        return Err("Escribe un nombre para el proyecto.".into());
    }
    if n.contains('/') || n == "." || n == ".." || n.starts_with('-') || n.starts_with('.') {
        return Err("El nombre no puede llevar «/» ni empezar por «.» o «-».".into());
    }
    if n.chars().count() > 80 {
        return Err("El nombre es demasiado largo.".into());
    }
    if !padre.is_dir() {
        return Err(format!("No existe la carpeta {}.", padre.display()));
    }
    let d = padre.join(n);
    if d.exists() && std::fs::read_dir(&d).map(|mut l| l.next().is_some()).unwrap_or(true) {
        return Err(format!("Ya hay una carpeta «{n}» con cosas dentro."));
    }
    Ok(d)
}

/// «Mi Juego 2» → «mi_juego_2» (para módulos de Python e identificadores).
pub fn identificador(nombre: &str) -> String {
    let s = crate::recetas::nombre_de_archivo_para(nombre).replace('-', "_");
    let s = if s == "receta" && !nombre.to_lowercase().contains("receta") { "proyecto".to_string() } else { s };
    if s.starts_with(|c: char| c.is_ascii_digit()) { format!("p_{s}") } else { s }
}

/// El nombre del paquete de cargo (con guiones).
fn nombre_crate(nombre: &str) -> String {
    identificador(nombre).replace('_', "-")
}

/// «mi_juego» → «MiJuego» (para el id de la aplicación GTK).
fn camello(ident: &str) -> String {
    ident
        .split('_')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let mut c = p.chars();
            c.next().map(|x| x.to_ascii_uppercase().to_string() + c.as_str()).unwrap_or_default()
        })
        .collect()
}

/// El archivo que se abre al crear el proyecto.
pub fn principal(p: &Pedido) -> String {
    let id = identificador(&p.nombre);
    match (p.lenguaje, p.tipo) {
        (Lenguaje::Python, "paquete") => format!("{id}/__main__.py"),
        (Lenguaje::Python, _) => "main.py".into(),
        (Lenguaje::Rust, "biblioteca") => "src/lib.rs".into(),
        (Lenguaje::Rust, _) => "src/main.rs".into(),
        (Lenguaje::C, _) => "src/main.c".into(),
        (Lenguaje::Cpp, _) => "src/main.cpp".into(),
    }
}

/// Las opciones de GTK para clangd (pkg-config), una por línea.
fn banderas_gtk() -> String {
    std::process::Command::new("pkg-config")
        .args(["--cflags", "gtk4"])
        .output()
        .ok()
        .filter(|s| s.status.success())
        .map(|s| String::from_utf8_lossy(&s.stdout).split_whitespace().collect::<Vec<_>>().join("\n"))
        .unwrap_or_default()
}

/// La edición de Rust que entiende el cargo instalado.
fn edicion_rust() -> &'static str {
    let v = std::process::Command::new("cargo").arg("--version").output().ok().map(|s| String::from_utf8_lossy(&s.stdout).into_owned()).unwrap_or_default();
    // «cargo 1.100.0 (…)»: la 2024 llegó con la 1.85.
    let menor = v.split_whitespace().nth(1).and_then(|n| n.split('.').nth(1)).and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
    if menor >= 85 || menor == 0 && v.is_empty() { "2024" } else { "2021" }
}

/// Los archivos del proyecto: (ruta relativa, contenido).
pub fn archivos(p: &Pedido) -> Vec<(String, String)> {
    let nombre = p.nombre.trim();
    let id = identificador(nombre);
    let poner = |t: &str| {
        t.replace("{{NOMBRE}}", nombre)
            .replace("{{ID}}", &id)
            .replace("{{CRATE}}", &nombre_crate(nombre))
            .replace("{{APPID}}", &format!("local.biacodigo.{}", camello(&id)))
            .replace("{{PY}}", if p.venv { ".venv/bin/python" } else { "python3" })
    };
    let mut v: Vec<(String, String)> = Vec::new();
    let mut f = |r: &str, t: &str| v.push((poner(r), poner(t)));
    match (p.lenguaje, p.tipo) {
        (Lenguaje::Python, "paquete") => {
            f("pyproject.toml", PY_PYPROJECT);
            f("{{ID}}/__init__.py", PY_PAQUETE_INIT);
            f("{{ID}}/__main__.py", PY_PAQUETE_MAIN);
            f("tests/test_{{ID}}.py", PY_PAQUETE_TEST);
            f(".lumen/tareas", PY_PAQUETE_TAREAS);
            f(".gitignore", PY_GITIGNORE);
            f("README.md", PY_PAQUETE_README);
        }
        (Lenguaje::Python, "gtk") => {
            f("main.py", PY_GTK);
            f(".gitignore", PY_GITIGNORE);
            f("README.md", PY_GTK_README);
        }
        (Lenguaje::Python, _) => {
            f("main.py", PY_MAIN);
            f("tests/test_main.py", PY_TEST);
            f(".gitignore", PY_GITIGNORE);
            f("README.md", PY_README);
        }
        (Lenguaje::Rust, tipo) => {
            let gtk = tipo == "gtk";
            let cargo = RS_CARGO.replace("{{EDICION}}", edicion_rust()).replace("{{DEPS}}", if gtk { "gtk = { package = \"gtk4\", version = \"0.11\" }\n" } else { "" });
            f("Cargo.toml", &cargo);
            match tipo {
                "biblioteca" => f("src/lib.rs", RS_LIB),
                "gtk" => f("src/main.rs", RS_GTK),
                _ => f("src/main.rs", RS_MAIN),
            }
            f(".gitignore", "/target\n");
            f("README.md", if tipo == "biblioteca" { RS_LIB_README } else { RS_README });
        }
        (Lenguaje::C, tipo) => {
            let gtk = tipo == "gtk";
            f("src/main.c", if gtk { C_GTK } else { C_MAIN });
            let make = MAKEFILE
                .replace("{{CC}}", "gcc")
                .replace("{{EXT}}", "c")
                .replace("{{STD}}", "-std=c17")
                .replace("{{GTK_CFLAGS}}", if gtk { " $(shell pkg-config --cflags gtk4)" } else { "" })
                .replace("{{GTK_LIBS}}", if gtk { "$(shell pkg-config --libs gtk4)" } else { "" });
            f("Makefile", &make);
            let mut banderas = "-std=c17\n-Wall\n-Wextra\n".to_string();
            if gtk {
                banderas.push_str(&banderas_gtk());
                banderas.push('\n');
            }
            f("compile_flags.txt", &banderas);
            f(".gitignore", "/{{ID}}\n*.o\n");
            f("README.md", C_README);
        }
        (Lenguaje::Cpp, _) => {
            f("src/main.cpp", CPP_MAIN);
            let make = MAKEFILE.replace("{{CC}}", "g++").replace("{{EXT}}", "cpp").replace("{{STD}}", "-std=c++20").replace("{{GTK_CFLAGS}}", "").replace("{{GTK_LIBS}}", "");
            f("Makefile", &make.replace("CFLAGS", "CXXFLAGS"));
            f("compile_flags.txt", "-std=c++20\n-Wall\n-Wextra\n");
            f(".gitignore", "/{{ID}}\n*.o\n");
            f("README.md", C_README);
        }
    }
    v
}

/// Crea el proyecto (en un hilo: el entorno virtual tarda unos segundos).
pub fn crear(p: &Pedido) -> Result<PathBuf, String> {
    let d = destino(&p.nombre, &p.padre)?;
    std::fs::create_dir_all(&d).map_err(|e| format!("No pude crear {}: {e}", d.display()))?;
    for (rel, texto) in archivos(p) {
        let r = d.join(&rel);
        if let Some(c) = r.parent() {
            std::fs::create_dir_all(c).map_err(|e| format!("No pude crear {}: {e}", c.display()))?;
        }
        std::fs::write(&r, texto).map_err(|e| format!("No pude escribir {rel}: {e}"))?;
    }
    let mut avisos = Vec::new();
    if p.git {
        let ok = std::process::Command::new("git").args(["init", "-q"]).current_dir(&d).status().is_ok_and(|s| s.success());
        if !ok {
            avisos.push("git init falló");
        }
    }
    if p.venv && p.lenguaje == Lenguaje::Python {
        let mut c = std::process::Command::new("python3");
        c.args(["-m", "venv"]);
        // Con GTK, el entorno ve los módulos del sistema (gi viene de Fedora).
        if p.tipo == "gtk" {
            c.arg("--system-site-packages");
        }
        let ok = c.arg(".venv").current_dir(&d).status().is_ok_and(|s| s.success());
        if !ok {
            avisos.push("no se pudo crear el entorno virtual");
        }
    }
    if avisos.is_empty() { Ok(d) } else { Err(format!("Proyecto creado en {}, pero {}.", d.display(), avisos.join(" y "))) }
}

// ── Lo último elegido, para la próxima vez ──────────────────────────────────

fn ruta_recuerdo() -> PathBuf {
    glib::user_config_dir().join("lumen").join("biacodigo-nuevo")
}

/// (lenguaje, carpeta donde se creó el último).
fn recuerdo() -> (Lenguaje, PathBuf) {
    let texto = std::fs::read_to_string(ruta_recuerdo()).unwrap_or_default();
    let mut l = texto.lines();
    let lenguaje = l.next().and_then(Lenguaje::de_id).unwrap_or(Lenguaje::Python);
    let carpeta = l.next().map(PathBuf::from).filter(|c| c.is_dir()).unwrap_or_else(|| {
        let casa = glib::home_dir();
        let p = casa.join("Proyectos");
        if p.is_dir() { p } else { casa }
    });
    (lenguaje, carpeta)
}

fn recordar(l: Lenguaje, carpeta: &Path) {
    let r = ruta_recuerdo();
    if let Some(d) = r.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let _ = std::fs::write(r, format!("{}\n{}\n", l.id(), carpeta.display()));
}

// ── La ventana ──────────────────────────────────────────────────────────────

struct Dialogo {
    ventana: gtk::Window,
    lenguaje: RefCell<Lenguaje>,
    tipos: gtk::Box,
    tipo: RefCell<&'static str>,
    nombre: gtk::Entry,
    padre: RefCell<PathBuf>,
    padre_l: gtk::Label,
    donde: gtk::Label,
    git: gtk::CheckButton,
    venv: gtk::CheckButton,
    lista: gtk::Label,
    crear: gtk::Button,
}

impl Dialogo {
    fn pedido(&self) -> Pedido {
        Pedido {
            lenguaje: *self.lenguaje.borrow(),
            tipo: *self.tipo.borrow(),
            nombre: self.nombre.text().trim().to_string(),
            padre: self.padre.borrow().clone(),
            git: self.git.is_active(),
            venv: self.venv.is_active() && *self.lenguaje.borrow() == Lenguaje::Python,
        }
    }

    /// Los tipos del lenguaje elegido, como botones de radio.
    fn pintar_tipos(self: &Rc<Self>) {
        while let Some(h) = self.tipos.first_child() {
            self.tipos.remove(&h);
        }
        let l = *self.lenguaje.borrow();
        let lista = tipos(l);
        if !lista.iter().any(|t| t.id == *self.tipo.borrow()) {
            *self.tipo.borrow_mut() = lista[0].id;
        }
        let mut grupo: Option<gtk::CheckButton> = None;
        for t in lista {
            let titulo = gtk::Label::new(Some(t.nombre));
            titulo.set_xalign(0.0);
            let desc = gtk::Label::new(Some(t.descripcion));
            desc.set_xalign(0.0);
            desc.set_wrap(true);
            desc.set_max_width_chars(48);
            desc.add_css_class("terminal-lateral-detalle");
            let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
            col.append(&titulo);
            col.append(&desc);
            let b = gtk::CheckButton::new();
            b.set_child(Some(&col));
            b.add_css_class("biacodigo-nuevo-tipo");
            if let Some(g) = &grupo {
                b.set_group(Some(g));
            } else {
                grupo = Some(b.clone());
            }
            b.set_active(t.id == *self.tipo.borrow());
            let (w, id) = (Rc::downgrade(self), t.id);
            b.connect_toggled(move |b| {
                if b.is_active()
                    && let Some(d) = w.upgrade()
                {
                    *d.tipo.borrow_mut() = id;
                    d.pintar();
                }
            });
            self.tipos.append(&b);
        }
        self.venv.set_visible(l == Lenguaje::Python);
    }

    /// Dónde se crea, si se puede, y qué archivos lleva.
    fn pintar(&self) {
        let p = self.pedido();
        self.padre_l.set_text(&crate::terminal::situacion::ruta_bonita(&p.padre.to_string_lossy()));
        match destino(&p.nombre, &p.padre) {
            Ok(d) => {
                self.donde.set_text(&format!("Se creará en {}", crate::terminal::situacion::ruta_bonita(&d.to_string_lossy())));
                self.donde.remove_css_class("terminal-bia-error");
                self.crear.set_sensitive(true);
            }
            Err(e) => {
                // Sin nombre todavía no es un error: solo falta escribirlo.
                self.donde.set_text(if p.nombre.is_empty() { "" } else { &e });
                self.donde.add_css_class("terminal-bia-error");
                self.crear.set_sensitive(false);
            }
        }
        let mut nombres: Vec<String> = archivos(&Pedido { nombre: if p.nombre.is_empty() { "proyecto".into() } else { p.nombre.clone() }, ..p.clone() }).into_iter().map(|(r, _)| r).collect();
        if p.venv {
            nombres.push(".venv/ (entorno virtual)".into());
        }
        if p.git {
            nombres.push(".git/".into());
        }
        nombres.sort();
        self.lista.set_text(&nombres.iter().map(|n| format!("  {n}")).collect::<Vec<_>>().join("\n"));
    }
}

fn rotulo(t: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(t));
    l.set_xalign(0.0);
    l.add_css_class("biacodigo-inicio-rotulo");
    l
}

impl Ventana {
    /// Ctrl+Mayús+N: la ventana de «Proyecto nuevo».
    pub(super) fn proyecto_nuevo(self: &Rc<Self>) {
        let (lenguaje, padre) = recuerdo();
        let ventana = gtk::Window::builder().transient_for(&self.win).modal(true).resizable(false).title("Proyecto nuevo").build();
        ventana.add_css_class("dialogo");
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 10);
        caja.add_css_class("dialogo-caja");
        caja.set_size_request(460, -1);
        let t = gtk::Label::new(Some("Proyecto nuevo"));
        t.add_css_class("subtitulo");
        t.set_xalign(0.0);
        caja.append(&t);

        // Lenguaje.
        caja.append(&rotulo("LENGUAJE"));
        let fila_l = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        fila_l.add_css_class("linked");
        fila_l.add_css_class("biacodigo-nuevo-lenguajes");
        caja.append(&fila_l);

        // Tipo.
        caja.append(&rotulo("TIPO"));
        let tipos_c = gtk::Box::new(gtk::Orientation::Vertical, 4);
        caja.append(&tipos_c);

        // Nombre y carpeta.
        caja.append(&rotulo("NOMBRE"));
        let nombre = gtk::Entry::new();
        nombre.add_css_class("dialogo-entrada");
        nombre.set_placeholder_text(Some("mi-programa"));
        nombre.set_activates_default(true);
        caja.append(&nombre);
        let fila_c = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let en = gtk::Label::new(Some("Dentro de"));
        en.add_css_class("tenue");
        let padre_l = gtk::Label::new(None);
        padre_l.set_xalign(0.0);
        padre_l.set_hexpand(true);
        padre_l.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
        let b_cambiar = gtk::Button::with_label("Cambiar…");
        b_cambiar.add_css_class("ajustes-boton");
        fila_c.append(&en);
        fila_c.append(&padre_l);
        fila_c.append(&b_cambiar);
        caja.append(&fila_c);
        let donde = gtk::Label::new(None);
        donde.set_xalign(0.0);
        donde.set_wrap(true);
        donde.add_css_class("terminal-lateral-detalle");
        caja.append(&donde);

        // Opciones.
        let git = gtk::CheckButton::with_label("Empezar con git (git init)");
        git.set_active(which("git"));
        git.set_sensitive(which("git"));
        let venv = gtk::CheckButton::with_label("Entorno virtual de Python (.venv)");
        venv.set_tooltip_text(Some("Para instalar paquetes con pip solo para este proyecto. Las tareas de Código de Lumen lo usan solas."));
        caja.append(&git);
        caja.append(&venv);

        // Lo que se crea.
        let lista = gtk::Label::new(None);
        lista.set_xalign(0.0);
        lista.add_css_class("biacodigo-nuevo-archivos");
        let exp = gtk::Expander::new(Some("Archivos que se crean"));
        exp.set_child(Some(&lista));
        caja.append(&exp);

        let botones = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        botones.set_halign(gtk::Align::End);
        botones.set_margin_top(6);
        let cancelar = gtk::Button::with_label("Cancelar");
        cancelar.add_css_class("ajustes-boton");
        let b_crear = gtk::Button::with_label("Crear proyecto");
        b_crear.add_css_class("ajustes-boton");
        b_crear.add_css_class("destacado");
        botones.append(&cancelar);
        botones.append(&b_crear);
        caja.append(&botones);
        ventana.set_child(Some(&caja));
        ventana.set_default_widget(Some(&b_crear));

        let d = Rc::new(Dialogo {
            ventana: ventana.clone(),
            lenguaje: RefCell::new(lenguaje),
            tipos: tipos_c,
            tipo: RefCell::new("programa"),
            nombre,
            padre: RefCell::new(padre),
            padre_l,
            donde,
            git,
            venv,
            lista,
            crear: b_crear.clone(),
        });

        let mut primero: Option<gtk::ToggleButton> = None;
        for l in LENGUAJES {
            let b = gtk::ToggleButton::with_label(l.nombre());
            b.add_css_class("ajustes-boton");
            if let Some(g) = &primero {
                b.set_group(Some(g));
            } else {
                primero = Some(b.clone());
            }
            b.set_active(l == lenguaje);
            let w = Rc::downgrade(&d);
            b.connect_toggled(move |b| {
                if b.is_active()
                    && let Some(d) = w.upgrade()
                {
                    *d.lenguaje.borrow_mut() = l;
                    d.pintar_tipos();
                    d.pintar();
                }
            });
            fila_l.append(&b);
        }
        d.pintar_tipos();
        d.pintar();

        for c in [&d.git, &d.venv] {
            let w = Rc::downgrade(&d);
            c.connect_toggled(move |_| {
                if let Some(d) = w.upgrade() {
                    d.pintar();
                }
            });
        }
        let w = Rc::downgrade(&d);
        d.nombre.connect_changed(move |_| {
            if let Some(d) = w.upgrade() {
                d.pintar();
            }
        });
        let w = Rc::downgrade(&d);
        b_cambiar.connect_clicked(move |_| {
            let Some(d) = w.upgrade() else { return };
            let dialogo = gtk::FileDialog::builder().title("¿Dónde se crea el proyecto?").modal(true).build();
            dialogo.set_initial_folder(Some(&gio::File::for_path(&*d.padre.borrow())));
            glib::spawn_future_local(async move {
                if let Ok(f) = dialogo.select_folder_future(Some(&d.ventana)).await
                    && let Some(r) = f.path()
                {
                    *d.padre.borrow_mut() = r;
                    d.pintar();
                }
            });
        });
        let vv = ventana.clone();
        cancelar.connect_clicked(move |_| vv.close());
        let teclas = gtk::EventControllerKey::new();
        let vv = ventana.clone();
        teclas.connect_key_pressed(move |_, tecla, _, _| {
            if tecla == gdk::Key::Escape {
                vv.close();
                return glib::Propagation::Stop;
            }
            glib::Propagation::Proceed
        });
        ventana.add_controller(teclas);

        let w = Rc::downgrade(self);
        let dd = d.clone();
        b_crear.connect_clicked(move |b| {
            let Some(v) = w.upgrade() else { return };
            let p = dd.pedido();
            if destino(&p.nombre, &p.padre).is_err() {
                return;
            }
            b.set_sensitive(false);
            b.set_label(if p.venv { "Creando (con el entorno virtual)…" } else { "Creando…" });
            recordar(p.lenguaje, &p.padre);
            let dd = dd.clone();
            glib::spawn_future_local(async move {
                let p2 = p.clone();
                let r = gio::spawn_blocking(move || crear(&p2)).await.unwrap_or_else(|_| Err("Algo falló al crear el proyecto.".into()));
                dd.ventana.close();
                let dir = match r {
                    Ok(d) => d,
                    Err(e) => {
                        // Puede que se haya creado a medias: si existe, se abre igual.
                        let _ = crate::dialogo::preguntar(&v.win, "Proyecto nuevo", &e, &[("Vale", Tono::Destacado)], None).await;
                        match destino(&p.nombre, &p.padre) {
                            Err(_) if p.padre.join(p.nombre.trim()).is_dir() => p.padre.join(p.nombre.trim()),
                            _ => return,
                        }
                    }
                };
                v.abrir_proyecto_nuevo(&dir, &p);
            });
        });
        ventana.present();
        d.nombre.grab_focus();
    }

    /// Abre el proyecto recién creado (aquí si la ventana está libre) con su
    /// archivo principal delante.
    fn abrir_proyecto_nuevo(self: &Rc<Self>, dir: &Path, p: &Pedido) {
        let v = match (self.raiz().is_none(), self.win.application()) {
            (true, _) | (false, None) => {
                self.abrir_proyecto(dir);
                self.clone()
            }
            (false, Some(app)) => {
                let v = super::ventana_de(&app, dir, false);
                v.win.present();
                v
            }
        };
        v.abrir(dir.join(principal(p)), None);
        let consejo = match (p.lenguaje, p.tipo) {
            (Lenguaje::Rust, "gtk") => "Proyecto creado. F5 o Ctrl+Mayús+B → «Ejecutar» (la primera vez compila GTK: tarda un par de minutos).",
            (Lenguaje::Rust, "biblioteca") => "Proyecto creado. Ctrl+Mayús+B → «Probar» para pasar las pruebas.",
            (Lenguaje::C | Lenguaje::Cpp, _) => "Proyecto creado. Ctrl+Mayús+B → «make run» para compilar y ejecutar.",
            _ => "Proyecto creado. Ctrl+Mayús+B para ejecutarlo o probarlo.",
        };
        v.avisar(consejo);
    }
}

fn which(programa: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(programa).is_file()))
}

// ── Los textos de las plantillas ────────────────────────────────────────────

const PY_GITIGNORE: &str = "__pycache__/\n*.pyc\n.venv/\n.pytest_cache/\n*.egg-info/\ndist/\nbuild/\n";

const PY_MAIN: &str = r#"#!/usr/bin/env python3
"""{{NOMBRE}}: tu programa en Python.

Ejecutar: F5 o Ctrl+Mayús+B → «Ejecutar main.py».
Probar:   Ctrl+Mayús+B → «Probar».
"""

def saludo(nombre: str) -> str:
    return f"¡Hola, {nombre}!"

def main() -> None:
    print(saludo("mundo"))

if __name__ == "__main__":
    main()
"#;

const PY_TEST: &str = r#"import unittest

from main import saludo

class PruebaSaludo(unittest.TestCase):
    def test_saluda(self):
        self.assertEqual(saludo("Lumen"), "¡Hola, Lumen!")

if __name__ == "__main__":
    unittest.main()
"#;

const PY_README: &str = r#"# {{NOMBRE}}

Programa de terminal en Python.

- Ejecutar: `{{PY}} main.py` (en Código de Lumen: F5 o Ctrl+Mayús+B).
- Probar: `{{PY}} -m unittest discover -s tests -v`.
"#;

const PY_PYPROJECT: &str = r#"[project]
name = "{{ID}}"
version = "0.1.0"
description = "{{NOMBRE}}"
requires-python = ">=3.10"
dependencies = []

[project.scripts]
{{CRATE}} = "{{ID}}.__main__:main"

[build-system]
requires = ["setuptools>=61"]
build-backend = "setuptools.build_meta"

[tool.setuptools]
packages = ["{{ID}}"]
"#;

const PY_PAQUETE_INIT: &str = r#""""{{NOMBRE}}."""

__version__ = "0.1.0"

def saludo(nombre: str) -> str:
    return f"¡Hola, {nombre}!"
"#;

const PY_PAQUETE_MAIN: &str = r#""""Punto de entrada: python3 -m {{ID}}"""

import argparse

from . import __version__, saludo

def main() -> None:
    args = argparse.ArgumentParser(prog="{{ID}}", description="{{NOMBRE}}")
    args.add_argument("nombre", nargs="?", default="mundo", help="a quién saludar")
    args.add_argument("--version", action="version", version=__version__)
    a = args.parse_args()
    print(saludo(a.nombre))

if __name__ == "__main__":
    main()
"#;

const PY_PAQUETE_TEST: &str = r#"import unittest

from {{ID}} import saludo

class PruebaSaludo(unittest.TestCase):
    def test_saluda(self):
        self.assertEqual(saludo("Lumen"), "¡Hola, Lumen!")

if __name__ == "__main__":
    unittest.main()
"#;

const PY_PAQUETE_TAREAS: &str = r#"# Tareas propias de este proyecto para Código de Lumen (Ctrl+Mayús+B).
# Cada una: [nombre] y debajo la orden. Huecos: {{nombre:valor de siempre}}.

[Ejecutar]
{{PY}} -m {{ID}}

[Ejecutar con un nombre]
{{PY}} -m {{ID}} {{nombre:Lumen}}
"#;

const PY_PAQUETE_README: &str = r#"# {{NOMBRE}}

Paquete de Python.

- Ejecutar: `{{PY}} -m {{ID}}` (en Código de Lumen: Ctrl+Mayús+B → «Ejecutar»).
- Probar: `{{PY}} -m unittest discover -s tests -v`.
- Instalarlo para tu usuario: `pip install --user .` (luego, la orden `{{CRATE}}`).
"#;

const PY_GTK: &str = r#"#!/usr/bin/env python3
"""{{NOMBRE}}: un programa con ventana (GTK 4).

Ejecutar: F5 o Ctrl+Mayús+B → «Ejecutar main.py».
Guía de GTK con Python: https://pygobject.gnome.org/
"""

import sys

import gi

gi.require_version("Gtk", "4.0")
from gi.repository import Gtk  # noqa: E402

class Ventana(Gtk.ApplicationWindow):
    def __init__(self, app):
        super().__init__(application=app, title="{{NOMBRE}}")
        self.set_default_size(360, 220)
        self.veces = 0

        self.etiqueta = Gtk.Label(label="Aún no has pulsado el botón.")
        boton = Gtk.Button(label="Púlsame")
        boton.connect("clicked", self.al_pulsar)

        caja = Gtk.Box(orientation=Gtk.Orientation.VERTICAL, spacing=12)
        caja.set_valign(Gtk.Align.CENTER)
        caja.set_halign(Gtk.Align.CENTER)
        caja.append(self.etiqueta)
        caja.append(boton)
        self.set_child(caja)

    def al_pulsar(self, _boton):
        self.veces += 1
        self.etiqueta.set_text(f"Has pulsado {self.veces} veces.")

def al_activar(app):
    Ventana(app).present()

def main():
    app = Gtk.Application(application_id="{{APPID}}")
    app.connect("activate", al_activar)
    return app.run(sys.argv)

if __name__ == "__main__":
    sys.exit(main())
"#;

const PY_GTK_README: &str = r#"# {{NOMBRE}}

Programa con ventana, en Python y GTK 4.

- Ejecutar: `{{PY}} main.py` (en Código de Lumen: F5 o Ctrl+Mayús+B).
- Hace falta `python3-gobject` (viene con Fedora).
"#;

const RS_CARGO: &str = r#"[package]
name = "{{CRATE}}"
version = "0.1.0"
edition = "{{EDICION}}"

[dependencies]
{{DEPS}}"#;

const RS_MAIN: &str = r#"//! {{NOMBRE}}: tu programa en Rust.
//!
//! Ejecutar: F5 o Ctrl+Mayús+B → «Ejecutar» (cargo run).
//! Probar:   Ctrl+Mayús+B → «Probar» (cargo test).

fn saludo(nombre: &str) -> String {
    format!("¡Hola, {nombre}!")
}

fn main() {
    println!("{}", saludo("mundo"));
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn saluda() {
        assert_eq!(saludo("Lumen"), "¡Hola, Lumen!");
    }
}
"#;

const RS_LIB: &str = r#"//! {{NOMBRE}}: una biblioteca en Rust.
//!
//! Probar: Ctrl+Mayús+B → «Probar» (cargo test).

/// Suma dos números.
///
/// ```
/// assert_eq!({{ID}}::sumar(2, 3), 5);
/// ```
pub fn sumar(a: i64, b: i64) -> i64 {
    a + b
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn suma() {
        assert_eq!(sumar(2, 2), 4);
        assert_eq!(sumar(-1, 1), 0);
    }
}
"#;

const RS_GTK: &str = r#"//! {{NOMBRE}}: un programa con ventana (GTK 4), como los de Lumen.
//!
//! Ejecutar: F5 o Ctrl+Mayús+B → «Ejecutar» (cargo run).
//! Guía de gtk4-rs: https://gtk-rs.org/gtk4-rs/stable/latest/book/

use gtk::glib;
use gtk::prelude::*;
use std::cell::Cell;
use std::rc::Rc;

const ID: &str = "{{APPID}}";

fn main() -> glib::ExitCode {
    let app = gtk::Application::builder().application_id(ID).build();
    app.connect_activate(construir);
    app.run()
}

fn construir(app: &gtk::Application) {
    let veces = Rc::new(Cell::new(0));
    let etiqueta = gtk::Label::new(Some("Aún no has pulsado el botón."));
    let boton = gtk::Button::with_label("Púlsame");
    boton.connect_clicked({
        let etiqueta = etiqueta.clone();
        move |_| {
            veces.set(veces.get() + 1);
            etiqueta.set_text(&format!("Has pulsado {} veces.", veces.get()));
        }
    });

    let caja = gtk::Box::new(gtk::Orientation::Vertical, 12);
    caja.set_valign(gtk::Align::Center);
    caja.set_halign(gtk::Align::Center);
    caja.append(&etiqueta);
    caja.append(&boton);

    let ventana = gtk::ApplicationWindow::builder()
        .application(app)
        .title("{{NOMBRE}}")
        .default_width(360)
        .default_height(220)
        .child(&caja)
        .build();
    ventana.present();
}
"#;

const RS_README: &str = r#"# {{NOMBRE}}

Programa en Rust.

- Ejecutar: `cargo run` (en Código de Lumen: F5 o Ctrl+Mayús+B).
- Probar: `cargo test`.
- Versión optimizada: `cargo build --release` → `target/release/{{CRATE}}`.
"#;

const RS_LIB_README: &str = r#"# {{NOMBRE}}

Biblioteca en Rust.

- Probar: `cargo test` (en Código de Lumen: Ctrl+Mayús+B → «Probar»).
- Usarla desde otro proyecto: en su Cargo.toml, `{{CRATE}} = { path = "../{{NOMBRE}}" }`.
"#;

const MAKEFILE: &str = "# Compilar: make · Ejecutar: make run · Limpiar: make clean
PROGRAMA := {{ID}}
CC := {{CC}}
CFLAGS := {{STD}} -Wall -Wextra -g{{GTK_CFLAGS}}
LDLIBS := {{GTK_LIBS}}
FUENTES := $(wildcard src/*.{{EXT}})

.PHONY: all run clean

all: $(PROGRAMA)

$(PROGRAMA): $(FUENTES) $(wildcard src/*.h)
\t$(CC) $(CFLAGS) -o $@ $(FUENTES) $(LDLIBS)

run: $(PROGRAMA)
\t./$(PROGRAMA)

clean:
\trm -f $(PROGRAMA)
";

const C_MAIN: &str = r#"/* {{NOMBRE}}: tu programa en C.
 *
 * Compilar y ejecutar: Ctrl+Mayús+B → «make run».
 */
#include <stdio.h>

static void saludar(const char *nombre)
{
    printf("¡Hola, %s!\n", nombre);
}

int main(int argc, char **argv)
{
    saludar(argc > 1 ? argv[1] : "mundo");
    return 0;
}
"#;

const C_GTK: &str = r#"/* {{NOMBRE}}: un programa con ventana (GTK 4) en C.
 *
 * Compilar y ejecutar: Ctrl+Mayús+B → «make run».
 * Guía de GTK: https://docs.gtk.org/gtk4/getting_started.html
 */
#include <gtk/gtk.h>

static int veces = 0;

static void al_pulsar(GtkButton *boton, gpointer datos)
{
    (void)boton;
    GtkLabel *etiqueta = GTK_LABEL(datos);
    char texto[64];
    veces++;
    g_snprintf(texto, sizeof texto, "Has pulsado %d veces.", veces);
    gtk_label_set_text(etiqueta, texto);
}

static void al_activar(GtkApplication *app, gpointer datos)
{
    (void)datos;
    GtkWidget *ventana = gtk_application_window_new(app);
    gtk_window_set_title(GTK_WINDOW(ventana), "{{NOMBRE}}");
    gtk_window_set_default_size(GTK_WINDOW(ventana), 360, 220);

    GtkWidget *caja = gtk_box_new(GTK_ORIENTATION_VERTICAL, 12);
    gtk_widget_set_valign(caja, GTK_ALIGN_CENTER);
    gtk_widget_set_halign(caja, GTK_ALIGN_CENTER);
    GtkWidget *etiqueta = gtk_label_new("Aún no has pulsado el botón.");
    GtkWidget *boton = gtk_button_new_with_label("Púlsame");
    g_signal_connect(boton, "clicked", G_CALLBACK(al_pulsar), etiqueta);
    gtk_box_append(GTK_BOX(caja), etiqueta);
    gtk_box_append(GTK_BOX(caja), boton);

    gtk_window_set_child(GTK_WINDOW(ventana), caja);
    gtk_window_present(GTK_WINDOW(ventana));
}

int main(int argc, char **argv)
{
    GtkApplication *app = gtk_application_new("{{APPID}}", G_APPLICATION_DEFAULT_FLAGS);
    g_signal_connect(app, "activate", G_CALLBACK(al_activar), NULL);
    int estado = g_application_run(G_APPLICATION(app), argc, argv);
    g_object_unref(app);
    return estado;
}
"#;

const CPP_MAIN: &str = r#"// {{NOMBRE}}: tu programa en C++.
//
// Compilar y ejecutar: Ctrl+Mayús+B → «make run».
#include <iostream>
#include <string>

static std::string saludo(const std::string &nombre)
{
    return "¡Hola, " + nombre + "!";
}

int main(int argc, char **argv)
{
    std::cout << saludo(argc > 1 ? argv[1] : "mundo") << '\n';
    return 0;
}
"#;

const C_README: &str = r#"# {{NOMBRE}}

- Compilar: `make` · Ejecutar: `make run` · Limpiar: `make clean`
  (en Código de Lumen: Ctrl+Mayús+B).
- `compile_flags.txt` le dice a clangd cómo se compila (para los errores y el autocompletado).
"#;

#[cfg(test)]
mod pruebas {
    use super::*;

    fn pedido(l: Lenguaje, tipo: &'static str, padre: &Path) -> Pedido {
        Pedido { lenguaje: l, tipo, nombre: "Mi Prueba 2".into(), padre: padre.to_path_buf(), git: false, venv: false }
    }

    #[test]
    fn nombres() {
        assert_eq!(identificador("Mi Juego 2"), "mi_juego_2");
        assert_eq!(identificador("3 en raya"), "p_3_en_raya");
        assert_eq!(identificador("año"), "ano");
        assert_eq!(identificador("¿?"), "proyecto");
        assert_eq!(nombre_crate("Mi Juego"), "mi-juego");
        assert_eq!(camello("mi_juego_2"), "MiJuego2");
        let d = std::env::temp_dir();
        assert!(destino("", &d).is_err());
        assert!(destino("a/b", &d).is_err());
        assert!(destino(".oculto", &d).is_err());
        assert!(destino("x", Path::new("/no/existe")).is_err());
    }

    #[test]
    fn todas_las_plantillas() {
        let d = std::env::temp_dir().join(format!("lumen-nuevo-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        for l in LENGUAJES {
            for t in tipos(l) {
                let p = pedido(l, t.id, &d);
                let a = archivos(&p);
                let rutas: Vec<&str> = a.iter().map(|(r, _)| r.as_str()).collect();
                assert!(rutas.contains(&principal(&p).as_str()), "{l:?} {}: {rutas:?}", t.id);
                assert!(rutas.contains(&"README.md") && rutas.contains(&".gitignore"));
                for (r, texto) in &a {
                    // Ningún hueco sin rellenar (los de .lumen/tareas son de verdad).
                    if !r.starts_with(".lumen") {
                        assert!(!texto.contains("{{"), "{r}: {texto}");
                    }
                }
            }
        }
        // Crear de verdad uno y no poder crearlo otra vez.
        let p = pedido(Lenguaje::Python, "paquete", &d);
        let dir = crear(&p).unwrap();
        assert!(dir.join("mi_prueba_2/__main__.py").is_file());
        let tareas = std::fs::read_to_string(dir.join(".lumen/tareas")).unwrap();
        assert!(tareas.contains("python3 -m mi_prueba_2"), "{tareas}");
        assert!(crear(&p).is_err());
        // Las tareas que salen solas.
        let t = super::super::tareas::del_proyecto(&dir);
        assert!(t.iter().any(|t| t.orden == "python3 -m mi_prueba_2"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn makefile_con_tabuladores_y_objetivos() {
        let p = pedido(Lenguaje::C, "programa", Path::new("/tmp"));
        let make = archivos(&p).into_iter().find(|(r, _)| r == "Makefile").unwrap().1;
        assert!(make.contains("\n\t$(CC) $(CFLAGS) -o $@"));
        assert!(make.contains("PROGRAMA := mi_prueba_2"));
        let p = pedido(Lenguaje::Cpp, "programa", Path::new("/tmp"));
        let make = archivos(&p).into_iter().find(|(r, _)| r == "Makefile").unwrap().1;
        assert!(make.contains("CC := g++") && make.contains("CXXFLAGS :=") && make.contains("$(wildcard src/*.cpp)"));
    }
}

/// Crea todas las plantillas en `$LUMEN_PLANTILLAS` para probarlas a mano:
/// `LUMEN_PLANTILLAS=/tmp/x cargo test crear_todas -- --ignored`.
#[cfg(test)]
#[test]
#[ignore]
fn crear_todas() {
    let Ok(d) = std::env::var("LUMEN_PLANTILLAS") else { return };
    let d = PathBuf::from(d);
    std::fs::create_dir_all(&d).unwrap();
    for l in LENGUAJES {
        for t in tipos(l) {
            let p = Pedido { lenguaje: l, tipo: t.id, nombre: format!("{} {}", l.id(), t.id), padre: d.clone(), git: true, venv: l == Lenguaje::Python && t.id == "gtk" };
            println!("{:?}", crear(&p));
        }
    }
}
