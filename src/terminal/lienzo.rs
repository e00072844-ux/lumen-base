//! El lienzo: dibuja la rejilla del motor con GSK y traduce teclado y ratón.
//!
//! Cada letra se coloca en su celda exacta (como VTE): se da forma al texto
//! con Pango por trozos del mismo color y estilo, y luego se mueve cada glifo
//! a su columna. Así no se descuadra nada aunque una letra salga de otra
//! fuente (emojis, símbolos, chino…). Lo dibujado de cada fila se guarda y
//! solo se rehace la fila que cambia.

use super::cajas;
use super::colores::{Paleta, mezcla, rgba};
use super::marcas::Ordenes;
use super::motor::{Aviso, Motor, Tamano};
use super::teclas;
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Boundary, Column, Direction, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::search::RegexSearch;
use alacritty_terminal::term::{Term, TermMode};
use alacritty_terminal::vte::ansi::{Color, CursorShape, NamedColor, Rgb};
use gtk::prelude::*;
use gtk::subclass::prelude::*;
use gtk::{gdk, gio, glib, graphene, gsk, pango};
use std::cell::{Cell, RefCell};
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// La letra de la terminal.
pub const FUENTE: &str = "Adwaita Mono 11";

/// Margen entre el borde y la rejilla, en píxeles.
pub const MARGEN_X: f64 = 10.0;
pub const MARGEN_Y: f64 = 8.0;
const PIXELES_POR_LINEA_RUEDA: f64 = 3.0;
const DOBLE_CLIC: Duration = Duration::from_millis(400);

/// Fila de la vista sin nada que enseñar (más abajo no hay texto).
const VACIA: i32 = i32::MIN;

/// Lo que enseña la cabecera flotante de un bloque.
#[derive(Clone, Debug, PartialEq)]
pub struct Cabecera {
    pub id: i64,
    /// Dónde va (píxeles desde arriba del lienzo).
    pub y: f64,
    /// El prompt quedó arriba, fuera de la vista: la cabecera se pega arriba
    /// y enseña la orden.
    pub pegada: bool,
    pub texto: Option<String>,
    pub codigo: Option<i32>,
    pub duracion: Option<Duration>,
    pub en_marcha: bool,
    pub plegada: bool,
    pub con_salida: bool,
}

/// Qué línea de la rejilla va en cada fila de la vista (las salidas
/// plegadas no se ven) y de qué orden es cada fila.
/// Con `sin_prompt`, el prompt que espera orden tampoco se ve (lo sustituye
/// el editor de órdenes).
fn calcular_vista<T>(t: &Term<T>, o: &Ordenes, sin_prompt: bool) -> (Vec<i32>, Vec<Option<i64>>) {
    let filas = t.screen_lines() as i32;
    let desplazado = t.grid().display_offset() as i32;
    let historia = t.history_size() as i64;
    let alterna = t.mode().contains(TermMode::ALT_SCREEN);
    let cursor_abs = historia + t.grid().cursor.point.line.0 as i64;
    let mut ocultas: Vec<(i32, i32)> = if alterna {
        Vec::new()
    } else {
        o.lista
            .iter()
            .filter(|x| x.plegada)
            .filter_map(|x| x.filas_salida(cursor_abs))
            .map(|(a, b)| ((a - historia) as i32, (b - historia) as i32))
            .collect()
    };
    if sin_prompt
        && !alterna
        && o.esperando()
        && let Some(x) = o.lista.last()
    {
        ocultas.push(((x.prompt.abs - historia) as i32, (cursor_abs - historia) as i32));
    }
    let lineas: Vec<i32> = if ocultas.is_empty() {
        (0..filas).map(|f| f - desplazado).collect()
    } else {
        // Se llena de abajo arriba (lo de abajo es lo último, como siempre).
        let oculta = |l: i32| ocultas.iter().any(|&(a, b)| l >= a && l <= b);
        let (arriba, abajo) = (t.topmost_line().0, t.bottommost_line().0);
        let mut v = Vec::with_capacity(filas as usize);
        let mut l = filas - 1 - desplazado;
        while v.len() < filas as usize && l >= arriba {
            if !oculta(l) {
                v.push(l);
            }
            l -= 1;
        }
        v.reverse();
        let mut l = filas - desplazado;
        while v.len() < filas as usize && l <= abajo {
            if !oculta(l) {
                v.push(l);
            }
            l += 1;
        }
        v.resize(filas as usize, VACIA);
        v
    };
    let bloques = if alterna || o.lista.is_empty() {
        vec![None; lineas.len()]
    } else {
        lineas
            .iter()
            .map(|&l| (l != VACIA).then(|| o.de_fila(historia + l as i64, cursor_abs).map(|x| x.id())).flatten())
            .collect()
    };
    (lineas, bloques)
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Metrica {
    ancho: f64,
    alto: f64,
    base: f64,
}

mod imp {
    use super::*;

    #[derive(Default)]
    pub struct Lienzo {
        pub estado: RefCell<Option<Rc<super::Estado>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Lienzo {
        const NAME: &'static str = "LumenLienzoTerminal";
        type Type = super::Lienzo;
        type ParentType = gtk::Widget;

        fn class_init(klass: &mut Self::Class) {
            klass.set_css_name("lienzo-terminal");
        }
    }

    impl ObjectImpl for Lienzo {
        // Lo que cuelgue del lienzo (el menú del clic derecho) se suelta al destruirlo.
        fn dispose(&self) {
            while let Some(hijo) = self.obj().first_child() {
                hijo.unparent();
            }
        }
    }

    impl WidgetImpl for Lienzo {
        fn snapshot(&self, s: &gtk::Snapshot) {
            let estado = self.estado.borrow().clone();
            if let Some(e) = estado {
                e.dibujar(&self.obj(), s);
            }
        }

        fn size_allocate(&self, ancho: i32, alto: i32, base: i32) {
            self.parent_size_allocate(ancho, alto, base);
            let estado = self.estado.borrow().clone();
            if let Some(e) = estado {
                e.ajustar(ancho, alto);
            }
        }
    }
}

glib::wrapper! {
    pub struct Lienzo(ObjectSubclass<imp::Lienzo>)
        @extends gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

/// Una letra ya resuelta: dónde va, qué es y cómo se pinta.
struct Letra<'a> {
    col: usize,
    ancho: usize,
    c: char,
    extra: Option<&'a [char]>,
    fg: Rgb,
    /// 0 normal, 1 negrita, 2 cursiva, 3 las dos (índice de `fuentes`).
    estilo: usize,
    /// Bits: 1 subrayado, 2 doble, 4 ondulado/punteado, 8 tachado.
    raya: u8,
    color_raya: Rgb,
}

fn picar(h: &mut impl Hasher, c: Rgb) {
    (c.r, c.g, c.b).hash(h);
}

/// Busca un enlace (http, https, ftp, file) que pase por la posición `pos`.
pub fn buscar_enlace(linea: &[char], pos: usize) -> Option<String> {
    const ESQUEMAS: [&str; 4] = ["https://", "http://", "ftp://", "file://"];
    let vale = |c: char| c.is_alphanumeric() || "-._~:/?#[]@!$&'()*+,;=%".contains(c);
    let mut i = 0;
    while i < linea.len() {
        let esquema = ESQUEMAS.iter().find(|e| {
            let e: Vec<char> = e.chars().collect();
            linea.len() >= i + e.len() && linea[i..i + e.len()] == e[..]
        });
        let Some(esquema) = esquema else {
            i += 1;
            continue;
        };
        let minimo = i + esquema.len();
        let mut fin = minimo;
        while fin < linea.len() && vale(linea[fin]) {
            fin += 1;
        }
        // Lo que cierra la frase no es parte del enlace, salvo un «)» que
        // cierra un «(» de dentro (como en la Wikipedia).
        while fin > minimo {
            let ultimo = linea[fin - 1];
            if ultimo == ')' {
                let abiertos = linea[i..fin].iter().filter(|c| **c == '(').count();
                let cerrados = linea[i..fin].iter().filter(|c| **c == ')').count();
                if abiertos >= cerrados {
                    break;
                }
            } else if !".,;:!?'\"]".contains(ultimo) {
                break;
            }
            fin -= 1;
        }
        if fin > minimo && (i..fin).contains(&pos) {
            return Some(linea[i..fin].iter().collect());
        }
        i = fin.max(i + 1);
    }
    None
}

/// Un sitio de un archivo escrito en la salida: `src/main.rs:4:20` (cargo,
/// gcc, pytest…) o `File "x.py", line 12` (Python). Solo si el archivo
/// existe; las rutas relativas, desde `carpeta`. Devuelve un enlace
/// `lugar:<ruta absoluta>:<línea>:<columna>` (ver `abrir_enlace`).
pub fn buscar_lugar(linea: &[char], pos: usize, carpeta: Option<&str>) -> Option<String> {
    use regex::Regex;
    use std::sync::LazyLock;
    static PYTHON: LazyLock<Regex> = LazyLock::new(|| Regex::new(r#"File "([^"]+)", line (\d+)"#).unwrap());
    static RUTA: LazyLock<Regex> =
        LazyLock::new(|| Regex::new(r"((?:[~./\w-][\w./+@-]*)?[\w-]+\.[A-Za-z0-9]+):(\d+)(?::(\d+))?").unwrap());
    if pos >= linea.len() {
        return None;
    }
    let texto: String = linea.iter().map(|c| if *c == '\0' { ' ' } else { *c }).collect();
    // De posición en bytes a posición en letras.
    let letra = |byte: usize| texto[..byte].chars().count();
    let resolver = |ruta: &str| -> Option<std::path::PathBuf> {
        let r = if let Some(resto) = ruta.strip_prefix("~/") {
            std::path::PathBuf::from(std::env::var("HOME").ok()?).join(resto)
        } else {
            let r = std::path::PathBuf::from(ruta);
            if r.is_absolute() { r } else { std::path::Path::new(carpeta?).join(r) }
        };
        r.is_file().then_some(r)
    };
    for c in PYTHON.captures_iter(&texto) {
        let m = c.get(0)?;
        if (letra(m.start())..letra(m.end())).contains(&pos)
            && let Some(r) = resolver(&c[1])
        {
            return Some(format!("lugar:{}:{}:1", r.display(), &c[2]));
        }
    }
    for c in RUTA.captures_iter(&texto) {
        let m = c.get(0)?;
        if (letra(m.start())..letra(m.end())).contains(&pos)
            && let Some(r) = resolver(&c[1])
        {
            let col = c.get(3).map_or("1", |x| x.as_str());
            return Some(format!("lugar:{}:{}:{col}", r.display(), &c[2]));
        }
    }
    None
}

/// Separa un enlace `lugar:` en (ruta, línea, columna).
pub fn leer_lugar(enlace: &str) -> Option<(std::path::PathBuf, i32, i32)> {
    let resto = enlace.strip_prefix("lugar:")?;
    let mut partes = resto.rsplitn(3, ':');
    let col = partes.next()?.parse().ok()?;
    let linea = partes.next()?.parse().ok()?;
    Some((std::path::PathBuf::from(partes.next()?), linea, col))
}

thread_local! {
    /// Quién abre los `lugar:` en este proceso (BIAcodigo los abre en su
    /// ventana; en la terminal, nadie: se lanza BIAcodigo).
    static ABRIR_LUGAR: RefCell<Option<Rc<dyn Fn(&std::path::Path, i32, i32)>>> = RefCell::new(None);
}

pub fn al_abrir_lugar(f: impl Fn(&std::path::Path, i32, i32) + 'static) {
    ABRIR_LUGAR.with(|a| *a.borrow_mut() = Some(Rc::new(f)));
}

/// Escapa lo que la búsqueda trataría como expresión regular.
fn escapar(texto: &str) -> String {
    let mut s = String::with_capacity(texto.len());
    for c in texto.chars() {
        if "\\.+*?()|[]{}^$".contains(c) {
            s.push('\\');
        }
        s.push(c);
    }
    s
}

/// Pega quitando lo que podría colar órdenes: saltos de línea como Intro
/// (como en cualquier terminal) y, con el pegado «entre corchetes», sin
/// dejar que el texto cierre los corchetes antes de tiempo.
pub fn preparar_pegado(texto: &str, corchetes: bool) -> Vec<u8> {
    let t = texto.replace("\r\n", "\r").replace('\n', "\r");
    if corchetes {
        let t = t.replace("\x1b[201~", "");
        format!("\x1b[200~{t}\x1b[201~").into_bytes()
    } else {
        t.into_bytes()
    }
}

pub struct Estado {
    pub motor: Rc<Motor>,
    lienzo: glib::WeakRef<Lienzo>,
    fuentes: RefCell<Vec<pango::FontDescription>>,
    atributos: RefCell<Vec<pango::AttrList>>,
    metrica: Cell<Metrica>,
    tam: Cell<Tamano>,
    paleta: RefCell<Paleta>,
    /// Lo dibujado de cada fila de la vista: (huella, nodo).
    filas: RefCell<Vec<(u64, Option<gsk::RenderNode>)>>,
    foco: Cell<bool>,
    pub ajuste: gtk::Adjustment,
    moviendo_ajuste: Cell<bool>,
    im: gtk::IMMulticontext,
    rueda: Cell<f64>,
    // Ratón
    inicio_arrastre: Cell<(f64, f64)>,
    seleccionando: Cell<bool>,
    /// Botón que se está contando al programa (modo ratón de htop, vim…).
    boton_programa: Cell<Option<u8>>,
    ultima_celda: Cell<(usize, usize)>,
    clics: Cell<(Instant, usize, usize, u32)>,
    /// Clic derecho: (x, y, enlace bajo el puntero).
    pub al_menu: RefCell<Option<Rc<dyn Fn(f64, f64, Option<String>)>>>,
    /// El lienzo recibió el foco (para saber qué panel está activo).
    pub al_foco: RefCell<Option<Rc<dyn Fn()>>>,
    // Bloques
    /// Lo que se dibujó: línea de la rejilla y orden de cada fila de la vista.
    vista: RefCell<(Vec<i32>, Vec<Option<i64>>)>,
    hover: Cell<Option<i64>>,
    elegido: Cell<Option<i64>>,
    cabecera: RefCell<Option<Cabecera>>,
    cabecera_pendiente: Cell<bool>,
    /// El puntero está sobre la cabecera (que no se esconda al salir del lienzo).
    pub sobre_cabecera: Cell<bool>,
    /// La cabecera cambió (o desaparece).
    pub al_cabecera: RefCell<Option<Rc<dyn Fn(Option<Cabecera>)>>>,
    /// El editor de órdenes está a la vista: el prompt del shell no se dibuja.
    pub ocultar_prompt: Cell<bool>,
    /// Se soltó el ratón tras seleccionar o hacer clic (para devolver el foco al editor).
    pub al_soltar: RefCell<Option<Rc<dyn Fn()>>>,
    /// Con el editor a la vista, lo que se escribe aquí va allí.
    pub al_desviar: RefCell<Option<Rc<dyn Fn(Option<&str>)>>>,
}

impl Lienzo {
    pub fn nuevo(motor: Rc<Motor>, escala: f64) -> (Lienzo, Rc<Estado>) {
        let lienzo: Lienzo = glib::Object::new();
        lienzo.set_focusable(true);
        lienzo.set_focus_on_click(true);
        lienzo.set_hexpand(true);
        lienzo.set_vexpand(true);
        lienzo.set_cursor_from_name(Some("text"));
        let tam = Tamano { columnas: 80, filas: 24, ancho_celda: 8.0, alto_celda: 16.0 };
        let e = Rc::new(Estado {
            motor,
            lienzo: lienzo.downgrade(),
            fuentes: RefCell::default(),
            atributos: RefCell::default(),
            metrica: Cell::default(),
            tam: Cell::new(tam),
            paleta: RefCell::new(Paleta::actual(&crate::ajustes::actual())),
            filas: RefCell::default(),
            foco: Cell::new(false),
            ajuste: gtk::Adjustment::new(0.0, 0.0, 1.0, 1.0, 1.0, 1.0),
            moviendo_ajuste: Cell::new(false),
            im: gtk::IMMulticontext::new(),
            rueda: Cell::new(0.0),
            inicio_arrastre: Cell::new((0.0, 0.0)),
            seleccionando: Cell::new(false),
            boton_programa: Cell::new(None),
            ultima_celda: Cell::new((usize::MAX, usize::MAX)),
            clics: Cell::new((Instant::now() - DOBLE_CLIC * 2, 0, 0, 0)),
            al_menu: RefCell::default(),
            al_foco: RefCell::default(),
            vista: RefCell::default(),
            hover: Cell::new(None),
            elegido: Cell::new(None),
            cabecera: RefCell::default(),
            cabecera_pendiente: Cell::new(false),
            sobre_cabecera: Cell::new(false),
            al_cabecera: RefCell::default(),
            ocultar_prompt: Cell::new(false),
            al_soltar: RefCell::default(),
            al_desviar: RefCell::default(),
        });
        e.poner_fuente(escala);
        lienzo.imp().estado.replace(Some(e.clone()));
        e.conectar(&lienzo);
        (lienzo, e)
    }
}

impl Estado {
    fn lienzo(&self) -> Option<Lienzo> {
        self.lienzo.upgrade()
    }

    // ── Fuente y tamaño ──────────────────────────────────────────────

    /// Prepara las cuatro variantes de la fuente a `escala` y mide la celda.
    fn poner_fuente(&self, escala: f64) {
        let mut base = pango::FontDescription::from_string(FUENTE);
        let tam = if base.size() > 0 { base.size() as f64 } else { 11.0 * pango::SCALE as f64 };
        base.set_size((tam * escala).round() as i32);
        let mut fuentes = Vec::with_capacity(4);
        for (negrita, cursiva) in [(false, false), (true, false), (false, true), (true, true)] {
            let mut f = base.clone();
            if negrita {
                f.set_weight(pango::Weight::Bold);
            }
            if cursiva {
                f.set_style(pango::Style::Italic);
            }
            fuentes.push(f);
        }
        let atributos = fuentes
            .iter()
            .map(|f| {
                let lista = pango::AttrList::new();
                lista.insert(pango::AttrFontDesc::new(f));
                // Sin ligaduras: en una terminal cada letra es una celda.
                lista.insert(pango::AttrFontFeatures::new("liga 0, calt 0, dlig 0"));
                lista
            })
            .collect();
        if let Some(l) = self.lienzo() {
            let capa = l.create_pango_layout(Some("MMMMMMMMMM"));
            capa.set_font_description(Some(&fuentes[0]));
            let (_, logico) = capa.extents();
            let s = pango::SCALE as f64;
            self.metrica.set(Metrica {
                ancho: (logico.width() as f64 / s / 10.0).max(1.0),
                alto: (logico.height() as f64 / s).ceil().max(1.0),
                base: (capa.baseline() as f64 / s).round(),
            });
        }
        *self.fuentes.borrow_mut() = fuentes;
        *self.atributos.borrow_mut() = atributos;
        self.filas.borrow_mut().clear();
    }

    pub fn zoom(&self, escala: f64) {
        self.poner_fuente(escala);
        if let Some(l) = self.lienzo() {
            self.ajustar(l.width(), l.height());
            l.queue_draw();
        }
    }

    pub fn poner_paleta(&self, p: Paleta) {
        if *self.paleta.borrow() != p {
            *self.paleta.borrow_mut() = p;
            self.filas.borrow_mut().clear();
            if let Some(l) = self.lienzo() {
                l.queue_draw();
            }
        }
    }

    /// Recalcula columnas y filas para el espacio que hay.
    fn ajustar(&self, ancho: i32, alto: i32) {
        if ancho <= 0 || alto <= 0 {
            return;
        }
        let m = self.metrica.get();
        let tam = Tamano {
            columnas: (((ancho as f64 - 2.0 * MARGEN_X) / m.ancho).floor() as usize).max(2),
            filas: (((alto as f64 - 2.0 * MARGEN_Y) / m.alto).floor() as usize).max(1),
            ancho_celda: m.ancho,
            alto_celda: m.alto,
        };
        if tam != self.tam.get() {
            self.tam.set(tam);
            self.motor.redimensionar(tam);
            self.filas.borrow_mut().clear();
            self.refrescar();
        }
    }

    pub fn tamano(&self) -> Tamano {
        self.tam.get()
    }

    // ── Dibujo ───────────────────────────────────────────────────────

    /// Hay cambios: dibujar y poner la barra de desplazamiento al día.
    pub fn refrescar(&self) {
        let (historia, desplazado, pantalla) = {
            let t = self.motor.term.lock();
            (t.history_size(), t.grid().display_offset(), t.screen_lines())
        };
        self.moviendo_ajuste.set(true);
        self.ajuste.configure(
            (historia - desplazado) as f64,
            0.0,
            (historia + pantalla) as f64,
            1.0,
            pantalla as f64,
            pantalla as f64,
        );
        self.moviendo_ajuste.set(false);
        if let Some(l) = self.lienzo() {
            l.queue_draw();
        }
    }

    fn dibujar(&self, w: &Lienzo, s: &gtk::Snapshot) {
        let pal = self.paleta.borrow().clone();
        let (ancho, alto) = (w.width() as f32, w.height() as f32);
        s.append_color(&rgba(pal.fondo), &graphene::Rect::new(0.0, 0.0, ancho, alto));
        let m = self.metrica.get();
        let foco = self.foco.get();
        let contexto = w.pango_context();

        let term = self.motor.term.lock();
        let ordenes = self.motor.ordenes.lock().unwrap_or_else(|e| e.into_inner());
        let contenido = term.renderable_content();
        let colores = contenido.colors;
        let seleccion = contenido.selection;
        let cursor = contenido.cursor;
        let filas = term.screen_lines();
        let columnas = term.columns();
        let (lineas, bloques) = calcular_vista(&term, &ordenes, self.ocultar_prompt.get());
        let historia = term.history_size() as i64;
        let fila_cursor = lineas.iter().position(|&l| l == cursor.point.line.0).map_or(-1, |f| f as i32);
        let forma_cursor = if contenido.mode.contains(TermMode::SHOW_CURSOR) { cursor.shape } else { CursorShape::Hidden };
        let bloque_lleno = foco && forma_cursor == CursorShape::Block;

        let mut cache = self.filas.borrow_mut();
        cache.resize(filas, (0, None));
        let x_de = |col: usize| (MARGEN_X + col as f64 * m.ancho).round() as f32;

        for f in 0..filas {
            if lineas[f] == VACIA {
                continue;
            }
            let linea = Line(lineas[f]);
            let fila = &term.grid()[linea];
            let y = (MARGEN_Y + f as f64 * m.alto) as f32;
            let linea_abs = historia + linea.0 as i64;

            // ── Bloque al que pertenece la fila ──
            let id = bloques[f];
            let orden = id.and_then(|id| ordenes.buscar(id));
            let separador = rgba(mezcla(pal.fondo, pal.texto, 0.13));
            if let Some(o) = orden {
                let mut tinte = o.fallo().then(|| mezcla(pal.fondo, pal.ansi[1], 0.07));
                if self.elegido.get() == id {
                    // Neutro y no del acento: un acento rojo parecería un fallo.
                    tinte = Some(mezcla(tinte.unwrap_or(pal.fondo), pal.texto, 0.09));
                } else if self.hover.get() == id {
                    tinte = Some(mezcla(tinte.unwrap_or(pal.fondo), pal.texto, 0.04));
                }
                if let Some(c) = tinte {
                    s.append_color(&rgba(c), &graphene::Rect::new(0.0, y, ancho, m.alto as f32));
                }
                // Una línea fina separa cada orden de la anterior.
                if f > 0 && linea_abs == o.id() {
                    s.append_color(&separador, &graphene::Rect::new(MARGEN_X as f32, y, ancho - 2.0 * MARGEN_X as f32, 1.0));
                }
                // La raya del margen: azul mientras corre, verde si fue bien,
                // roja si falló (azul y no el acento: un acento rojo parecería un error).
                let color = match (o.fin, o.codigo) {
                    (None, _) => pal.ansi[4],
                    (Some(_), Some(0)) => pal.ansi[2],
                    (Some(_), Some(_)) => pal.ansi[1],
                    (Some(_), None) => pal.tenue(pal.texto),
                };
                let primera = f == 0 || bloques[f - 1] != id;
                let ultima = f + 1 >= filas || bloques[f + 1] != id;
                let y0 = y + if primera { 2.0 } else { 0.0 };
                let y1 = y + m.alto as f32 - if ultima { 2.0 } else { 0.0 };
                let mut c = rgba(color);
                c.set_alpha(0.85);
                let grueso = if self.elegido.get() == id { 4.0 } else { 3.0 };
                s.append_color(&c, &graphene::Rect::new(3.0, y0, grueso, (y1 - y0).max(1.0)));
            } else if f > 0 && bloques[f - 1].is_some() && id.is_none() {
                s.append_color(&separador, &graphene::Rect::new(MARGEN_X as f32, y, ancho - 2.0 * MARGEN_X as f32, 1.0));
            }
            let mut letras: Vec<Letra> = Vec::new();
            // Fondos de la fila, juntando celdas seguidas del mismo color.
            let mut tramo: Option<(usize, usize, Rgb)> = None;
            let mut fondos: Vec<(usize, usize, Rgb)> = Vec::new();

            for col in 0..columnas {
                let celda = &fila[Column(col)];
                let flags = celda.flags;
                let punto = Point::new(linea, Column(col));
                let mut fg = pal.resolver(celda.fg, colores);
                let mut bg = pal.resolver(celda.bg, colores);
                let mut propio = celda.bg != Color::Named(NamedColor::Background);
                if flags.contains(Flags::DIM) {
                    fg = pal.tenue(fg);
                }
                if flags.contains(Flags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                    propio = true;
                }
                if seleccion.is_some_and(|r| r.contains(punto)) {
                    bg = pal.seleccion();
                    propio = true;
                }
                let es_cursor = f as i32 == fila_cursor
                    && (col == cursor.point.column.0
                        || (flags.contains(Flags::WIDE_CHAR_SPACER) && col == cursor.point.column.0 + 1));
                if es_cursor && bloque_lleno {
                    bg = pal.acento;
                    fg = pal.fondo;
                    propio = true;
                }
                if flags.contains(Flags::HIDDEN) {
                    fg = bg;
                }

                // Fondo
                match &mut tramo {
                    Some((_, fin, color)) if propio && *color == bg && *fin == col => *fin = col + 1,
                    _ => {
                        if let Some(t) = tramo.take() {
                            fondos.push(t);
                        }
                        if propio {
                            tramo = Some((col, col + 1, bg));
                        }
                    }
                }

                // Letra
                if flags.intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER) {
                    continue;
                }
                let extra = celda.zerowidth();
                let mut raya = 0u8;
                if flags.contains(Flags::UNDERLINE) {
                    raya |= 1;
                }
                if flags.contains(Flags::DOUBLE_UNDERLINE) {
                    raya |= 2;
                }
                if flags.intersects(Flags::UNDERCURL | Flags::DOTTED_UNDERLINE | Flags::DASHED_UNDERLINE) {
                    raya |= 4;
                }
                if flags.contains(Flags::STRIKEOUT) {
                    raya |= 8;
                }
                let vacia = (celda.c == ' ' || celda.c == '\0' || celda.c == '\t') && extra.is_none();
                if vacia && raya == 0 {
                    continue;
                }
                let estilo = flags.contains(Flags::BOLD) as usize + 2 * flags.contains(Flags::ITALIC) as usize;
                let color_raya = celda.underline_color().map_or(fg, |c| pal.resolver(c, colores));
                letras.push(Letra {
                    col,
                    ancho: if flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 },
                    c: if vacia { ' ' } else { celda.c },
                    extra,
                    fg,
                    estilo,
                    raya,
                    color_raya,
                });
            }
            if let Some(t) = tramo.take() {
                fondos.push(t);
            }
            for (ini, fin, color) in fondos {
                let (x0, x1) = (x_de(ini), x_de(fin));
                s.append_color(&rgba(color), &graphene::Rect::new(x0, y, x1 - x0, m.alto as f32));
            }

            // Texto (de la caché si la fila no cambió).
            let mut h = std::collections::hash_map::DefaultHasher::new();
            for l in &letras {
                (l.col, l.ancho, l.c, l.extra, l.estilo, l.raya).hash(&mut h);
                picar(&mut h, l.fg);
                picar(&mut h, l.color_raya);
            }
            let huella = h.finish();
            let entrada = &mut cache[f];
            if entrada.0 != huella || entrada.1.is_none() && !letras.is_empty() {
                *entrada = (huella, self.nodo_fila(&contexto, &letras, m));
            }
            if let Some(nodo) = &entrada.1 {
                s.save();
                s.translate(&graphene::Point::new(0.0, y));
                s.append_node(nodo);
                s.restore();
            }

            // Salida plegada: una pastilla al final de la fila de la orden.
            if let Some(o) = orden.filter(|o| o.plegada)
                && let Some((ini, fin)) = o.filas_salida(historia + cursor.point.line.0 as i64)
                && linea_abs == ini - 1
            {
                let n = fin - ini + 1;
                let texto = if n == 1 { "⋯ 1 línea".to_string() } else { format!("⋯ {n} líneas") };
                let capa = w.create_pango_layout(Some(&texto));
                let (lw, lh) = capa.pixel_size();
                let (pw, ph) = (lw as f32 + 16.0, (lh as f32 + 2.0).min(m.alto as f32 - 2.0));
                // Justo detrás de la orden (a la derecha va la cabecera flotante).
                let tras = letras.iter().map(|l| l.col + l.ancho).max().unwrap_or(0) + 2;
                let px = x_de(tras).min(ancho - MARGEN_X as f32 - pw);
                let py = y + (m.alto as f32 - ph) / 2.0;
                let caja = graphene::Rect::new(px, py, pw, ph);
                s.push_rounded_clip(&gsk::RoundedRect::from_rect(caja, ph / 2.0));
                s.append_color(&rgba(mezcla(pal.fondo, pal.texto, 0.12)), &caja);
                s.pop();
                s.save();
                s.translate(&graphene::Point::new(px + 8.0, py + (ph - lh as f32) / 2.0));
                s.append_layout(&capa, &rgba(mezcla(pal.fondo, pal.texto, 0.75)));
                s.restore();
            }
        }

        // Cursor que no es un bloque lleno.
        if forma_cursor != CursorShape::Hidden && fila_cursor >= 0 && (fila_cursor as usize) < filas && !bloque_lleno {
            let col = cursor.point.column.0;
            let ancho_c = if term.grid()[cursor.point].flags.contains(Flags::WIDE_CHAR) { 2 } else { 1 };
            let x = x_de(col);
            let x1 = x_de(col + ancho_c);
            let y = (MARGEN_Y + fila_cursor as f64 * m.alto) as f32;
            let a = m.alto as f32;
            let color = rgba(pal.acento);
            let rect = |x: f32, y: f32, w: f32, h: f32| s.append_color(&color, &graphene::Rect::new(x, y, w, h));
            if !foco {
                rect(x, y, x1 - x, 1.0);
                rect(x, y + a - 1.0, x1 - x, 1.0);
                rect(x, y, 1.0, a);
                rect(x1 - 1.0, y, 1.0, a);
            } else if forma_cursor == CursorShape::Beam {
                rect(x, y, 2.0, a);
            } else if forma_cursor == CursorShape::Underline {
                rect(x, y + a - 2.0, x1 - x, 2.0);
            } else {
                // Bloque hueco pedido por el programa.
                rect(x, y, x1 - x, 1.0);
                rect(x, y + a - 1.0, x1 - x, 1.0);
                rect(x, y, 1.0, a);
                rect(x1 - 1.0, y, 1.0, a);
            }
            self.im.set_cursor_location(&gdk::Rectangle::new(x as i32, y as i32, (x1 - x) as i32, a as i32));
        }
        drop(ordenes);
        drop(term);
        *self.vista.borrow_mut() = (lineas, bloques);
        // La cabecera flotante se coloca después (no se puede tocar widgets dibujando).
        if (self.hover.get().is_some() || self.elegido.get().is_some() || self.cabecera.borrow().is_some())
            && !self.cabecera_pendiente.replace(true)
        {
            let l = w.downgrade();
            glib::idle_add_local_once(move || {
                let estado = l.upgrade().and_then(|l| l.imp().estado.borrow().clone());
                if let Some(e) = estado {
                    e.cabecera_pendiente.set(false);
                    e.actualizar_cabecera();
                }
            });
        }
    }

    /// Calcula la cabecera del bloque señalado (o elegido) y avisa si cambió.
    fn actualizar_cabecera(&self) {
        let id = self.elegido.get().or(self.hover.get());
        let nueva = id.and_then(|id| {
            let m = self.metrica.get();
            let vista = self.vista.borrow();
            let f = vista.1.iter().position(|b| *b == Some(id))?;
            let t = self.motor.term.lock();
            let o = self.motor.ordenes.lock().ok()?;
            let x = o.buscar(id)?;
            let historia = t.history_size() as i64;
            let cursor_abs = historia + t.grid().cursor.point.line.0 as i64;
            let pegada = vista.0[f] as i64 + historia != id;
            Some(Cabecera {
                id,
                y: if pegada { 0.0 } else { MARGEN_Y + f as f64 * m.alto },
                pegada,
                texto: x.texto.clone(),
                codigo: x.codigo,
                duracion: x.duracion,
                en_marcha: x.en_marcha(),
                plegada: x.plegada,
                con_salida: x.filas_salida(cursor_abs).is_some(),
            })
        });
        if *self.cabecera.borrow() != nueva {
            *self.cabecera.borrow_mut() = nueva.clone();
            let f = self.al_cabecera.borrow().clone();
            if let Some(f) = f {
                f(nueva);
            }
        }
    }

    /// Las letras de una fila, con cada glifo puesto en su columna.
    fn nodo_fila(&self, contexto: &pango::Context, letras: &[Letra], m: Metrica) -> Option<gsk::RenderNode> {
        if letras.is_empty() {
            return None;
        }
        let atributos = self.atributos.borrow();
        let escala = pango::SCALE as f64;
        let ancho_pu = m.ancho * escala;
        let mut nodos: Vec<gsk::RenderNode> = Vec::new();
        let base = m.base as f32;

        // Rayas (subrayado y tachado).
        for l in letras.iter().filter(|l| l.raya != 0) {
            let x0 = (MARGEN_X + l.col as f64 * m.ancho).round() as f32;
            let x1 = (MARGEN_X + (l.col + l.ancho) as f64 * m.ancho).round() as f32;
            let color = rgba(l.color_raya);
            let mut linea = |y: f32, alto: f32| {
                nodos.push(gsk::ColorNode::new(&color, &graphene::Rect::new(x0, y, x1 - x0, alto)).upcast());
            };
            if l.raya & 1 != 0 || l.raya & 4 != 0 {
                linea(base + 2.0, 1.0);
            }
            if l.raya & 2 != 0 {
                linea(base + 1.0, 1.0);
                linea(base + 3.0, 1.0);
            }
            if l.raya & 8 != 0 {
                linea((m.alto * 0.55).round() as f32, 1.0);
            }
        }

        // Bloques y cajas: a mano, para que encajen sin rendijas.
        let x_de = |col: usize| (MARGEN_X + col as f64 * m.ancho).round() as f32;
        for l in letras.iter().filter(|l| l.extra.is_none() && cajas::es_propia(l.c)) {
            cajas::dibujar(l.c, x_de(l.col), 0.0, x_de(l.col + l.ancho), m.alto as f32, rgba(l.fg), &mut nodos);
        }
        let letras: Vec<&Letra> = letras.iter().filter(|l| l.extra.is_some() || !cajas::es_propia(l.c)).collect();

        // Trozos seguidos del mismo color y estilo (los huecos no importan:
        // cada glifo lleva su posición).
        let mut i = 0;
        while i < letras.len() {
            let (fg, estilo) = (letras[i].fg, letras[i].estilo);
            let mut j = i;
            let mut texto = String::new();
            let mut sitios: Vec<(usize, usize, usize)> = Vec::new();
            while j < letras.len() && letras[j].fg == fg && letras[j].estilo == estilo {
                let l = &letras[j];
                sitios.push((texto.len(), l.col, l.ancho));
                texto.push(l.c);
                if let Some(extra) = l.extra {
                    texto.extend(extra.iter());
                }
                j += 1;
            }
            i = j;
            if texto.trim().is_empty() {
                continue;
            }
            let color = rgba(fg);
            for item in pango::itemize(contexto, &texto, 0, texto.len() as i32, &atributos[estilo], None) {
                let inicio = item.offset() as usize;
                let fin = inicio + item.length() as usize;
                let mut glifos = pango::GlyphString::new();
                pango::shape(&texto[inicio..fin], item.analysis(), &mut glifos);
                let grupos: Vec<i32> = glifos.log_clusters().to_vec();
                let mut grupo_anterior = -1;
                let mut acumulado = 0i32;
                let mut centro = 0f64;
                for (k, info) in glifos.glyph_info_mut().iter_mut().enumerate() {
                    let byte = inicio + grupos[k] as usize;
                    let n = sitios.partition_point(|s| s.0 <= byte).saturating_sub(1);
                    let (_, col, celdas) = sitios[n];
                    let natural = info.geometry().width();
                    if grupos[k] != grupo_anterior {
                        grupo_anterior = grupos[k];
                        acumulado = 0;
                        // Un glifo más ancho o más estrecho que su sitio va centrado.
                        centro = (celdas as f64 * ancho_pu - natural as f64) / 2.0;
                    }
                    let x = (col as f64 * ancho_pu + centro) as i32 + acumulado + info.geometry().x_offset();
                    acumulado += natural;
                    let g = info.geometry_mut();
                    g.set_x_offset(x);
                    g.set_width(0);
                }
                let fuente = item.analysis().font();
                if let Some(n) = gsk::TextNode::new(&fuente, &glifos, &color, &graphene::Point::new(MARGEN_X as f32, base)) {
                    nodos.push(n.upcast());
                }
            }
        }
        if nodos.is_empty() { None } else { Some(gsk::ContainerNode::new(&nodos).upcast()) }
    }

    // ── Teclado, foco y ratón ────────────────────────────────────────

    fn conectar(self: &Rc<Self>, l: &Lienzo) {
        let debil = Rc::downgrade(self);

        // Teclado: el método de entrada se queda las letras (y compone
        // acentos y teclas muertas); lo demás se traduce aquí.
        self.im.set_client_widget(Some(l));
        self.im.set_use_preedit(false);
        self.im.connect_commit({
            let e = debil.clone();
            move |_, texto| {
                if let Some(e) = e.upgrade()
                    && !e.desviar(Some(texto))
                {
                    e.teclear(texto.as_bytes());
                }
            }
        });
        let teclas_ctl = gtk::EventControllerKey::new();
        teclas_ctl.set_im_context(Some(&self.im));
        teclas_ctl.connect_key_pressed({
            let e = debil.clone();
            move |_, tecla, _, estado| {
                let Some(e) = e.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                if e.tecla(tecla, estado) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
            }
        });
        l.add_controller(teclas_ctl);

        let foco = gtk::EventControllerFocus::new();
        foco.connect_enter({
            let e = debil.clone();
            move |_| {
                if let Some(e) = e.upgrade() {
                    e.cambiar_foco(true);
                }
            }
        });
        foco.connect_leave({
            let e = debil.clone();
            move |_| {
                if let Some(e) = e.upgrade() {
                    e.cambiar_foco(false);
                }
            }
        });
        l.add_controller(foco);

        // Pulsar, arrastrar y soltar (todos los botones).
        let arrastre = gtk::GestureDrag::new();
        arrastre.set_button(0);
        arrastre.connect_drag_begin({
            let e = debil.clone();
            move |g, x, y| {
                if let Some(e) = e.upgrade() {
                    e.pulsar(g, x, y);
                }
            }
        });
        arrastre.connect_drag_update({
            let e = debil.clone();
            move |_, dx, dy| {
                if let Some(e) = e.upgrade() {
                    let (x0, y0) = e.inicio_arrastre.get();
                    e.arrastrar(x0 + dx, y0 + dy);
                }
            }
        });
        arrastre.connect_drag_end({
            let e = debil.clone();
            move |g, _, _| {
                if let Some(e) = e.upgrade() {
                    e.soltar(g);
                }
            }
        });
        l.add_controller(arrastre);

        let movimiento = gtk::EventControllerMotion::new();
        movimiento.connect_motion({
            let e = debil.clone();
            move |c, x, y| {
                if let Some(e) = e.upgrade() {
                    e.mover(c.current_event_state(), x, y);
                }
            }
        });
        movimiento.connect_leave({
            let e = debil.clone();
            move |_| {
                // Un poco de margen para llegar con el puntero a la cabecera.
                let e = e.clone();
                glib::timeout_add_local_once(Duration::from_millis(300), move || {
                    if let Some(e) = e.upgrade()
                        && !e.sobre_cabecera.get()
                    {
                        e.hover.set(None);
                        if let Some(l) = e.lienzo() {
                            l.queue_draw();
                        }
                    }
                });
            }
        });
        l.add_controller(movimiento);

        let rueda = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        rueda.connect_scroll({
            let e = debil.clone();
            move |c, _, dy| {
                let Some(e) = e.upgrade() else {
                    return glib::Propagation::Proceed;
                };
                let lineas = if c.unit() == gdk::ScrollUnit::Wheel {
                    dy * PIXELES_POR_LINEA_RUEDA
                } else {
                    dy / e.metrica.get().alto
                };
                e.rodar(lineas, c.current_event_state());
                glib::Propagation::Stop
            }
        });
        l.add_controller(rueda);

        // La barra de desplazamiento mueve la vista.
        self.ajuste.connect_value_changed({
            let e = debil.clone();
            move |a| {
                let Some(e) = e.upgrade() else { return };
                if e.moviendo_ajuste.get() {
                    return;
                }
                {
                    let mut t = e.motor.term.lock();
                    let historia = t.history_size() as i32;
                    let deseado = historia - a.value().round() as i32;
                    let ahora = t.grid().display_offset() as i32;
                    if deseado != ahora {
                        t.scroll_display(Scroll::Delta(deseado - ahora));
                    }
                }
                if let Some(l) = e.lienzo() {
                    l.queue_draw();
                }
            }
        });

        // Y al tema de la terminal.
        super::colores::al_cambiar_tema({
            let e = debil.clone();
            move || {
                if let Some(e) = e.upgrade() {
                    e.poner_paleta(Paleta::actual(&crate::ajustes::actual()));
                }
            }
        });
        // Los colores siguen a los ajustes de Lumen (acento, tema, modo).
        crate::ajustes::oir({
            let e = debil;
            move |a| {
                if let Some(e) = e.upgrade() {
                    e.poner_paleta(Paleta::actual(a));
                }
            }
        });
    }

    fn modo(&self) -> TermMode {
        *self.motor.term.lock().mode()
    }

    /// Con el editor a la vista, el texto (o Intro, borrar…) va al editor. `true` si fue.
    fn desviar(&self, texto: Option<&str>) -> bool {
        if !self.ocultar_prompt.get() {
            return false;
        }
        let f = self.al_desviar.borrow().clone();
        match f {
            Some(f) => {
                f(texto);
                true
            }
            None => false,
        }
    }

    /// Manda lo tecleado al programa y vuelve abajo si se estaba leyendo el historial.
    fn teclear(&self, bytes: &[u8]) {
        {
            let mut t = self.motor.term.lock();
            if t.grid().display_offset() != 0 {
                t.scroll_display(Scroll::Bottom);
            }
        }
        self.motor.escribir(bytes.to_vec());
        self.refrescar();
    }

    /// Una tecla que no quiso el método de entrada. `true` si se usó.
    fn tecla(&self, tecla: gdk::Key, estado: gdk::ModifierType) -> bool {
        if teclas::es_modificador(tecla) {
            return false;
        }
        let modo = self.modo();
        let mayus = estado.contains(gdk::ModifierType::SHIFT_MASK);
        let ctrl = estado.contains(gdk::ModifierType::CONTROL_MASK);
        let alt = estado.contains(gdk::ModifierType::ALT_MASK);
        // Editor a la vista: texto e Intro/borrar van a él (Ctrl y Alt siguen al shell).
        if !ctrl && !alt {
            let texto = teclas::texto(tecla).map(|c| c.to_string());
            let de_editor = texto.is_some()
                || matches!(tecla, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::BackSpace | gdk::Key::Tab);
            if de_editor && self.desviar(texto.as_deref()) {
                return true;
            }
        }
        // Mayús+RePág/AvPág/Inicio/Fin: recorrer el historial (fuera de vim, htop…).
        if mayus && !ctrl && !modo.contains(TermMode::ALT_SCREEN) {
            let paso = match tecla {
                gdk::Key::Page_Up | gdk::Key::KP_Page_Up => Some(Scroll::PageUp),
                gdk::Key::Page_Down | gdk::Key::KP_Page_Down => Some(Scroll::PageDown),
                gdk::Key::Home | gdk::Key::KP_Home => Some(Scroll::Top),
                gdk::Key::End | gdk::Key::KP_End => Some(Scroll::Bottom),
                _ => None,
            };
            if let Some(p) = paso {
                self.motor.term.lock().scroll_display(p);
                self.refrescar();
                return true;
            }
        }
        if let Some(bytes) = teclas::codificar(tecla, estado, modo) {
            self.teclear(&bytes);
            return true;
        }
        if !ctrl
            && !estado.contains(gdk::ModifierType::ALT_MASK)
            && let Some(c) = teclas::texto(tecla)
        {
            let mut b = [0u8; 4];
            self.teclear(c.encode_utf8(&mut b).as_bytes());
            return true;
        }
        // Ctrl+ñ y similares, como texto.
        if ctrl && let Some(c) = teclas::texto(tecla) {
            let mut b = [0u8; 4];
            self.teclear(c.encode_utf8(&mut b).as_bytes());
            return true;
        }
        false
    }

    fn cambiar_foco(&self, dentro: bool) {
        self.foco.set(dentro);
        if dentro {
            let aviso = self.al_foco.borrow().clone();
            if let Some(f) = aviso {
                f();
            }
            self.im.focus_in();
        } else {
            self.im.focus_out();
        }
        let informar = {
            let mut t = self.motor.term.lock();
            t.is_focused = dentro;
            t.mode().contains(TermMode::FOCUS_IN_OUT)
        };
        if informar {
            self.motor.escribir(if dentro { b"\x1b[I".to_vec() } else { b"\x1b[O".to_vec() });
        }
        self.filas.borrow_mut().clear();
        if let Some(l) = self.lienzo() {
            l.queue_draw();
        }
    }

    /// Columna, fila de la vista y mitad de la celda bajo (x, y).
    fn celda_en(&self, x: f64, y: f64) -> (usize, usize, Side) {
        let m = self.metrica.get();
        let tam = self.tam.get();
        let cx = ((x - MARGEN_X) / m.ancho).max(0.0);
        let col = (cx.floor() as usize).min(tam.columnas - 1);
        let lado = if cx.floor() as usize >= tam.columnas || cx.fract() >= 0.5 { Side::Right } else { Side::Left };
        let fila = ((((y - MARGEN_Y) / m.alto).max(0.0)).floor() as usize).min(tam.filas - 1);
        (col, fila, lado)
    }

    /// La celda de la rejilla en (columna, fila de la vista), con lo plegado en cuenta.
    fn punto(&self, t: &Term<super::motor::Oyente>, col: usize, fila: usize) -> Point {
        let linea = self
            .vista
            .borrow()
            .0
            .get(fila)
            .copied()
            .filter(|&l| l != VACIA)
            .unwrap_or(fila as i32 - t.grid().display_offset() as i32);
        let linea = linea.clamp(t.topmost_line().0, t.bottommost_line().0);
        Point::new(Line(linea), Column(col))
    }

    /// La orden de la fila de la vista que hay en `y`.
    fn bloque_de_fila(&self, fila: usize) -> Option<i64> {
        self.vista.borrow().1.get(fila).copied().flatten()
    }

    pub fn bloque_en(&self, x: f64, y: f64) -> Option<i64> {
        let (_, fila, _) = self.celda_en(x, y);
        self.bloque_de_fila(fila)
    }

    /// Cuenta un botón al programa (modos de ratón de xterm).
    fn informar(&self, boton: u8, pulsado: bool, movimiento: bool, col: usize, fila: usize, estado: gdk::ModifierType) {
        let modo = self.modo();
        let mut b = boton;
        if movimiento {
            b += 32;
        }
        if estado.contains(gdk::ModifierType::SHIFT_MASK) {
            b += 4;
        }
        if estado.contains(gdk::ModifierType::ALT_MASK) {
            b += 8;
        }
        if estado.contains(gdk::ModifierType::CONTROL_MASK) {
            b += 16;
        }
        let bytes = if modo.contains(TermMode::SGR_MOUSE) {
            format!("\x1b[<{b};{};{}{}", col + 1, fila + 1, if pulsado { 'M' } else { 'm' }).into_bytes()
        } else {
            // El formato viejo no distingue qué botón se suelta.
            let b = if pulsado { b } else { 3 + (b & !3 & !32) + if movimiento { 32 } else { 0 } };
            if col + 1 > 223 || fila + 1 > 223 {
                return;
            }
            vec![0x1b, b'[', b'M', 32 + b, 32 + col as u8 + 1, 32 + fila as u8 + 1]
        };
        self.motor.escribir(bytes);
    }

    fn pulsar(&self, g: &gtk::GestureDrag, x: f64, y: f64) {
        let Some(l) = self.lienzo() else { return };
        l.grab_focus();
        self.inicio_arrastre.set((x, y));
        let boton = g.current_button();
        let estado = g.current_event_state();
        let mayus = estado.contains(gdk::ModifierType::SHIFT_MASK);
        let ctrl = estado.contains(gdk::ModifierType::CONTROL_MASK);
        let (col, fila, lado) = self.celda_en(x, y);
        self.ultima_celda.set((col, fila));

        let (cuando, c0, f0, n0) = self.clics.get();
        let n = if boton == gdk::BUTTON_PRIMARY && cuando.elapsed() < DOBLE_CLIC && c0 == col && f0 == fila {
            n0 % 3 + 1
        } else {
            1
        };
        self.clics.set((Instant::now(), col, fila, n));

        // Programas que usan el ratón (Mayús lo salta para poder seleccionar).
        if self.modo().intersects(TermMode::MOUSE_MODE) && !mayus {
            let b = match boton {
                gdk::BUTTON_PRIMARY => 0,
                gdk::BUTTON_MIDDLE => 1,
                gdk::BUTTON_SECONDARY => 2,
                _ => return,
            };
            self.boton_programa.set(Some(b));
            self.informar(b, true, false, col, fila, estado);
            return;
        }

        match boton {
            gdk::BUTTON_PRIMARY if x < MARGEN_X => {
                // Clic en el margen: elegir (o soltar) el bloque de esa fila.
                let bloque = self.bloque_de_fila(fila);
                let nuevo = if self.elegido.get() == bloque { None } else { bloque };
                self.elegir(nuevo);
            }
            gdk::BUTTON_PRIMARY => {
                if self.elegido.get().is_some() {
                    self.elegir(None);
                }
                if ctrl {
                    if let Some(e) = self.enlace_celda(col, fila) {
                        abrir_enlace(&e);
                    }
                    return;
                }
                {
                    let mut t = self.motor.term.lock();
                    let p = self.punto(&t, col, fila);
                    match (&mut t.selection, mayus) {
                        (Some(s), true) => s.update(p, lado),
                        _ => {
                            let tipo = match n {
                                1 => SelectionType::Simple,
                                2 => SelectionType::Semantic,
                                _ => SelectionType::Lines,
                            };
                            t.selection = Some(Selection::new(tipo, p, lado));
                        }
                    }
                }
                self.seleccionando.set(true);
                if n > 1 {
                    self.a_primaria();
                }
                l.queue_draw();
            }
            gdk::BUTTON_MIDDLE => self.pegar(true),
            gdk::BUTTON_SECONDARY => {
                let enlace = self.enlace_celda(col, fila);
                let menu = self.al_menu.borrow().clone();
                if let Some(f) = menu {
                    f(x, y, enlace);
                }
            }
            _ => {}
        }
    }

    fn arrastrar(&self, x: f64, y: f64) {
        let (col, fila, lado) = self.celda_en(x, y);
        if let Some(b) = self.boton_programa.get() {
            if (col, fila) != self.ultima_celda.get() && self.modo().intersects(TermMode::MOUSE_DRAG | TermMode::MOUSE_MOTION) {
                self.ultima_celda.set((col, fila));
                self.informar(b, true, true, col, fila, gdk::ModifierType::empty());
            }
            return;
        }
        if !self.seleccionando.get() {
            return;
        }
        {
            let mut t = self.motor.term.lock();
            // Fuera del lienzo por arriba o por abajo: el historial corre.
            let alto = self.lienzo().map_or(0, |l| l.height()) as f64;
            if y < 0.0 {
                t.scroll_display(Scroll::Delta(1));
            } else if y > alto {
                t.scroll_display(Scroll::Delta(-1));
            }
            let p = self.punto(&t, col, fila);
            if let Some(s) = &mut t.selection {
                s.update(p, lado);
            }
        }
        self.refrescar();
    }

    fn soltar(&self, g: &gtk::GestureDrag) {
        if let Some(b) = self.boton_programa.take() {
            let (col, fila) = self.ultima_celda.get();
            self.informar(b, false, false, col, fila, g.current_event_state());
            return;
        }
        if self.seleccionando.replace(false) {
            self.a_primaria();
        }
        let f = self.al_soltar.borrow().clone();
        if let Some(f) = f {
            f();
        }
    }

    fn mover(&self, estado: gdk::ModifierType, x: f64, y: f64) {
        let (col, fila, _) = self.celda_en(x, y);
        let Some(l) = self.lienzo() else { return };
        // El bloque bajo el puntero se ilumina y enseña su cabecera.
        let bloque = self.bloque_de_fila(fila);
        if self.hover.replace(bloque) != bloque {
            l.queue_draw();
        }
        if estado.contains(gdk::ModifierType::CONTROL_MASK) && self.enlace_celda(col, fila).is_some() {
            l.set_cursor_from_name(Some("pointer"));
        } else {
            l.set_cursor_from_name(Some("text"));
        }
        // Movimiento sin botones (solo si el programa lo pidió).
        if self.boton_programa.get().is_none()
            && self.modo().contains(TermMode::MOUSE_MOTION)
            && (col, fila) != self.ultima_celda.get()
        {
            self.ultima_celda.set((col, fila));
            self.informar(3, true, true, col, fila, estado);
        }
    }

    fn rodar(&self, lineas: f64, estado: gdk::ModifierType) {
        let total = self.rueda.get() + lineas;
        let enteras = total.trunc() as i32;
        self.rueda.set(total - enteras as f64);
        if enteras == 0 {
            return;
        }
        let modo = self.modo();
        let mayus = estado.contains(gdk::ModifierType::SHIFT_MASK);
        if modo.intersects(TermMode::MOUSE_MODE) && !mayus {
            let (col, fila) = self.ultima_celda.get();
            let tam = self.tam.get();
            let (col, fila) = (col.min(tam.columnas - 1), fila.min(tam.filas - 1));
            let b = if enteras < 0 { 64 } else { 65 };
            for _ in 0..enteras.unsigned_abs() {
                self.informar(b, true, false, col, fila, estado);
            }
        } else if modo.contains(TermMode::ALT_SCREEN) && modo.contains(TermMode::ALTERNATE_SCROLL) {
            // less, man… en la pantalla alterna: la rueda manda flechas.
            let flecha: &[u8] = match (enteras < 0, modo.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            self.motor.escribir(flecha.repeat(enteras.unsigned_abs() as usize));
        } else {
            self.motor.term.lock().scroll_display(Scroll::Delta(-enteras));
            self.refrescar();
        }
    }

    // ── Enlaces ──────────────────────────────────────────────────────

    /// El enlace en una celda de la vista: el que puso el programa (OSC 8)
    /// o una dirección escrita en la línea (aunque ocupe varias filas).
    fn enlace_celda(&self, col: usize, fila: usize) -> Option<String> {
        let t = self.motor.term.lock();
        let p = self.punto(&t, col, fila);
        if let Some(h) = t.grid()[p].hyperlink() {
            return Some(h.uri().to_string());
        }
        let columnas = t.columns();
        let ultima = Column(columnas - 1);
        let mut ini = p.line;
        while ini > t.topmost_line() && t.grid()[Line(ini.0 - 1)][ultima].flags.contains(Flags::WRAPLINE) {
            ini = Line(ini.0 - 1);
        }
        let mut fin = p.line;
        while fin < t.bottommost_line() && t.grid()[fin][ultima].flags.contains(Flags::WRAPLINE) {
            fin = Line(fin.0 + 1);
        }
        let mut letras = Vec::new();
        for n in ini.0..=fin.0 {
            let fila = &t.grid()[Line(n)];
            for c in 0..columnas {
                let celda = &fila[Column(c)];
                letras.push(if celda.flags.contains(Flags::WIDE_CHAR_SPACER) { '\0' } else { celda.c });
            }
        }
        let pos = (p.line.0 - ini.0) as usize * columnas + col;
        buscar_enlace(&letras, pos).or_else(|| {
            let carpeta = super::situacion::de(self.motor.pid).carpeta;
            buscar_lugar(&letras, pos, carpeta.as_deref())
        })
    }

    pub fn enlace_en(&self, x: f64, y: f64) -> Option<String> {
        let (col, fila, _) = self.celda_en(x, y);
        self.enlace_celda(col, fila)
    }

    // ── Copiar, pegar, seleccionar, buscar ───────────────────────────

    pub fn texto_seleccionado(&self) -> Option<String> {
        self.motor.term.lock().selection_to_string().filter(|t| !t.is_empty())
    }

    pub fn copiar(&self) {
        if let (Some(t), Some(l)) = (self.texto_seleccionado(), self.lienzo()) {
            l.clipboard().set_text(&t);
        }
    }

    fn a_primaria(&self) {
        if let (Some(t), Some(l)) = (self.texto_seleccionado(), self.lienzo()) {
            l.primary_clipboard().set_text(&t);
        }
    }

    pub fn pegar(&self, primaria: bool) {
        let Some(l) = self.lienzo() else { return };
        let portapapeles = if primaria { l.primary_clipboard() } else { l.clipboard() };
        let lienzo = l.downgrade();
        portapapeles.read_text_async(None::<&gio::Cancellable>, move |r| {
            let Ok(Some(texto)) = r else { return };
            let Some(l) = lienzo.upgrade() else { return };
            let estado = l.imp().estado.borrow().clone();
            if let Some(e) = estado {
                let corchetes = e.modo().contains(TermMode::BRACKETED_PASTE);
                e.teclear(&preparar_pegado(&texto, corchetes));
            }
        });
    }

    pub fn seleccionar_todo(&self) {
        {
            let mut t = self.motor.term.lock();
            let inicio = Point::new(t.topmost_line(), Column(0));
            let fin = Point::new(t.bottommost_line(), t.last_column());
            let mut s = Selection::new(SelectionType::Simple, inicio, Side::Left);
            s.update(fin, Side::Right);
            t.selection = Some(s);
        }
        self.a_primaria();
        self.refrescar();
    }

    /// Busca `texto` hacia arriba (o hacia abajo) desde lo encontrado antes;
    /// `de_nuevo` empieza por el final. Lo encontrado queda seleccionado.
    pub fn buscar(&self, texto: &str, abajo: bool, de_nuevo: bool) -> bool {
        let encontrado = {
            let mut t = self.motor.term.lock();
            if texto.is_empty() {
                t.selection = None;
                false
            } else if let Ok(mut re) = RegexSearch::new(&escapar(texto)) {
                let actual = if de_nuevo { None } else { t.selection.as_ref().and_then(|s| s.to_range(&t)) };
                let origen = match actual {
                    Some(r) if abajo => r.end.add(&*t, Boundary::Grid, 1),
                    Some(r) => r.start.sub(&*t, Boundary::Grid, 1),
                    None => Point::new(t.bottommost_line(), t.last_column()),
                };
                let direccion = if abajo { Direction::Right } else { Direction::Left };
                match t.search_next(&mut re, origen, direccion, Side::Left, None) {
                    Some(m) => {
                        let historia = t.history_size() as i64;
                        let cursor_abs = historia + t.grid().cursor.point.line.0 as i64;
                        let abs = historia + m.start().line.0 as i64;
                        if let Ok(mut o) = self.motor.ordenes.lock() {
                            for x in o.lista.iter_mut().filter(|x| x.plegada) {
                                if x.filas_salida(cursor_abs).is_some_and(|(a, b)| abs >= a && abs <= b) {
                                    x.plegada = false;
                                }
                            }
                        }
                        let mut s = Selection::new(SelectionType::Simple, *m.start(), Side::Left);
                        s.update(*m.end(), Side::Right);
                        t.selection = Some(s);
                        t.scroll_to_point(*m.start());
                        true
                    }
                    None => false,
                }
            } else {
                false
            }
        };
        self.refrescar();
        encontrado
    }

    /// Salta al prompt de la orden anterior (o siguiente) a lo que se ve arriba.
    pub fn saltar(&self, arriba: bool) {
        {
            let mut t = self.motor.term.lock();
            let Ok(o) = self.motor.ordenes.lock() else { return };
            let historia = t.history_size() as i64;
            let desplazado = t.grid().display_offset() as i64;
            let tope = historia - desplazado;
            let prompts = o.lista.iter().map(|x| x.prompt.abs);
            let destino = if arriba {
                prompts.filter(|&a| a < tope).max()
            } else {
                prompts.filter(|&a| a > tope).min()
            };
            let elegido = destino.filter(|&a| o.buscar(a).is_some_and(|x| x.salida.is_some()));
            match destino {
                Some(a) => {
                    let nuevo = (historia - a).clamp(0, historia);
                    t.scroll_display(Scroll::Delta((nuevo - desplazado) as i32));
                }
                None if !arriba => t.scroll_display(Scroll::Bottom),
                None => {}
            }
            self.elegido.set(elegido);
        }
        self.refrescar();
        self.actualizar_cabecera();
    }

    // ── Bloques ──────────────────────────────────────────────────────

    /// Elige (resalta) un bloque, o ninguno.
    pub fn elegir(&self, id: Option<i64>) {
        self.elegido.set(id);
        if let Some(l) = self.lienzo() {
            l.queue_draw();
        }
        // Sin dibujar nada nuevo, la cabecera también tiene que enterarse.
        self.actualizar_cabecera();
    }

    /// Con qué código terminó esa orden.
    pub fn codigo_orden(&self, id: i64) -> Option<i32> {
        self.motor.ordenes.lock().ok()?.buscar(id)?.codigo
    }

    /// Lo que se escribió en esa orden.
    pub fn texto_orden(&self, id: i64) -> Option<String> {
        self.motor.ordenes.lock().ok()?.buscar(id)?.texto.clone()
    }

    /// Cuántas filas ocupa la salida de esa orden (sin sacarla como texto).
    pub fn filas_de_salida(&self, id: i64) -> Option<i64> {
        let t = self.motor.term.lock();
        let o = self.motor.ordenes.lock().ok()?;
        let (ini, fin) = o.buscar(id)?.filas_salida(t.history_size() as i64 + t.grid().cursor.point.line.0 as i64)?;
        Some(fin - ini + 1)
    }

    /// La salida de esa orden, como texto.
    pub fn texto_salida(&self, id: i64) -> Option<String> {
        let t = self.motor.term.lock();
        let o = self.motor.ordenes.lock().ok()?;
        let x = o.buscar(id)?;
        let historia = t.history_size() as i64;
        let (ini, fin) = x.filas_salida(historia + t.grid().cursor.point.line.0 as i64)?;
        let arriba = t.topmost_line().0 as i64;
        let ini = Point::new(Line((ini - historia).max(arriba) as i32), Column(0));
        let fin = Point::new(Line((fin - historia) as i32), t.last_column());
        if fin < ini {
            return None;
        }
        let texto = t.bounds_to_string(ini, fin);
        let texto: Vec<&str> = texto.lines().map(str::trim_end).collect();
        Some(texto.join("\n").trim_end().to_string())
    }

    /// La última orden que terminó.
    pub fn ultima_terminada(&self) -> Option<i64> {
        self.motor.ordenes.lock().ok()?.ultima_terminada().map(|o| o.id())
    }

    /// Pliega (o despliega) todas las salidas terminadas.
    pub fn plegar_todas(&self, plegar: bool) {
        if let Ok(mut o) = self.motor.ordenes.lock() {
            for x in o.lista.iter_mut().filter(|x| x.fin.is_some()) {
                x.plegada = plegar;
            }
        }
        self.refrescar();
        self.actualizar_cabecera();
    }

    pub fn copiar_texto(&self, texto: &str) {
        if let Some(l) = self.lienzo() {
            l.clipboard().set_text(texto);
        }
    }

    /// Pliega o despliega la salida de una orden terminada.
    pub fn plegar(&self, id: i64) {
        if let Ok(mut o) = self.motor.ordenes.lock()
            && let Some(x) = o.buscar_mut(id)
            && x.fin.is_some()
        {
            x.plegada = !x.plegada;
        }
        self.refrescar();
        self.actualizar_cabecera();
    }

    pub fn quitar_seleccion(&self) {
        self.motor.term.lock().selection = None;
        self.refrescar();
    }

    // ── Avisos del motor ─────────────────────────────────────────────

    /// Atiende lo que es cosa del lienzo; devuelve lo que es de la ventana.
    pub fn atender(&self, aviso: Aviso) -> Option<Aviso> {
        match aviso {
            Aviso::Cambio => {
                self.motor.visto();
                self.refrescar();
            }
            Aviso::Escribir(t) => self.motor.escribir(t.into_bytes()),
            Aviso::Copiar(primaria, t) => {
                if let Some(l) = self.lienzo() {
                    if primaria { l.primary_clipboard() } else { l.clipboard() }.set_text(&t);
                }
            }
            Aviso::PedirColor(i, formato) => {
                let rgb = {
                    let t = self.motor.term.lock();
                    self.paleta.borrow().indice(i.min(268), t.colors())
                };
                self.motor.escribir(formato(rgb).into_bytes());
            }
            Aviso::PedirTamano(formato) => self.motor.escribir(formato(self.tam.get().ventana()).into_bytes()),
            otro => return Some(otro),
        }
        None
    }
}

/// Abre un enlace con la aplicación que toque.
pub fn abrir_enlace(enlace: &str) {
    if let Some((ruta, l, c)) = leer_lugar(enlace) {
        match ABRIR_LUGAR.with(|a| a.borrow().clone()) {
            Some(f) => f(&ruta, l, c),
            None => {
                let _ = (l, c);
                let ctx = gdk::Display::default().map(|d| d.app_launch_context());
                let uri = gio::File::for_path(&ruta).uri();
                let _ = gio::AppInfo::launch_default_for_uri(&uri, ctx.as_ref());
            }
        }
        return;
    }
    let ctx = gdk::Display::default().map(|d| d.app_launch_context());
    if let Err(e) = gio::AppInfo::launch_default_for_uri(enlace, ctx.as_ref()) {
        eprintln!("lumen terminal: no pude abrir {enlace}: {e}");
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn letras(s: &str) -> Vec<char> {
        s.chars().collect()
    }

    #[test]
    fn enlaces_en_una_linea() {
        let l = letras("mira https://lumen.dev/a?b=1, y ya");
        assert_eq!(buscar_enlace(&l, 10).as_deref(), Some("https://lumen.dev/a?b=1"));
        assert_eq!(buscar_enlace(&l, 2), None);
        assert_eq!(buscar_enlace(&l, 30), None);
        let l = letras("(ver https://es.wikipedia.org/wiki/Faro_(edificio))");
        assert_eq!(buscar_enlace(&l, 8).as_deref(), Some("https://es.wikipedia.org/wiki/Faro_(edificio)"));
        let l = letras("file:///home/edip/a.txt.");
        assert_eq!(buscar_enlace(&l, 0).as_deref(), Some("file:///home/edip/a.txt"));
        assert_eq!(buscar_enlace(&letras("https://"), 3), None);
    }

    #[test]
    fn sitios_de_archivos_en_la_salida() {
        let d = std::env::temp_dir().join(format!("lumen-lugar-{}", std::process::id()));
        std::fs::create_dir_all(d.join("src")).unwrap();
        std::fs::write(d.join("src/main.rs"), "").unwrap();
        std::fs::write(d.join("a.py"), "").unwrap();
        let c = d.to_str();
        let l = letras("  --> src/main.rs:4:20");
        let esperado = format!("lugar:{}:4:20", d.join("src/main.rs").display());
        assert_eq!(buscar_lugar(&l, 10, c), Some(esperado.clone()));
        assert_eq!(leer_lugar(&esperado), Some((d.join("src/main.rs"), 4, 20)));
        assert_eq!(buscar_lugar(&l, 1, c), None);
        // Sin columna; y un archivo que no existe no es enlace.
        assert!(buscar_lugar(&letras("src/main.rs:7: aviso"), 3, c).unwrap().ends_with("main.rs:7:1"));
        assert_eq!(buscar_lugar(&letras("src/otro.rs:7"), 3, c), None);
        // Python, con ruta absoluta.
        let py = format!("  File \"{}\", line 12, in f", d.join("a.py").display());
        assert!(buscar_lugar(&letras(&py), 5, None).unwrap().ends_with("a.py:12:1"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn pegar_sin_colar_ordenes() {
        assert_eq!(preparar_pegado("ls\nrm", false), b"ls\rrm");
        assert_eq!(preparar_pegado("a\x1b[201~b", true), b"\x1b[200~ab\x1b[201~");
    }

    #[test]
    fn una_salida_plegada_no_ocupa_filas() {
        use super::super::marcas::Escaner;
        use alacritty_terminal::event::VoidListener;
        use alacritty_terminal::term::Config;
        use alacritty_terminal::term::test::TermSize;
        use alacritty_terminal::vte::ansi::Processor;
        let mut t = Term::new(Config::default(), &TermSize::new(20, 8), VoidListener);
        let mut p: Processor = Processor::new();
        let mut esc = Escaner::default();
        let mut o = Ordenes::default();
        let datos: &[u8] = b"\x1b]133;A\x07$ \x1b]133;B\x07uno\r\n\x1b]133;C\x07a\r\nb\r\nc\r\n\x1b]133;D;0\x07\
            \x1b]133;A\x07$ \x1b]133;B\x07dos\r\n\x1b]133;C\x07d\r\n\x1b]133;D;1\x07\x1b]133;A\x07$ \x1b]133;B\x07";
        let mut ini = 0;
        for (fin, m) in esc.pasar(datos) {
            p.advance(&mut t, &datos[ini..fin]);
            ini = fin;
            o.registrar(&t, m);
        }
        p.advance(&mut t, &datos[ini..]);
        // Sin plegar: cada fila es su línea; las 4 primeras son de «uno», las 2 siguientes de «dos».
        let (lineas, bloques) = calcular_vista(&t, &o, false);
        assert_eq!(lineas, (0..8).collect::<Vec<_>>());
        assert_eq!(&bloques[..7], &[Some(0), Some(0), Some(0), Some(0), Some(4), Some(4), None]);
        // Plegada «uno»: sus 3 líneas de salida desaparecen y lo de abajo sube.
        o.buscar_mut(0).unwrap().plegada = true;
        let (lineas, bloques) = calcular_vista(&t, &o, false);
        assert_eq!(&lineas[..5], &[0, 4, 5, 6, 7]);
        assert_eq!(&bloques[..4], &[Some(0), Some(4), Some(4), None]);
        assert_eq!(lineas[7], VACIA);
    }

    #[test]
    fn la_busqueda_es_literal() {
        assert_eq!(escapar("a.b*(c)"), "a\\.b\\*\\(c\\)");
    }
}
