//! Barra superior: escritorios, ventana activa, reloj y estado del equipo.

use crate::notif::Avisos;
use crate::{Difusor, niri, sistema};
use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use gtk4_layer_shell::{Edge, Layer, LayerShell};
use std::cell::RefCell;
use std::rc::Rc;

pub struct Barra {
    ventana: gtk::ApplicationWindow,
    reloj: gtk::MenuButton,
}

impl Barra {
    pub fn nuevo(
        app: &gtk::Application,
        monitor: &gdk::Monitor,
        sis: &Rc<Difusor<sistema::Sis>>,
        ventanas: &Rc<Difusor<niri::Estado>>,
        avisos: &Rc<Avisos>,
        bandeja: &Rc<crate::bandeja::Bandeja>,
        abrir: impl Fn(&str) + Clone + 'static,
    ) -> Rc<Self> {
        let ventana = gtk::ApplicationWindow::new(app);
        ventana.init_layer_shell();
        ventana.set_namespace(Some("lumen-barra"));
        ventana.set_layer(Layer::Top);
        ventana.set_monitor(Some(monitor));
        let conector = monitor.connector().map(|c| c.to_string());
        for borde in [Edge::Left, Edge::Right] {
            ventana.set_anchor(borde, true);
        }
        ventana.auto_exclusive_zone_enable();
        ventana.add_css_class("barra");

        let caja = gtk::CenterBox::new();
        caja.add_css_class("barra-caja");
        ventana.set_child(Some(&caja));

        // ── Izquierda: lanzador, escritorios, ventana activa ──
        let izq = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let inicio = boton_icono("view-app-grid-symbolic", "Aplicaciones");
        inicio.connect_clicked({
            let abrir = abrir.clone();
            move |_| abrir("lanzador")
        });
        izq.append(&inicio);

        let escritorios = gtk::Box::new(gtk::Orientation::Horizontal, 5);
        escritorios.add_css_class("escritorios");
        escritorios.set_valign(gtk::Align::Center);
        let rueda = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        rueda.connect_scroll(|_, _, dy| {
            if dy != 0.0 {
                niri::escritorio_vecino(dy > 0.0);
            }
            glib::Propagation::Stop
        });
        escritorios.add_controller(rueda);
        izq.append(&escritorios);

        let titulo = gtk::Label::new(None);
        titulo.add_css_class("titulo");
        titulo.set_ellipsize(pango::EllipsizeMode::End);
        titulo.set_max_width_chars(40);
        izq.append(&titulo);
        caja.set_start_widget(Some(&izq));

        let puntos: Rc<RefCell<Vec<(u64, gtk::Button)>>> = Rc::default();
        ventanas.oir({
            let (escritorios, titulo) = (escritorios.clone(), titulo.clone());
            move |estado| {
                // Cada barra enseña los escritorios de su monitor.
                let todos = &estado.workspaces.workspaces;
                let mios = |w: &&niri_ipc::Workspace| w.output.is_some() && w.output == conector;
                let mut lista: Vec<_> = if todos.values().any(|w| mios(&w)) {
                    todos.values().filter(mios).collect()
                } else {
                    todos.values().collect()
                };
                lista.sort_by_key(|w| (w.output.clone(), w.idx));
                let mut puntos = puntos.borrow_mut();
                // Los botones solo se rehacen si cambia la lista: así la
                // transición del escritorio activo se ve fluida.
                let ids: Vec<u64> = lista.iter().map(|w| w.id).collect();
                if puntos.iter().map(|p| p.0).ne(ids.iter().copied()) {
                    for (_, b) in puntos.drain(..) {
                        escritorios.remove(&b);
                    }
                    let numeros = crate::ajustes::actual().barra_numeros;
                    for (n, id) in ids.into_iter().enumerate() {
                        let b = gtk::Button::new();
                        let cifra = gtk::Label::new(Some(&(n + 1).to_string()));
                        cifra.set_visible(numeros);
                        b.set_child(Some(&cifra));
                        b.add_css_class("escritorio");
                        b.set_valign(gtk::Align::Center);
                        b.connect_clicked(move |_| niri::ir_a_escritorio(id));
                        escritorios.append(&b);
                        puntos.push((id, b));
                    }
                }
                for (w, (_, b)) in lista.iter().zip(puntos.iter()) {
                    let ocupado = estado
                        .windows
                        .windows
                        .values()
                        .any(|v| v.workspace_id == Some(w.id));
                    clase(b, "activo", w.is_focused);
                    clase(b, "ocupado", ocupado);
                    clase(b, "urgente", w.is_urgent);
                    b.set_tooltip_text(Some(
                        &w.name.clone().unwrap_or_else(|| format!("Escritorio {}", w.idx)),
                    ));
                }
                let activa = estado.windows.windows.values().find(|v| v.is_focused);
                titulo.set_text(activa.and_then(|v| v.title.as_deref()).unwrap_or(""));
            }
        });

        // ── Centro: reloj con calendario ──
        let reloj = gtk::MenuButton::new();
        reloj.add_css_class("reloj");
        reloj.add_css_class("plano");
        let hora = gtk::Label::new(None);
        reloj.set_child(Some(&hora));
        let calendario = gtk::Calendar::new();
        let globo = gtk::Popover::new();
        globo.add_css_class("globo");
        globo.set_has_arrow(false);
        globo.set_offset(0, 8);
        let col = gtk::Box::new(gtk::Orientation::Vertical, 8);
        let hoy = gtk::Label::new(None);
        hoy.add_css_class("hoy");
        hoy.set_halign(gtk::Align::Start);
        col.append(&hoy);
        col.append(&calendario);
        globo.set_child(Some(&col));
        globo.connect_show({
            let (calendario, hoy) = (calendario.clone(), hoy.clone());
            move |_| {
                if let Ok(ahora) = glib::DateTime::now_local() {
                    calendario.select_day(&ahora);
                    hoy.set_text(&formato(&ahora, "%A, %-d de %B"));
                }
            }
        });
        reloj.set_popover(Some(&globo));
        hora.set_justify(gtk::Justification::Center);
        let tic = {
            let hora = hora.clone();
            move || {
                if let Ok(ahora) = glib::DateTime::now_local() {
                    let a = crate::ajustes::actual();
                    // En vertical, una cifra encima de otra (y sin fecha).
                    if a.barra_vertical() {
                        let patron = match (a.reloj_12h, a.reloj_segundos) {
                            (false, false) => "%H\n%M",
                            (false, true) => "%H\n%M\n%S",
                            (true, false) => "%-I\n%M\n%p",
                            (true, true) => "%-I\n%M\n%S\n%p",
                        };
                        hora.set_text(&formato(&ahora, patron));
                        return;
                    }
                    let patron = match (a.reloj_12h, a.reloj_segundos) {
                        (false, false) => "%H:%M",
                        (false, true) => "%H:%M:%S",
                        (true, false) => "%-I:%M %p",
                        (true, true) => "%-I:%M:%S %p",
                    };
                    let patron = if a.reloj_fecha {
                        format!("%a %-d %b   {patron}")
                    } else {
                        patron.to_string()
                    };
                    hora.set_text(&formato(&ahora, &patron));
                }
            }
        };
        tic();
        let tic_reloj = tic.clone();
        glib::timeout_add_seconds_local(1, move || {
            let tic = &tic_reloj;
            tic();
            glib::ControlFlow::Continue
        });
        caja.set_center_widget(Some(&reloj));

        // ── Derecha: avisos, estado, sesión ──
        let der = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        // La bandeja es una sola: vive en la primera barra que se crea.
        if bandeja.caja.parent().is_none() {
            der.append(&bandeja.caja);
        }
        der.append(&crate::captura::indicador());
        der.append(&crate::musica::boton());
        der.append(&crate::recursos::boton());
        let estado = gtk::Button::new();
        estado.add_css_class("estado");
        estado.add_css_class("plano");
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        let fila_estado = fila.clone();
        let i_silencio = gtk::Image::from_icon_name("notifications-disabled-symbolic");
        i_silencio.set_visible(false);
        let i_red = gtk::Image::new();
        let i_vol = gtk::Image::new();
        let i_bat = gtk::Image::new();
        let t_bat = gtk::Label::new(None);
        t_bat.add_css_class("cifra");
        let t_bat_ajuste = t_bat.downgrade();
        let bat = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        let bat_caja = bat.clone();
        bat.append(&i_bat);
        bat.append(&t_bat);
        fila.append(&i_silencio);
        fila.append(&i_red);
        fila.append(&i_vol);
        fila.append(&bat);
        estado.set_child(Some(&fila));
        estado.connect_clicked({
            let abrir = abrir.clone();
            move |_| abrir("centro")
        });
        // La rueda sobre el estado sube y baja el volumen.
        let rueda = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        rueda.connect_scroll(|_, _, dy| {
            if dy != 0.0 {
                sistema::volumen_paso(if dy < 0.0 { 2 } else { -2 });
            }
            glib::Propagation::Stop
        });
        estado.add_controller(rueda);
        der.append(&estado);

        let apagar = boton_icono("system-shutdown-symbolic", "Sesión");
        apagar.connect_clicked(move |_| abrir("sesion"));
        der.append(&apagar);
        caja.set_end_widget(Some(&der));

        let tic_ajuste = tic.clone();
        sis.oir(move |s| {
            i_red.set_icon_name(Some(sistema::icono_red(&s.red, s.wifi_activo)));
            i_vol.set_icon_name(Some(sistema::icono_volumen(s)));
            bat.set_visible(s.bateria.is_some());
            if let Some((pct, enchufada)) = s.bateria {
                i_bat.set_icon_name(Some(&sistema::icono_bateria(pct, enchufada)));
                t_bat.set_text(&format!("{pct} %"));
                clase(&bat, "baja", pct <= 15 && !enchufada);
            }
            let red = match &s.red {
                sistema::Red::Wifi { nombre, .. } => nombre.clone(),
                sistema::Red::Cable => "Cable".into(),
                sistema::Red::Nada => "Sin red".into(),
            };
            estado.set_tooltip_text(Some(&format!("{red} · Volumen {} %", s.vol)));
        });
        avisos.silencio.oir(move |callado| i_silencio.set_visible(*callado));
        crate::ajustes::oir({
            let cajas: Vec<glib::WeakRef<gtk::Widget>> = [
                caja.clone().upcast::<gtk::Widget>(),
                izq.clone().upcast(),
                der.clone().upcast(),
                fila_estado.clone().upcast(),
                bat_caja.clone().upcast(),
                escritorios.clone().upcast(),
                bandeja.caja.clone().upcast(),
            ]
            .iter()
            .map(|w| w.downgrade())
            .collect();
            let (titulo, t_bat) = (titulo.downgrade(), t_bat_ajuste);
            let (ventana, escritorios) = (ventana.downgrade(), escritorios.downgrade());
            let (globo, bandeja) = (globo.downgrade(), bandeja.caja.downgrade());
            move |a| {
                let vertical = a.barra_vertical();
                let orient = if vertical { gtk::Orientation::Vertical } else { gtk::Orientation::Horizontal };
                for w in cajas.iter().filter_map(|w| w.upgrade()) {
                    if let Some(o) = w.dynamic_cast_ref::<gtk::Orientable>() {
                        o.set_orientation(orient);
                    }
                    // En vertical los botones van centrados, no estirados.
                    let mut hijo = w.first_child();
                    while let Some(h) = hijo {
                        h.set_halign(if vertical { gtk::Align::Center } else { gtk::Align::Fill });
                        h.set_valign(if vertical { gtk::Align::Fill } else { gtk::Align::Center });
                        hijo = h.next_sibling();
                    }
                }
                tic_ajuste();
                if let (Some(titulo), Some(t_bat)) = (titulo.upgrade(), t_bat.upgrade()) {
                    titulo.set_visible(a.barra_titulo && !vertical);
                    t_bat.set_visible(a.barra_porcentaje);
                }
                if let Some(v) = ventana.upgrade() {
                    let lado = a.barra_posicion.as_str();
                    let pegada = a.barra_estilo == "pegada";
                    let (borde, lados) = if pegada { (0, 0) } else { (8, 10) };
                    // El borde donde va pegada; los dos perpendiculares, anclados.
                    let pegado = match lado {
                        "abajo" => Edge::Bottom,
                        "izquierda" => Edge::Left,
                        "derecha" => Edge::Right,
                        _ => Edge::Top,
                    };
                    for e in [Edge::Top, Edge::Bottom, Edge::Left, Edge::Right] {
                        let perpendicular = if vertical {
                            matches!(e, Edge::Top | Edge::Bottom)
                        } else {
                            matches!(e, Edge::Left | Edge::Right)
                        };
                        v.set_anchor(e, perpendicular || e == pegado);
                        v.set_margin(e, if e == pegado { borde } else if perpendicular { lados } else { 0 });
                    }
                    clase(&v, "pegada", pegada);
                    for l in ["abajo", "izquierda", "derecha"] {
                        clase(&v, l, lado == l);
                    }
                    clase(&v, "vertical", vertical);
                    clase(&v, "compacta", a.barra_alto == "compacta");
                    clase(&v, "amplia", a.barra_alto == "amplia");
                    if let Some(g) = globo.upgrade() {
                        let (pos, dx, dy) = globo_junto_a_barra(lado);
                        g.set_position(pos);
                        g.set_offset(dx, dy);
                    }
                }
                if let Some(e) = escritorios.upgrade() {
                    e.set_visible(a.barra_escritorios);
                    clase(&e, "numeros", a.barra_numeros);
                    let mut hijo = e.first_child();
                    while let Some(b) = hijo {
                        if let Some(cifra) = b.first_child() {
                            cifra.set_visible(a.barra_numeros);
                        }
                        hijo = b.next_sibling();
                    }
                }
                if let Some(b) = bandeja.upgrade() {
                    b.set_visible(a.barra_bandeja);
                }
            }
        });

        ventana.present();
        Rc::new(Self { ventana, reloj })
    }

    pub fn cerrar(&self) {
        self.ventana.destroy();
    }

    pub fn calendario(&self) {
        self.reloj.set_active(!self.reloj.is_active());
    }
}

/// Dónde sale un globo de la barra según el borde en que esté: (lado, dx, dy).
pub fn globo_junto_a_barra(lado: &str) -> (gtk::PositionType, i32, i32) {
    match lado {
        "abajo" => (gtk::PositionType::Top, 0, -8),
        "izquierda" => (gtk::PositionType::Right, 8, 0),
        "derecha" => (gtk::PositionType::Left, -8, 0),
        _ => (gtk::PositionType::Bottom, 0, 8),
    }
}

fn formato(t: &glib::DateTime, f: &str) -> String {
    t.format(f).map(|s| s.to_string()).unwrap_or_default()
}

pub fn boton_icono(icono: &str, ayuda: &str) -> gtk::Button {
    let b = gtk::Button::from_icon_name(icono);
    b.add_css_class("plano");
    b.add_css_class("redondo");
    b.set_tooltip_text(Some(ayuda));
    b.set_valign(gtk::Align::Center);
    b
}

pub fn clase(w: &impl IsA<gtk::Widget>, nombre: &str, poner: bool) {
    if poner {
        w.add_css_class(nombre);
    } else {
        w.remove_css_class(nombre);
    }
}
