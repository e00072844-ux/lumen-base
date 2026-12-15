//! Centro de control: ajustes rápidos, volumen, brillo, música y avisos.

use crate::barra::{boton_icono, clase};
use crate::notif::{Aviso, Avisos, tarjeta_aviso};
use crate::panel::{Opciones, Panel};
use crate::sesion::{self, Sesion};
use crate::{Difusor, accesos, redes, sistema};
use gtk::prelude::*;
use gtk::{glib, pango};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

pub struct Centro {
    panel: Panel,
    pila: gtk::Stack,
    media: Media,
    avisos: Rc<Avisos>,
    /// Relee los accesos rápidos que no avisan solos (BIA, batería…);
    /// `true` al abrir el panel (entonces también los lentos).
    repasar: Rc<dyn Fn(bool)>,
}

impl Centro {
    pub fn nuevo(
        app: &gtk::Application,
        sis: &Rc<Difusor<sistema::Sis>>,
        avisos: &Rc<Avisos>,
        sesion: &Rc<Sesion>,
        fondos: &Rc<crate::fondos::Fondos>,
    ) -> Rc<Self> {
        let marco = gtk::Box::new(gtk::Orientation::Vertical, 0);
        marco.add_css_class("tarjeta");
        marco.add_css_class("centro");
        marco.set_size_request(400, -1);
        marco.set_margin_top(58);
        marco.set_margin_end(10);
        marco.set_margin_bottom(24);
        marco.set_margin_start(24);
        // Página principal y subpáginas (Wi-Fi, Bluetooth), una a la vez.
        let pila = gtk::Stack::new();
        pila.set_transition_type(gtk::StackTransitionType::SlideLeftRight);
        pila.set_transition_duration(180);
        pila.set_vhomogeneous(false);
        pila.set_interpolate_size(false);
        marco.append(&pila);
        let tarjeta = gtk::Box::new(gtk::Orientation::Vertical, 14);
        pila.add_named(&tarjeta, Some("principal"));

        let panel = Panel::nuevo(
            app,
            Opciones {
                nombre: "centro",
                halign: gtk::Align::End,
                valign: gtk::Align::Start,
                transicion: gtk::RevealerTransitionType::Crossfade,
                velo: false,
            },
            &marco,
        );

        // Junto a la barra, al lado del botón que lo abre: con la barra
        // arriba/abajo sale en la esquina derecha; con la barra a un lado,
        // pegado a ella y abajo (donde queda el botón en vertical).
        crate::ajustes::oir({
            let (panel, marco) = (panel.clone(), marco.downgrade());
            move |a| {
                let Some(marco) = marco.upgrade() else { return };
                let lado = a.barra_posicion.as_str();
                let (h, v) = match lado {
                    "abajo" => (gtk::Align::End, gtk::Align::End),
                    "izquierda" => (gtk::Align::Start, gtk::Align::End),
                    "derecha" => (gtk::Align::End, gtk::Align::End),
                    _ => (gtk::Align::End, gtk::Align::Start),
                };
                marco.set_margin_top(if lado == "arriba" { 58 } else { 24 });
                marco.set_margin_bottom(match lado {
                    "abajo" => 58,
                    "izquierda" | "derecha" => 10,
                    _ => 24,
                });
                marco.set_margin_start(if lado == "izquierda" { 66 } else { 24 });
                marco.set_margin_end(if lado == "derecha" { 66 } else if lado == "izquierda" { 24 } else { 10 });
                panel.alinear(h, v);
            }
        });

        // ── Cabecera ──
        let cabecera = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let usuario = std::env::var("USER").unwrap_or_else(|_| "usuario".into());
        let inicial = gtk::Label::new(Some(
            &usuario.chars().next().unwrap_or('?').to_uppercase().to_string(),
        ));
        inicial.add_css_class("avatar");
        inicial.set_valign(gtk::Align::Center);
        cabecera.append(&inicial);
        let quien = gtk::Box::new(gtk::Orientation::Vertical, 0);
        quien.set_hexpand(true);
        quien.set_valign(gtk::Align::Center);
        let nombre = gtk::Label::new(Some(&usuario));
        nombre.add_css_class("fuerte");
        nombre.set_halign(gtk::Align::Start);
        let equipo = std::fs::read_to_string("/etc/hostname").unwrap_or_default();
        let bateria = gtk::Label::new(Some(equipo.trim()));
        bateria.add_css_class("tenue");
        bateria.set_halign(gtk::Align::Start);
        quien.append(&nombre);
        quien.append(&bateria);
        cabecera.append(&quien);
        let lapiz = boton_icono("document-edit-symbolic", "Elegir los accesos rápidos");
        lapiz.add_css_class("relleno");
        cabecera.append(&lapiz);
        let rueda = boton_icono("emblem-system-symbolic", "Ajustes");
        rueda.add_css_class("relleno");
        rueda.connect_clicked({
            let panel = panel.clone();
            move |_| {
                panel.cerrar();
                crate::abrir_ajustes();
            }
        });
        cabecera.append(&rueda);
        let cuadro = boton_icono("preferences-desktop-wallpaper-symbolic", "Fondo de pantalla");
        cuadro.add_css_class("relleno");
        cuadro.connect_clicked({
            let (panel, fondos) = (panel.clone(), fondos.clone());
            move |_| {
                panel.cerrar();
                fondos.alternar();
            }
        });
        cabecera.append(&cuadro);
        let candado = boton_icono("system-lock-screen-symbolic", "Bloquear");
        candado.add_css_class("relleno");
        candado.connect_clicked({
            let panel = panel.clone();
            move |_| {
                panel.cerrar();
                sesion::bloquear();
            }
        });
        cabecera.append(&candado);
        let apagar = boton_icono("system-shutdown-symbolic", "Sesión");
        apagar.add_css_class("relleno");
        apagar.connect_clicked({
            let (panel, sesion) = (panel.clone(), sesion.clone());
            move |_| {
                panel.cerrar();
                sesion.alternar();
            }
        });
        cabecera.append(&apagar);
        tarjeta.append(&cabecera);

        // ── Interruptores ──
        // Cada acceso rápido se crea una vez; cuáles salen y en qué orden lo
        // dicen los ajustes (se eligen con el lápiz o en Ajustes). Se colocan
        // de dos en dos y sin huecos: si uno no está disponible, los demás suben.
        let rejilla = gtk::Grid::new();
        rejilla.set_row_spacing(10);
        rejilla.set_column_spacing(10);
        rejilla.set_column_homogeneous(true);
        let teclas: Rc<HashMap<&'static str, Tecla>> = Rc::new(
            accesos::TODAS
                .iter()
                .map(|d| {
                    let flecha = matches!(d.id, "wifi" | "bluetooth" | "captura" | "dns" | "bia");
                    (d.id, Tecla::nueva(d.icono, d.nombre, flecha))
                })
                .collect(),
        );
        let t = |id: &str| teclas[id].clone();
        let colocar: Rc<dyn Fn()> = Rc::new({
            let (rejilla, teclas) = (rejilla.clone(), teclas.clone());
            move || {
                while let Some(hijo) = rejilla.first_child() {
                    rejilla.remove(&hijo);
                }
                let a = crate::ajustes::actual();
                let puestas = accesos::elegidas(&a).into_iter().filter(|id| accesos::falta(id).is_none());
                for (i, id) in puestas.enumerate() {
                    rejilla.attach(&teclas[id].caja, (i % 2) as i32, (i / 2) as i32, 1, 1);
                }
            }
        });
        crate::ajustes::oir({
            let colocar = colocar.clone();
            let lista = RefCell::new(None::<String>);
            move |a| {
                if lista.replace(Some(a.centro_teclas.clone())).as_ref() != Some(&a.centro_teclas) {
                    colocar();
                }
            }
        });
        let (wifi, azul, calma, perfil) = (t("wifi"), t("bluetooth"), t("calma"), t("energia"));
        let (noche, avion, foto, tono) = (t("noche"), t("avion"), t("captura"), t("tono"));
        foto.estado.set_text("Una zona");
        // Sin Wi-Fi (un PC de mesa, una VM), el botón es solo «Red»: dice si
        // hay cable y abre Ajustes → Red.
        let sin_wifi = !sistema::hay_wifi();
        if sin_wifi {
            wifi.titulo.set_text("Red");
            wifi.flecha.set_visible(false);
        }
        // Tono de la pantalla: cada clic pasa al siguiente (Neutro → Frío → Cálido).
        tono.boton.set_tooltip_text(Some("Neutro → Frío → Cálido"));
        tono.boton.connect_clicked(|_| crate::vista::siguiente_tono());
        crate::ajustes::oir({
            let tono = tono.clone();
            move |a| tono.fijar(a.tono != "neutro", crate::vista::nombre_tono(&a.tono))
        });
        foto.boton.connect_clicked({
            let panel = panel.clone();
            move |_| {
                panel.cerrar();
                crate::captura::capturar("zona", 0);
            }
        });
        tarjeta.append(&rejilla);

        // Micrófono: su estado llega con el resto del sistema (más abajo).
        let micro = t("micro");
        micro.boton.connect_clicked(|_| sistema::micro_mudo());

        // Mantener despierta: sin apagar pantalla, bloquear ni suspender por
        // inactividad hasta quitarla (o reiniciar la sesión).
        let despierta = t("despierta");
        let pintar_despierta = {
            let despierta = despierta.clone();
            move || {
                let si = crate::reposo::despierta();
                despierta.fijar(si, if si { "Encendida" } else { "Apagada" });
            }
        };
        pintar_despierta();
        despierta.boton.connect_clicked({
            let pintar = pintar_despierta.clone();
            move |_| {
                crate::reposo::poner_despierta(!crate::reposo::despierta());
                pintar();
            }
        });

        // Grabar toda la pantalla. Al empezar se cierra el panel y se espera a
        // que se vaya, para que no salga en el vídeo.
        let grabar = t("grabar");
        let grabando = Rc::new(Cell::new(false));
        crate::captura::oir({
            let (grabar, grabando) = (grabar.clone(), grabando.clone());
            move |e| {
                grabando.set(e.is_some());
                match e {
                    Some(s) => grabar.fijar(true, &format!("Grabando · {}", crate::captura::tiempo(*s))),
                    None => grabar.fijar(false, "Toda la pantalla"),
                }
            }
        });
        grabar.boton.connect_clicked({
            let panel = panel.clone();
            move |_| {
                if grabando.get() {
                    crate::captura::alternar_grabacion(false);
                    return;
                }
                panel.cerrar();
                glib::timeout_add_local_once(Duration::from_millis(350), || {
                    crate::captura::alternar_grabacion(false);
                });
            }
        });

        // Modo oscuro o claro.
        let oscuro = t("oscuro");
        oscuro.boton.connect_clicked(|_| {
            crate::ajustes::modificar(|a| a.modo = if a.modo == "oscuro" { "claro" } else { "oscuro" }.into());
        });
        crate::ajustes::oir({
            let oscuro = oscuro.clone();
            move |a| {
                let si = a.modo == "oscuro";
                oscuro.fijar(si, if si { "Encendido" } else { "Apagado" });
            }
        });

        // Proteger la batería (límite de carga de UPower). Se lee al abrir el
        // panel, y solo si está en él: preguntar a UPower no es gratis.
        let carga = t("carga");
        let pintar_carga = {
            let carga = carga.clone();
            move || {
                if carga.caja.parent().is_none() {
                    return;
                }
                let carga = carga.clone();
                sistema::en_hilo(sistema::limite_carga, move |r| {
                    if let Some((_, activo, fin)) = r {
                        let texto = if activo { format!("Hasta el {fin} %") } else { "Carga completa".into() };
                        carga.fijar(activo, &texto);
                    }
                });
            }
        };
        // Recién añadida (o al arrancar, si ya estaba): leerla una vez.
        crate::ajustes::oir({
            let (pintar, tenia) = (pintar_carga.clone(), Cell::new(false));
            move |a| {
                let tiene = accesos::elegidas(a).contains(&"carga");
                if tiene && !tenia.replace(tiene) {
                    pintar();
                }
                tenia.set(tiene);
            }
        });
        carga.boton.connect_clicked({
            let pintar = pintar_carga.clone();
            move |_| {
                let pintar = pintar.clone();
                sistema::en_hilo(sistema::limite_carga, move |r| {
                    let Some((ruta, activo, _)) = r else { return };
                    sistema::poner_limite_carga(&ruta, !activo, move |hecho| {
                        if let Err(e) = hecho {
                            eprintln!("lumen: límite de carga: {e}");
                        }
                        pintar();
                    });
                });
            }
        });

        let repasar: Rc<dyn Fn(bool)> = Rc::new(move |al_abrir| {
            pintar_despierta();
            if al_abrir {
                pintar_carga();
            }
        });
        tarjeta.append(&rejilla);

        // El lápiz: elegir cuáles salen y en qué orden, aquí mismo.
        {
            let editor = accesos::editor(|lista| crate::ajustes::modificar(|a| a.centro_teclas = lista));
            let caja = gtk::Box::new(gtk::Orientation::Vertical, 10);
            let cabecera = gtk::Box::new(gtk::Orientation::Horizontal, 8);
            let atras = boton_icono("go-previous-symbolic", "Volver");
            atras.add_css_class("relleno");
            atras.connect_clicked({
                let pila = pila.clone();
                move |_| pila.set_visible_child_name("principal")
            });
            cabecera.append(&atras);
            let rotulo = gtk::Label::new(Some("Accesos rápidos"));
            rotulo.add_css_class("subtitulo");
            rotulo.set_hexpand(true);
            rotulo.set_halign(gtk::Align::Start);
            cabecera.append(&rotulo);
            caja.append(&cabecera);
            let rollo = gtk::ScrolledWindow::builder()
                .hscrollbar_policy(gtk::PolicyType::Never)
                .propagate_natural_height(true)
                .max_content_height(620)
                .child(&editor.caja)
                .build();
            caja.append(&rollo);
            pila.add_named(&caja, Some("editar"));
            lapiz.connect_clicked({
                let (pila, cargar) = (pila.clone(), editor.cargar.clone());
                move |_| {
                    cargar();
                    pila.set_visible_child_name("editar");
                }
            });
        }

        // Luz nocturna: encendida siempre, o apagada. El horario se elige en Ajustes.
        noche.boton.connect_clicked(|_| {
            crate::ajustes::modificar(|a| {
                a.vista_modo = if a.vista_modo == "apagado" { "siempre" } else { "apagado" }.into();
            });
        });
        crate::ajustes::oir({
            let noche = noche.clone();
            move |a| {
                let estado = match a.vista_modo.as_str() {
                    "siempre" => "Encendida",
                    "horario" => "Con horario",
                    _ => "Apagada",
                };
                noche.fijar(a.vista_modo != "apagado", estado);
            }
        });
        avion.boton.connect_clicked(|_| {
            let activar = !sistema::modo_avion();
            sistema::poner_modo_avion(activar);
        });

        // La flecha de Wi-Fi y Bluetooth abre su lista.
        let volver = {
            let pila = pila.clone();
            move || pila.set_visible_child_name("principal")
        };
        let paginas = [
            ("wifi", &wifi, redes::wifi(volver.clone())),
            ("bluetooth", &azul, redes::bluetooth(volver.clone())),
            ("captura", &foto, crate::captura::pagina(volver, {
                let panel = panel.clone();
                move || panel.cerrar()
            })),
        ];
        for (nombre, tecla, pagina) in paginas {
            pila.add_named(&pagina.caja, Some(nombre));
            tecla.flecha.connect_clicked({
                let pila = pila.clone();
                move |_| {
                    (pagina.cargar)();
                    pila.set_visible_child_name(nombre);
                }
            });
        }

        // El último estado conocido, para saber a qué cambiar al pulsar.
        let ultimo: Rc<RefCell<sistema::Sis>> = Rc::default();
        wifi.boton.connect_clicked({
            let u = ultimo.clone();
            move |_| {
                if sin_wifi {
                    crate::abrir_modo(&["ajustes", "red"]);
                } else {
                    sistema::wifi(!u.borrow().wifi_activo)
                }
            }
        });
        azul.boton.connect_clicked({
            let u = ultimo.clone();
            move |_| sistema::bluetooth(!u.borrow().bluetooth)
        });
        perfil.boton.connect_clicked({
            let u = ultimo.clone();
            move |_| {
                sistema::perfil(match u.borrow().perfil.as_str() {
                    "power-saver" => "balanced",
                    "balanced" => "performance",
                    _ => "power-saver",
                })
            }
        });
        calma.boton.connect_clicked({
            let avisos = avisos.clone();
            move |_| avisos.alternar_silencio()
        });
        calma.fijar(avisos.callado(), "Apagado");
        avisos.silencio.oir({
            let calma = calma.clone();
            move |callado| calma.fijar(*callado, if *callado { "Encendido" } else { "Apagado" })
        });

        // ── Deslizadores ──
        let volumen = Deslizador::nuevo("audio-volume-high-symbolic", sistema::volumen);
        volumen.boton.connect_clicked(|_| sistema::volumen_mudo());
        volumen.boton.set_tooltip_text(Some("Silenciar"));
        // Si el sonido sale por unos audífonos Bluetooth, se ve al final de la barra.
        let por_bt = gtk::Image::from_icon_name("bluetooth-active-symbolic");
        por_bt.add_css_class("salida-bt");
        por_bt.set_visible(false);
        volumen.caja.append(&por_bt);
        tarjeta.append(&volumen.caja);
        let brillo = Deslizador::nuevo("display-brightness-symbolic", sistema::brillo);
        brillo.boton.set_can_target(false);
        brillo.caja.set_visible(sistema::hay_brillo());
        tarjeta.append(&brillo.caja);

        sis.oir({
            let ultimo = ultimo.clone();
            move |s| {
                *ultimo.borrow_mut() = s.clone();
                let conectada = !matches!(s.red, sistema::Red::Nada);
                wifi.icono.set_icon_name(Some(match s.red {
                    sistema::Red::Nada if sin_wifi => "network-wired-disconnected-symbolic",
                    _ => sistema::icono_red(&s.red, s.wifi_activo),
                }));
                let red = match &s.red {
                    sistema::Red::Wifi { nombre, .. } => nombre.as_str(),
                    sistema::Red::Cable => "Cable",
                    sistema::Red::Nada if s.wifi_activo || sin_wifi => "Sin conexión",
                    sistema::Red::Nada => "Apagado",
                };
                wifi.fijar(if sin_wifi { conectada } else { s.wifi_activo }, red);
                azul.icono.set_icon_name(Some(if s.bluetooth {
                    "bluetooth-active-symbolic"
                } else {
                    "bluetooth-disabled-symbolic"
                }));
                // Como el Wi-Fi con su red: si hay algo conectado, se dice qué.
                let estado = match s.bt_conectados.as_slice() {
                    _ if !s.bluetooth => "Apagado".to_string(),
                    [] => "Encendido".to_string(),
                    [uno] => uno.clone(),
                    varios => format!("{} conectados", varios.len()),
                };
                azul.fijar(s.bluetooth, &estado);
                azul.boton.set_tooltip_text(
                    (!s.bt_conectados.is_empty())
                        .then(|| format!("Conectado: {}", s.bt_conectados.join(", ")))
                        .as_deref(),
                );
                let (icono, texto) = match s.perfil.as_str() {
                    "power-saver" => ("power-profile-power-saver-symbolic", "Ahorro"),
                    "performance" => ("power-profile-performance-symbolic", "Rendimiento"),
                    _ => ("power-profile-balanced-symbolic", "Equilibrado"),
                };
                perfil.icono.set_icon_name(Some(icono));
                perfil.fijar(s.perfil != "balanced" && !s.perfil.is_empty(), texto);
                perfil.boton.set_sensitive(!s.perfil.is_empty());

                volumen.icono.set_icon_name(Some(sistema::icono_volumen(s)));
                volumen.fijar(s.vol);
                por_bt.set_visible(s.salida_bt.is_some());
                por_bt.set_tooltip_text(
                    s.salida_bt.as_ref().map(|n| format!("El sonido sale por {n}")).as_deref(),
                );
                brillo.fijar(s.brillo);
                match s.micro {
                    Some(mudo) => {
                        micro.icono.set_icon_name(Some(if mudo {
                            "microphone-sensitivity-muted-symbolic"
                        } else {
                            "audio-input-microphone-symbolic"
                        }));
                        micro.fijar(!mudo, if mudo { "Silenciado" } else { "Activo" });
                    }
                    None => micro.fijar(false, "No hay micrófono"),
                }
                micro.boton.set_sensitive(s.micro.is_some());
                let en_avion = sistema::modo_avion();
                avion.fijar(en_avion, if en_avion { "Encendido" } else { "Apagado" });
                if let Some((pct, enchufada)) = s.bateria {
                    let estado = if enchufada { "cargando" } else { "batería" };
                    bateria.set_text(&format!("{} · {pct} % {estado}", equipo.trim()));
                }
            }
        });

        // ── Música ──
        let media = Media::nuevo();
        tarjeta.append(&media.caja);

        // ── Avisos ──
        let titulo = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let rotulo = gtk::Label::new(Some("Avisos"));
        rotulo.add_css_class("fuerte");
        rotulo.set_hexpand(true);
        rotulo.set_halign(gtk::Align::Start);
        titulo.append(&rotulo);
        let limpiar = gtk::Button::with_label("Limpiar");
        limpiar.add_css_class("plano");
        limpiar.add_css_class("pastilla");
        limpiar.connect_clicked({
            let avisos = avisos.clone();
            move |_| avisos.limpiar()
        });
        titulo.append(&limpiar);
        tarjeta.append(&titulo);

        let lista = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(300)
            .child(&lista)
            .build();
        tarjeta.append(&rollo);
        let pintar = {
            let avisos = Rc::downgrade(avisos);
            move |todos: &Vec<Aviso>| {
                while let Some(hijo) = lista.first_child() {
                    lista.remove(&hijo);
                }
                limpiar.set_visible(!todos.is_empty());
                if todos.is_empty() {
                    let vacio = gtk::Label::new(Some("Sin avisos"));
                    vacio.add_css_class("tenue");
                    vacio.add_css_class("vacio");
                    lista.append(&vacio);
                }
                for aviso in todos {
                    let fila = tarjeta_aviso(aviso, false);
                    fila.add_css_class("aviso-fila");
                    let quitar = gtk::Button::from_icon_name("window-close-symbolic");
                    quitar.add_css_class("plano");
                    quitar.add_css_class("redondo");
                    quitar.add_css_class("mini");
                    quitar.set_valign(gtk::Align::Start);
                    let (avisos, id) = (avisos.clone(), aviso.id);
                    quitar.connect_clicked(move |_| {
                        if let Some(avisos) = avisos.upgrade() {
                            avisos.quitar(id);
                        }
                    });
                    fila.append(&quitar);
                    lista.append(&fila);
                }
            }
        };
        pintar(&Vec::new());
        avisos.historial.oir(pintar);

        let yo = Rc::new(Self {
            panel,
            pila,
            media,
            avisos: avisos.clone(),
            repasar,
        });
        // La música solo se consulta mientras el panel está a la vista.
        glib::timeout_add_seconds_local(2, {
            let yo = Rc::downgrade(&yo);
            move || {
                let Some(yo) = yo.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if yo.panel.visible() {
                    yo.media.leer();
                    (yo.repasar)(false);
                }
                glib::ControlFlow::Continue
            }
        });
        yo
    }

    pub fn visible(&self) -> bool {
        self.panel.visible()
    }

    pub fn alternar(&self) {
        if !self.panel.visible() {
            self.pila.set_visible_child_name("principal");
            self.media.leer();
            (self.repasar)(true);
            sistema::refrescar();
            // El panel ya enseña los avisos: los globos sobran.
            self.avisos.recoger();
        }
        self.panel.alternar();
    }
}

// ── Piezas ─────────────────────────────────────────────────────────────────

/// Interruptor grande con icono, nombre y estado; opcionalmente con una
/// flecha a la derecha que abre más opciones.
#[derive(Clone)]
struct Tecla {
    caja: gtk::Box,
    boton: gtk::Button,
    flecha: gtk::Button,
    icono: gtk::Image,
    titulo: gtk::Label,
    estado: gtk::Label,
}

impl Tecla {
    fn nueva(icono: &str, nombre: &str, con_flecha: bool) -> Self {
        let caja = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        caja.add_css_class("tecla");
        let boton = gtk::Button::new();
        boton.add_css_class("tecla-principal");
        boton.set_hexpand(true);
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        let icono = gtk::Image::from_icon_name(icono);
        fila.append(&icono);
        let textos = gtk::Box::new(gtk::Orientation::Vertical, 0);
        textos.set_valign(gtk::Align::Center);
        let titulo = gtk::Label::new(Some(nombre));
        titulo.add_css_class("fuerte");
        titulo.set_halign(gtk::Align::Start);
        let estado = gtk::Label::new(None);
        estado.add_css_class("tecla-estado");
        estado.set_halign(gtk::Align::Start);
        estado.set_ellipsize(pango::EllipsizeMode::End);
        estado.set_max_width_chars(if con_flecha { 13 } else { 15 });
        textos.append(&titulo);
        textos.append(&estado);
        fila.append(&textos);
        boton.set_child(Some(&fila));
        caja.append(&boton);

        let flecha = gtk::Button::from_icon_name("go-next-symbolic");
        flecha.add_css_class("tecla-flecha");
        flecha.set_tooltip_text(Some("Ver lista"));
        flecha.set_visible(con_flecha);
        caja.append(&flecha);
        Self {
            caja,
            boton,
            flecha,
            icono,
            titulo,
            estado,
        }
    }

    fn fijar(&self, encendida: bool, estado: &str) {
        clase(&self.caja, "encendida", encendida);
        self.estado.set_text(estado);
    }
}

/// Barra de 0 a 100 con su icono.
pub struct Deslizador {
    pub caja: gtk::Box,
    pub boton: gtk::Button,
    pub icono: gtk::Image,
    escala: gtk::Scale,
    /// Evita que pintar el valor leído vuelva a enviarlo como cambio.
    pintando: Rc<Cell<bool>>,
    tocado: Rc<Cell<Option<Instant>>>,
}

impl Deslizador {
    pub fn nuevo(icono: &str, al_cambiar: impl Fn(u32) + 'static) -> Self {
        let caja = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        caja.add_css_class("deslizador");
        let boton = gtk::Button::new();
        boton.add_css_class("plano");
        boton.add_css_class("redondo");
        let icono = gtk::Image::from_icon_name(icono);
        boton.set_child(Some(&icono));
        let escala = gtk::Scale::with_range(gtk::Orientation::Horizontal, 0.0, 100.0, 1.0);
        escala.set_hexpand(true);
        caja.append(&boton);
        caja.append(&escala);

        let pintando = Rc::new(Cell::new(false));
        let tocado = Rc::new(Cell::new(None));
        escala.connect_value_changed({
            let (pintando, tocado) = (pintando.clone(), tocado.clone());
            move |e| {
                if !pintando.get() {
                    tocado.set(Some(Instant::now()));
                    al_cambiar(e.value().round() as u32);
                }
            }
        });
        Self {
            caja,
            boton,
            icono,
            escala,
            pintando,
            tocado,
        }
    }

    pub fn fijar(&self, pct: u32) {
        // Mientras se arrastra, las lecturas llegan atrasadas: se ignoran.
        if self
            .tocado
            .get()
            .is_some_and(|t| t.elapsed() < Duration::from_millis(700))
        {
            return;
        }
        self.pintando.set(true);
        self.escala.set_value(pct as f64);
        self.pintando.set(false);
    }
}

/// Tarjeta del reproductor activo (MPRIS, vía playerctl).
struct Media {
    caja: gtk::Box,
    titulo: gtk::Label,
    artista: gtk::Label,
    pausa: gtk::Button,
}

impl Media {
    fn nuevo() -> Self {
        let caja = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        caja.add_css_class("media");
        caja.set_visible(false);
        let nota = gtk::Image::from_icon_name("folder-music-symbolic");
        nota.add_css_class("media-icono");
        caja.append(&nota);
        let textos = gtk::Box::new(gtk::Orientation::Vertical, 0);
        textos.set_hexpand(true);
        textos.set_valign(gtk::Align::Center);
        textos.set_margin_start(6);
        let titulo = gtk::Label::new(None);
        titulo.add_css_class("fuerte");
        let artista = gtk::Label::new(None);
        artista.add_css_class("tenue");
        for t in [&titulo, &artista] {
            t.set_halign(gtk::Align::Start);
            t.set_ellipsize(pango::EllipsizeMode::End);
            t.set_max_width_chars(22);
            textos.append(t);
        }
        caja.append(&textos);

        let anterior = boton_icono("media-skip-backward-symbolic", "Anterior");
        let pausa = boton_icono("media-playback-start-symbolic", "Reproducir o pausar");
        let siguiente = boton_icono("media-skip-forward-symbolic", "Siguiente");
        anterior.connect_clicked(|_| sistema::media("previous"));
        pausa.connect_clicked(|_| sistema::media("play-pause"));
        siguiente.connect_clicked(|_| sistema::media("next"));
        caja.append(&anterior);
        caja.append(&pausa);
        caja.append(&siguiente);
        Self {
            caja,
            titulo,
            artista,
            pausa,
        }
    }

    fn leer(&self) {
        // playerctl tarda unos milisegundos: se consulta fuera del hilo de la interfaz.
        let (tx, rx) = async_channel::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send_blocking(sistema::media_actual());
        });
        let (caja, titulo, artista, pausa) = (
            self.caja.clone(),
            self.titulo.clone(),
            self.artista.clone(),
            self.pausa.clone(),
        );
        glib::spawn_future_local(async move {
            let Ok(dato) = rx.recv().await else { return };
            caja.set_visible(dato.is_some());
            if let Some((t, a, sonando)) = dato {
                titulo.set_text(&t);
                artista.set_text(&a);
                artista.set_visible(!a.is_empty());
                pausa.set_icon_name(if sonando {
                    "media-playback-pause-symbolic"
                } else {
                    "media-playback-start-symbolic"
                });
            }
        });
    }
}
