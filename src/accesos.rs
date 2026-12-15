//! Accesos rápidos del centro de control: cuáles hay, cuáles se enseñan y en
//! qué orden (ajuste `centro_teclas`), y el editor para elegirlos, que usan el
//! propio panel (botón del lápiz) y Ajustes.

use crate::ajustes::Ajustes;
use gtk::prelude::*;
use std::cell::{OnceCell, RefCell};
use std::rc::{Rc, Weak};

pub struct Def {
    pub id: &'static str,
    pub nombre: &'static str,
    pub icono: &'static str,
    /// Qué hace, en pocas palabras (se ve en el editor).
    pub detalle: &'static str,
}

const fn d(id: &'static str, nombre: &'static str, icono: &'static str, detalle: &'static str) -> Def {
    Def { id, nombre, icono, detalle }
}

/// Todas las que hay, en el orden en que se ofrecen para añadir.
pub const TODAS: &[Def] = &[
    d("wifi", "Wi-Fi", "network-wireless-signal-excellent-symbolic", "Encender o apagar; la flecha elige red."),
    d("bluetooth", "Bluetooth", "bluetooth-active-symbolic", "Encender o apagar; la flecha conecta aparatos."),
    d("calma", "No molestar", "notifications-disabled-symbolic", "Calla los avisos."),
    d("energia", "Energía", "power-profile-balanced-symbolic", "Ahorro, equilibrado o rendimiento."),
    d("noche", "Luz nocturna", "night-light-symbolic", "Pantalla más cálida para la noche."),
    d("avion", "Modo avión", "airplane-mode-symbolic", "Apaga Wi-Fi y Bluetooth de golpe."),
    d("captura", "Captura", "camera-photo-symbolic", "Foto de una zona; la flecha da más opciones."),
    d("tono", "Tono", "display-brightness-symbolic", "Pantalla neutra, fría o cálida."),
    d("micro", "Micrófono", "audio-input-microphone-symbolic", "Silenciarlo o activarlo."),
    d(
        "despierta",
        "Mantener despierta",
        "view-reveal-symbolic",
        "Ni apaga la pantalla, ni bloquea, ni suspende por inactividad mientras esté encendida.",
    ),
    d("grabar", "Grabar pantalla", "media-record-symbolic", "Empieza o para un vídeo de toda la pantalla."),
    d("oscuro", "Modo oscuro", "weather-clear-night-symbolic", "Cambia entre oscuro y claro."),
    d(
        "carga",
        "Proteger batería",
        "battery-level-80-charging-symbolic",
        "Deja de cargar antes de llenarse; alarga su vida si pasa mucho enchufada.",
    ),
];

/// Las de siempre (las que había antes de poder elegirlas).
pub const PREDETERMINADAS: &str = "wifi,bluetooth,calma,energia,noche,avion,captura,tono";

pub fn def(id: &str) -> Option<&'static Def> {
    TODAS.iter().find(|d| d.id == id)
}

/// Las elegidas, en orden, sin repetidas ni desconocidas.
pub fn elegidas(a: &Ajustes) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = Vec::new();
    for id in a.centro_teclas.split(',').map(str::trim) {
        if let Some(d) = def(id)
            && !v.contains(&d.id)
        {
            v.push(d.id);
        }
    }
    v
}

/// Si en este equipo no se puede usar, por qué. Las que no se pueden usar no
/// salen en el panel aunque estén elegidas (así no queda un hueco).
pub fn falta(id: &str) -> Option<&'static str> {
    thread_local! {
        static CARGA: OnceCell<bool> = const { OnceCell::new() };
    }
    match id {
        "bluetooth" if !crate::sistema::hay_bluetooth() => Some("Este equipo no tiene Bluetooth."),
        "avion" if !crate::sistema::hay_wifi() && !crate::sistema::hay_bluetooth() => {
            Some("Este equipo no tiene Wi-Fi ni Bluetooth.")
        }
        "carga" if !CARGA.with(|c| *c.get_or_init(|| crate::sistema::limite_carga().is_some())) => {
            Some("Esta batería no admite límite de carga.")
        }
        _ => None,
    }
}

/// El editor: las que están en el panel (subir, bajar, quitar) y las que se
/// pueden añadir. `guardar` recibe la lista nueva, p. ej. «wifi,bluetooth,…».
pub struct Editor {
    pub caja: gtk::Box,
    /// Vuelve a leer la lista de los ajustes (al abrirlo).
    pub cargar: Rc<dyn Fn()>,
}

struct Datos {
    lista: RefCell<Vec<&'static str>>,
    puestas: gtk::Box,
    resto: gtk::Box,
    guardar: Box<dyn Fn(String)>,
}

pub fn editor(guardar: impl Fn(String) + 'static) -> Editor {
    let caja = gtk::Box::new(gtk::Orientation::Vertical, 6);
    let rotulo = |texto: &str| {
        let l = gtk::Label::new(Some(texto));
        l.add_css_class("ajustes-grupo");
        l.set_halign(gtk::Align::Start);
        caja.append(&l);
    };
    let tarjeta = || {
        let t = gtk::Box::new(gtk::Orientation::Vertical, 0);
        t.add_css_class("ajustes-tarjeta");
        caja.append(&t);
        t
    };
    rotulo("En el panel");
    let puestas = tarjeta();
    rotulo("Para añadir");
    let resto = tarjeta();
    let de_siempre = gtk::Button::with_label("Volver a las de siempre");
    de_siempre.add_css_class("ajustes-boton");
    de_siempre.set_halign(gtk::Align::End);
    de_siempre.set_margin_top(6);
    caja.append(&de_siempre);

    let datos = Rc::new(Datos {
        lista: RefCell::new(elegidas(&crate::ajustes::actual())),
        puestas,
        resto,
        guardar: Box::new(guardar),
    });
    datos.pintar();
    de_siempre.connect_clicked({
        let datos = Rc::downgrade(&datos);
        move |_| {
            if let Some(d) = datos.upgrade() {
                let a = Ajustes { centro_teclas: PREDETERMINADAS.into(), ..Default::default() };
                d.cambiar(|v| *v = elegidas(&a));
            }
        }
    });
    // Los botones solo guardan una referencia débil: la caja mantiene vivos
    // los datos mientras exista, la use quien la use.
    caja.connect_destroy({
        let datos = datos.clone();
        move |_| {
            let _ = &datos;
        }
    });
    let cargar: Rc<dyn Fn()> = Rc::new(move || {
        *datos.lista.borrow_mut() = elegidas(&crate::ajustes::actual());
        datos.pintar();
    });
    Editor { caja, cargar }
}

impl Datos {
    fn cambiar(self: &Rc<Self>, f: impl FnOnce(&mut Vec<&'static str>)) {
        f(&mut self.lista.borrow_mut());
        let texto = self.lista.borrow().join(",");
        (self.guardar)(texto);
        self.pintar();
    }

    fn pintar(self: &Rc<Self>) {
        for caja in [&self.puestas, &self.resto] {
            while let Some(h) = caja.first_child() {
                caja.remove(&h);
            }
        }
        let lista = self.lista.borrow().clone();
        let n = lista.len();
        for (i, id) in lista.iter().copied().enumerate() {
            let Some(d) = def(id) else { continue };
            let fila = fila(d);
            let boton = |icono: &str, ayuda: &str, activo: bool, f: fn(&mut Vec<&'static str>, usize)| {
                let b = gtk::Button::from_icon_name(icono);
                b.add_css_class("plano");
                b.add_css_class("redondo");
                b.set_valign(gtk::Align::Center);
                b.set_tooltip_text(Some(ayuda));
                b.set_sensitive(activo);
                let yo: Weak<Self> = Rc::downgrade(self);
                b.connect_clicked(move |_| {
                    if let Some(yo) = yo.upgrade() {
                        yo.cambiar(|v| f(v, i));
                    }
                });
                fila.append(&b);
            };
            boton("go-up-symbolic", "Subir", i > 0, |v, i| v.swap(i, i - 1));
            boton("go-down-symbolic", "Bajar", i + 1 < n, |v, i| v.swap(i, i + 1));
            boton("list-remove-symbolic", "Quitar del panel", true, |v, i| {
                v.remove(i);
            });
            self.puestas.append(&fila);
        }
        if n == 0 {
            self.puestas.append(&vacio("El panel no tiene ninguna. Añade alguna de abajo."));
        }
        let mut quedan = 0;
        for d in TODAS.iter().filter(|d| !lista.contains(&d.id)) {
            let fila = fila(d);
            let b = gtk::Button::from_icon_name("list-add-symbolic");
            b.add_css_class("plano");
            b.add_css_class("redondo");
            b.set_valign(gtk::Align::Center);
            b.set_tooltip_text(Some("Añadir al panel"));
            let (yo, id) = (Rc::downgrade(self), d.id);
            b.connect_clicked(move |_| {
                if let Some(yo) = yo.upgrade() {
                    yo.cambiar(|v| v.push(id));
                }
            });
            fila.append(&b);
            self.resto.append(&fila);
            quedan += 1;
        }
        if quedan == 0 {
            self.resto.append(&vacio("Ya están todas en el panel."));
        }
    }
}

/// Fila con icono, nombre y explicación (o por qué no se puede usar aquí).
fn fila(d: &Def) -> gtk::Box {
    let caja = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    caja.add_css_class("ajustes-fila");
    let icono = gtk::Image::from_icon_name(d.icono);
    icono.set_valign(gtk::Align::Center);
    caja.append(&icono);
    let textos = gtk::Box::new(gtk::Orientation::Vertical, 2);
    textos.set_hexpand(true);
    textos.set_valign(gtk::Align::Center);
    let nombre = gtk::Label::new(Some(d.nombre));
    nombre.set_halign(gtk::Align::Start);
    textos.append(&nombre);
    let (texto, aviso) = match falta(d.id) {
        Some(por_que) => (format!("No sale en el panel: {por_que}"), true),
        None => (d.detalle.to_string(), false),
    };
    let detalle = gtk::Label::new(Some(&texto));
    detalle.add_css_class("tenue");
    detalle.set_halign(gtk::Align::Start);
    detalle.set_xalign(0.0);
    detalle.set_wrap(true);
    if aviso {
        nombre.add_css_class("tenue");
    }
    textos.append(&detalle);
    caja.append(&textos);
    caja
}

fn vacio(texto: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(texto));
    l.add_css_class("tenue");
    l.add_css_class("ajustes-fila");
    l.set_wrap(true);
    l.set_xalign(0.0);
    l
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn elegidas_limpia_la_lista() {
        let a = Ajustes { centro_teclas: "micro, wifi,,nada,micro,calma".into(), ..Default::default() };
        assert_eq!(elegidas(&a), vec!["micro", "wifi", "calma"]);
    }

    #[test]
    fn predeterminadas_existen() {
        let a = Ajustes { centro_teclas: PREDETERMINADAS.into(), ..Default::default() };
        assert_eq!(elegidas(&a).len(), PREDETERMINADAS.split(',').count());
        assert_eq!(Ajustes::default().centro_teclas, PREDETERMINADAS);
    }
}
