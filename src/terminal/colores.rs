//! Colores de la terminal nueva: la paleta de Lumen (la misma que la terminal
//! de siempre) y cómo se resuelve cada color que pide un programa.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, Rgb};
use gtk::gdk;
use gtk::gio::prelude::{FileExt, FileMonitorExt};
use std::cell::RefCell;

/// Color del texto y los 16 colores ANSI (8 normales y 8 vivos) del tema «Lumen».
pub const TEXTO: &str = "#f4f4f6";
pub const PALETA: [&str; 16] = [
    "#303036", "#e0434b", "#3fc57f", "#e9b824", "#4a94f0", "#b06bd0", "#2bb9d3", "#c8c8cc", "#6c6c78", "#f66a70",
    "#6fe3a1", "#f8dd66", "#7ab5ff", "#cf8ee6", "#6cd7ea", "#f6f5f4",
];

/// Un tema de colores para la terminal.
pub struct Tema {
    pub id: &'static str,
    pub nombre: &'static str,
    pub fondo: &'static str,
    pub texto: &'static str,
    pub ansi: [&'static str; 16],
}

/// «lumen» sigue a los ajustes de Lumen; los demás son fijos (todos oscuros).
/// El cursor y la selección llevan siempre el acento de Lumen.
pub const TEMAS: [Tema; 9] = [
    Tema { id: "lumen", nombre: "Lumen", fondo: "", texto: "", ansi: [""; 16] },
    Tema {
        id: "medianoche",
        nombre: "Medianoche",
        fondo: "#0e1320",
        texto: "#dfe6f2",
        ansi: [
            "#1c2333", "#ef5f6b", "#4fd18b", "#f2c14e", "#5aa2ff", "#b48cf2", "#3fc8de", "#c5cdd9", "#5c6880", "#ff7f89",
            "#78e3a8", "#ffd77a", "#85bbff", "#cfa9ff", "#7adcec", "#f2f5fa",
        ],
    },
    Tema {
        id: "bosque",
        nombre: "Bosque",
        fondo: "#0f1a14",
        texto: "#d4e8d8",
        ansi: [
            "#1e2e24", "#e06c6c", "#6fcf7f", "#e6c86e", "#6aa9d8", "#c68be0", "#5fc9b8", "#b8cfbd", "#4a6352", "#f08a8a",
            "#8fe39c", "#f2d98d", "#8cc2ec", "#d9a8f0", "#82dccd", "#e6f2e8",
        ],
    },
    Tema {
        id: "ambar",
        nombre: "Ámbar (retro)",
        fondo: "#120d05",
        texto: "#ffb000",
        ansi: [
            "#2a1d08", "#ff6b35", "#ffb000", "#ffd060", "#e09000", "#ff8c42", "#ffc040", "#ffb000", "#6b4a12", "#ff8a5c",
            "#ffc533", "#ffe08a", "#f0a830", "#ffa868", "#ffd070", "#ffe2a0",
        ],
    },
    Tema {
        id: "nord",
        nombre: "Nord",
        fondo: "#2e3440",
        texto: "#d8dee9",
        ansi: [
            "#3b4252", "#bf616a", "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#88c0d0", "#e5e9f0", "#4c566a", "#bf616a",
            "#a3be8c", "#ebcb8b", "#81a1c1", "#b48ead", "#8fbcbb", "#eceff4",
        ],
    },
    Tema {
        id: "gruvbox",
        nombre: "Gruvbox oscuro",
        fondo: "#282828",
        texto: "#ebdbb2",
        ansi: [
            "#282828", "#cc241d", "#98971a", "#d79921", "#458588", "#b16286", "#689d6a", "#a89984", "#928374", "#fb4934",
            "#b8bb26", "#fabd2f", "#83a598", "#d3869b", "#8ec07c", "#ebdbb2",
        ],
    },
    Tema {
        id: "catppuccin",
        nombre: "Catppuccin Mocha",
        fondo: "#1e1e2e",
        texto: "#cdd6f4",
        ansi: [
            "#45475a", "#f38ba8", "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#bac2de", "#585b70", "#f38ba8",
            "#a6e3a1", "#f9e2af", "#89b4fa", "#f5c2e7", "#94e2d5", "#a6adc8",
        ],
    },
    Tema {
        id: "tokyo",
        nombre: "Tokyo Night",
        fondo: "#1a1b26",
        texto: "#c0caf5",
        ansi: [
            "#15161e", "#f7768e", "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#a9b1d6", "#414868", "#f7768e",
            "#9ece6a", "#e0af68", "#7aa2f7", "#bb9af7", "#7dcfff", "#c0caf5",
        ],
    },
    Tema {
        id: "carbon",
        nombre: "Carbón",
        fondo: "#000000",
        texto: "#e8e8e8",
        ansi: [
            "#1c1c1c", "#ff5f5f", "#5fd75f", "#ffd75f", "#5fafff", "#d787ff", "#5fd7d7", "#c6c6c6", "#5a5a5a", "#ff8787",
            "#87ff87", "#ffff87", "#87d7ff", "#ffafff", "#87ffff", "#ffffff",
        ],
    },
];

thread_local! {
    static TEMA: RefCell<String> = RefCell::new(
        crate::terminal::situacion::opcion("tema").unwrap_or_else(|| "lumen".into()),
    );
    static CSS: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
    static OYENTES: RefCell<Vec<Box<dyn Fn()>>> = RefCell::new(Vec::new());
}

/// Llama a `f` cada vez que cambie el tema.
pub fn al_cambiar_tema(f: impl Fn() + 'static) {
    OYENTES.with(|o| o.borrow_mut().push(Box::new(f)));
}

pub fn tema_actual() -> String {
    TEMA.with(|t| t.borrow().clone())
}

pub fn poner_tema(id: &str) {
    TEMA.with(|t| *t.borrow_mut() = id.to_string());
    crate::terminal::situacion::poner_opcion("tema", id);
    aplicar_css();
    OYENTES.with(|o| {
        for f in o.borrow().iter() {
            f();
        }
    });
}

/// Las barras, la lateral y el editor toman el tono del tema (con «lumen», el de siempre).
pub fn aplicar_css() {
    let id = tema_actual();
    let css = TEMAS.iter().find(|t| t.id == id && t.id != "lumen").map(|t| {
        let fondo = hex(t.fondo);
        let texto = hex(t.texto);
        let negro = Rgb { r: 0, g: 0, b: 0 };
        let barras = mezcla(fondo, negro, 0.25);
        let editor = mezcla(fondo, texto, 0.04);
        let c = |r: Rgb| format!("#{:02x}{:02x}{:02x}", r.r, r.g, r.b);
        format!(
            "window.terminal-nueva {{ background: {f}; }}\n\
             window.terminal-nueva .terminal-tira, window.terminal-nueva .terminal-estado,\n\
             window.terminal-nueva .terminal-busqueda, window.terminal-nueva .terminal-lateral,\n\
             window.terminal-nueva .terminal-bia {{ background: {b}; }}\n\
             window.terminal-nueva .terminal-editor {{ background: {e}; }}\n\
             window.terminal-nueva .terminal-cabecera {{ background: alpha({b}, 0.95); }}\n\
             window.biacodigo {{ background: {v}; color: {t}; }}\n\
             window.biacodigo .terminal-lateral, window.biacodigo .terminal-bia,\n\
             window.biacodigo .biacodigo-bia {{ background: {b}; }}\n",
            f = c(fondo),
            b = c(barras),
            e = c(editor),
            v = c(mezcla(fondo, negro, 0.12)),
            t = c(texto),
        )
    });
    let Some(pantalla) = gdk::Display::default() else { return };
    CSS.with(|p| {
        let mut p = p.borrow_mut();
        let proveedor = p.get_or_insert_with(|| {
            let nuevo = gtk::CssProvider::new();
            // Por encima de la hoja de Lumen (USER + 10).
            gtk::style_context_add_provider_for_display(&pantalla, &nuevo, gtk::STYLE_PROVIDER_PRIORITY_USER + 30);
            nuevo
        });
        proveedor.load_from_string(css.as_deref().unwrap_or(""));
    });
}

// ── El tema en el editor (Código de Lumen, Texto, el editor de órdenes) ───────────

/// Vigila el tema elegido en OTRO programa de Lumen (la terminal y Código de Lumen
/// son procesos distintos y lo guardan en el mismo `terminal.conf`).
pub fn vigilar_tema() {
    thread_local! {
        static VIGIA: RefCell<Option<gtk::gio::FileMonitor>> = const { RefCell::new(None) };
    }
    if VIGIA.with(|v| v.borrow().is_some()) {
        return;
    }
    let archivo = gtk::gio::File::for_path(crate::terminal::situacion::ruta_opciones());
    let Ok(m) = archivo.monitor_file(gtk::gio::FileMonitorFlags::NONE, gtk::gio::Cancellable::NONE) else { return };
    m.connect_changed(|_, _, _, _| {
        let nuevo = crate::terminal::situacion::opcion("tema").unwrap_or_else(|| "lumen".into());
        if nuevo != tema_actual() {
            TEMA.with(|t| *t.borrow_mut() = nuevo);
            aplicar_css();
            OYENTES.with(|o| {
                for f in o.borrow().iter() {
                    f();
                }
            });
        }
    });
    VIGIA.with(|v| *v.borrow_mut() = Some(m));
}

fn color(c: Rgb) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r, c.g, c.b)
}

/// El esquema de colores de GtkSourceView hecho con los colores de un tema:
/// mismo fondo, mismo texto y los colores ANSI para cada clase de palabra.
pub fn esquema_xml(id: &str, nombre: &str, p: &Paleta) -> String {
    let a = &p.ansi;
    let (f, t) = (p.fondo, p.texto);
    let linea = mezcla(f, t, 0.05);
    let tenue_ = mezcla(f, t, 0.38);
    let comentario = mezcla(a[8], t, 0.25);
    let estilos: Vec<(&str, String)> = vec![
        ("text", format!("foreground=\"{}\" background=\"{}\"", color(t), color(f))),
        ("selection", format!("background=\"{}\"", color(p.seleccion()))),
        ("selection-unfocused", format!("background=\"{}\"", color(mezcla(f, p.acento, 0.25)))),
        ("cursor", format!("foreground=\"{}\"", color(p.acento))),
        ("current-line", format!("background=\"{}\"", color(linea))),
        ("line-numbers", format!("foreground=\"{}\" background=\"{}\"", color(tenue_), color(f))),
        ("current-line-number", format!("foreground=\"{}\" background=\"{}\" bold=\"true\"", color(t), color(linea))),
        ("right-margin", format!("foreground=\"{}\" background=\"{}\"", color(mezcla(f, t, 0.12)), color(mezcla(f, t, 0.02)))),
        ("draw-spaces", format!("foreground=\"{}\"", color(mezcla(f, t, 0.2)))),
        ("bracket-match", format!("background=\"{}\" bold=\"true\"", color(mezcla(f, p.acento, 0.35)))),
        ("bracket-mismatch", format!("foreground=\"{}\" underline=\"error\"", color(a[1]))),
        ("search-match", format!("background=\"{}\"", color(mezcla(f, a[3], 0.35)))),
        ("map-overlay", format!("background=\"{}\"", color(mezcla(f, t, 0.12)))),
        ("def:comment", format!("foreground=\"{}\" italic=\"true\"", color(comentario))),
        ("def:shebang", format!("foreground=\"{}\" bold=\"true\"", color(comentario))),
        ("def:doc-comment-element", format!("foreground=\"{}\" bold=\"true\"", color(comentario))),
        ("def:string", format!("foreground=\"{}\"", color(a[2]))),
        ("def:character", format!("foreground=\"{}\"", color(a[2]))),
        ("def:special-char", format!("foreground=\"{}\"", color(a[6]))),
        ("def:keyword", format!("foreground=\"{}\" bold=\"true\"", color(a[5]))),
        ("def:statement", format!("foreground=\"{}\" bold=\"true\"", color(a[5]))),
        ("def:type", format!("foreground=\"{}\"", color(a[3]))),
        ("def:builtin", format!("foreground=\"{}\"", color(a[6]))),
        ("def:function", format!("foreground=\"{}\"", color(a[4]))),
        ("def:preprocessor", format!("foreground=\"{}\"", color(a[6]))),
        ("def:constant", format!("foreground=\"{}\"", color(a[9]))),
        ("def:special-constant", format!("foreground=\"{}\"", color(a[9]))),
        ("def:boolean", format!("foreground=\"{}\"", color(a[9]))),
        ("def:number", format!("foreground=\"{}\"", color(a[9]))),
        ("def:floating-point", format!("foreground=\"{}\"", color(a[9]))),
        ("def:decimal", format!("foreground=\"{}\"", color(a[9]))),
        ("def:base-n-integer", format!("foreground=\"{}\"", color(a[9]))),
        ("def:identifier", format!("foreground=\"{}\"", color(t))),
        ("def:error", format!("underline=\"error\" underline-color=\"{}\"", color(a[1]))),
        ("def:warning", format!("underline=\"error\" underline-color=\"{}\"", color(a[3]))),
        ("def:note", format!("foreground=\"{}\" bold=\"true\"", color(a[4]))),
        ("def:net-address", format!("foreground=\"{}\" underline=\"single\"", color(a[4]))),
        ("def:link-text", format!("foreground=\"{}\"", color(a[4]))),
        ("def:heading", format!("foreground=\"{}\" bold=\"true\"", color(a[4]))),
        ("def:emphasis", "italic=\"true\"".into()),
        ("def:strong-emphasis", "bold=\"true\"".into()),
        ("def:inline-code", format!("foreground=\"{}\"", color(a[2]))),
        ("def:insertion", format!("foreground=\"{}\"", color(a[2]))),
        ("def:deletion", format!("foreground=\"{}\"", color(a[1]))),
        ("diff:location", format!("foreground=\"{}\"", color(a[6]))),
        ("diff:diff-file", format!("foreground=\"{}\" bold=\"true\"", color(a[4]))),
    ];
    let mut x = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<!-- Lo escribe Lumen con los colores del tema «{nombre}»: no tocar. -->\n\
         <style-scheme id=\"lumen-{id}\" name=\"Lumen · {nombre}\" version=\"1.0\">\n  <description>{nombre}</description>\n"
    );
    for (e, attr) in estilos {
        x.push_str(&format!("  <style name=\"{e}\" {attr}/>\n"));
    }
    x.push_str("</style-scheme>\n");
    x
}

/// Carpeta de los esquemas de Lumen (se añade al gestor de GtkSourceView).
fn carpeta_esquemas() -> std::path::PathBuf {
    gtk::glib::user_cache_dir().join("lumen").join("esquemas")
}

/// El esquema del editor para el tema actual. Con «Lumen» en modo claro, el
/// de siempre (Adwaita): los temas son todos oscuros.
pub fn esquema_editor() -> Option<sourceview5::StyleScheme> {
    let ajustes = crate::ajustes::actual();
    let gestor = sourceview5::StyleSchemeManager::default();
    let id = tema_actual();
    if id == "lumen" && ajustes.modo == "claro" {
        return gestor.scheme("Adwaita");
    }
    let nombre = TEMAS.iter().find(|t| t.id == id).map_or("Lumen", |t| t.nombre);
    let xml = esquema_xml(&id, nombre, &Paleta::actual(&ajustes));
    let dir = carpeta_esquemas();
    let ruta = dir.join(format!("lumen-{id}.xml"));
    if std::fs::read_to_string(&ruta).ok().as_deref() != Some(xml.as_str()) {
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::fs::write(&ruta, &xml);
        let d = dir.to_string_lossy();
        if !gestor.search_path().iter().any(|p| p.as_str() == d) {
            gestor.append_search_path(&d);
        }
        gestor.force_rescan();
    } else {
        let d = dir.to_string_lossy();
        if !gestor.search_path().iter().any(|p| p.as_str() == d) {
            gestor.append_search_path(&d);
        }
    }
    gestor.scheme(&format!("lumen-{id}")).or_else(|| gestor.scheme("Adwaita-dark"))
}

#[derive(Clone, Debug, PartialEq)]
pub struct Paleta {
    pub ansi: [Rgb; 16],
    pub texto: Rgb,
    pub fondo: Rgb,
    /// El acento de Lumen: cursor y selección.
    pub acento: Rgb,
}

pub fn hex(h: &str) -> Rgb {
    let (r, g, b) = crate::ajustes::rgb(h);
    Rgb { r, g, b }
}

pub fn rgba(c: Rgb) -> gdk::RGBA {
    gdk::RGBA::new(c.r as f32 / 255.0, c.g as f32 / 255.0, c.b as f32 / 255.0, 1.0)
}

/// `a` con un `cuanto` (0–1) de `b`.
pub fn mezcla(a: Rgb, b: Rgb, cuanto: f64) -> Rgb {
    let m = |x: u8, y: u8| (x as f64 + (y as f64 - x as f64) * cuanto).round() as u8;
    Rgb { r: m(a.r, b.r), g: m(a.g, b.g), b: m(a.b, b.b) }
}

fn tenue(c: Rgb) -> Rgb {
    let m = |x: u8| (x as f64 * 0.66).round() as u8;
    Rgb { r: m(c.r), g: m(c.g), b: m(c.b) }
}

/// Los 240 colores fijos de xterm: el cubo de 6×6×6 y la escala de grises.
fn fijo(i: usize) -> Rgb {
    if i >= 232 {
        let v = (8 + 10 * (i - 232)) as u8;
        return Rgb { r: v, g: v, b: v };
    }
    let i = i - 16;
    let nivel = |v: usize| if v == 0 { 0 } else { (55 + 40 * v) as u8 };
    Rgb { r: nivel(i / 36), g: nivel((i / 6) % 6), b: nivel(i % 6) }
}

impl Paleta {
    /// La paleta del tema elegido.
    pub fn actual(a: &crate::ajustes::Ajustes) -> Self {
        let id = tema_actual();
        match TEMAS.iter().find(|t| t.id == id && t.id != "lumen") {
            Some(t) => {
                let mut ansi = [Rgb::default(); 16];
                for (i, c) in t.ansi.iter().enumerate() {
                    ansi[i] = hex(c);
                }
                Self {
                    ansi,
                    texto: hex(t.texto),
                    fondo: hex(t.fondo),
                    acento: hex(crate::ajustes::color_acento(&a.acento)),
                }
            }
            None => Self::de_lumen(a),
        }
    }

    pub fn de_lumen(a: &crate::ajustes::Ajustes) -> Self {
        let mut ansi = [Rgb::default(); 16];
        for (i, c) in PALETA.iter().enumerate() {
            ansi[i] = hex(c);
        }
        Self {
            ansi,
            texto: hex(TEXTO),
            fondo: hex(&crate::ajustes::fondo_terminal(a)),
            acento: hex(crate::ajustes::color_acento(&a.acento)),
        }
    }

    /// El color número `i` (0–268, ver `term::color`), con lo que haya
    /// cambiado el programa con OSC 4/10/11 por encima.
    pub fn indice(&self, i: usize, cambiados: &Colors) -> Rgb {
        if let Some(c) = cambiados[i] {
            return c;
        }
        match i {
            0..16 => self.ansi[i],
            16..256 => fijo(i),
            256 | 267 => self.texto,
            257 => self.fondo,
            258 => self.acento,
            259..267 => tenue(self.indice(i - 259, cambiados)),
            268 => tenue(self.texto),
            _ => self.texto,
        }
    }

    pub fn resolver(&self, c: Color, cambiados: &Colors) -> Rgb {
        match c {
            Color::Spec(rgb) => rgb,
            Color::Indexed(i) => self.indice(i as usize, cambiados),
            Color::Named(n) => self.indice(n as usize, cambiados),
        }
    }

    pub fn tenue(&self, c: Rgb) -> Rgb {
        tenue(c)
    }

    /// Fondo de lo seleccionado: el acento mezclado con el fondo.
    pub fn seleccion(&self) -> Rgb {
        mezcla(self.fondo, self.acento, 0.45)
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;
    use alacritty_terminal::vte::ansi::NamedColor;

    fn paleta() -> Paleta {
        Paleta::de_lumen(&crate::ajustes::Ajustes::default())
    }

    #[test]
    fn colores_fijos_de_xterm() {
        assert_eq!(fijo(16), Rgb { r: 0, g: 0, b: 0 });
        assert_eq!(fijo(231), Rgb { r: 255, g: 255, b: 255 });
        assert_eq!(fijo(196), Rgb { r: 255, g: 0, b: 0 });
        assert_eq!(fijo(232), Rgb { r: 8, g: 8, b: 8 });
        assert_eq!(fijo(255), Rgb { r: 238, g: 238, b: 238 });
    }

    #[test]
    fn nombres_y_cambios_del_programa() {
        let p = paleta();
        let mut cambiados = Colors::default();
        assert_eq!(p.resolver(Color::Named(NamedColor::Red), &cambiados), hex("#e0434b"));
        assert_eq!(p.resolver(Color::Named(NamedColor::Background), &cambiados), p.fondo);
        assert_eq!(p.resolver(Color::Indexed(9), &cambiados), hex("#f66a70"));
        cambiados[1] = Some(Rgb { r: 1, g: 2, b: 3 });
        assert_eq!(p.resolver(Color::Named(NamedColor::Red), &cambiados), Rgb { r: 1, g: 2, b: 3 });
        let spec = Rgb { r: 9, g: 8, b: 7 };
        assert_eq!(p.resolver(Color::Spec(spec), &cambiados), spec);
    }
}

#[cfg(test)]
mod pruebas_esquema {
    use super::*;

    #[test]
    fn cada_tema_da_un_esquema_valido() {
        let a = crate::ajustes::Ajustes::default();
        for t in TEMAS.iter().filter(|t| t.id != "lumen") {
            let mut ansi = [Rgb::default(); 16];
            for (i, c) in t.ansi.iter().enumerate() {
                ansi[i] = hex(c);
            }
            let p = Paleta { ansi, texto: hex(t.texto), fondo: hex(t.fondo), acento: hex(crate::ajustes::color_acento(&a.acento)) };
            let x = esquema_xml(t.id, t.nombre, &p);
            assert!(x.contains(&format!("id=\"lumen-{}\"", t.id)));
            assert!(x.contains(&format!("background=\"{}\"", t.fondo.to_lowercase())), "{}: el fondo del editor es el de la terminal", t.id);
            assert!(x.contains(&format!("<style name=\"def:string\" foreground=\"{}\"/>", t.ansi[2].to_lowercase())));
            // XML bien cerrado: tantas etiquetas de estilo como líneas que las abren.
            assert_eq!(x.matches("<style ").count(), x.matches("/>").count());
            assert!(x.trim_end().ends_with("</style-scheme>"));
        }
    }
}
