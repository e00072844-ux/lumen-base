//! Avisos: servidor org.freedesktop.Notifications propio, con globos
//! arriba a la derecha, historial y modo «no molestar».

use crate::Difusor;
use gtk::prelude::*;
use gtk::{gio, glib, pango};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

const NOMBRE: &str = "org.freedesktop.Notifications";
const RUTA: &str = "/org/freedesktop/Notifications";
const XML: &str = r#"<node><interface name="org.freedesktop.Notifications">
<method name="Notify">
  <arg type="s" direction="in"/><arg type="u" direction="in"/><arg type="s" direction="in"/>
  <arg type="s" direction="in"/><arg type="s" direction="in"/><arg type="as" direction="in"/>
  <arg type="a{sv}" direction="in"/><arg type="i" direction="in"/><arg type="u" direction="out"/>
</method>
<method name="CloseNotification"><arg type="u" direction="in"/></method>
<method name="GetCapabilities"><arg type="as" direction="out"/></method>
<method name="GetServerInformation">
  <arg type="s" direction="out"/><arg type="s" direction="out"/>
  <arg type="s" direction="out"/><arg type="s" direction="out"/>
</method>
<signal name="NotificationClosed"><arg type="u"/><arg type="u"/></signal>
<signal name="ActionInvoked"><arg type="u"/><arg type="s"/></signal>
</interface></node>"#;

const HISTORIAL_MAX: usize = 30;
/// Globos a la vista a la vez: un programa que mande cientos sin caducidad no
/// debe llenar la pantalla. Al pasar el tope se retira el más antiguo (sigue
/// en el historial).
const GLOBOS_MAX: usize = 5;

/// Lo que hace la propia interfaz cuando se pulsa un botón de un aviso suyo.
pub type AlPulsar = Rc<dyn Fn(&str)>;

/// Un aviso que manda la propia interfaz (sin pasar por D-Bus).
pub struct Nuevo<'a> {
    pub app: &'a str,
    pub icono: &'a str,
    pub titulo: &'a str,
    pub cuerpo: &'a str,
    /// (clave, texto del botón)
    pub botones: &'a [(&'a str, &'a str)],
    /// No queda en el historial.
    pub pasajero: bool,
    pub urgente: bool,
    /// Milisegundos en pantalla; -1 = lo de los ajustes.
    pub caduca: i32,
}

#[derive(Clone, Debug)]
pub struct Aviso {
    pub id: u32,
    pub app: String,
    pub icono: String,
    pub titulo: String,
    pub cuerpo: String,
    pub hora: String,
}

pub struct Avisos {
    pub silencio: Rc<Difusor<bool>>,
    pub historial: Rc<Difusor<Vec<Aviso>>>,
    callado: Cell<bool>,
    lista: RefCell<Vec<Aviso>>,
    ventana: gtk::ApplicationWindow,
    pila: gtk::Box,
    globos: RefCell<HashMap<u32, gtk::Revealer>>,
    respuestas: RefCell<HashMap<u32, AlPulsar>>,
    bus: RefCell<Option<gio::DBusConnection>>,
    siguiente: Cell<u32>,
}

impl Avisos {
    pub fn nuevo(app: &gtk::Application) -> Rc<Self> {
        let ventana = gtk::ApplicationWindow::new(app);
        ventana.init_layer_shell();
        ventana.set_namespace(Some("lumen-avisos"));
        ventana.set_layer(Layer::Overlay);
        ventana.set_anchor(Edge::Top, true);
        ventana.set_anchor(Edge::Right, true);
        ventana.set_margin(Edge::Top, 6);
        ventana.set_margin(Edge::Right, 4);
        ventana.set_keyboard_mode(KeyboardMode::None);
        ventana.add_css_class("panel");
        let pila = gtk::Box::new(gtk::Orientation::Vertical, 0);
        ventana.set_child(Some(&pila));

        marcar_silencio(false);
        let yo = Rc::new(Self {
            silencio: Difusor::nuevo(),
            historial: Difusor::nuevo(),
            callado: Cell::new(false),
            lista: RefCell::default(),
            ventana,
            pila,
            globos: RefCell::default(),
            respuestas: RefCell::default(),
            bus: RefCell::default(),
            siguiente: Cell::new(1),
        });

        // Dónde salen: esquina superior derecha, arriba al centro o abajo a la derecha.
        crate::ajustes::oir({
            let v = yo.ventana.downgrade();
            move |a| {
                let Some(v) = v.upgrade() else { return };
                let (arriba, derecha) = match a.aviso_posicion.as_str() {
                    "arriba-centro" => (true, false),
                    "abajo-derecha" => (false, true),
                    _ => (true, true),
                };
                // Si la barra está en el mismo borde, se dejan más márgenes.
                let barra_aqui = match a.barra_posicion.as_str() {
                    "abajo" => !arriba,
                    "arriba" => arriba,
                    _ => false,
                };
                let margen = if barra_aqui { 6 } else { 10 };
                v.set_anchor(Edge::Top, arriba);
                v.set_anchor(Edge::Bottom, !arriba);
                v.set_anchor(Edge::Right, derecha);
                v.set_margin(Edge::Top, if arriba { margen } else { 0 });
                v.set_margin(Edge::Bottom, if arriba { 0 } else { margen });
                v.set_margin(Edge::Right, if derecha { 4 } else { 0 });
            }
        });

        let debil = Rc::downgrade(&yo);
        gio::bus_own_name(
            gio::BusType::Session,
            NOMBRE,
            gio::BusNameOwnerFlags::REPLACE | gio::BusNameOwnerFlags::ALLOW_REPLACEMENT,
            move |bus, _| {
                let Some(yo) = debil.upgrade() else { return };
                let nodo = gio::DBusNodeInfo::for_xml(XML).expect("XML de avisos");
                let interfaz = nodo.lookup_interface(NOMBRE).expect("interfaz de avisos");
                let debil = Rc::downgrade(&yo);
                let registro = bus
                    .register_object(RUTA, &interfaz)
                    .method_call(move |_, _, _, _, metodo, datos, respuesta| {
                        let Some(yo) = debil.upgrade() else { return };
                        match metodo {
                            "Notify" => {
                                let id = yo.recibir(&datos);
                                respuesta.return_value(Some(&(id,).to_variant()));
                            }
                            "CloseNotification" => {
                                if let Some((id,)) = datos.get::<(u32,)>() {
                                    yo.cerrar_globo(id, 3);
                                }
                                respuesta.return_value(None);
                            }
                            "GetCapabilities" => {
                                let caps = vec!["body", "body-markup", "actions", "persistence"];
                                respuesta.return_value(Some(&(caps,).to_variant()));
                            }
                            _ => {
                                let info = ("lumen", "lumen", env!("CARGO_PKG_VERSION"), "1.2");
                                respuesta.return_value(Some(&info.to_variant()));
                            }
                        }
                    })
                    .build();
                if let Err(e) = registro {
                    eprintln!("lumen: avisos: {e}");
                }
                *yo.bus.borrow_mut() = Some(bus);
            },
            |_, _| {},
            |_, _| eprintln!("lumen: otro programa atiende los avisos; los de lumen quedan apagados"),
        );
        yo
    }

    pub fn callado(&self) -> bool {
        self.callado.get()
    }

    pub fn alternar_silencio(&self) {
        let v = !self.callado.get();
        self.callado.set(v);
        marcar_silencio(v);
        self.silencio.emitir(&v);
    }

    /// Poner «no molestar» en un estado concreto (órdenes `no-molestar-si/no`).
    pub fn poner_silencio(&self, v: bool) {
        if self.callado.get() != v {
            self.alternar_silencio();
        }
    }

    /// Retira los globos a la vista (siguen en el historial).
    pub fn recoger(self: &Rc<Self>) {
        let ids: Vec<u32> = self.globos.borrow().keys().copied().collect();
        for id in ids {
            self.cerrar_globo(id, 2);
        }
    }

    pub fn limpiar(&self) {
        self.lista.borrow_mut().clear();
        self.historial.emitir(&Vec::new());
    }

    pub fn quitar(&self, id: u32) {
        self.lista.borrow_mut().retain(|a| a.id != id);
        let copia = self.lista.borrow().clone();
        self.historial.emitir(&copia);
    }

    /// Aviso propio de la interfaz; `al_pulsar` recibe la clave del botón
    /// pulsado («default» si se pulsa el aviso entero).
    pub fn avisar(self: &Rc<Self>, n: Nuevo, al_pulsar: Option<AlPulsar>) -> u32 {
        let mut acciones: Vec<String> = Vec::new();
        for (clave, texto) in n.botones {
            acciones.push(clave.to_string());
            acciones.push(texto.to_string());
        }
        let mut pistas: HashMap<String, glib::Variant> = HashMap::new();
        pistas.insert("urgency".into(), (if n.urgente { 2u8 } else { 1u8 }).to_variant());
        if n.pasajero {
            pistas.insert("transient".into(), true.to_variant());
        }
        let datos = (
            n.app.to_string(),
            0u32,
            n.icono.to_string(),
            n.titulo.to_string(),
            glib::markup_escape_text(n.cuerpo).to_string(),
            acciones,
            pistas,
            n.caduca,
        )
            .to_variant();
        // Antes de mostrarlo, para que el botón ya sepa a quién llamar.
        let id = self.siguiente.get();
        if let Some(f) = al_pulsar {
            self.respuestas.borrow_mut().insert(id, f);
        }
        self.recibir(&datos)
    }

    /// Retira un aviso propio que ya no viene a cuento (globo e historial).
    pub fn retirar(self: &Rc<Self>, id: u32) {
        self.cerrar_globo(id, 3);
        self.quitar(id);
    }

    /// Un botón (o el aviso entero) pulsado: lo atiende la interfaz si el
    /// aviso es suyo; si no, se avisa a la aplicación por D-Bus.
    fn pulsado(self: &Rc<Self>, id: u32, clave: &str) {
        let propio = self.respuestas.borrow().get(&id).cloned();
        match propio {
            Some(f) => f(clave),
            None => self.senal("ActionInvoked", (id, clave).to_variant()),
        }
    }

    fn recibir(self: &Rc<Self>, datos: &glib::Variant) -> u32 {
        type Notify = (
            String,
            u32,
            String,
            String,
            String,
            Vec<String>,
            HashMap<String, glib::Variant>,
            i32,
        );
        let Some((app, reemplaza, icono, titulo, cuerpo, acciones, pistas, caduca)) =
            datos.get::<Notify>()
        else {
            return 0;
        };
        let id = if reemplaza != 0 {
            // Los avisos propios nunca llegan con «reemplaza»: si llega, es un
            // programa de fuera, y no debe heredar los botones de la interfaz.
            self.respuestas.borrow_mut().remove(&reemplaza);
            reemplaza
        } else {
            let n = self.siguiente.get();
            self.siguiente.set(n.wrapping_add(1).max(1));
            n
        };
        // El aviso de captura de niri (en inglés) sobra: la interfaz pone el
        // suyo, con botones, al oír el evento ScreenshotCaptured.
        if app == "niri" && titulo.starts_with("Screenshot") {
            return id;
        }
        let urgente = pistas.get("urgency").and_then(|v| v.get::<u8>()) == Some(2);
        let pasajero = pistas.get("transient").and_then(|v| v.get::<bool>()) == Some(true);
        let icono = if icono.is_empty() {
            pistas
                .get("image-path")
                .and_then(|v| v.get::<String>())
                .or_else(|| pistas.get("desktop-entry").and_then(|v| v.get::<String>()))
                .unwrap_or_default()
        } else {
            icono
        };
        let hora = glib::DateTime::now_local()
            .ok()
            .and_then(|t| t.format("%H:%M").ok())
            .map(|s| s.to_string())
            .unwrap_or_default();
        let aviso = Aviso {
            id,
            app,
            icono,
            titulo,
            cuerpo,
            hora,
        };

        if !pasajero {
            let mut lista = self.lista.borrow_mut();
            lista.retain(|a| a.id != id);
            lista.insert(0, aviso.clone());
            lista.truncate(HISTORIAL_MAX);
            let copia = lista.clone();
            drop(lista);
            self.historial.emitir(&copia);
        }

        if !self.callado.get() || urgente {
            let ms = match caduca {
                0 => 0,
                n if n > 0 => (n as u64).clamp(2000, 20000),
                _ if urgente => 0,
                _ => crate::ajustes::actual().aviso_segundos as u64 * 1000,
            };
            let botones: Vec<(String, String)> = acciones
                .chunks_exact(2)
                .filter(|par| par[0] != "default" && !par[1].is_empty())
                .map(|par| (par[0].clone(), par[1].clone()))
                .take(3)
                .collect();
            self.mostrar(&aviso, acciones.iter().step_by(2).any(|a| a == "default"), &botones, ms);
        } else {
            self.respuestas.borrow_mut().remove(&id);
        }
        id
    }

    fn mostrar(self: &Rc<Self>, aviso: &Aviso, con_accion: bool, botones: &[(String, String)], ms: u64) {
        let id = aviso.id;
        if let Some(viejo) = self.globos.borrow_mut().remove(&id) {
            self.pila.remove(&viejo);
        }
        while self.globos.borrow().len() >= GLOBOS_MAX {
            let Some(viejo) = self.mas_antiguo() else { break };
            self.cerrar_globo(viejo, 1);
        }

        let tarjeta = tarjeta_aviso(aviso, true);
        let globo = gtk::Box::new(gtk::Orientation::Vertical, 10);
        globo.add_css_class("tarjeta");
        globo.add_css_class("globo-aviso");
        globo.append(&tarjeta);
        if !botones.is_empty() {
            let fila = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            fila.add_css_class("aviso-botones");
            fila.set_homogeneous(true);
            // Alineados con el texto, no con el icono.
            fila.set_margin_start(44);
            fila.set_margin_end(30);
            for (clave, texto) in botones {
                let b = gtk::Button::with_label(texto);
                b.add_css_class("aviso-boton");
                b.set_focus_on_click(false);
                b.set_can_focus(false);
                b.connect_clicked({
                    let yo = Rc::downgrade(self);
                    let clave = clave.clone();
                    move |_| {
                        let Some(yo) = yo.upgrade() else { return };
                        yo.pulsado(id, &clave);
                        yo.cerrar_globo(id, 2);
                        yo.quitar(id);
                    }
                });
                fila.append(&b);
            }
            globo.append(&fila);
        }
        let cerrar = gtk::Button::from_icon_name("window-close-symbolic");
        cerrar.add_css_class("plano");
        cerrar.add_css_class("redondo");
        cerrar.add_css_class("mini");
        cerrar.set_valign(gtk::Align::Start);
        cerrar.connect_clicked({
            let yo = Rc::downgrade(self);
            move |_| {
                if let Some(yo) = yo.upgrade() {
                    yo.cerrar_globo(id, 2);
                }
            }
        });
        tarjeta.append(&cerrar);

        let clic = gtk::GestureClick::new();
        clic.connect_released({
            let yo = Rc::downgrade(self);
            move |_, _, _, _| {
                let Some(yo) = yo.upgrade() else { return };
                if con_accion {
                    yo.pulsado(id, "default");
                }
                yo.cerrar_globo(id, 2);
                yo.quitar(id);
            }
        });
        tarjeta.add_controller(clic);

        let revelador = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideDown)
            .transition_duration(200)
            .child(&globo)
            .build();
        self.pila.prepend(&revelador);
        self.globos.borrow_mut().insert(id, revelador.clone());
        self.ventana.present();
        // Un instante después, para que la entrada se vea animada.
        glib::idle_add_local_once({
            let r = revelador.clone();
            move || r.set_reveal_child(true)
        });

        if ms > 0 {
            let yo = Rc::downgrade(self);
            glib::timeout_add_local_once(Duration::from_millis(ms), move || {
                if let Some(yo) = yo.upgrade()
                    // Si lo reemplazaron, este temporizador ya no es el suyo.
                    && yo.globos.borrow().get(&id) == Some(&revelador)
                {
                    yo.cerrar_globo(id, 1);
                }
            });
        }
    }

    /// El globo vivo más abajo de la pila (los nuevos entran arriba).
    fn mas_antiguo(&self) -> Option<u32> {
        let globos = self.globos.borrow();
        let mut hijo = self.pila.last_child();
        while let Some(h) = hijo {
            if let Some((id, _)) = globos.iter().find(|(_, r)| r.upcast_ref::<gtk::Widget>() == &h) {
                return Some(*id);
            }
            hijo = h.prev_sibling();
        }
        globos.keys().min().copied()
    }

    /// Motivo: 1 caducó, 2 lo cerró el usuario, 3 lo cerró la aplicación.
    fn cerrar_globo(self: &Rc<Self>, id: u32, motivo: u32) {
        let Some(revelador) = self.globos.borrow_mut().remove(&id) else {
            return;
        };
        self.senal("NotificationClosed", (id, motivo).to_variant());
        // Sin globo ya no hay botones que pulsar.
        self.respuestas.borrow_mut().remove(&id);
        revelador.set_reveal_child(false);
        let yo = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(220), move || {
            let Some(yo) = yo.upgrade() else { return };
            yo.pila.remove(&revelador);
            if yo.globos.borrow().is_empty() {
                yo.ventana.set_visible(false);
            } else {
                // Obliga a la capa a encogerse al nuevo contenido.
                yo.ventana.set_default_size(1, 1);
            }
        });
    }

    fn senal(&self, nombre: &str, datos: glib::Variant) {
        if let Some(bus) = self.bus.borrow().as_ref() {
            let _ = bus.emit_signal(None, RUTA, NOMBRE, nombre, Some(&datos));
        }
    }
}

fn imagen(icono: &str) -> gtk::Image {
    let img = if icono.starts_with("file://") {
        // gio descodifica los «%20» y demás escapes de la URI.
        match gio::File::for_uri(icono).path() {
            Some(ruta) => gtk::Image::from_file(ruta),
            None => gtk::Image::from_icon_name("preferences-system-notifications-symbolic"),
        }
    } else if icono.starts_with('/') {
        gtk::Image::from_file(icono)
    } else if icono.is_empty() {
        gtk::Image::from_icon_name("preferences-system-notifications-symbolic")
    } else {
        gtk::Image::from_icon_name(icono)
    };
    // Una imagen de verdad (una captura, una portada) se ve más grande.
    let archivo = icono.starts_with('/') || icono.starts_with("file://");
    img.set_pixel_size(if archivo { 56 } else { 32 });
    img.set_valign(gtk::Align::Start);
    img
}

/// Icono + textos de un aviso; lo usan los globos y el centro de control.
pub fn tarjeta_aviso(aviso: &Aviso, ancho_fijo: bool) -> gtk::Box {
    let caja = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    if ancho_fijo {
        caja.set_size_request(360, -1);
    }
    caja.append(&imagen(&aviso.icono));

    let textos = gtk::Box::new(gtk::Orientation::Vertical, 2);
    textos.set_hexpand(true);
    let cabecera = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let titulo = gtk::Label::new(Some(&aviso.titulo));
    titulo.add_css_class("aviso-titulo");
    titulo.set_halign(gtk::Align::Start);
    titulo.set_hexpand(true);
    titulo.set_xalign(0.0);
    titulo.set_ellipsize(pango::EllipsizeMode::End);
    cabecera.append(&titulo);
    let hora = gtk::Label::new(Some(&aviso.hora));
    hora.add_css_class("tenue");
    hora.add_css_class("cifra");
    cabecera.append(&hora);
    textos.append(&cabecera);

    if !aviso.cuerpo.is_empty() {
        let cuerpo = gtk::Label::new(None);
        if pango::parse_markup(&aviso.cuerpo, '\0').is_ok() {
            cuerpo.set_markup(&aviso.cuerpo);
        } else {
            cuerpo.set_text(&aviso.cuerpo);
        }
        cuerpo.add_css_class("tenue");
        cuerpo.set_xalign(0.0);
        cuerpo.set_wrap(true);
        cuerpo.set_wrap_mode(pango::WrapMode::WordChar);
        cuerpo.set_lines(3);
        cuerpo.set_ellipsize(pango::EllipsizeMode::End);
        cuerpo.set_max_width_chars(36);
        textos.append(&cuerpo);
    }
    if !aviso.app.is_empty() {
        textos.set_tooltip_text(Some(&aviso.app));
    }
    caja.append(&textos);
    caja
}

/// Deja a la vista si «no molestar» está puesto, para quien no vive en este
/// proceso (BIA lo lee: `$XDG_RUNTIME_DIR/lumen-no-molestar` existe = puesto).
fn marcar_silencio(v: bool) {
    let ruta = glib::user_runtime_dir().join("lumen-no-molestar");
    let _ = if v { std::fs::write(&ruta, b"1") } else { std::fs::remove_file(&ruta) };
}
