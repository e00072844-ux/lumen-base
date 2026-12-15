//! Problemas: los errores y avisos que escribe una orden (cargo, rustc,
//! gcc/clang, pytest, tracebacks de Python, pánicos de Rust), sacados del
//! texto de su salida, con su archivo y su línea. Se ven en la pestaña
//! «Problemas» del panel de abajo y en el margen del editor.

use gtk::prelude::*;
use gtk::{glib, pango};
use regex::Regex;
use std::cell::RefCell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Nivel {
    Error,
    Aviso,
    Nota,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Problema {
    pub nivel: Nivel,
    pub mensaje: String,
    pub ruta: PathBuf,
    /// Desde 1.
    pub linea: i32,
    pub columna: i32,
    /// Se refiere al archivo tal como está en disco (la salida de una orden,
    /// `cargo check`), no a lo que hay en la pestaña: si la pestaña tiene
    /// cambios sin guardar, la línea se traslada al marcarla.
    pub en_disco: bool,
}

fn nivel_de(t: &str) -> Nivel {
    match t.to_ascii_lowercase().as_str() {
        "error" | "fatal error" => Nivel::Error,
        "warning" => Nivel::Aviso,
        _ => Nivel::Nota,
    }
}

/// Programas cuya salida manda: al terminar, sus problemas sustituyen a los
/// de antes (aunque no haya ninguno: «sin problemas»).
pub fn es_de_compilar(orden: &str) -> bool {
    let primera = orden.split_whitespace().find(|p| !p.contains('=')).unwrap_or("");
    let nombre = primera.rsplit('/').next().unwrap_or(primera);
    matches!(
        nombre,
        "cargo" | "rustc" | "make" | "gcc" | "g++" | "cc" | "clang" | "clang++" | "pytest" | "python" | "python3"
            | "npm" | "npx" | "tsc" | "go" | "meson" | "ninja" | "cmake" | "javac" | "gradle" | "mvn"
    )
}

/// Saca los problemas del texto de una salida. Las rutas relativas, desde
/// `carpeta`; solo los de archivos que existen.
pub fn leer(salida: &str, carpeta: &Path) -> Vec<Problema> {
    static CABECERA_RUST: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(error|warning)(?:\[\w+\])?: (.+)$").unwrap());
    static FLECHA_RUST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*--> (.+?):(\d+):(\d+)\s*$").unwrap());
    static GCC: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^(.+?):(\d+):(\d+): (error|warning|fatal error|note): (.+)$").unwrap());
    static PANICO: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"^thread '.*' panicked at (.+?):(\d+):(\d+):?\s*(.*)$").unwrap());
    static PY_FRAME: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"^\s*File "([^"]+)", line (\d+)"#).unwrap());
    static PY_EXC: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^([A-Za-z_][\w.]*(?:Error|Exception|Warning|Exit|Interrupt)\b.*)$").unwrap());
    static PYTEST: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^(.+?\.py):(\d+): (\w+(?:Error|Exception)\w*)$").unwrap());
    static PYTEST_FALLO: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^FAILED (.+?\.py)::(\S+)(?: - (.+))?$").unwrap());

    let resolver = |ruta: &str| -> Option<PathBuf> {
        let r = PathBuf::from(ruta.trim());
        let r = if r.is_absolute() { r } else { carpeta.join(r) };
        r.is_file().then_some(r)
    };
    let lineas: Vec<&str> = salida.lines().collect();
    let mut v: Vec<Problema> = Vec::new();
    let mut i = 0;
    // El último frame de Python visto (para el traceback que está por acabar).
    let mut frame: Option<(PathBuf, i32)> = None;
    while i < lineas.len() {
        let l = lineas[i].trim_end();
        if let Some(c) = CABECERA_RUST.captures(l) {
            // La flecha con el sitio viene en las líneas de después.
            // (sin pasar a otro mensaje: «error: could not compile» no tiene).
            let sitio = lineas[i + 1..]
                .iter()
                .take(4)
                .take_while(|x| !x.trim().is_empty() && !CABECERA_RUST.is_match(x))
                .find_map(|x| FLECHA_RUST.captures(x));
            if let Some(s) = sitio
                && let Some(r) = resolver(&s[1])
            {
                v.push(Problema {
                    nivel: nivel_de(&c[1]),
                    mensaje: c[2].to_string(),
                    ruta: r,
                    linea: s[2].parse().unwrap_or(1),
                    columna: s[3].parse().unwrap_or(1),
                    en_disco: true,
                });
            }
        } else if let Some(c) = GCC.captures(l) {
            if let Some(r) = resolver(&c[1]) {
                v.push(Problema {
                    nivel: nivel_de(&c[4]),
                    mensaje: c[5].to_string(),
                    ruta: r,
                    linea: c[2].parse().unwrap_or(1),
                    columna: c[3].parse().unwrap_or(1),
                    en_disco: true,
                });
            }
        } else if let Some(c) = PANICO.captures(l) {
            if let Some(r) = resolver(&c[1]) {
                // El mensaje va detrás o en la línea siguiente (Rust ≥ 1.73).
                let mensaje = if c[4].trim().is_empty() { lineas.get(i + 1).map(|x| x.trim()).unwrap_or("") } else { c[4].trim() };
                v.push(Problema {
                    nivel: Nivel::Error,
                    mensaje: format!("pánico: {mensaje}"),
                    ruta: r,
                    linea: c[2].parse().unwrap_or(1),
                    columna: c[3].parse().unwrap_or(1),
                    en_disco: true,
                });
            }
        } else if let Some(c) = PY_FRAME.captures(l) {
            // Solo cuentan los frames del proyecto (no los de la biblioteca).
            if let Some(r) = resolver(&c[1]).filter(|r| r.starts_with(carpeta)) {
                frame = Some((r, c[2].parse().unwrap_or(1)));
            }
        } else if let Some(c) = PYTEST.captures(l) {
            if let Some(r) = resolver(&c[1]) {
                v.push(Problema { nivel: Nivel::Error, mensaje: c[3].to_string(), ruta: r, linea: c[2].parse().unwrap_or(1), columna: 1, en_disco: true });
            }
        } else if let Some(c) = PYTEST_FALLO.captures(l) {
            if let Some(r) = resolver(&c[1]) {
                let msg = c.get(3).map_or_else(|| format!("falla {}", &c[2]), |m| format!("{}: {}", &c[2], m.as_str()));
                // Sin línea: la del test, buscándola en el archivo.
                let nombre = c[2].rsplit("::").next().unwrap_or(&c[2]).split('[').next().unwrap_or("").to_string();
                let linea = linea_de_def(&r, &nombre).unwrap_or(1);
                v.push(Problema { nivel: Nivel::Error, mensaje: msg, ruta: r, linea, columna: 1, en_disco: true });
            }
        } else if !l.starts_with(' ')
            && let Some(c) = PY_EXC.captures(l)
            && let Some((r, n)) = frame.take()
        {
            v.push(Problema { nivel: Nivel::Error, mensaje: c[1].to_string(), ruta: r, linea: n, columna: 1, en_disco: true });
        }
        i += 1;
    }
    // Sin repetidos (cargo repite avisos entre bin y test, pytest dice el
    // mismo fallo dos veces), errores primero, luego por archivo y línea.
    let mut vistos = std::collections::HashSet::new();
    v.retain(|p| vistos.insert((p.ruta.clone(), p.linea, p.columna, p.mensaje.clone())));
    v.sort_by(|a, b| a.nivel.cmp(&b.nivel).then(a.ruta.cmp(&b.ruta)).then(a.linea.cmp(&b.linea)));
    v
}

/// La línea de `def nombre` (o `fn nombre`) en un archivo.
fn linea_de_def(ruta: &Path, nombre: &str) -> Option<i32> {
    if nombre.is_empty() {
        return None;
    }
    let texto = std::fs::read_to_string(ruta).ok()?;
    texto
        .lines()
        .position(|l| {
            let t = l.trim_start();
            t.starts_with(&format!("def {nombre}(")) || t.starts_with(&format!("async def {nombre}(")) || t.starts_with(&format!("fn {nombre}("))
        })
        .map(|i| i as i32 + 1)
}

pub fn icono(n: Nivel) -> &'static str {
    match n {
        Nivel::Error => "dialog-error-symbolic",
        Nivel::Aviso => "dialog-warning-symbolic",
        Nivel::Nota => "dialog-information-symbolic",
    }
}

/// «2 errores, 1 aviso».
pub fn resumen(v: &[Problema]) -> String {
    let e = v.iter().filter(|p| p.nivel == Nivel::Error).count();
    let a = v.iter().filter(|p| p.nivel == Nivel::Aviso).count();
    match (e, a) {
        (0, 0) => "Sin problemas".into(),
        (e, 0) => super::buscar::plural(e, "error", "errores"),
        (0, a) => super::buscar::plural(a, "aviso", "avisos"),
        (e, a) => format!("{}, {}", super::buscar::plural(e, "error", "errores"), super::buscar::plural(a, "aviso", "avisos")),
    }
}

// ── La pestaña «Problemas» ──────────────────────────────────────────────────

pub struct PanelProblemas {
    pub raiz: gtk::Box,
    lista: gtk::ListBox,
    vacio: gtk::Label,
    origen: gtk::Label,
    /// Todos (los de la última orden y los del analizador, sin repetir):
    /// los de la lista, los del margen y los de F8.
    pub problemas: RefCell<Vec<Problema>>,
    /// Los de la salida de la última orden: (problemas, orden, código).
    de_orden: RefCell<(Vec<Problema>, String, Option<i32>)>,
    /// Los del servidor del lenguaje (rust-analyzer, pylsp…).
    analizador: RefCell<Vec<Problema>>,
    /// Ir a un problema.
    pub ir: RefCell<Option<Rc<dyn Fn(&Problema)>>>,
    raiz_proyecto: RefCell<PathBuf>,
}

impl PanelProblemas {
    pub fn nuevo() -> Rc<Self> {
        let lista = gtk::ListBox::new();
        lista.add_css_class("terminal-lateral-lista");
        lista.add_css_class("biacodigo-problemas");
        lista.set_activate_on_single_click(true);
        let vacio = gtk::Label::new(Some("Aún no hay problemas: compila o pasa las pruebas (Ctrl+Mayús+B)."));
        vacio.add_css_class("terminal-lateral-detalle");
        vacio.set_margin_top(10);
        let origen = gtk::Label::new(None);
        origen.set_xalign(0.0);
        origen.set_ellipsize(pango::EllipsizeMode::End);
        origen.add_css_class("terminal-lateral-detalle");
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&lista)
            .build();
        origen.set_hexpand(true);
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        fila.append(&origen);
        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 4);
        raiz.add_css_class("biacodigo-problemas-caja");
        raiz.append(&fila);
        raiz.append(&vacio);
        raiz.append(&rollo);
        let p = Rc::new(Self {
            raiz,
            lista,
            vacio,
            origen,
            problemas: RefCell::default(),
            de_orden: RefCell::default(),
            analizador: RefCell::default(),
            ir: RefCell::new(None),
            raiz_proyecto: RefCell::default(),
        });
        p.lista.connect_row_activated({
            let w = Rc::downgrade(&p);
            move |_, fila| {
                let Some(p) = w.upgrade() else { return };
                let x = p.problemas.borrow().get(fila.index().max(0) as usize).cloned();
                let ir = p.ir.borrow().clone();
                if let (Some(x), Some(ir)) = (x, ir) {
                    ir(&x);
                }
            }
        });
        p
    }

    pub fn poner_raiz(&self, r: &Path) {
        *self.raiz_proyecto.borrow_mut() = r.to_path_buf();
    }

    /// Pone los problemas que salieron de `orden` (con su código de salida).
    pub fn poner(&self, v: Vec<Problema>, orden: &str, codigo: Option<i32>) {
        *self.de_orden.borrow_mut() = (v, orden.to_string(), codigo);
        self.pintar();
    }

    /// Pone los del analizador (todos los archivos).
    pub fn poner_analizador(&self, v: Vec<Problema>) {
        if *self.analizador.borrow() == v {
            return;
        }
        *self.analizador.borrow_mut() = v;
        self.pintar();
    }

    pub fn analizador(&self) -> Vec<Problema> {
        self.analizador.borrow().clone()
    }

    fn pintar(&self) {
        self.lista.remove_all();
        let raiz = self.raiz_proyecto.borrow().clone();
        let (de_orden, orden, codigo) = self.de_orden.borrow().clone();
        let analizador = self.analizador.borrow().clone();
        // Juntos y sin repetir (cargo y rust-analyzer suelen decir lo mismo).
        let mut v = de_orden.clone();
        for a in &analizador {
            if !v.iter().any(|x| x.ruta == a.ruta && x.linea == a.linea && x.mensaje.lines().next() == a.mensaje.lines().next()) {
                v.push(a.clone());
            }
        }
        v.sort_by(|a, b| a.nivel.cmp(&b.nivel).then(a.ruta.cmp(&b.ruta)).then(a.linea.cmp(&b.linea)));
        for x in &v {
            let fila = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let ic = gtk::Image::from_icon_name(icono(x.nivel));
            ic.add_css_class(match x.nivel {
                Nivel::Error => "biacodigo-error",
                Nivel::Aviso => "biacodigo-aviso",
                Nivel::Nota => "terminal-lateral-icono",
            });
            let m = gtk::Label::new(Some(x.mensaje.lines().next().unwrap_or("")));
            m.set_xalign(0.0);
            m.set_hexpand(true);
            m.set_ellipsize(pango::EllipsizeMode::End);
            m.set_tooltip_text(Some(&x.mensaje));
            let rel = super::proyecto::relativa(&raiz, &x.ruta);
            let d = gtk::Label::new(Some(&format!("{rel}:{}:{}", x.linea, x.columna)));
            d.add_css_class("terminal-lateral-detalle");
            d.set_ellipsize(pango::EllipsizeMode::Start);
            d.set_max_width_chars(40);
            fila.append(&ic);
            fila.append(&m);
            fila.append(&d);
            self.lista.append(&fila);
        }
        let mut partes = Vec::new();
        if !orden.is_empty() {
            let codigo = match codigo {
                Some(0) => "terminó bien".to_string(),
                Some(c) => format!("terminó con código {c}"),
                None => "terminó".to_string(),
            };
            partes.push(format!("«{}» {codigo}: {}", orden.lines().next().unwrap_or(&orden), resumen(&de_orden).to_lowercase()));
        }
        if !analizador.is_empty() {
            partes.push(format!("al escribir: {}", resumen(&analizador)));
        }
        self.origen.set_text(&partes.join(" · "));
        self.vacio.set_visible(v.is_empty());
        let hubo = !orden.is_empty();
        self.vacio.set_text(if hubo { "Nada que señalar." } else { "Aún no hay problemas: compila o pasa las pruebas (Ctrl+Mayús+B)." });
        *self.problemas.borrow_mut() = v;
    }

    /// Marca la fila del problema `i` (F8) y la enseña, sin quitarle el foco al editor.
    pub fn marcar(&self, i: usize) {
        let Some(f) = self.lista.row_at_index(i as i32) else { return };
        self.lista.select_row(Some(&f));
        let lista = self.lista.clone();
        glib::idle_add_local_once(move || {
            if let Some(adj) = lista.adjustment()
                && let Some(b) = f.compute_bounds(&lista)
            {
                let (y, h) = (b.y() as f64, b.height() as f64);
                if y < adj.value() {
                    adj.set_value(y);
                } else if y + h > adj.value() + adj.page_size() {
                    adj.set_value(y + h - adj.page_size());
                }
            }
        });
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn carpeta() -> PathBuf {
        // Una por prueba: corren a la vez y se pisaban (una vaciaba test_a.py mientras otra lo leía).
        static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!("lumen-problemas-{}-{n}", std::process::id()));
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::create_dir_all(d.join("tests")).unwrap();
        for f in ["src/main.rs", "src/lib.c", "app.py", "tests/test_a.py"] {
            std::fs::write(d.join(f), "").unwrap();
        }
        std::fs::write(d.join("tests/test_a.py"), "import x\n\ndef test_suma():\n    assert 1 == 2\n").unwrap();
        d
    }

    #[test]
    fn cargo_y_rustc() {
        let d = carpeta();
        let salida = "   Compiling x v0.1.0\nerror[E0425]: cannot find value `contador` in this scope\n --> src/main.rs:4:20\n  |\n4 |     println!(\"{}\", contador);\n\nwarning: unused variable: `a`\n --> src/main.rs:2:9\n\nerror: could not compile `x` (bin \"x\") due to 1 previous error\nwarning: unused variable: `a`\n --> src/main.rs:2:9\n";
        let v = leer(salida, &d);
        assert_eq!(v.len(), 2, "{v:?}");
        assert_eq!((v[0].nivel, v[0].linea, v[0].columna), (Nivel::Error, 4, 20));
        assert!(v[0].mensaje.starts_with("cannot find value"));
        assert_eq!((v[1].nivel, v[1].linea), (Nivel::Aviso, 2));
        assert_eq!(resumen(&v), "1 error, 1 aviso");
    }

    #[test]
    fn gcc_y_panico() {
        let d = carpeta();
        let v = leer("src/lib.c:3:5: error: expected ';' before '}' token\nsrc/nada.c:1:1: error: x\n", &d);
        assert_eq!(v.len(), 1);
        assert_eq!((v[0].linea, v[0].columna), (3, 5));
        let v = leer("thread 'main' panicked at src/main.rs:10:5:\nindex out of bounds\nnote: run with `RUST_BACKTRACE=1`", &d);
        assert_eq!(v[0].mensaje, "pánico: index out of bounds");
        assert_eq!(v[0].linea, 10);
    }

    #[test]
    fn python_y_pytest() {
        let d = carpeta();
        let tb = format!(
            "Traceback (most recent call last):\n  File \"{0}/app.py\", line 7, in <module>\n    main()\n  File \"/usr/lib64/python3.14/json/__init__.py\", line 346, in loads\n    return x\nValueError: invalid literal for int() with base 10: ''\n",
            d.display()
        );
        let v = leer(&tb, &d);
        assert_eq!(v.len(), 1, "{v:?}");
        assert_eq!((v[0].linea, v[0].mensaje.as_str()), (7, "ValueError: invalid literal for int() with base 10: ''"));
        let v = leer("tests/test_a.py:4: AssertionError\nFAILED tests/test_a.py::test_suma - assert 1 == 2\n", &d);
        assert_eq!(v.len(), 2);
        assert!(v.iter().any(|p| p.linea == 3 && p.mensaje.starts_with("test_suma")));
        assert!(v.iter().any(|p| p.linea == 4 && p.mensaje == "AssertionError"));
    }

    #[test]
    fn unittest_con_error_y_fallo() {
        let d = carpeta();
        std::fs::write(d.join("calculo.py"), "").unwrap();
        let salida = format!(
            "ERROR: test_media_vacia (test_calculo.PruebasMedia.test_media_vacia)\n----------\nTraceback (most recent call last):\n  File \"{0}/tests/test_a.py\", line 11, in test_media_vacia\n    self.assertEqual(media([]), 0)\n                     ~~~~~^^^^\n  File \"{0}/calculo.py\", line 2, in dividir\n    return a / b\nZeroDivisionError: division by zero\n\n======\nFAIL: test_media_simple\nTraceback (most recent call last):\n  File \"{0}/tests/test_a.py\", line 8, in test_media_simple\n    self.assertEqual(media([1, 2, 3]), 3)\nAssertionError: 2.0 != 3\n\nFAILED (failures=1, errors=1)\n",
            d.display()
        );
        let v = leer(&salida, &d);
        assert_eq!(v.len(), 2, "{v:?}");
        assert!(v.iter().any(|p| p.ruta.ends_with("calculo.py") && p.linea == 2 && p.mensaje.starts_with("ZeroDivisionError")));
        assert!(v.iter().any(|p| p.ruta.ends_with("test_a.py") && p.linea == 8 && p.mensaje == "AssertionError: 2.0 != 3"));
    }

    #[test]
    fn que_ordenes_mandan() {
        assert!(es_de_compilar("cargo build --release"));
        assert!(es_de_compilar("RUST_BACKTRACE=1 cargo test"));
        assert!(es_de_compilar("python3 -m pytest -x"));
        assert!(es_de_compilar("/usr/bin/make"));
        assert!(!es_de_compilar("ls -la"));
        assert!(!es_de_compilar("git status"));
    }
}
