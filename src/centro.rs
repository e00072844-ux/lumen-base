//! Centro de control: ajustes rápidos, volumen, brillo, música y avisos.

use crate::barra::{boton_icono, clase};
use crate::notif::{Aviso, Avisos, tarjeta_aviso};
use crate::panel::{Opciones, Panel};
use crate::sesion::{self, Sesion};
use crate::{Difusor, redes, sistema};
use gtk::prelude::*;
use gtk::{glib, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

pub struct Centro {
    panel: Panel,
    pila: gtk::Stack,
    media: Media,
    avisos: Rc<Avisos>,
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
        let rejilla = gtk::Grid::new();
        rejilla.set_row_spacing(10);
        rejilla.set_column_spacing(10);
        rejilla.set_column_homogeneous(true);
        let wifi = Tecla::nueva("network-wireless-signal-excellent-symbolic", "Wi-Fi", true);
        let azul = Tecla::nueva("bluetooth-active-symbolic", "Bluetooth", true);
        let calma = Tecla::nueva("notifications-disabled-symbolic", "No molestar", false);
        let perfil = Tecla::nueva("power-profile-balanced-symbolic", "Energía", false);
        rejilla.attach(&wifi.caja, 0, 0, 1, 1);
        rejilla.attach(&azul.caja, 1, 0, 1, 1);
        rejilla.attach(&calma.caja, 0, 1, 1, 1);
        rejilla.attach(&perfil.caja, 1, 1, 1, 1);
        let noche = Tecla::nueva("night-light-symbolic", "Luz nocturna", false);
        let avion = Tecla::nueva("airplane-mode-symbolic", "Modo avión", false);
        rejilla.attach(&noche.caja, 0, 2, 1, 1);
        rejilla.attach(&avion.caja, 1, 2, 1, 1);
        let foto = Tecla::nueva("camera-photo-symbolic", "Captura", true);
        foto.estado.set_text("Una zona");
        rejilla.attach(&foto.caja, 0, 3, 1, 1);
        // Tono de la pantalla: cada clic pasa al siguiente (Neutro → Frío → Cálido).
        let tono = Tecla::nueva("display-brightness-symbolic", "Tono", false);
        tono.boton.set_tooltip_text(Some("Neutro → Frío → Cálido"));
        rejilla.attach(&tono.caja, 0, 4, 1, 1);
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
            move |_| sistema::wifi(!u.borrow().wifi_activo)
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
        tarjeta.append(&volumen.caja);
        let brillo = Deslizador::nuevo("display-brightness-symbolic", sistema::brillo);
        brillo.boton.set_can_target(false);
        brillo.caja.set_visible(sistema::hay_brillo());
        tarjeta.append(&brillo.caja);

        sis.oir({
            let ultimo = ultimo.clone();
            move |s| {
                *ultimo.borrow_mut() = s.clone();
                wifi.icono
                    .set_icon_name(Some(sistema::icono_red(&s.red, s.wifi_activo)));
                let red = match &s.red {
                    sistema::Red::Wifi { nombre, .. } => nombre.as_str(),
                    sistema::Red::Cable => "Cable",
                    sistema::Red::Nada if s.wifi_activo => "Sin conexión",
                    sistema::Red::Nada => "Apagado",
                };
                wifi.fijar(s.wifi_activo, red);
                azul.icono.set_icon_name(Some(if s.bluetooth {
                    "bluetooth-active-symbolic"
                } else {
                    "bluetooth-disabled-symbolic"
                }));
                azul.fijar(s.bluetooth, if s.bluetooth { "Encendido" } else { "Apagado" });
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
                brillo.fijar(s.brillo);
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
