//! Preferencias de LUMEN: un archivo `clave = valor` en ~/.config/lumen/ajustes.conf.
//! La ventana de ajustes lo escribe; la interfaz lo relee al recibir «recargar».
//!
//! Lo que toca a niri (ventanas, teclado, ratón, pantallas) se traduce además a
//! ~/.config/lumen/ajustes.kdl, que niri incluye y relee solo (ver `niri_conf`).

use gtk::gdk;
use std::cell::RefCell;
use std::rc::Rc;

/// Tipos que puede tener un ajuste en el archivo.
trait Valor: Sized {
    fn leer(texto: &str) -> Option<Self>;
    fn escribir(&self) -> String;
}

impl Valor for bool {
    fn leer(t: &str) -> Option<Self> {
        match t {
            "si" => Some(true),
            "no" => Some(false),
            _ => None,
        }
    }
    fn escribir(&self) -> String {
        if *self { "si" } else { "no" }.into()
    }
}

impl Valor for u32 {
    fn leer(t: &str) -> Option<Self> {
        t.parse().ok()
    }
    fn escribir(&self) -> String {
        self.to_string()
    }
}

impl Valor for i32 {
    fn leer(t: &str) -> Option<Self> {
        t.parse().ok()
    }
    fn escribir(&self) -> String {
        self.to_string()
    }
}

impl Valor for String {
    fn leer(t: &str) -> Option<Self> {
        Some(t.to_string())
    }
    fn escribir(&self) -> String {
        self.clone()
    }
}

/// Declara la estructura con sus valores por defecto, y su lectura y escritura.
macro_rules! ajustes {
    ($($(#[$m:meta])* $campo:ident : $tipo:ty = $defecto:expr),* $(,)?) => {
        #[derive(Clone, PartialEq, Debug)]
        pub struct Ajustes {
            $($(#[$m])* pub $campo: $tipo,)*
        }

        impl Default for Ajustes {
            fn default() -> Self {
                Self { $($campo: $defecto.into(),)* }
            }
        }

        impl Ajustes {
            fn poner(&mut self, clave: &str, valor: &str) {
                match clave {
                    $(stringify!($campo) => {
                        if let Some(v) = <$tipo as Valor>::leer(valor) {
                            self.$campo = v;
                        }
                    })*
                    _ => {}
                }
            }

            fn texto(&self) -> String {
                let mut t = String::from("# Preferencias de LUMEN. Las escribe «lumen ajustes».\n");
                $(t.push_str(&format!("{} = {}\n", stringify!($campo), Valor::escribir(&self.$campo)));)*
                t
            }
        }
    };
}

ajustes! {
    // Apariencia
    /// Nombre de un color de `ACENTOS`.
    acento: String = "azul",
    /// Nombre de un tema de `TEMAS`.
    tema: String = "grafito",
    /// Interfaz de Lumen: oscuro | claro.
    modo: String = "oscuro",
    /// Opacidad de paneles, menús y avisos, en %.
    opacidad: u32 = 84u32,
    /// Opacidad de la barra, en % (0 = transparente).
    barra_opacidad: u32 = 84u32,
    /// Opacidad del dock, en % (0 = transparente).
    dock_opacidad: u32 = 93u32,
    /// Preferencia de las demás aplicaciones: oscuro, claro o sistema.
    apps_estilo: String = "oscuro",
    /// Tamaño del texto de las aplicaciones, en %.
    texto_escala: u32 = 100u32,
    /// Tema del puntero (vacío = el del sistema).
    cursor_tema: String = "",
    cursor_tam: u32 = 24u32,

    // Barra
    reloj_12h: bool = false,
    reloj_segundos: bool = false,
    reloj_fecha: bool = true,
    /// arriba | abajo
    barra_posicion: String = "arriba",
    /// flotante | pegada
    barra_estilo: String = "flotante",
    /// compacta | normal | amplia
    barra_alto: String = "normal",
    barra_titulo: bool = true,
    barra_porcentaje: bool = true,
    barra_escritorios: bool = true,
    barra_numeros: bool = false,
    barra_bandeja: bool = true,
    /// Medidor de recursos en la barra.
    barra_recursos: bool = true,
    /// Botón con lo que suena (solo sale si hay algo puesto).
    barra_musica: bool = true,
    /// Tarjetas del globo de recursos (claves de `recursos::PIEZAS`, por comas).
    recursos: String = "cpu,ram,red,almacenamiento",
    /// Cifra junto al medidor: icono | cpu | cpu_ram | red
    recursos_barra: String = "icono",

    // Dock
    dock: bool = true,
    dock_fijo: bool = false,
    /// Tamaño de los iconos en píxeles.
    dock_iconos: u32 = 40u32,
    dock_rejilla: bool = true,
    dock_puntos: bool = true,
    /// Aplicaciones fijadas: ids de .desktop separados por comas.
    dock_fijadas: String = "",
    /// Milisegundos que espera antes de esconderse.
    dock_retardo: u32 = 450u32,

    // Centro de control
    /// Accesos rápidos del panel, en orden (ids de `accesos::TODAS`, separados por comas).
    centro_teclas: String = crate::accesos::PREDETERMINADAS,

    // Avisos
    aviso_segundos: u32 = 5u32,
    /// arriba-derecha | arriba-centro | abajo-derecha
    aviso_posicion: String = "arriba-derecha",
    /// Avisar al conectar o quitar un USB o disco externo.
    aviso_usb: bool = true,

    // Energía e inactividad
    /// Minutos sin actividad hasta bloquear (0 = nunca).
    bloquear_min: u32 = 0u32,
    /// Minutos sin actividad hasta apagar la pantalla (0 = nunca).
    pantalla_min: u32 = 10u32,
    /// Minutos sin actividad hasta suspender (0 = nunca).
    suspender_min: u32 = 0u32,
    /// Bajar el brillo un poco antes de apagar la pantalla.
    atenuar: bool = true,
    bloquear_al_suspender: bool = true,
    /// Con batería (sin cargador) usar los tiempos `bat_*` en vez de los de arriba.
    bateria_aparte: bool = false,
    /// Lo mismo que `bloquear_min`, `pantalla_min` y `suspender_min`, solo con batería.
    bat_bloquear_min: u32 = 5u32,
    bat_pantalla_min: u32 = 5u32,
    bat_suspender_min: u32 = 15u32,

    // Protector de la vista (wlsunset)
    /// apagado | horario | siempre
    vista_modo: String = "apagado",
    /// Temperatura de noche en K (más baja = más naranja).
    vista_noche: u32 = 4000u32,
    /// Tono de la pantalla (de día, o siempre si el protector está apagado):
    /// frio | neutro | calido. Ver `vista::temperatura_tono`.
    tono: String = "neutro",
    vista_desde: String = "19:00",
    vista_hasta: String = "07:00",
    /// Minutos que dura el paso de día a noche.
    vista_transicion: u32 = 30u32,
    /// Gamma en centésimas (100 = sin tocar).
    vista_gamma: u32 = 100u32,

    // Ventanas (layout de niri)
    ven_huecos: u32 = 12u32,
    /// Proporción del ancho de una columna nueva.
    ven_ancho: String = "0.5",
    /// never | on-overflow | always
    ven_centrar: String = "never",
    ven_centrar_unica: bool = false,
    ven_anillo: bool = true,
    ven_anillo_ancho: u32 = 2u32,
    ven_borde: bool = false,
    ven_esquinas: u32 = 14u32,
    ven_sombra: bool = true,
    ven_animaciones: bool = true,
    /// lenta | normal | rapida
    ven_anim_vel: String = "normal",
    ven_foco_raton: bool = true,
    ven_mover_raton: bool = false,
    ven_atajos_inicio: bool = false,
    /// Selector de ventanas de niri con Alt+Tab.
    ven_alttab: bool = true,
    /// Qué ventanas recorre: todas, pantalla o escritorio.
    ven_alttab_ambito: String = "todas",
    /// Tamaño de las vistas previas: pequena, normal o grande.
    ven_alttab_vista: String = "normal",

    // Teclado
    /// «distribución» o «distribución:variante»; vacío = la del sistema.
    kb_distribucion: String = "",
    /// Opciones xkb separadas por comas.
    kb_opciones: String = "",
    kb_retardo: u32 = 600u32,
    kb_velocidad: u32 = 25u32,
    kb_numlock: bool = false,

    // Ratón
    /// Velocidad del puntero, de -100 a 100.
    raton_vel: i32 = 0i32,
    raton_plano: bool = false,
    raton_natural: bool = false,
    raton_zurdo: bool = false,
    raton_central: bool = false,

    // Touchpad
    tp_vel: i32 = 0i32,
    tp_plano: bool = false,
    tp_tocar: bool = true,
    tp_arrastrar: bool = true,
    tp_natural: bool = true,
    tp_dwt: bool = true,
    /// two-finger | edge
    tp_desplazar: String = "two-finger",
    /// auto | clickfinger | button-areas
    tp_clic: String = "auto",
    tp_sin_raton: bool = false,

    // BIA
    /// Aro de BIA en la barra.
    bia_barra: bool = true,
    /// Encender BIA al entrar en la sesión.
    bia_inicio: bool = false,
    /// Al encenderse, escuchar «Hey Bia» desde el principio.
    bia_voz: bool = false,
    /// Oído siempre encendido (servicio sin red): «Hey Bia» enciende a BIA
    /// aunque esté apagada. Ver `bia_oido`.
    bia_oido: bool = false,
    /// Minutos sin usarla tras los que BIA se apaga sola (0 = nunca). Lo lee
    /// el puente de BIA directamente de este archivo.
    bia_dormir: u32 = 10u32,

    // Capturas
    /// Sonido de las grabaciones: no, equipo o micro.
    grabar_audio: String = "no",

    // Pantallas: «nombre|modo|escala|giro|vrr|encendida» separadas por «;».
    pantallas: String = "",
}

/// (nombre, color de relleno). El tono claro para textos e indicadores se deriva de él.
pub const ACENTOS: [(&str, &str); 9] = [
    ("azul", "#3584e4"),
    ("turquesa", "#2190a4"),
    ("verde", "#3a944a"),
    ("amarillo", "#c88800"),
    ("naranja", "#ed5b00"),
    ("rojo", "#e62d42"),
    ("rosa", "#d56199"),
    ("morado", "#9141ac"),
    ("gris", "#6f8396"),
];

/// (id, nombre visible, color base de las superficies, fondo de escritorio sin imagen).
pub const TEMAS: [(&str, &str, &str, [&str; 4]); 6] = [
    ("grafito", "Grafito", "#232327", ["#1b2440", "#2b2350", "#5a2e5e", "#b0545a"]),
    ("negro", "Negro puro", "#121212", ["#000000", "#0b0b10", "#16161f", "#24242e"]),
    ("medianoche", "Medianoche", "#1c2333", ["#0b1226", "#14204a", "#1f3a6b", "#3e6aa8"]),
    ("nordico", "Nórdico", "#2b303b", ["#2e3440", "#3b4252", "#4c566a", "#81a1c1"]),
    ("bosque", "Bosque", "#1f2a24", ["#0f1a14", "#1c3326", "#2f5a3c", "#7a9a5a"]),
    ("vino", "Vino", "#2a1f26", ["#1a0f16", "#33172a", "#5a2140", "#a84a5a"]),
];

/// Para valores de texto que deben ser uno de una lista.
fn uno_de(valor: &mut String, validos: &[&str]) {
    if !validos.contains(&valor.as_str()) {
        *valor = validos[0].to_string();
    }
}

fn hora_valida(h: &str) -> bool {
    let Some((a, b)) = h.split_once(':') else { return false };
    h.len() == 5 && matches!((a.parse::<u32>(), b.parse::<u32>()), (Ok(a), Ok(b)) if a < 24 && b < 60)
}

impl Ajustes {
    /// Pone dentro de su rango lo que venga raro del archivo.
    fn sanear(&mut self) {
        let d = Ajustes::default();
        if !ACENTOS.iter().any(|(n, _)| *n == self.acento) {
            self.acento = d.acento.clone();
        }
        if !TEMAS.iter().any(|t| t.0 == self.tema) {
            self.tema = d.tema.clone();
        }
        self.opacidad = self.opacidad.clamp(40, 100);
        self.barra_opacidad = self.barra_opacidad.min(100);
        self.dock_opacidad = self.dock_opacidad.min(100);
        uno_de(&mut self.apps_estilo, &["oscuro", "claro", "sistema"]);
        uno_de(&mut self.modo, &["oscuro", "claro"]);
        self.texto_escala = self.texto_escala.clamp(75, 200);
        self.cursor_tam = self.cursor_tam.clamp(12, 96);
        uno_de(&mut self.barra_posicion, &["arriba", "abajo", "izquierda", "derecha"]);
        uno_de(&mut self.barra_estilo, &["flotante", "pegada"]);
        uno_de(&mut self.barra_alto, &["normal", "compacta", "amplia"]);
        uno_de(&mut self.recursos_barra, &["icono", "cpu", "cpu_ram", "red"]);
        self.recursos = self
            .recursos
            .split(',')
            .filter(|c| crate::recursos::PIEZAS.iter().any(|p| p.0 == *c))
            .collect::<Vec<_>>()
            .join(",");
        self.dock_iconos = self.dock_iconos.clamp(24, 72);
        self.dock_retardo = self.dock_retardo.clamp(100, 5000);
        self.aviso_segundos = self.aviso_segundos.clamp(2, 30);
        uno_de(&mut self.aviso_posicion, &["arriba-derecha", "arriba-centro", "abajo-derecha"]);
        self.bloquear_min = self.bloquear_min.min(240);
        self.pantalla_min = self.pantalla_min.min(240);
        self.suspender_min = self.suspender_min.min(600);
        self.bat_bloquear_min = self.bat_bloquear_min.min(240);
        self.bat_pantalla_min = self.bat_pantalla_min.min(240);
        self.bat_suspender_min = self.bat_suspender_min.min(600);
        uno_de(&mut self.vista_modo, &["apagado", "horario", "siempre"]);
        uno_de(&mut self.grabar_audio, &["no", "equipo", "micro"]);
        self.vista_noche = self.vista_noche.clamp(1900, 6400);
        uno_de(&mut self.tono, &["frio", "neutro", "calido"]);
        for (h, def) in [(&mut self.vista_desde, &d.vista_desde), (&mut self.vista_hasta, &d.vista_hasta)] {
            if !hora_valida(h) {
                *h = def.clone();
            }
        }
        self.vista_transicion = self.vista_transicion.clamp(1, 180);
        self.vista_gamma = self.vista_gamma.clamp(50, 150);
        self.ven_huecos = self.ven_huecos.min(64);
        uno_de(&mut self.ven_ancho, &["0.5", "0.33333", "0.66667", "1.0"]);
        uno_de(&mut self.ven_centrar, &["never", "on-overflow", "always"]);
        self.ven_anillo_ancho = self.ven_anillo_ancho.clamp(1, 12);
        self.ven_esquinas = self.ven_esquinas.min(32);
        uno_de(&mut self.ven_anim_vel, &["normal", "lenta", "rapida"]);
        uno_de(&mut self.ven_alttab_ambito, &["todas", "pantalla", "escritorio"]);
        uno_de(&mut self.ven_alttab_vista, &["normal", "pequena", "grande"]);
        // Solo letras, números y lo que usa xkb: no puede romper el kdl.
        let limpio = |s: &str| s.chars().all(|c| c.is_ascii_alphanumeric() || "_:,-".contains(c));
        if !limpio(&self.kb_distribucion) {
            self.kb_distribucion.clear();
        }
        if !limpio(&self.kb_opciones) {
            self.kb_opciones.clear();
        }
        if !self.cursor_tema.chars().all(|c| c.is_ascii_alphanumeric() || "_-. ".contains(c)) {
            self.cursor_tema.clear();
        }
        self.kb_retardo = self.kb_retardo.clamp(150, 1500);
        self.kb_velocidad = self.kb_velocidad.clamp(5, 80);
        self.raton_vel = self.raton_vel.clamp(-100, 100);
        self.tp_vel = self.tp_vel.clamp(-100, 100);
        uno_de(&mut self.tp_desplazar, &["two-finger", "edge"]);
        uno_de(&mut self.tp_clic, &["auto", "clickfinger", "button-areas"]);
    }

    /// La barra va en un lado (izquierda o derecha), en vertical.
    pub fn barra_vertical(&self) -> bool {
        matches!(self.barra_posicion.as_str(), "izquierda" | "derecha")
    }

    /// Lista de aplicaciones fijadas en el dock.
    pub fn fijadas(&self) -> Vec<String> {
        self.dock_fijadas
            .split(',')
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(String::from)
            .collect()
    }
}

/// Fija en el dock o quita de él una aplicación (id del .desktop).
/// Devuelve si queda fijada.
pub fn alternar_fijada(id: &str) -> bool {
    let mut fijada = false;
    modificar(|a| {
        let mut l = a.fijadas();
        fijada = if l.iter().any(|x| x == id) {
            l.retain(|x| x != id);
            false
        } else {
            l.push(id.to_string());
            true
        };
        a.dock_fijadas = l.join(",");
    });
    fijada
}

/// Cambia preferencias partiendo de lo que hay AHORA en el archivo, no de la
/// copia en memoria: la ventana de Ajustes y el escritorio son procesos
/// distintos, y guardar una copia vieja deshacía lo que el otro había cambiado
/// (p. ej. apagar el protector de la vista desde el panel y que volviera al
/// tocar cualquier cosa en Ajustes).
pub fn modificar(f: impl FnOnce(&mut Ajustes)) {
    let mut a = leer();
    f(&mut a);
    guardar(&a);
}

fn ruta() -> std::path::PathBuf {
    crate::fondo::dir_config().join("ajustes.conf")
}

fn leer() -> Ajustes {
    desde_texto(&std::fs::read_to_string(ruta()).unwrap_or_default())
}

fn desde_texto(texto: &str) -> Ajustes {
    let mut a = Ajustes::default();
    let tiene = |clave: &str| {
        texto.lines().any(|l| l.split_once('=').is_some_and(|(c, _)| c.trim() == clave))
    };
    // Archivos de antes de separar barra y dock de la opacidad única:
    // conservan el aspecto que tenían.
    let (barra_vieja, dock_viejo) = (!tiene("barra_opacidad"), !tiene("dock_opacidad"));
    for linea in texto.lines() {
        if linea.trim_start().starts_with('#') {
            continue;
        }
        if let Some((clave, valor)) = linea.split_once('=') {
            a.poner(clave.trim(), valor.trim());
        }
    }
    a.sanear();
    if barra_vieja {
        a.barra_opacidad = a.opacidad;
    }
    if dock_viejo {
        a.dock_opacidad = (a.opacidad + 9).min(100);
    }
    a
}

thread_local! {
    static ACTUAL: RefCell<Ajustes> = RefCell::new(leer());
    static OYENTES: RefCell<Vec<Rc<dyn Fn(&Ajustes)>>> = const { RefCell::new(Vec::new()) };
    static CSS: gtk::CssProvider = gtk::CssProvider::new();
    static ESTILO: RefCell<Option<(String, String, (u32, u32, u32), String)>> = const { RefCell::new(None) };
}

pub fn actual() -> Ajustes {
    ACTUAL.with(|a| a.borrow().clone())
}

/// Llama a `f` ahora y cada vez que cambien las preferencias.
pub fn oir(f: impl Fn(&Ajustes) + 'static) {
    f(&actual());
    OYENTES.with(|o| o.borrow_mut().push(Rc::new(f)));
}

fn avisar() {
    let a = actual();
    // Se copia la lista: un oyente podría registrar otro mientras se recorre.
    let oyentes: Vec<_> = OYENTES.with(|o| o.borrow().clone());
    for f in oyentes {
        f(&a);
    }
}

/// Relee el archivo (lo cambió la ventana de ajustes).
pub fn recargar() {
    let nuevo = leer();
    let cambio = ACTUAL.with(|a| a.replace(nuevo.clone()) != nuevo);
    if cambio {
        avisar();
    }
}

/// Guarda y aplica en este mismo programa.
pub fn guardar(a: &Ajustes) {
    let mut a = a.clone();
    a.sanear();
    let archivo = ruta();
    if let Some(dir) = archivo.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Err(e) = std::fs::write(&archivo, a.texto()) {
        eprintln!("lumen: no pude guardar {}: {e}", archivo.display());
    }
    crate::niri_conf::escribir(&a);
    ACTUAL.with(|x| *x.borrow_mut() = a);
    avisar();
}

/// Mezcla un color `#rrggbb` con blanco (cuanto > 0) o con negro (cuanto < 0).
pub fn mezclar(hex: &str, cuanto: f64) -> String {
    let (r, g, b) = rgb(hex);
    let m = |c: u8| {
        let c = c as f64;
        if cuanto >= 0.0 {
            (c + (255.0 - c) * cuanto).round() as u8
        } else {
            (c * (1.0 + cuanto)).round() as u8
        }
    };
    format!("#{:02x}{:02x}{:02x}", m(r), m(g), m(b))
}

pub fn rgb(hex: &str) -> (u8, u8, u8) {
    let canal = |i: usize| u8::from_str_radix(hex.get(i..i + 2).unwrap_or("80"), 16).unwrap_or(128);
    (canal(1), canal(3), canal(5))
}

pub fn color_acento(nombre: &str) -> &'static str {
    ACENTOS.iter().find(|(n, _)| *n == nombre).map_or(ACENTOS[0].1, |(_, c)| *c)
}

pub fn tema(id: &str) -> &'static (&'static str, &'static str, &'static str, [&'static str; 4]) {
    TEMAS.iter().find(|t| t.0 == id).unwrap_or(&TEMAS[0])
}

/// Color base del tema (diálogos). En claro, el mismo tono casi blanco: cada
/// tema conserva su matiz.
pub fn base_tema(a: &Ajustes) -> String {
    let base_oscura = tema(&a.tema).2;
    if a.modo == "claro" { mezclar(base_oscura, 0.95) } else { base_oscura.to_string() }
}

/// Las superficies hundidas: más oscuras que la base en los dos modos.
pub fn hundir(a: &Ajustes, cuanto: f64) -> String {
    let base = base_tema(a);
    if a.modo == "claro" { mezclar(&base, -cuanto / 5.0) } else { mezclar(&base, -cuanto) }
}

/// Fondo de las ventanas de aplicación (Archivos, Pulso, VMs…). La terminal
/// y las apps de fuera usan el mismo para que no se note el cambio de tono.
pub fn fondo_ventanas(a: &Ajustes) -> String {
    hundir(a, 0.16)
}

/// Fondo de la terminal: el de las ventanas; en el tema claro sigue oscura
/// (su paleta es oscura, ver `ISLAS_OSCURAS`).
pub fn fondo_terminal(a: &Ajustes) -> String {
    if a.modo == "claro" { "#1b1b1f".into() } else { fondo_ventanas(a) }
}

/// En el tema claro siguen oscuros a propósito la terminal (su paleta es
/// oscura), la pantalla de bloqueo (va sobre el fondo oscurecido) y el visor
/// a pantalla completa. Como los colores de la hoja ya son claros, aquí se
/// repiten con valores fijos.
const ISLAS_OSCURAS: &str = r#"
window.terminal, window.bloqueo, window.visor.completa { color: #f4f4f6; }
window.terminal { background: #1b1b1f; }
window.terminal .terminal-tira, window.terminal .terminal-busqueda { background: #16161a; }
window.terminal .terminal-ficha-caja:hover { background: rgba(255, 255, 255, 0.05); }
window.terminal .terminal-ficha-caja.activa { background: rgba(255, 255, 255, 0.11); }
window.terminal button.terminal-ficha { color: rgba(244, 244, 246, 0.7); }
window.terminal button.terminal-ficha:checked,
window.terminal .terminal-ficha-caja.activa button.terminal-ficha { color: #f4f4f6; }
window.terminal .terminal-busqueda entry { background: rgba(255, 255, 255, 0.08); color: #f4f4f6; }
window.terminal button:hover { background: rgba(255, 255, 255, 0.08); }
.bloqueo-fecha { color: rgba(244, 244, 246, 0.8); }
.bloqueo-aviso { color: rgba(244, 244, 246, 0.75); }
entry.bloqueo-clave { background: rgba(255, 255, 255, 0.12); color: #f4f4f6; }
.bloqueo-velo { background: rgba(8, 8, 14, 0.5); }
"#;

/// Carga la hoja de estilos de LUMEN con el acento, el tema y la opacidad pedidos.
///
/// Se recarga la hoja entera (con los colores sustituidos) en vez de
/// redefinirlos en otra hoja: GTK guarda en caché los estilos ya calculados y
/// con una redefinición los elementos aún no mostrados se quedaban con el color viejo.
pub fn aplicar_estilo(a: &Ajustes) {
    let clave = (
        a.acento.clone(),
        a.tema.clone(),
        (a.opacidad, a.barra_opacidad, a.dock_opacidad),
        a.modo.clone(),
    );
    if ESTILO.with(|e| e.replace(Some(clave.clone())) == Some(clave)) {
        return;
    }
    let Some(pantalla) = gdk::Display::default() else {
        return;
    };
    let claro = a.modo == "claro";
    if let Some(aj) = gtk::Settings::default() {
        // Los controles propios de GTK (menús, barras de desplazamiento…).
        aj.set_gtk_application_prefer_dark_theme(!claro);
    }
    // Un «#rrggbb» también vale (Descargas toma el acento de una miniatura).
    let fondo = if a.acento.starts_with('#') { a.acento.as_str() } else { color_acento(&a.acento) };
    let (_, _, _, degradado) = *tema(&a.tema);
    let base = base_tema(a);
    let base = base.as_str();
    let hondo = |cuanto: f64| hundir(a, cuanto);
    let (r, g, b) = rgb(&if claro { mezclar(base, 0.3) } else { mezclar(base, -0.06) });
    let alfa = a.opacidad as f64 / 100.0;
    let translucido = |extra: f64| format!("rgba({r}, {g}, {b}, {:.2})", (alfa + extra).min(1.0));
    let mut hoja = include_str!("estilo.css").to_string();
    // Barra y dock, cada uno con su opacidad (hasta 0 = transparentes). Va
    // antes que lo demás: las líneas originales coinciden con los reemplazos
    // generales de abajo. El borde y la sombra se desvanecen con el fondo
    // para que a 0 % no quede un marco flotando.
    let (ab, ad) = (a.barra_opacidad.min(100) as f64 / 100.0, a.dock_opacidad.min(100) as f64 / 100.0);
    let sombra = if claro { 0.1 } else { 0.4 };
    hoja = hoja
        .replace(
            "@define-color superficie_barra rgba(30, 30, 34, 0.84);",
            &format!("@define-color superficie_barra rgba({r}, {g}, {b}, {ab:.2});"),
        )
        .replace(
            "@define-color borde_barra alpha(@tinta, 0.09);",
            &format!("@define-color borde_barra alpha(@tinta, {:.3});", 0.09 * (ab * 2.0).min(1.0)),
        )
        .replace(
            "@define-color superficie_dock rgba(30, 30, 35, 0.93);",
            &format!("@define-color superficie_dock rgba({r}, {g}, {b}, {ad:.2});"),
        )
        .replace(
            "@define-color sombra_dock rgba(0, 0, 0, 0.4);",
            &format!("@define-color sombra_dock rgba(0, 0, 0, {:.2});", sombra * ad),
        );
    if claro {
        hoja = hoja
            .replace("@define-color texto #f4f4f6;", "@define-color texto #1f1f24;")
            .replace("@define-color tinta #ffffff;", "@define-color tinta rgba(0, 0, 0, 0.75);")
            .replace("@define-color hundido #000000;", "@define-color hundido rgba(0, 0, 0, 0.22);")
            .replace("@define-color sobre_acento #1d1d21;", "@define-color sobre_acento #ffffff;")
            .replace("@define-color peligro #ff7b72;", "@define-color peligro #c01c28;")
            .replace("@define-color bueno #8ff0a4;", "@define-color bueno #1a7f45;")
            // El velo de los paneles a pantalla completa aclara en vez de oscurecer.
            .replace("background: rgba(0, 0, 0, 0.45);", "background: rgba(246, 246, 248, 0.62);")
            // Sombras más suaves.
            .replace("rgba(0, 0, 0, 0.4", "rgba(0, 0, 0, 0.1")
            .replace("rgba(0, 0, 0, 0.35)", "rgba(0, 0, 0, 0.12)")
            .replace("rgba(0, 0, 0, 0.5)", "rgba(0, 0, 0, 0.16)");
        hoja.push_str(ISLAS_OSCURAS);
    }
    let acento = if claro { mezclar(fondo, -0.12) } else { mezclar(fondo, 0.38) };
    let hoja = hoja
        .replace("@define-color acento #78aeed;", &format!("@define-color acento {acento};"))
        .replace(
            "@define-color acento_fondo #3584e4;",
            &format!("@define-color acento_fondo {fondo};"),
        )
        // Superficies translúcidas: barra, paneles, dock, menús.
        .replace("rgba(30, 30, 34, 0.84)", &translucido(0.0))
        .replace("rgba(30, 30, 35, 0.93)", &translucido(0.09))
        .replace("rgba(32, 32, 37, 0.95)", &translucido(0.11))
        // Superficies opacas de las ventanas, de la más clara a la más oscura.
        .replace("#232327", base)
        .replace("#1d1d21", &hondo(0.16))
        .replace("#17171a", &hondo(0.33))
        .replace("#151518", &hondo(0.40))
        // Fondo de escritorio cuando no hay imagen.
        .replace("#1b2440 0%", &format!("{} 0%", degradado[0]))
        .replace("#2b2350 38%", &format!("{} 38%", degradado[1]))
        .replace("#5a2e5e 70%", &format!("{} 70%", degradado[2]))
        .replace("#b0545a 100%", &format!("{} 100%", degradado[3]));
    CSS.with(|css| {
        css.load_from_string(&hoja);
        // Por encima del gtk.css del usuario: la interfaz no hereda temas ajenos.
        // (Añadir dos veces el mismo proveedor no lo duplica.)
        gtk::style_context_add_provider_for_display(&pantalla, css, gtk::STYLE_PROVIDER_PRIORITY_USER + 10);
    });
}

/// Nombre del acento de GNOME (`accent-color`) más parecido a uno de Lumen.
fn acento_gnome(nombre: &str) -> &'static str {
    match nombre {
        "turquesa" => "teal",
        "verde" => "green",
        "amarillo" => "yellow",
        "naranja" => "orange",
        "rojo" => "red",
        "rosa" => "pink",
        "morado" => "purple",
        "gris" => "slate",
        _ => "blue",
    }
}

/// Claves de org.gnome.desktop.interface que leen las demás aplicaciones:
/// GTK4/libadwaita y Flatpak (por el portal) el esquema y el acento; GTK3 el
/// tema (adw-gtk3, si está instalado); Qt copia el de GTK3 con
/// QT_QPA_PLATFORMTHEME=gtk3 (en niri.kdl).
pub fn claves_apps(a: &Ajustes, hay_adw_gtk3: bool) -> Vec<(&'static str, String)> {
    let oscuro = a.apps_estilo == "oscuro";
    let mut claves = vec![
        (
            "color-scheme",
            match a.apps_estilo.as_str() {
                "oscuro" => "prefer-dark",
                "claro" => "prefer-light",
                _ => "default",
            }
            .to_string(),
        ),
        ("accent-color", acento_gnome(&a.acento).to_string()),
        ("text-scaling-factor", format!("{:.2}", a.texto_escala as f64 / 100.0)),
    ];
    if hay_adw_gtk3 {
        claves.push(("gtk-theme", if oscuro { "adw-gtk3-dark" } else { "adw-gtk3" }.to_string()));
    }
    claves
}

thread_local! {
    static ENVIADAS: RefCell<Vec<(&'static str, String)>> = const { RefCell::new(Vec::new()) };
    static CSS_APPS: RefCell<String> = const { RefCell::new(String::new()) };
}

/// Primera línea del gtk.css que escribe Lumen: si el archivo no la lleva es
/// del usuario y no se toca.
const MARCA_CSS_APPS: &str = "/* LUMEN: archivo generado por Ajustes → Apariencia. Se reescribe solo. */";

/// gtk.css para las apps de fuera (libadwaita y adw-gtk3): con las apps en
/// oscuro, sus fondos toman el tono de las ventanas de Lumen (si no, cada
/// una trae su gris y se nota al tenerlas juntas). En claro o «sistema» no
/// se cambia nada.
pub fn css_apps(a: &Ajustes) -> String {
    let mut css = format!("{MARCA_CSS_APPS}\n");
    if a.apps_estilo != "oscuro" || a.modo == "claro" {
        return css;
    }
    let ventana = fondo_ventanas(a);
    let lateral = hundir(a, 0.33);
    let base = base_tema(a);
    let colores = [
        ("window_bg_color", &ventana),
        ("view_bg_color", &ventana),
        ("headerbar_bg_color", &ventana),
        ("headerbar_backdrop_color", &ventana),
        ("sidebar_bg_color", &lateral),
        ("sidebar_backdrop_color", &lateral),
        ("secondary_sidebar_bg_color", &lateral),
        ("secondary_sidebar_backdrop_color", &lateral),
        ("dialog_bg_color", &base),
        ("popover_bg_color", &base),
    ];
    for (n, c) in colores {
        css.push_str(&format!("@define-color {n} {c};\n"));
    }
    // libadwaita 1.6+ lee variables CSS; las de arriba quedan para adw-gtk3.
    css.push_str(":root {\n");
    for (n, c) in colores {
        css.push_str(&format!("  --{}: {c};\n", n.replace('_', "-")));
    }
    css.push_str("}\n");
    css
}

fn escribir_css_apps(css: &str) {
    for dir in ["gtk-3.0", "gtk-4.0"] {
        let ruta = gtk::glib::user_config_dir().join(dir).join("gtk.css");
        let ajeno = std::fs::read_to_string(&ruta)
            .is_ok_and(|t| !t.trim().is_empty() && !t.starts_with(MARCA_CSS_APPS));
        if ajeno {
            continue;
        }
        if let Some(padre) = ruta.parent() {
            let _ = std::fs::create_dir_all(padre);
        }
        if let Err(e) = std::fs::write(&ruta, css) {
            eprintln!("lumen: no pude escribir {}: {e}", ruta.display());
        }
    }
}

/// Pasa al sistema lo que Lumen tiene guardado para las demás apps. Solo
/// escribe si algo cambió desde la última vez.
pub fn sincronizar_apps(a: &Ajustes) {
    let hay_adw_gtk3 = ["/usr/share/themes", "/usr/local/share/themes"]
        .iter()
        .any(|d| std::path::Path::new(d).join("adw-gtk3-dark").is_dir());
    let css = css_apps(a);
    if CSS_APPS.with(|c| c.replace(css.clone()) != css) {
        escribir_css_apps(&css);
    }
    let claves = claves_apps(a, hay_adw_gtk3);
    if ENVIADAS.with(|e| *e.borrow() == claves) {
        return;
    }
    ENVIADAS.with(|e| *e.borrow_mut() = claves.clone());
    std::thread::spawn(move || {
        for (clave, valor) in claves {
            let _ = std::process::Command::new("gsettings")
                .args(["set", "org.gnome.desktop.interface", clave, &valor])
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status();
        }
    });
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn claves_para_las_apps() {
        let mut a = actual();
        a.apps_estilo = "oscuro".into();
        a.acento = "rojo".into();
        a.texto_escala = 125;
        let c = claves_apps(&a, true);
        assert!(c.contains(&("color-scheme", "prefer-dark".into())));
        assert!(c.contains(&("accent-color", "red".into())));
        assert!(c.contains(&("text-scaling-factor", "1.25".into())));
        assert!(c.contains(&("gtk-theme", "adw-gtk3-dark".into())));
        a.apps_estilo = "claro".into();
        assert!(claves_apps(&a, true).contains(&("gtk-theme", "adw-gtk3".into())));
        // Sin adw-gtk3 instalado no se toca el tema GTK3.
        assert!(!claves_apps(&a, false).iter().any(|(k, _)| *k == "gtk-theme"));
        for (n, _) in ACENTOS {
            assert!(n == "azul" || acento_gnome(n) != "blue", "{n} sin acento GNOME");
        }
    }

    #[test]
    fn css_para_las_apps() {
        let mut a = actual();
        a.apps_estilo = "oscuro".into();
        a.modo = "oscuro".into();
        a.tema = "negro".into();
        let css = css_apps(&a);
        assert!(css.starts_with(MARCA_CSS_APPS));
        let fondo = fondo_ventanas(&a);
        assert!(css.contains(&format!("@define-color window_bg_color {fondo};")));
        assert!(css.contains(&format!("--window-bg-color: {fondo};")));
        assert_eq!(fondo_terminal(&a), fondo);
        a.apps_estilo = "claro".into();
        assert!(!css_apps(&a).contains("window_bg_color"));
        a.apps_estilo = "oscuro".into();
        a.modo = "claro".into();
        assert!(!css_apps(&a).contains("window_bg_color"));
        assert_eq!(fondo_terminal(&a), "#1b1b1f");
    }

    #[test]
    fn ida_y_vuelta() {
        let mut a = Ajustes::default();
        a.raton_vel = -40;
        a.dock_fijadas = "firefox.desktop,dev.lumen.Terminal.desktop".into();
        a.vista_desde = "20:30".into();
        let mut b = Ajustes::default();
        for linea in a.texto().lines().skip(1) {
            let (c, v) = linea.split_once('=').unwrap();
            b.poner(c.trim(), v.trim());
        }
        b.sanear();
        assert_eq!(a, b);
        assert_eq!(b.fijadas().len(), 2);
    }

    #[test]
    fn sanea_lo_raro() {
        let mut a = Ajustes::default();
        a.poner("ven_ancho", "7");
        a.poner("kb_opciones", "caps:escape\"; spawn");
        a.poner("vista_desde", "25:00");
        a.poner("opacidad", "3");
        a.sanear();
        assert_eq!(a.ven_ancho, "0.5");
        assert!(a.kb_opciones.is_empty());
        assert_eq!(a.vista_desde, "19:00");
        assert_eq!(a.opacidad, 40);
    }

    #[test]
    fn opacidad_de_barra_y_dock() {
        // Archivo viejo: heredan de la opacidad única de antes.
        let a = desde_texto("opacidad = 100\n");
        assert_eq!((a.barra_opacidad, a.dock_opacidad), (100, 100));
        let a = desde_texto("opacidad = 60\n");
        assert_eq!((a.barra_opacidad, a.dock_opacidad), (60, 69));
        // Elegidas: se respetan, también 0 (transparentes).
        let a = desde_texto("opacidad = 100\nbarra_opacidad = 0\ndock_opacidad = 35\n");
        assert_eq!((a.barra_opacidad, a.dock_opacidad, a.opacidad), (0, 35, 100));
        let a = desde_texto("barra_opacidad = 250\n");
        assert_eq!(a.barra_opacidad, 100);
    }
}
