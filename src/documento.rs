//! Lo común a los editores de Lumen (`lumen texto` y `lumen biacodigo`):
//! un documento (GtkSourceView + su archivo), leer y escribir archivos, las
//! preferencias del editor y las barras de buscar/reemplazar e ir a la línea.

use crate::barra::{boton_icono, clase};
use gtk::prelude::*;
use gtk::{gio, glib, pango};
use sourceview5::prelude::*;
use std::cell::{Cell, RefCell};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::SystemTime;

pub const TAM_FUENTE: f64 = 11.0;
/// Archivos más grandes se abren solo tras preguntar.
pub const GRANDE: u64 = 20 * 1024 * 1024;

// ── Preferencias ────────────────────────────────────────────────────────────

#[derive(Clone, Debug, PartialEq)]
pub struct Prefs {
    pub ajuste: bool,
    pub mapa: bool,
    pub numeros: bool,
    pub margen: bool,
    pub espacios: bool,
    pub sangria: u32,
    pub zoom: f64,
    /// Formatear al guardar (Código de Lumen, con el servidor del lenguaje).
    pub formatear: bool,
}

impl Default for Prefs {
    fn default() -> Self {
        Self { ajuste: true, mapa: true, numeros: true, margen: false, espacios: true, sangria: 4, zoom: 1.0, formatear: false }
    }
}

impl Prefs {
    /// Lee `ruta`; lo que falte o no se entienda queda como en `base`.
    pub fn leer(ruta: &Path, base: Prefs) -> Prefs {
        let mut p = base;
        let Ok(txt) = std::fs::read_to_string(ruta) else { return p };
        p.leer_texto(&txt);
        p
    }

    fn leer_texto(&mut self, txt: &str) {
        for linea in txt.lines() {
            let Some((k, v)) = linea.split_once('=') else { continue };
            let (k, v) = (k.trim(), v.trim());
            let si = v == "true";
            match k {
                "ajuste" => self.ajuste = si,
                "mapa" => self.mapa = si,
                "numeros" => self.numeros = si,
                "margen" => self.margen = si,
                "espacios" => self.espacios = si,
                "sangria" => self.sangria = v.parse().unwrap_or(4).clamp(1, 16),
                "formatear" => self.formatear = si,
                "zoom" => self.zoom = v.parse().unwrap_or(1.0f64).clamp(0.5, 3.0),
                _ => {}
            }
        }
    }

    fn texto(&self) -> String {
        format!(
            "ajuste = {}\nmapa = {}\nnumeros = {}\nmargen = {}\nespacios = {}\nsangria = {}\nzoom = {:.2}\nformatear = {}\n",
            self.ajuste, self.mapa, self.numeros, self.margen, self.espacios, self.sangria, self.zoom, self.formatear
        )
    }

    pub fn guardar(&self, ruta: &Path) {
        if let Some(dir) = ruta.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(ruta, self.texto());
    }
}

thread_local! {
    /// Hoja con el tamaño de letra (el zoom es el mismo en todas las ventanas).
    static LETRA: gtk::CssProvider = gtk::CssProvider::new();
}

/// Pone la hoja de la letra en la pantalla (una vez, al arrancar).
pub fn instalar_letra() {
    if let Some(pantalla) = gtk::gdk::Display::default() {
        LETRA.with(|c| gtk::style_context_add_provider_for_display(&pantalla, c, gtk::STYLE_PROVIDER_PRIORITY_USER + 20));
    }
}

pub fn poner_letra(zoom: f64) {
    let tam = TAM_FUENTE * zoom;
    // La regla global `* { font-size }` de Lumen pisaría también la letra
    // diminuta del mapa: se le devuelve aquí, con más prioridad.
    LETRA.with(|c| {
        c.load_from_string(&format!(
            "textview.texto-vista {{ font-family: \"Adwaita Mono\", monospace; font-size: {tam:.1}pt; }}\n\
             textview.texto-mapa {{ font-family: \"BuilderBlocks\"; font-size: 1pt; }}"
        ))
    });
}

// ── Leer archivos ───────────────────────────────────────────────────────────

/// Lo que hay en un archivo de texto.
#[derive(Debug, PartialEq)]
pub struct Leido {
    pub texto: String,
    /// No era UTF-8 y se leyó como Latin-1 / Windows-1252.
    pub convertido: bool,
}

/// Lee un archivo de texto. Uno que no existe vale como vacío (se crea al guardar).
pub fn leer_archivo(ruta: &Path) -> Result<Leido, String> {
    match std::fs::read(ruta) {
        Ok(bytes) => {
            if bytes.iter().take(8000).any(|b| *b == 0) {
                return Err(format!("«{}» parece un archivo binario: no lo abro.", ruta.display()));
            }
            Ok(match String::from_utf8(bytes) {
                Ok(texto) => Leido { texto, convertido: false },
                Err(e) => Leido { texto: latin1(e.as_bytes()), convertido: true },
            })
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Leido { texto: String::new(), convertido: false }),
        Err(e) => Err(format!("No pude abrir «{}»: {e}", ruta.display())),
    }
}

/// Decodifica bytes que no son UTF-8 como Latin-1 / Windows-1252 (lo más
/// habitual en archivos viejos en español).
pub fn latin1(bytes: &[u8]) -> String {
    const CP1252: [char; 32] = [
        '€', '\u{81}', '‚', 'ƒ', '„', '…', '†', '‡', 'ˆ', '‰', 'Š', '‹', 'Œ', '\u{8d}', 'Ž', '\u{8f}', '\u{90}', '‘',
        '’', '“', '”', '•', '–', '—', '˜', '™', 'š', '›', 'œ', '\u{9d}', 'ž', 'Ÿ',
    ];
    bytes
        .iter()
        .map(|&b| match b {
            0x80..=0x9f => CP1252[(b - 0x80) as usize],
            _ => b as char,
        })
        .collect()
}

fn sello_de(ruta: &Path) -> Option<SystemTime> {
    std::fs::metadata(ruta).and_then(|m| m.modified()).ok()
}

// ── Documento ───────────────────────────────────────────────────────────────

/// Un archivo abierto: su vista, su búfer, el mapa lateral y la búsqueda.
pub struct Documento {
    pub vista: sourceview5::View,
    pub buf: sourceview5::Buffer,
    pub mapa: sourceview5::Map,
    /// Vista + mapa: lo que se mete en la ventana.
    pub pagina: gtk::Box,
    pub archivo: RefCell<Option<gio::File>>,
    /// El archivo no era UTF-8 y se convirtió al abrirlo.
    pub convertido: Cell<bool>,
    pub busqueda: sourceview5::SearchContext,
    /// Fecha de modificación del archivo cuando lo leímos o guardamos: si
    /// cambia, alguien lo tocó fuera.
    sello: Cell<Option<SystemTime>>,
    /// Otra vista del mismo texto (la del editor dividido) que tiene el foco.
    vista_activa: RefCell<Option<sourceview5::View>>,
    /// Mensajes de los problemas marcados, por línea (desde 0).
    mensajes: RefCell<std::collections::HashMap<i32, String>>,
}

/// Un problema que marcar en el texto (ver `Documento::poner_problemas`).
pub struct Marca {
    /// Línea y columna desde 1.
    pub linea: i32,
    pub columna: i32,
    pub error: bool,
    pub mensaje: String,
}

const MARCA_ERROR: &str = "problema-error";
const MARCA_AVISO: &str = "problema-aviso";

/// Lo común a cualquier vista de un documento (la principal o la del
/// editor dividido).
pub fn preparar_vista(vista: &sourceview5::View) {
    vista.add_css_class("texto-vista");
    vista.set_monospace(true);
    vista.set_highlight_current_line(true);
    vista.set_auto_indent(true);
    vista.set_smart_backspace(true);
    vista.set_smart_home_end(sourceview5::SmartHomeEndType::Before);
    vista.set_right_margin_position(100);
    vista.set_left_margin(6);
    vista.set_top_margin(4);
    vista.set_bottom_margin(120);
    vista.set_hexpand(true);
    vista.set_vexpand(true);
}

pub fn aplicar_prefs_vista(vista: &sourceview5::View, p: &Prefs) {
    vista.set_wrap_mode(if p.ajuste { gtk::WrapMode::WordChar } else { gtk::WrapMode::None });
    vista.set_show_line_numbers(p.numeros);
    vista.set_show_right_margin(p.margen);
    vista.set_insert_spaces_instead_of_tabs(p.espacios);
    vista.set_tab_width(p.sangria);
    vista.set_indent_width(p.sangria as i32);
}

impl Documento {
    pub fn nuevo(prefs: &Prefs, archivo: Option<gio::File>) -> Rc<Self> {
        let buf = sourceview5::Buffer::new(None::<&gtk::TextTagTable>);
        buf.set_highlight_matching_brackets(true);
        buf.set_highlight_syntax(true);
        let vista = sourceview5::View::with_buffer(&buf);
        preparar_vista(&vista);
        let rollo = gtk::ScrolledWindow::builder().child(&vista).hexpand(true).vexpand(true).build();
        let mapa = sourceview5::Map::new();
        mapa.set_view(&vista);
        mapa.add_css_class("texto-mapa");
        // Sin esto el mapa reclama el ancho sobrante y deja la vista en nada.
        mapa.set_hexpand(false);
        mapa.set_halign(gtk::Align::End);
        let pagina = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        pagina.append(&rollo);
        pagina.append(&mapa);

        let ajustes_busqueda = sourceview5::SearchSettings::new();
        ajustes_busqueda.set_wrap_around(true);
        let busqueda = sourceview5::SearchContext::new(&buf, Some(&ajustes_busqueda));
        busqueda.set_highlight(false);

        let d = Rc::new(Self {
            vista,
            buf,
            mapa,
            pagina,
            archivo: RefCell::new(archivo),
            convertido: Cell::new(false),
            busqueda,
            sello: Cell::new(None),
            vista_activa: RefCell::new(None),
            mensajes: RefCell::default(),
        });
        // Iconos de error y aviso en el margen, con el mensaje al pasar el ratón.
        for (categoria, icono, prioridad) in [(MARCA_ERROR, "dialog-error-symbolic", 20), (MARCA_AVISO, "dialog-warning-symbolic", 10)] {
            let atributos = sourceview5::MarkAttributes::new();
            atributos.set_icon_name(icono);
            let w = Rc::downgrade(&d);
            atributos.connect_query_tooltip_text(move |_, marca| {
                let Some(d) = w.upgrade() else { return String::new() };
                let linea = d.buf.iter_at_mark(marca).line();
                d.mensajes.borrow().get(&linea).cloned().unwrap_or_default()
            });
            d.vista.set_mark_attributes(categoria, &atributos, prioridad);
        }
        d.poner_esquema(None);
        d.aplicar_prefs(prefs);
        d
    }

    /// Esquema de colores de GtkSourceView; sin nombre, el del tema de Lumen
    /// (el mismo que la terminal: ver `terminal::colores::esquema_editor`).
    pub fn poner_esquema(&self, nombre: Option<&str>) {
        let defecto = if crate::ajustes::actual().modo == "claro" { "Adwaita" } else { "Adwaita-dark" };
        let gestor = sourceview5::StyleSchemeManager::default();
        let e = nombre
            .and_then(|n| gestor.scheme(n))
            .or_else(crate::terminal::colores::esquema_editor)
            .or_else(|| gestor.scheme(defecto));
        if let Some(e) = e {
            self.buf.set_style_scheme(Some(&e));
        }
    }

    pub fn nombre(&self) -> String {
        self.archivo
            .borrow()
            .as_ref()
            .and_then(|f| f.basename())
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Sin título".into())
    }

    pub fn ruta(&self) -> Option<PathBuf> {
        self.archivo.borrow().as_ref().and_then(|f| f.path())
    }

    pub fn es(&self, f: &gio::File) -> bool {
        self.archivo.borrow().as_ref().is_some_and(|a| a.equal(f))
    }

    /// Vacío, sin archivo y sin tocar: se puede reutilizar para abrir otro.
    pub fn vacio(&self) -> bool {
        self.archivo.borrow().is_none() && !self.buf.is_modified() && self.buf.char_count() == 0
    }

    pub fn aplicar_prefs(&self, p: &Prefs) {
        self.mapa.set_visible(p.mapa);
        aplicar_prefs_vista(&self.vista, p);
    }

    /// La vista con la que se está trabajando: la del editor dividido si
    /// tiene el foco; si no, la principal.
    pub fn vista_enfocada(&self) -> sourceview5::View {
        self.vista_activa.borrow().clone().unwrap_or_else(|| self.vista.clone())
    }

    pub fn poner_vista_activa(&self, vista: Option<&sourceview5::View>) {
        *self.vista_activa.borrow_mut() = vista.cloned();
    }

    /// Cambia todo el texto de una vez (un solo paso para Ctrl+Z), dejando
    /// el cursor en la misma línea.
    pub fn cambiar_texto(&self, nuevo: &str) {
        let (l, c) = self.posicion();
        self.buf.begin_user_action();
        let (mut a, mut b) = (self.buf.start_iter(), self.buf.end_iter());
        self.buf.delete(&mut a, &mut b);
        let mut a = self.buf.start_iter();
        self.buf.insert(&mut a, nuevo);
        self.buf.end_user_action();
        self.ir_a(l, c);
    }

    /// Selecciona de la columna `desde` a `hasta` (en caracteres, desde 0) de
    /// la línea `linea` (desde 1) y la enseña.
    pub fn seleccionar(&self, linea: i32, desde: usize, hasta: usize) {
        let l = (linea.max(1) - 1).min(self.buf.line_count() - 1);
        let Some(mut a) = self.buf.iter_at_line(l) else { return };
        let largo = a.chars_in_line().max(0) as usize;
        let mut b = a;
        a.set_line_offset(desde.min(largo) as i32);
        b.set_line_offset(hasta.min(largo) as i32);
        self.buf.select_range(&b, &a);
        self.ensenar_cursor();
    }

    /// Desplaza la vista hasta el cursor (a un 40 % de la altura, sin pasar
    /// de los bordes del texto).
    ///
    /// La cuenta se hace aquí y no con `scroll_to_mark` de GTK: una vista
    /// recién puesta en la ventana aún no tiene tamaño, GTK aún no ha medido
    /// las líneas, y su desplazamiento podía dejar la vista en cualquier
    /// sitio (al final de un archivo corto, a medio camino en uno largo).
    /// Se repite en cada fotograma hasta que la vista se queda quieta.
    pub fn ensenar_cursor(&self) {
        let vista = self.vista_enfocada();
        let marca = self.buf.get_insert();
        if vista.height() > 0 {
            colocar(vista.upcast_ref(), &marca);
        }
        let quietos = Cell::new(0u32);
        let vueltas = Cell::new(0u32);
        let m = marca.downgrade();
        vista.add_tick_callback(move |v, _| {
            vueltas.set(vueltas.get() + 1);
            let Some(m) = m.upgrade() else { return glib::ControlFlow::Break };
            if v.height() == 0 {
                return if vueltas.get() > 120 { glib::ControlFlow::Break } else { glib::ControlFlow::Continue };
            }
            let movida = colocar(v.upcast_ref(), &m);
            quietos.set(if movida { 0 } else { quietos.get() + 1 });
            if quietos.get() >= 2 || vueltas.get() > 120 { glib::ControlFlow::Break } else { glib::ControlFlow::Continue }
        });
    }

    pub fn poner_lenguaje(&self, nombre_archivo: Option<&str>, tipo: Option<&str>) {
        let gestor = sourceview5::LanguageManager::default();
        let lenguaje = gestor.guess_language(nombre_archivo, tipo);
        self.buf.set_language(lenguaje.as_ref());
    }

    pub fn texto(&self) -> glib::GString {
        self.buf.text(&self.buf.start_iter(), &self.buf.end_iter(), true)
    }

    /// Pone lo leído de `f` (sin deshacer posible, sin marcar como modificado).
    pub fn cargar(&self, f: &gio::File, leido: Leido) {
        *self.archivo.borrow_mut() = Some(f.clone());
        self.buf.begin_irreversible_action();
        self.buf.set_text(&leido.texto);
        self.buf.end_irreversible_action();
        self.buf.place_cursor(&self.buf.start_iter());
        self.buf.set_modified(false);
        self.convertido.set(leido.convertido);
        let nombre = f.basename().map(|n| n.to_string_lossy().into_owned());
        let muestra = leido.texto.as_bytes().get(..leido.texto.len().min(4096)).unwrap_or(&[]);
        let tipo = gio::content_type_guess(nombre.as_deref(), muestra).0;
        self.poner_lenguaje(nombre.as_deref(), Some(tipo.as_str()));
        self.sello.set(f.path().and_then(|r| sello_de(&r)));
    }

    /// Escribe el documento en `destino`. `replace_contents` escribe en un
    /// temporal y lo renombra: nunca deja el archivo a medias, y conserva los
    /// permisos del original.
    pub async fn escribir(&self, destino: &gio::File) -> Result<(), glib::Error> {
        let texto = self.texto();
        destino
            .replace_contents_future(texto.as_bytes().to_vec(), None, false, gio::FileCreateFlags::NONE)
            .await
            .map_err(|(_, e)| e)?;
        let nuevo = !self.es(destino);
        *self.archivo.borrow_mut() = Some(destino.clone());
        self.convertido.set(false);
        self.buf.set_modified(false);
        if nuevo && self.buf.language().is_none() {
            let nombre = destino.basename().map(|n| n.to_string_lossy().into_owned());
            self.poner_lenguaje(nombre.as_deref(), None);
        }
        self.sello.set(destino.path().and_then(|r| sello_de(&r)));
        Ok(())
    }

    /// ¿Alguien cambió (o borró) el archivo en disco desde que lo leímos?
    pub fn cambiado_fuera(&self) -> bool {
        let Some(ruta) = self.ruta() else { return false };
        let Some(antes) = self.sello.get() else { return false };
        sello_de(&ruta) != Some(antes)
    }

    /// Marca problemas (errores del compilador, de las pruebas…): icono en
    /// el margen, subrayado ondulado desde la columna hasta el final de la
    /// palabra, y el mensaje al pasar el ratón por el icono. Quita los de antes.
    pub fn poner_problemas(&self, marcas: &[Marca]) {
        let (inicio, fin) = (self.buf.start_iter(), self.buf.end_iter());
        self.buf.remove_source_marks(&inicio, &fin, None);
        let tabla = self.buf.tag_table();
        for (nombre, color) in [(MARCA_ERROR, "#ff5f57"), (MARCA_AVISO, "#e5c07b")] {
            if tabla.lookup(nombre).is_none() {
                let rgba = gtk::gdk::RGBA::parse(color).ok();
                let etiqueta = gtk::TextTag::builder().name(nombre).underline(pango::Underline::Error).build();
                etiqueta.set_underline_rgba(rgba.as_ref());
                tabla.add(&etiqueta);
            }
            self.buf.remove_tag_by_name(nombre, &inicio, &fin);
        }
        let mut mensajes = std::collections::HashMap::new();
        self.vista.set_show_line_marks(!marcas.is_empty());
        let total = self.buf.line_count();
        for m in marcas {
            let l = m.linea - 1;
            if l < 0 || l >= total {
                continue;
            }
            let Some(principio) = self.buf.iter_at_line(l) else { continue };
            let categoria = if m.error { MARCA_ERROR } else { MARCA_AVISO };
            // Una línea con error y aviso se queda con el error.
            let entrada = mensajes.entry(l).or_insert_with(String::new);
            if !entrada.is_empty() {
                entrada.push('\n');
            }
            entrada.push_str(&m.mensaje);
            self.buf.create_source_mark(None, categoria, &principio);
            let mut a = principio;
            let largo = a.chars_in_line();
            a.set_line_offset((m.columna - 1).clamp(0, (largo - 1).max(0)));
            // Sin columna (Python no la da): desde lo primero que no es sangría.
            if m.columna <= 1 {
                while a.line() == l && !a.ends_line() && a.char().is_whitespace() {
                    a.forward_char();
                }
            }
            let mut b = a;
            if !b.ends_word() && !b.forward_word_end() || b.line() != l {
                b = a;
                b.forward_to_line_end();
            }
            if b.offset() == a.offset() {
                b.forward_to_line_end();
            }
            self.buf.apply_tag_by_name(categoria, &a, &b);
        }
        *self.mensajes.borrow_mut() = mensajes;
    }

    /// Avisar cuando cambie el lenguaje del coloreado.
    pub fn al_cambiar_lenguaje(&self, f: impl Fn() + 'static) {
        self.buf.connect_language_notify(move |_| f());
    }

    /// El archivo desapareció del disco: lo de la pestaña se conserva y, al
    /// cerrar, se pregunta si guardarlo.
    pub fn quedarse_sin_archivo(&self) {
        self.aceptar_cambio_fuera();
        self.buf.set_modified(true);
    }

    /// Da por visto el cambio de fuera (el usuario decidió quedarse con lo suyo).
    pub fn aceptar_cambio_fuera(&self) {
        self.sello.set(self.ruta().and_then(|r| sello_de(&r)));
    }

    /// Vuelve a leer el archivo del disco, dejando el cursor en la misma línea.
    pub fn recargar(&self) -> Result<(), String> {
        let Some(f) = self.archivo.borrow().clone() else { return Ok(()) };
        let Some(ruta) = f.path() else { return Ok(()) };
        let leido = leer_archivo(&ruta)?;
        let linea = self.buf.iter_at_offset(self.buf.cursor_position()).line();
        let lenguaje = self.buf.language();
        self.cargar(&f, leido);
        if lenguaje.is_some() {
            self.buf.set_language(lenguaje.as_ref());
        }
        self.ir_a(linea + 1, 1);
        Ok(())
    }

    /// Lleva el cursor a la línea y columna (desde 1) y la enseña.
    pub fn ir_a(&self, linea: i32, columna: i32) {
        let total = self.buf.line_count();
        let l = (linea.max(1) - 1).min(total - 1);
        if let Some(mut it) = self.buf.iter_at_line(l) {
            let fin = it.chars_in_line().max(1) - 1;
            it.set_line_offset((columna - 1).clamp(0, fin.max(0)));
            self.buf.place_cursor(&it);
            self.ensenar_cursor();
        }
    }

    /// Línea y columna (desde 1) del cursor.
    pub fn posicion(&self) -> (i32, i32) {
        let it = self.buf.iter_at_offset(self.buf.cursor_position());
        (it.line() + 1, self.vista.visual_column(&it) as i32 + 1)
    }
}

/// Pone la marca a un 40 % de la altura (dentro de los bordes) y, a lo
/// ancho, a la vista sin mover nada si la columna cabe desde el margen
/// izquierdo. `true` si movió algo.
fn colocar(v: &gtk::TextView, m: &gtk::TextMark) -> bool {
    let Some(buf) = m.buffer() else { return false };
    let sitio = v.iter_location(&buf.iter_at_mark(m));
    let mut movida = false;
    if let Some(a) = v.vadjustment() {
        let alto = a.page_size();
        let tope = (a.upper() - alto).max(a.lower());
        let deseado = (sitio.y() as f64 - alto * 0.4).clamp(a.lower(), tope);
        if (a.value() - deseado).abs() > 2.0 {
            a.set_value(deseado);
            movida = true;
        }
    }
    if let Some(a) = v.hadjustment() {
        let ancho = a.page_size();
        let (x, fin) = (sitio.x() as f64, (sitio.x() + sitio.width()) as f64);
        let deseado = if fin < ancho - 40.0 {
            a.lower()
        } else if x < a.value() || fin > a.value() + ancho {
            (x - ancho * 0.3).clamp(a.lower(), (a.upper() - ancho).max(a.lower()))
        } else {
            a.value()
        };
        if (a.value() - deseado).abs() > 2.0 {
            a.set_value(deseado);
            movida = true;
        }
    }
    movida
}

// ── Buscar, reemplazar, ir a la línea ──────────────────────────────────────

type Actual = Rc<dyn Fn() -> Option<Rc<Documento>>>;

/// Las barras de abajo del editor: buscar/reemplazar en el documento actual
/// e ir a una línea. La ventana dice cuál es el documento actual.
pub struct Busqueda {
    /// Las dos barras, para meterlas debajo de los documentos.
    pub caja: gtk::Box,
    barra_buscar: gtk::Revealer,
    buscar: gtk::SearchEntry,
    reemplazar: gtk::Entry,
    fila_reemplazar: gtk::Box,
    cuenta: gtk::Label,
    mayus: gtk::ToggleButton,
    barra_linea: gtk::Revealer,
    linea: gtk::Entry,
    actual: Actual,
    /// Para contar cosas («12 reemplazos») en el pie de la ventana.
    avisar: Rc<dyn Fn(&str)>,
}

impl Busqueda {
    pub fn nueva(actual: impl Fn() -> Option<Rc<Documento>> + 'static, avisar: impl Fn(&str) + 'static) -> Rc<Self> {
        let buscar = gtk::SearchEntry::new();
        buscar.set_placeholder_text(Some("Buscar…"));
        buscar.set_hexpand(true);
        buscar.set_search_delay(150);
        let cuenta = gtk::Label::new(None);
        cuenta.add_css_class("tenue");
        cuenta.add_css_class("cifra");
        let mayus = gtk::ToggleButton::with_label("Aa");
        mayus.add_css_class("plano");
        mayus.set_tooltip_text(Some("Distinguir mayúsculas"));
        let b_ant = boton_icono("go-up-symbolic", "Anterior (Mayús+Intro)");
        let b_sig = boton_icono("go-down-symbolic", "Siguiente (Intro)");
        let b_reemp = boton_icono("edit-find-replace-symbolic", "Reemplazar (Ctrl+H)");
        let b_cerrar = boton_icono("window-close-symbolic", "Cerrar (Esc)");
        let fila_buscar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        for w in [
            buscar.upcast_ref::<gtk::Widget>(),
            cuenta.upcast_ref(),
            mayus.upcast_ref(),
            b_ant.upcast_ref(),
            b_sig.upcast_ref(),
            b_reemp.upcast_ref(),
            b_cerrar.upcast_ref(),
        ] {
            fila_buscar.append(w);
        }
        let reemplazar = gtk::Entry::new();
        reemplazar.set_placeholder_text(Some("Reemplazar por…"));
        reemplazar.set_hexpand(true);
        let b_uno = gtk::Button::with_label("Reemplazar");
        let b_todos = gtk::Button::with_label("Todos");
        for b in [&b_uno, &b_todos] {
            b.add_css_class("ajustes-boton");
        }
        let fila_reemplazar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        fila_reemplazar.append(&reemplazar);
        fila_reemplazar.append(&b_uno);
        fila_reemplazar.append(&b_todos);
        fila_reemplazar.set_visible(false);
        let caja_buscar = gtk::Box::new(gtk::Orientation::Vertical, 6);
        caja_buscar.add_css_class("terminal-busqueda");
        caja_buscar.append(&fila_buscar);
        caja_buscar.append(&fila_reemplazar);
        let barra_buscar = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .transition_duration(140)
            .child(&caja_buscar)
            .build();

        let linea = gtk::Entry::new();
        linea.set_placeholder_text(Some("Ir a la línea (o línea:columna)"));
        linea.set_input_purpose(gtk::InputPurpose::Number);
        linea.set_hexpand(true);
        let caja_linea = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        caja_linea.add_css_class("terminal-busqueda");
        caja_linea.append(&linea);
        let barra_linea = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .transition_duration(140)
            .child(&caja_linea)
            .build();

        let caja = gtk::Box::new(gtk::Orientation::Vertical, 0);
        caja.append(&barra_buscar);
        caja.append(&barra_linea);

        let b = Rc::new(Self {
            caja,
            barra_buscar,
            buscar,
            reemplazar,
            fila_reemplazar,
            cuenta,
            mayus,
            barra_linea,
            linea,
            actual: Rc::new(actual),
            avisar: Rc::new(avisar),
        });

        let conectar = |boton: &gtk::Button, f: fn(&Busqueda)| {
            let w = Rc::downgrade(&b);
            boton.connect_clicked(move |_| {
                if let Some(b) = w.upgrade() {
                    f(&b);
                }
            });
        };
        conectar(&b_reemp, |b| b.mostrar_busqueda(true));
        conectar(&b_cerrar, |b| b.cerrar());
        conectar(&b_sig, |b| b.siguiente(true));
        conectar(&b_ant, |b| b.siguiente(false));
        conectar(&b_uno, |b| b.reemplazar_uno());
        conectar(&b_todos, |b| b.reemplazar_todos());
        b.buscar.connect_search_changed({
            let w = Rc::downgrade(&b);
            move |_| {
                if let Some(b) = w.upgrade() {
                    b.poner();
                    b.siguiente_desde_seleccion();
                }
            }
        });
        b.mayus.connect_toggled({
            let w = Rc::downgrade(&b);
            move |_| {
                if let Some(b) = w.upgrade() {
                    b.poner();
                }
            }
        });
        b.buscar.connect_activate({
            let w = Rc::downgrade(&b);
            move |_| {
                if let Some(b) = w.upgrade() {
                    b.siguiente(true);
                }
            }
        });
        b.reemplazar.connect_activate({
            let w = Rc::downgrade(&b);
            move |_| {
                if let Some(b) = w.upgrade() {
                    b.reemplazar_uno();
                }
            }
        });
        b.linea.connect_activate({
            let w = Rc::downgrade(&b);
            move |e| {
                if let Some(b) = w.upgrade() {
                    b.ir_a_linea(&e.text());
                }
            }
        });
        b
    }

    /// Para cada documento nuevo: la cuenta de resultados se repinta sola.
    pub fn vigilar(self: &Rc<Self>, d: &Rc<Documento>) {
        let (b, dd) = (Rc::downgrade(self), Rc::downgrade(d));
        d.busqueda.connect_occurrences_count_notify(move |_| {
            if let (Some(b), Some(d)) = (b.upgrade(), dd.upgrade())
                && (b.actual)().is_some_and(|a| Rc::ptr_eq(&a, &d))
            {
                b.pintar_cuenta(&d);
            }
        });
    }

    /// La ventana cambió de documento.
    pub fn cambiado(&self, antes: Option<&Rc<Documento>>) {
        if let Some(a) = antes {
            a.busqueda.set_highlight(false);
        }
        if self.barra_buscar.reveals_child() {
            self.poner();
        }
    }

    pub fn abierta(&self) -> bool {
        self.barra_buscar.reveals_child() || self.barra_linea.reveals_child()
    }

    /// Atajos de las barras. `true` si la tecla era suya.
    pub fn tecla(&self, ctrl: bool, mayus: bool, nombre: &str) -> bool {
        match (ctrl, mayus, nombre) {
            (true, false, "f") => self.mostrar_busqueda(false),
            (true, false, "h") => self.mostrar_busqueda(true),
            (true, false, "g") => self.mostrar_linea(),
            (false, _, "escape") if self.abierta() => self.cerrar(),
            (false, false, "f3") => self.siguiente(true),
            (false, true, "f3") => self.siguiente(false),
            (false, true, "return") if self.buscar.has_focus() => self.siguiente(false),
            _ => return false,
        }
        true
    }

    pub fn mostrar_busqueda(&self, con_reemplazo: bool) {
        self.barra_linea.set_reveal_child(false);
        self.fila_reemplazar.set_visible(con_reemplazo);
        self.barra_buscar.set_reveal_child(true);
        // Lo seleccionado (si es una sola línea) es lo que se busca.
        if let Some(d) = (self.actual)()
            && let Some((a, b)) = d.buf.selection_bounds()
        {
            let sel = d.buf.text(&a, &b, false);
            if !sel.is_empty() && !sel.contains('\n') {
                self.buscar.set_text(&sel);
            }
        }
        self.buscar.grab_focus();
        self.buscar.select_region(0, -1);
        self.poner();
    }

    pub fn cerrar(&self) {
        self.barra_buscar.set_reveal_child(false);
        self.barra_linea.set_reveal_child(false);
        if let Some(d) = (self.actual)() {
            d.busqueda.set_highlight(false);
            d.vista_enfocada().grab_focus();
        }
    }

    fn poner(&self) {
        let Some(d) = (self.actual)() else { return };
        let ajustes = d.busqueda.settings();
        let texto = self.buscar.text();
        ajustes.set_search_text((!texto.is_empty()).then_some(texto.as_str()));
        ajustes.set_case_sensitive(self.mayus.is_active());
        d.busqueda.set_highlight(true);
        self.pintar_cuenta(&d);
    }

    fn pintar_cuenta(&self, d: &Rc<Documento>) {
        let n = d.busqueda.occurrences_count();
        let texto = if self.buscar.text().is_empty() {
            String::new()
        } else if n < 0 {
            "…".into()
        } else if n == 0 {
            "Sin resultados".into()
        } else {
            match d.buf.selection_bounds() {
                Some((a, b)) if d.busqueda.occurrence_position(&a, &b) > 0 => {
                    format!("{} de {n}", d.busqueda.occurrence_position(&a, &b))
                }
                _ => format!("{n}"),
            }
        };
        clase(&self.cuenta, "aviso", n == 0 && !self.buscar.text().is_empty());
        self.cuenta.set_text(&texto);
    }

    /// Al escribir en el buscador: la primera coincidencia desde el cursor.
    fn siguiente_desde_seleccion(&self) {
        let Some(d) = (self.actual)() else { return };
        let desde = d.buf.selection_bounds().map(|(a, _)| a).unwrap_or_else(|| d.buf.iter_at_offset(d.buf.cursor_position()));
        if let Some((a, b, _)) = d.busqueda.forward(&desde) {
            self.elegir_resultado(&d, &a, &b);
        }
    }

    pub fn siguiente(&self, adelante: bool) {
        let Some(d) = (self.actual)() else { return };
        if self.buscar.text().is_empty() {
            return;
        }
        let (ini, fin) = d.buf.selection_bounds().unwrap_or_else(|| {
            let c = d.buf.iter_at_offset(d.buf.cursor_position());
            (c, c)
        });
        let r = if adelante { d.busqueda.forward(&fin) } else { d.busqueda.backward(&ini) };
        if let Some((a, b, _)) = r {
            self.elegir_resultado(&d, &a, &b);
        }
    }

    fn elegir_resultado(&self, d: &Rc<Documento>, a: &gtk::TextIter, b: &gtk::TextIter) {
        d.buf.select_range(a, b);
        d.vista_enfocada().scroll_to_iter(&mut a.clone(), 0.2, false, 0.0, 0.5);
        self.pintar_cuenta(d);
    }

    fn reemplazar_uno(&self) {
        let Some(d) = (self.actual)() else { return };
        let nuevo = self.reemplazar.text();
        if let Some((mut a, mut b)) = d.buf.selection_bounds()
            && d.busqueda.occurrence_position(&a, &b) > 0
        {
            let _ = d.busqueda.replace(&mut a, &mut b, &nuevo);
        }
        self.siguiente(true);
    }

    fn reemplazar_todos(&self) {
        let Some(d) = (self.actual)() else { return };
        let nuevo = self.reemplazar.text();
        match d.busqueda.replace_all(&nuevo) {
            Ok(n) => (self.avisar)(&format!("{n} reemplazos")),
            Err(e) => (self.avisar)(e.message()),
        }
    }

    pub fn mostrar_linea(&self) {
        self.barra_buscar.set_reveal_child(false);
        self.barra_linea.set_reveal_child(true);
        self.linea.set_text("");
        self.linea.grab_focus();
    }

    fn ir_a_linea(&self, texto: &str) {
        let Some(d) = (self.actual)() else { return };
        if let Some((l, c)) = linea_columna(texto) {
            d.ir_a(l, c);
        }
        self.cerrar();
    }
}

/// «12» o «12:5» → (12, 5); la columna por defecto es 1.
pub fn linea_columna(texto: &str) -> Option<(i32, i32)> {
    let mut partes = texto.trim().split(':');
    let l = partes.next().and_then(|n| n.trim().parse::<i32>().ok())?;
    let c = partes.next().and_then(|n| n.trim().parse::<i32>().ok()).unwrap_or(1);
    Some((l, c))
}

// ── Selector de lenguaje (para el pie) ──────────────────────────────────────

pub struct SelectorLenguaje {
    pub desplegable: gtk::DropDown,
    ids: Vec<Option<String>>,
    /// Mientras se pinta el desplegable no se toma como un cambio del usuario.
    pintando: Cell<bool>,
}

impl SelectorLenguaje {
    pub fn nuevo(actual: impl Fn() -> Option<Rc<Documento>> + 'static) -> Rc<Self> {
        let gestor = sourceview5::LanguageManager::default();
        let mut pares: Vec<(String, Option<String>)> = gestor
            .language_ids()
            .iter()
            .filter_map(|id| gestor.language(id))
            .filter(|l| !l.is_hidden())
            .map(|l| (l.name().to_string(), Some(l.id().to_string())))
            .collect();
        pares.sort_by_key(|(n, _)| n.to_lowercase());
        pares.insert(0, ("Texto sin formato".into(), None));
        let nombres: Vec<&str> = pares.iter().map(|(n, _)| n.as_str()).collect();
        let desplegable = gtk::DropDown::from_strings(&nombres);
        desplegable.set_enable_search(true);
        desplegable.set_expression(Some(gtk::PropertyExpression::new(
            gtk::StringObject::static_type(),
            None::<gtk::Expression>,
            "string",
        )));
        desplegable.add_css_class("texto-lenguaje");
        desplegable.set_tooltip_text(Some("Lenguaje del coloreado"));
        let s = Rc::new(Self { desplegable, ids: pares.into_iter().map(|(_, id)| id).collect(), pintando: Cell::new(false) });
        s.desplegable.connect_selected_notify({
            let w = Rc::downgrade(&s);
            move |dd| {
                let Some(s) = w.upgrade() else { return };
                if s.pintando.get() {
                    return;
                }
                let Some(d) = actual() else { return };
                let id = s.ids.get(dd.selected() as usize).cloned().flatten();
                let l = id.and_then(|id| sourceview5::LanguageManager::default().language(&id));
                d.buf.set_language(l.as_ref());
            }
        });
        s
    }

    pub fn pintar(&self, d: &Documento) {
        let id = d.buf.language().map(|l| l.id().to_string());
        let i = self.ids.iter().position(|l| *l == id).unwrap_or(0);
        self.pintando.set(true);
        self.desplegable.set_selected(i as u32);
        self.pintando.set(false);
    }
}

/// Texto de la ficha de un documento: «● nombre» si tiene cambios.
pub fn titulo_ficha(d: &Documento) -> String {
    let nombre = d.nombre();
    if d.buf.is_modified() { format!("● {nombre}") } else { nombre }
}

/// Etiqueta para una ficha: corta por el medio si no cabe.
pub fn etiqueta_ficha() -> gtk::Label {
    let titulo = gtk::Label::new(Some("Sin título"));
    titulo.set_ellipsize(pango::EllipsizeMode::Middle);
    titulo.set_max_width_chars(24);
    titulo.set_hexpand(true);
    titulo
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn latin1_basico() {
        assert_eq!(latin1(b"a\xf1o \x80"), "año €");
    }

    #[test]
    fn prefs_ida_y_vuelta() {
        let p = Prefs { ajuste: false, mapa: false, numeros: true, margen: true, espacios: false, sangria: 2, zoom: 1.3, formatear: true };
        let mut q = Prefs::default();
        q.leer_texto(&p.texto());
        assert_eq!(p, q);
        // Lo raro se ignora o se recorta.
        let mut r = Prefs::default();
        r.leer_texto("sangria = 99\nzoom = nada\nbasura\n");
        assert_eq!(r.sangria, 16);
        assert_eq!(r.zoom, 1.0);
    }

    #[test]
    fn leer_archivos() {
        let dir = std::env::temp_dir().join(format!("lumen-doc-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let utf8 = dir.join("a.txt");
        std::fs::write(&utf8, "año\n").unwrap();
        assert_eq!(leer_archivo(&utf8).unwrap(), Leido { texto: "año\n".into(), convertido: false });
        let viejo = dir.join("b.txt");
        std::fs::write(&viejo, b"a\xf1o").unwrap();
        assert_eq!(leer_archivo(&viejo).unwrap(), Leido { texto: "año".into(), convertido: true });
        let bin = dir.join("c.bin");
        std::fs::write(&bin, b"ELF\0\0\x01").unwrap();
        assert!(leer_archivo(&bin).is_err());
        assert_eq!(leer_archivo(&dir.join("no-existe")).unwrap().texto, "");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lineas_y_columnas() {
        assert_eq!(linea_columna("12"), Some((12, 1)));
        assert_eq!(linea_columna(" 12:5 "), Some((12, 5)));
        assert_eq!(linea_columna("x"), None);
    }
}
