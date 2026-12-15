//! Bluetooth por D-Bus (BlueZ): lista de dispositivos, búsqueda, emparejado
//! y el «agente» que BlueZ consulta cuando hay que confirmar un código.

use gtk::prelude::*;
use gtk::{gio, glib};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

const BLUEZ: &str = "org.bluez";
const DISPOSITIVO: &str = "org.bluez.Device1";
const ADAPTADOR: &str = "org.bluez.Adapter1";
const PROPIEDADES: &str = "org.freedesktop.DBus.Properties";
const RUTA_AGENTE: &str = "/dev/lumen/Agente";
const RECHAZADO: &str = "org.bluez.Error.Rejected";
const AGENTE_XML: &str = r#"<node><interface name="org.bluez.Agent1">
<method name="Release"/>
<method name="RequestPinCode"><arg type="o" direction="in"/><arg type="s" direction="out"/></method>
<method name="DisplayPinCode"><arg type="o" direction="in"/><arg type="s" direction="in"/></method>
<method name="RequestPasskey"><arg type="o" direction="in"/><arg type="u" direction="out"/></method>
<method name="DisplayPasskey">
  <arg type="o" direction="in"/><arg type="u" direction="in"/><arg type="q" direction="in"/>
</method>
<method name="RequestConfirmation"><arg type="o" direction="in"/><arg type="u" direction="in"/></method>
<method name="RequestAuthorization"><arg type="o" direction="in"/></method>
<method name="AuthorizeService"><arg type="o" direction="in"/><arg type="s" direction="in"/></method>
<method name="Cancel"/>
</interface></node>"#;

type Objetos = Vec<(String, HashMap<String, HashMap<String, glib::Variant>>)>;

/// Respuesta de GetManagedObjects → (ruta, interfaz → propiedades).
fn desglosar(resp: &glib::Variant) -> Objetos {
    if resp.n_children() != 1 {
        return Vec::new();
    }
    let mapa = resp.child_value(0);
    (0..mapa.n_children())
        .filter_map(|i| {
            let entrada = mapa.child_value(i);
            let ruta = entrada.child_value(0).str()?.to_string();
            Some((ruta, entrada.child_value(1).get()?))
        })
        .collect()
}

/// Nombres de los aparatos conectados ahora mismo. Espera la respuesta (como
/// mucho 2 s): es para el hilo que vigila el equipo, no para la interfaz.
/// No despierta a bluetoothd si no está en marcha.
pub fn conectados() -> Vec<String> {
    static BUS: OnceLock<Option<gio::DBusConnection>> = OnceLock::new();
    let Some(bus) = BUS.get_or_init(|| gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok())
    else {
        return Vec::new();
    };
    let Ok(resp) = bus.call_sync(
        Some(BLUEZ),
        "/",
        "org.freedesktop.DBus.ObjectManager",
        "GetManagedObjects",
        None,
        None,
        gio::DBusCallFlags::NO_AUTO_START,
        2000,
        gio::Cancellable::NONE,
    ) else {
        return Vec::new();
    };
    let mut nombres: Vec<String> = desglosar(&resp)
        .into_iter()
        .filter_map(|(_, interfaces)| {
            let p = interfaces.get(DISPOSITIVO)?;
            if !p.get("Connected").and_then(|v| v.get::<bool>()).unwrap_or(false) {
                return None;
            }
            let texto = |clave: &str| p.get(clave).and_then(|v| v.str().map(str::to_string));
            texto("Name").or_else(|| texto("Alias"))
        })
        .collect();
    nombres.sort();
    nombres
}

/// Llama a `f` en cuanto un aparato se conecta o se desconecta (sin esperar
/// a la siguiente vuelta del vigilante). Dura toda la sesión.
pub fn al_cambiar_conexion(f: impl Fn() + 'static) {
    thread_local! {
        static VIGIA: RefCell<Option<(gio::DBusConnection, gio::SignalSubscription)>> = const { RefCell::new(None) };
    }
    let Ok(bus) = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) else {
        return;
    };
    let vigia = bus.subscribe_to_signal(
        Some(BLUEZ),
        Some(PROPIEDADES),
        Some("PropertiesChanged"),
        None,
        Some(DISPOSITIVO),
        gio::DBusSignalFlags::NONE,
        move |senal| {
            // (interfaz, cambiadas a{sv}, invalidadas as)
            let cambiadas = senal.parameters.child_value(1);
            if glib::VariantDict::new(Some(&cambiadas)).contains("Connected") {
                f();
            }
        },
    );
    VIGIA.with(|v| *v.borrow_mut() = Some((bus, vigia)));
}

#[derive(Clone, Debug, PartialEq)]
pub struct Aparato {
    /// Ruta del objeto en BlueZ (/org/bluez/hci0/dev_AA_BB_…).
    pub ruta: String,
    pub nombre: String,
    pub icono: String,
    pub emparejado: bool,
    pub conectado: bool,
}

/// Lo que BlueZ quiere que la persona vea o decida durante un emparejado.
#[derive(Clone, Debug)]
pub struct Pregunta {
    pub texto: String,
    /// `true`: hay que contestar sí o no. `false`: solo es un código que mostrar.
    pub decidir: bool,
}

pub struct Bluez {
    bus: gio::DBusConnection,
    /// La consulta de BlueZ que espera respuesta.
    pendiente: RefCell<Option<gio::DBusMethodInvocation>>,
    /// Quien pinta las preguntas (la página de Bluetooth).
    al_preguntar: RefCell<Option<Box<dyn Fn(Option<Pregunta>)>>>,
}

impl Bluez {
    /// `None` si no hay bus del sistema (sin él no hay BlueZ).
    pub fn nuevo() -> Option<Rc<Self>> {
        let bus = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE).ok()?;
        let yo = Rc::new(Self {
            bus,
            pendiente: RefCell::default(),
            al_preguntar: RefCell::default(),
        });
        yo.registrar_agente();
        Some(yo)
    }

    pub fn oir_preguntas(&self, f: impl Fn(Option<Pregunta>) + 'static) {
        *self.al_preguntar.borrow_mut() = Some(Box::new(f));
    }

    fn preguntar(&self, p: Option<Pregunta>) {
        if let Some(f) = self.al_preguntar.borrow().as_ref() {
            f(p);
        }
    }

    /// Contesta a la confirmación pendiente (los botones Sí / No).
    pub fn responder(&self, si: bool) {
        if let Some(consulta) = self.pendiente.borrow_mut().take() {
            if si {
                consulta.return_value(None);
            } else {
                consulta.return_dbus_error(RECHAZADO, "Rechazado");
            }
        }
        self.preguntar(None);
    }

    fn registrar_agente(self: &Rc<Self>) {
        let nodo = gio::DBusNodeInfo::for_xml(AGENTE_XML).expect("XML del agente");
        let interfaz = nodo.lookup_interface("org.bluez.Agent1").expect("interfaz del agente");
        let debil = Rc::downgrade(self);
        let registro = self
            .bus
            .register_object(RUTA_AGENTE, &interfaz)
            .method_call(move |_, _, _, _, metodo, datos, consulta| {
                let Some(yo) = debil.upgrade() else {
                    consulta.return_dbus_error(RECHAZADO, "Sin interfaz");
                    return;
                };
                // Si quedaba otra consulta sin contestar, se da por rechazada.
                let nueva_decision = |texto: String| {
                    if let Some(vieja) = yo.pendiente.borrow_mut().replace(consulta.clone()) {
                        vieja.return_dbus_error(RECHAZADO, "Sustituida");
                    }
                    yo.preguntar(Some(Pregunta { texto, decidir: true }));
                };
                match metodo {
                    "RequestConfirmation" => {
                        let codigo = datos.child_value(1).get::<u32>().unwrap_or(0);
                        nueva_decision(format!("¿Aparece el código {codigo:06} en el otro dispositivo?"));
                    }
                    "RequestAuthorization" => {
                        nueva_decision("¿Permitir que este dispositivo se empareje?".into());
                    }
                    "DisplayPasskey" => {
                        let codigo = datos.child_value(1).get::<u32>().unwrap_or(0);
                        yo.preguntar(Some(Pregunta {
                            texto: format!("Escribe {codigo:06} en el dispositivo y pulsa Intro."),
                            decidir: false,
                        }));
                        consulta.return_value(None);
                    }
                    "DisplayPinCode" => {
                        let codigo = datos.child_value(1).str().unwrap_or("").to_string();
                        yo.preguntar(Some(Pregunta {
                            texto: format!("Escribe {codigo} en el dispositivo y pulsa Intro."),
                            decidir: false,
                        }));
                        consulta.return_value(None);
                    }
                    // Dispositivos antiguos que piden inventar un PIN: no se admiten aquí.
                    "RequestPinCode" | "RequestPasskey" => {
                        consulta.return_dbus_error(RECHAZADO, "Este dispositivo pide un PIN");
                    }
                    "Cancel" => {
                        if let Some(vieja) = yo.pendiente.borrow_mut().take() {
                            vieja.return_dbus_error("org.bluez.Error.Canceled", "Cancelado");
                        }
                        yo.preguntar(None);
                        consulta.return_value(None);
                    }
                    // AuthorizeService (un dispositivo ya emparejado usa un servicio) y Release.
                    _ => consulta.return_value(None),
                }
            })
            .build();
        if let Err(e) = registro {
            eprintln!("lumen: agente bluetooth: {e}");
            return;
        }
        let yo = self.clone();
        glib::spawn_future_local(async move {
            let ruta = glib::variant::ObjectPath::try_from(RUTA_AGENTE).expect("ruta del agente");
            let alta = (ruta.clone(), "DisplayYesNo").to_variant();
            // Sin bluetoothd estas llamadas fallan sin más: no hay nada que emparejar.
            if yo.llamar("/org/bluez", "org.bluez.AgentManager1", "RegisterAgent", Some(&alta), 5).await.is_ok() {
                let _ = yo
                    .llamar("/org/bluez", "org.bluez.AgentManager1", "RequestDefaultAgent", Some(&(ruta,).to_variant()), 5)
                    .await;
            }
        });
    }

    async fn llamar(
        &self,
        ruta: &str,
        interfaz: &str,
        metodo: &str,
        datos: Option<&glib::Variant>,
        segundos: i32,
    ) -> Result<glib::Variant, String> {
        self.bus
            .call_future(Some(BLUEZ), ruta, interfaz, metodo, datos, None, gio::DBusCallFlags::NONE, segundos * 1000)
            .await
            .map_err(|e| {
                // "GDBus.Error:org.bluez.Error.Failed: mensaje" → "mensaje"
                let texto = e.message().to_string();
                texto.rsplit_once(": ").map_or(texto.clone(), |(_, m)| m.to_string())
            })
    }

    /// Todos los objetos de BlueZ: (ruta, interfaz → propiedades).
    async fn objetos(&self) -> Objetos {
        let Ok(resp) = self
            .llamar("/", "org.freedesktop.DBus.ObjectManager", "GetManagedObjects", None, 5)
            .await
        else {
            return Vec::new();
        };
        desglosar(&resp)
    }

    async fn adaptador(&self) -> Option<String> {
        self.objetos()
            .await
            .into_iter()
            .find(|(_, i)| i.contains_key(ADAPTADOR))
            .map(|(ruta, _)| ruta)
    }

    /// Emparejados primero (los conectados arriba) y luego los que están a la vista.
    pub async fn aparatos(&self) -> Vec<Aparato> {
        let mut lista: Vec<Aparato> = self
            .objetos()
            .await
            .into_iter()
            .filter_map(|(ruta, interfaces)| {
                let p = interfaces.get(DISPOSITIVO)?;
                let texto = |clave: &str| p.get(clave).and_then(|v| v.str().map(str::to_string));
                let cierto = |clave: &str| p.get(clave).and_then(|v| v.get::<bool>()).unwrap_or(false);
                let emparejado = cierto("Paired");
                // Sin emparejar y sin nombre es ruido (direcciones sueltas que pasan cerca).
                let nombre = match texto("Name") {
                    Some(n) => n,
                    None if emparejado => texto("Alias")?,
                    None => return None,
                };
                Some(Aparato {
                    ruta,
                    nombre,
                    icono: texto("Icon").unwrap_or_default(),
                    emparejado,
                    conectado: cierto("Connected"),
                })
            })
            .collect();
        lista.sort_by_key(|a| (!a.emparejado, !a.conectado, a.nombre.to_lowercase()));
        lista
    }

    pub async fn buscar(&self, activo: bool) -> Result<(), String> {
        let adaptador = self.adaptador().await.ok_or("No hay adaptador Bluetooth")?;
        let metodo = if activo { "StartDiscovery" } else { "StopDiscovery" };
        self.llamar(&adaptador, ADAPTADOR, metodo, None, 5).await.map(|_| ())
    }

    /// Empareja, marca como de confianza y conecta.
    pub async fn emparejar(&self, ruta: &str) -> Result<(), String> {
        self.llamar(ruta, DISPOSITIVO, "Pair", None, 60).await?;
        let confiar = (DISPOSITIVO, "Trusted", true.to_variant()).to_variant();
        let _ = self.llamar(ruta, PROPIEDADES, "Set", Some(&confiar), 5).await;
        // Hay dispositivos que no aceptan conexión directa (p. ej. algunos móviles): no es un fallo.
        let _ = self.llamar(ruta, DISPOSITIVO, "Connect", None, 20).await;
        Ok(())
    }

    pub async fn conectar(&self, ruta: &str, conectar: bool) -> Result<(), String> {
        let metodo = if conectar { "Connect" } else { "Disconnect" };
        self.llamar(ruta, DISPOSITIVO, metodo, None, 20).await.map(|_| ())
    }

    pub async fn olvidar(&self, ruta: &str) -> Result<(), String> {
        let adaptador = self.adaptador().await.ok_or("No hay adaptador Bluetooth")?;
        let objeto = glib::variant::ObjectPath::try_from(ruta).map_err(|_| "Ruta no válida".to_string())?;
        self.llamar(&adaptador, ADAPTADOR, "RemoveDevice", Some(&(objeto,).to_variant()), 10)
            .await
            .map(|_| ())
    }
}
