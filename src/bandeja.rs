//! Bandeja del sistema: LUMEN hace de vigilante y anfitrión del protocolo
//! StatusNotifierItem y pinta los menús (dbusmenu) con su propio estilo.

use crate::barra::clase;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

const VIGILANTE: &str = "org.kde.StatusNotifierWatcher";
const ELEMENTO: &str = "org.kde.StatusNotifierItem";
const MENU: &str = "com.canonical.dbusmenu";
const XML: &str = r#"<node><interface name="org.kde.StatusNotifierWatcher">
<method name="RegisterStatusNotifierItem"><arg type="s" direction="in"/></method>
<method name="RegisterStatusNotifierHost"><arg type="s" direction="in"/></method>
<property name="RegisteredStatusNotifierItems" type="as" access="read"/>
<property name="IsStatusNotifierHostRegistered" type="b" access="read"/>
<property name="ProtocolVersion" type="i" access="read"/>
<signal name="StatusNotifierItemRegistered"><arg type="s"/></signal>
<signal name="StatusNotifierItemUnregistered"><arg type="s"/></signal>
<signal name="StatusNotifierHostRegistered"/>
</interface></node>"#;

struct Elemento {
    servicio: String,
    ruta: String,
    boton: gtk::Button,
    imagen: gtk::Image,
    /// Ruta del menú dbusmenu, si el programa ofrece uno.
    menu: RefCell<Option<String>>,
    suscripcion: RefCell<Option<gio::SignalSubscription>>,
}

pub struct Bandeja {
    pub caja: gtk::Box,
    bus: RefCell<Option<gio::DBusConnection>>,
    vigia: RefCell<Option<gio::SignalSubscription>>,
    elementos: RefCell<HashMap<String, Rc<Elemento>>>,
}

impl Bandeja {
    pub fn nuevo() -> Rc<Self> {
        let caja = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        caja.add_css_class("bandeja");
        caja.set_visible(false);
        let yo = Rc::new(Self {
            caja,
            bus: RefCell::default(),
            vigia: RefCell::default(),
            elementos: RefCell::default(),
        });

        let debil = Rc::downgrade(&yo);
        gio::bus_own_name(
            gio::BusType::Session,
            VIGILANTE,
            gio::BusNameOwnerFlags::NONE,
            move |bus, _| {
                if let Some(yo) = debil.upgrade() {
                    yo.atender(bus);
                }
            },
            |_, _| {},
            |_, _| eprintln!("lumen: ya hay otra bandeja en la sesión; la de lumen queda apagada"),
        );
        yo
    }

    fn atender(self: &Rc<Self>, bus: gio::DBusConnection) {
        let nodo = gio::DBusNodeInfo::for_xml(XML).expect("XML de bandeja");
        let interfaz = nodo.lookup_interface(VIGILANTE).expect("interfaz de bandeja");
        let registro = bus
            .register_object("/StatusNotifierWatcher", &interfaz)
            .method_call({
                let yo = Rc::downgrade(self);
                move |_, remitente, _, _, metodo, datos, respuesta| {
                    if metodo == "RegisterStatusNotifierItem"
                        && let (Some(yo), Some(remitente), Some((arg,))) =
                            (yo.upgrade(), remitente, datos.get::<(String,)>())
                    {
                        // Unos programas mandan su nombre de bus y otros solo la ruta.
                        let (servicio, ruta) = if arg.starts_with('/') {
                            (remitente.to_string(), arg)
                        } else {
                            (arg, "/StatusNotifierItem".to_string())
                        };
                        yo.agregar(servicio, ruta);
                    }
                    respuesta.return_value(None);
                }
            })
            .property({
                let yo = Rc::downgrade(self);
                move |_, _, _, _, nombre| match nombre {
                    "RegisteredStatusNotifierItems" => yo
                        .upgrade()
                        .map(|yo| yo.elementos.borrow().keys().cloned().collect::<Vec<_>>())
                        .unwrap_or_default()
                        .to_variant(),
                    "IsStatusNotifierHostRegistered" => true.to_variant(),
                    _ => 0i32.to_variant(),
                }
            })
            .build();
        if let Err(e) = registro {
            eprintln!("lumen: bandeja: {e}");
            return;
        }

        // Un programa que se cierra deja de tener dueño en el bus: se retira su icono.
        let yo = Rc::downgrade(self);
        let vigia = bus.subscribe_to_signal(
            Some("org.freedesktop.DBus"),
            Some("org.freedesktop.DBus"),
            Some("NameOwnerChanged"),
            Some("/org/freedesktop/DBus"),
            None,
            gio::DBusSignalFlags::NONE,
            move |senal| {
                if let (Some(yo), Some((nombre, _, nuevo))) =
                    (yo.upgrade(), senal.parameters.get::<(String, String, String)>())
                    && nuevo.is_empty()
                {
                    yo.quitar_de(&nombre);
                }
            },
        );
        *self.vigia.borrow_mut() = Some(vigia);
        *self.bus.borrow_mut() = Some(bus.clone());
        let _ = bus.emit_signal(
            None,
            "/StatusNotifierWatcher",
            VIGILANTE,
            "StatusNotifierHostRegistered",
            None,
        );
    }

    fn agregar(self: &Rc<Self>, servicio: String, ruta: String) {
        let Some(bus) = self.bus.borrow().clone() else {
            return;
        };
        let id = format!("{servicio}{ruta}");
        if self.elementos.borrow().contains_key(&id) {
            return;
        }
        let imagen = gtk::Image::from_icon_name("image-missing-symbolic");
        imagen.set_pixel_size(16);
        let boton = gtk::Button::new();
        boton.set_child(Some(&imagen));
        boton.add_css_class("plano");
        boton.add_css_class("redondo");
        boton.set_valign(gtk::Align::Center);
        let e = Rc::new(Elemento {
            servicio: servicio.clone(),
            ruta: ruta.clone(),
            boton,
            imagen,
            menu: RefCell::default(),
            suscripcion: RefCell::default(),
        });

        // Clic izquierdo: activar (o menú si el programa no sabe); derecho: menú; central: acción secundaria.
        let clic = gtk::GestureClick::new();
        clic.set_button(0);
        clic.connect_pressed({
            let (e, bus) = (e.clone(), bus.clone());
            move |gesto, _, _, _| {
                gesto.set_state(gtk::EventSequenceState::Claimed);
                match gesto.current_button() {
                    gdk::BUTTON_PRIMARY => {
                        let (e, bus) = (e.clone(), bus.clone());
                        glib::spawn_future_local(async move {
                            if llamar(&bus, &e.servicio, &e.ruta, ELEMENTO, "Activate", &(0i32, 0i32).to_variant())
                                .await
                                .is_err()
                            {
                                abrir_menu(&bus, &e).await;
                            }
                        });
                    }
                    gdk::BUTTON_MIDDLE => {
                        let (e, bus) = (e.clone(), bus.clone());
                        glib::spawn_future_local(async move {
                            let _ = llamar(
                                &bus,
                                &e.servicio,
                                &e.ruta,
                                ELEMENTO,
                                "SecondaryActivate",
                                &(0i32, 0i32).to_variant(),
                            )
                            .await;
                        });
                    }
                    _ => {
                        let (e, bus) = (e.clone(), bus.clone());
                        glib::spawn_future_local(async move { abrir_menu(&bus, &e).await });
                    }
                }
            }
        });
        e.boton.add_controller(clic);

        // El programa avisa (NewIcon, NewStatus, NewToolTip…) y se vuelve a leer todo.
        let suscripcion = bus.subscribe_to_signal(
            Some(&servicio),
            Some(ELEMENTO),
            None,
            Some(&ruta),
            None,
            gio::DBusSignalFlags::NONE,
            {
                let e = Rc::downgrade(&e);
                move |senal| {
                    if let Some(e) = e.upgrade() {
                        glib::spawn_future_local(leer(senal.connection.clone(), e));
                    }
                }
            },
        );
        *e.suscripcion.borrow_mut() = Some(suscripcion);

        self.caja.append(&e.boton);
        self.caja.set_visible(true);
        self.elementos.borrow_mut().insert(id.clone(), e.clone());
        glib::spawn_future_local(leer(bus.clone(), e));
        let _ = bus.emit_signal(
            None,
            "/StatusNotifierWatcher",
            VIGILANTE,
            "StatusNotifierItemRegistered",
            Some(&(id,).to_variant()),
        );
    }

    fn quitar_de(&self, servicio: &str) {
        let ids: Vec<String> = self
            .elementos
            .borrow()
            .iter()
            .filter(|(_, e)| e.servicio == servicio)
            .map(|(id, _)| id.clone())
            .collect();
        for id in ids {
            let Some(e) = self.elementos.borrow_mut().remove(&id) else {
                continue;
            };
            self.caja.remove(&e.boton);
            // Soltar la suscripción la da de baja.
            e.suscripcion.borrow_mut().take();
            if let Some(bus) = self.bus.borrow().as_ref() {
                let _ = bus.emit_signal(
                    None,
                    "/StatusNotifierWatcher",
                    VIGILANTE,
                    "StatusNotifierItemUnregistered",
                    Some(&(id,).to_variant()),
                );
            }
        }
        self.caja.set_visible(!self.elementos.borrow().is_empty());
    }
}

async fn llamar(
    bus: &gio::DBusConnection,
    servicio: &str,
    ruta: &str,
    interfaz: &str,
    metodo: &str,
    datos: &glib::Variant,
) -> Result<glib::Variant, glib::Error> {
    bus.call_future(
        Some(servicio),
        ruta,
        interfaz,
        metodo,
        Some(datos),
        None,
        gio::DBusCallFlags::NONE,
        3000,
    )
    .await
}

/// Lee icono, título, estado y menú del elemento.
async fn leer(bus: gio::DBusConnection, e: Rc<Elemento>) {
    let Ok(resp) = llamar(
        &bus,
        &e.servicio,
        &e.ruta,
        "org.freedesktop.DBus.Properties",
        "GetAll",
        &(ELEMENTO,).to_variant(),
    )
    .await
    else {
        return;
    };
    let Some((p,)) = resp.get::<(HashMap<String, glib::Variant>,)>() else {
        return;
    };
    let texto = |clave: &str| {
        p.get(clave)
            .and_then(|v| v.str().map(str::to_string))
            .unwrap_or_default()
    };

    let nombre = texto("IconName");
    if nombre.starts_with('/') {
        e.imagen.set_from_file(Some(&nombre));
    } else if !nombre.is_empty() {
        let carpeta = texto("IconThemePath");
        if !carpeta.is_empty()
            && let Some(pantalla) = gdk::Display::default()
        {
            let tema = gtk::IconTheme::for_display(&pantalla);
            if !tema.search_path().iter().any(|c| c.to_string_lossy() == carpeta) {
                tema.add_search_path(&carpeta);
            }
        }
        e.imagen.set_icon_name(Some(&nombre));
    } else if let Some(textura) = p.get("IconPixmap").and_then(mapa_de_bits) {
        e.imagen.set_paintable(Some(&textura));
    }

    let titulo = match texto("Title") {
        t if t.is_empty() => texto("Id"),
        t => t,
    };
    e.boton
        .set_tooltip_text(if titulo.is_empty() { None } else { Some(&titulo) });
    e.boton.set_visible(texto("Status") != "Passive");
    clase(&e.boton, "urgente", texto("Status") == "NeedsAttention");
    *e.menu.borrow_mut() = p
        .get("Menu")
        .and_then(|v| v.str().map(str::to_string))
        .filter(|m| m.len() > 1);
}

/// `a(iiay)`: se elige la imagen más grande; los bytes vienen como ARGB.
fn mapa_de_bits(v: &glib::Variant) -> Option<gdk::Texture> {
    // Tope de 1024×1024: con tamaños absurdos `ancho * alto * 4` daría la
    // vuelta en i32 y pasaría la comprobación con menos bytes de los debidos.
    const TOPE: i32 = 1024;
    let (ancho, alto, bytes) = v
        .get::<Vec<(i32, i32, Vec<u8>)>>()?
        .into_iter()
        .filter(|(a, h, b)| {
            (1..=TOPE).contains(a) && (1..=TOPE).contains(h) && b.len() >= *a as usize * *h as usize * 4
        })
        .max_by_key(|(a, _, _)| *a)?;
    Some(
        gdk::MemoryTexture::new(
            ancho,
            alto,
            gdk::MemoryFormat::A8r8g8b8,
            &glib::Bytes::from_owned(bytes),
            (ancho * 4) as usize,
        )
        .upcast(),
    )
}

// ── Menús (dbusmenu) ───────────────────────────────────────────────────────

struct Opcion {
    id: i32,
    texto: String,
    activa: bool,
    separador: bool,
    /// Some(marcada) si es una casilla o un botón de opción.
    marca: Option<bool>,
    hijas: Vec<Opcion>,
}

/// `(ia{sv}av)` → árbol de opciones; las ocultas se descartan.
fn opcion(v: &glib::Variant) -> Option<Opcion> {
    if v.n_children() != 3 {
        return None;
    }
    let id = v.child_value(0).get::<i32>()?;
    let p = v.child_value(1).get::<HashMap<String, glib::Variant>>()?;
    let cierto = |clave: &str| p.get(clave).and_then(|x| x.get::<bool>()).unwrap_or(true);
    let texto = |clave: &str| p.get(clave).and_then(|x| x.str()).unwrap_or("");
    if !cierto("visible") {
        return None;
    }
    let hijas = v.child_value(2);
    Some(Opcion {
        id,
        // El guion bajo marca la tecla de acceso («_Salir»).
        texto: texto("label").replace("__", "\u{1}").replace('_', "").replace('\u{1}', "_"),
        activa: cierto("enabled"),
        separador: texto("type") == "separator",
        marca: (!texto("toggle-type").is_empty())
            .then(|| p.get("toggle-state").and_then(|x| x.get::<i32>()) == Some(1)),
        hijas: (0..hijas.n_children())
            .filter_map(|i| opcion(&hijas.child_value(i).as_variant()?))
            .collect(),
    })
}

async fn abrir_menu(bus: &gio::DBusConnection, e: &Rc<Elemento>) {
    let Some(ruta) = e.menu.borrow().clone() else {
        // Sin dbusmenu: el programa enseña su propio menú, si lo tiene.
        let _ = llamar(bus, &e.servicio, &e.ruta, ELEMENTO, "ContextMenu", &(0i32, 0i32).to_variant()).await;
        return;
    };
    // Algunos programas rellenan el menú justo ahora.
    let _ = llamar(bus, &e.servicio, &ruta, MENU, "AboutToShow", &(0i32,).to_variant()).await;
    let pedido = (0i32, -1i32, Vec::<String>::new()).to_variant();
    let Ok(resp) = llamar(bus, &e.servicio, &ruta, MENU, "GetLayout", &pedido).await else {
        return;
    };
    if resp.n_children() != 2 {
        return;
    }
    let Some(raiz) = opcion(&resp.child_value(1)) else {
        return;
    };

    let globo = gtk::Popover::new();
    globo.add_css_class("globo");
    globo.add_css_class("menu");
    globo.set_has_arrow(false);
    globo.set_offset(0, 8);
    let lista = gtk::Box::new(gtk::Orientation::Vertical, 2);
    pintar(&lista, &raiz.hijas, 0, bus, e, &ruta, &globo);
    globo.set_child(Some(&lista));
    globo.set_parent(&e.boton);
    globo.connect_closed(|g| {
        // Se suelta en el siguiente ciclo: GTK aún lo está usando en este.
        let g = g.clone();
        glib::idle_add_local_once(move || g.unparent());
    });
    globo.popup();
}

fn pintar(
    lista: &gtk::Box,
    opciones: &[Opcion],
    nivel: i32,
    bus: &gio::DBusConnection,
    e: &Rc<Elemento>,
    ruta: &str,
    globo: &gtk::Popover,
) {
    for o in opciones {
        if o.separador {
            lista.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            continue;
        }
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        fila.set_margin_start(nivel * 14);
        let texto = gtk::Label::new(Some(&o.texto));
        texto.set_halign(gtk::Align::Start);
        texto.set_hexpand(true);
        fila.append(&texto);
        if o.marca == Some(true) {
            fila.append(&gtk::Image::from_icon_name("object-select-symbolic"));
        }
        if !o.hijas.is_empty() {
            // Un submenú se pinta como título con sus opciones debajo.
            fila.add_css_class("menu-titulo");
            lista.append(&fila);
            pintar(lista, &o.hijas, nivel + 1, bus, e, ruta, globo);
            continue;
        }
        let boton = gtk::Button::new();
        boton.set_child(Some(&fila));
        boton.add_css_class("plano");
        boton.add_css_class("menu-opcion");
        boton.set_sensitive(o.activa);
        boton.connect_clicked({
            let (bus, e, ruta, globo, id) = (bus.clone(), e.clone(), ruta.to_string(), globo.clone(), o.id);
            move |_| {
                globo.popdown();
                let (bus, e, ruta) = (bus.clone(), e.clone(), ruta.clone());
                glib::spawn_future_local(async move {
                    let evento = (id, "clicked", 0i32.to_variant(), 0u32).to_variant();
                    let _ = llamar(&bus, &e.servicio, &ruta, MENU, "Event", &evento).await;
                });
            }
        });
        lista.append(&boton);
    }
}
