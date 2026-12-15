//! Dock: aplicaciones abiertas, abajo al centro. Se esconde solo y vuelve al
//! llevar el puntero al borde inferior (o cuando el escritorio está vacío).

use crate::barra::clase;
use crate::niri;
use gtk::prelude::*;
use gtk::{gdk, gio, glib};
use gtk4_layer_shell::{Edge, KeyboardMode, Layer, LayerShell};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

const MS: u32 = 200;

/// Las ventanas de una misma aplicación (o una aplicación fijada sin ventanas).
#[derive(Clone, Default, PartialEq)]
struct Grupo {
    app: String,
    /// Con qué se reconoce: el id del .desktop si se conoce, si no el app_id.
    clave: String,
    fijada: bool,
    /// Ids de sus ventanas, de la más antigua a la más nueva.
    ventanas: Vec<u64>,
    enfocada: Option<u64>,
    /// La última que tuvo el foco: a esa se vuelve al pulsar.
    reciente: Option<u64>,
    titulo: String,
    /// Ventanas que vienen de otro equipo (lumen laboratorio): van aparte de
    /// las de la misma app de este equipo, con su etiqueta.
    remota: bool,
}

/// Etiqueta de las ventanas que vienen de otro equipo, y el principio de su
/// globo («En otro equipo: Firefox»).
const ETIQUETA_REMOTA: &str = "Remota";
const EN_REMOTA: &str = "En otro equipo";
const ICONO_REMOTA: &str = "network-server-symbolic";

/// Lo que el dock necesita de cada ventana de niri.
struct Vista {
    id: u64,
    app: String,
    titulo: String,
    enfocada: bool,
    momento: (u64, u32),
}

struct Ficha {
    boton: gtk::Button,
    grupo: Rc<RefCell<Grupo>>,
}

pub struct Dock {
    ventana: gtk::ApplicationWindow,
    revelador: gtk::Revealer,
    rejilla: gtk::Button,
    apps: gtk::Box,
    /// Las ventanas de la última vez, para repintar al cambiar los ajustes.
    vistas: RefCell<Vec<Vista>>,
    /// Iconos y fijadas con que se hicieron los botones.
    hechos_con: RefCell<(u32, String)>,
    separador: gtk::Separator,
    fichas: RefCell<Vec<Ficha>>,
    /// Aplicaciones instaladas, para dar con el icono de cada ventana.
    instaladas: RefCell<Vec<gio::AppInfo>>,
    conocidas: RefCell<HashMap<String, Option<gio::AppInfo>>>,
    dentro: Cell<bool>,
    fijado: Cell<bool>,
    vacio: Cell<bool>,
    /// Menú abierto de una aplicación, y si el puntero está sobre él.
    menu: RefCell<Option<gtk::Popover>>,
    en_menu: Cell<bool>,
    turno: Cell<u32>,
}

impl Dock {
    pub fn nuevo(
        app: &gtk::Application,
        ventanas: &Rc<crate::Difusor<niri::Estado>>,
        abrir: impl Fn(&str) + 'static,
    ) -> Rc<Self> {
        let ventana = gtk::ApplicationWindow::new(app);
        ventana.init_layer_shell();
        ventana.set_namespace(Some("lumen-dock"));
        ventana.set_layer(Layer::Top);
        ventana.set_anchor(Edge::Bottom, true);
        ventana.set_keyboard_mode(KeyboardMode::None);
        ventana.add_css_class("panel");

        let caja = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        caja.add_css_class("tarjeta");
        caja.add_css_class("dock");
        caja.set_halign(gtk::Align::Center);

        let rejilla = gtk::Button::new();
        let icono = gtk::Image::from_icon_name("view-app-grid-symbolic");
        icono.set_pixel_size(26);
        rejilla.set_child(Some(&icono));
        rejilla.add_css_class("dock-app");
        rejilla.add_css_class("dock-rejilla");
        rejilla.set_tooltip_text(Some("Aplicaciones"));
        rejilla.connect_clicked(move |_| abrir("lanzador"));
        caja.append(&rejilla);
        let separador = gtk::Separator::new(gtk::Orientation::Vertical);
        separador.set_visible(false);
        caja.append(&separador);
        let apps = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        caja.append(&apps);

        let revelador = gtk::Revealer::builder()
            .transition_type(gtk::RevealerTransitionType::SlideUp)
            .transition_duration(MS)
            .child(&caja)
            .build();
        // Franja siempre presente en el borde: es la que nota llegar al puntero.
        let franja = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        franja.set_size_request(520, 2);
        let pila = gtk::Box::new(gtk::Orientation::Vertical, 0);
        pila.append(&revelador);
        pila.append(&franja);
        ventana.set_child(Some(&pila));

        let yo = Rc::new(Self {
            ventana,
            revelador,
            rejilla,
            apps,
            vistas: RefCell::default(),
            hechos_con: RefCell::default(),
            separador,
            fichas: RefCell::default(),
            instaladas: RefCell::default(),
            conocidas: RefCell::default(),
            dentro: Cell::new(false),
            fijado: Cell::new(false),
            vacio: Cell::new(true),
            menu: RefCell::default(),
            en_menu: Cell::new(false),
            turno: Cell::new(0),
        });

        let puntero = gtk::EventControllerMotion::new();
        puntero.connect_enter({
            let yo = Rc::downgrade(&yo);
            move |_, _, _| {
                if let Some(yo) = yo.upgrade() {
                    yo.dentro.set(true);
                    yo.decidir();
                }
            }
        });
        // Por si la entrada no llegó: cualquier movimiento cuenta como estar dentro.
        puntero.connect_motion({
            let yo = Rc::downgrade(&yo);
            move |_, _, _| {
                if let Some(yo) = yo.upgrade()
                    && !yo.dentro.replace(true)
                {
                    yo.decidir();
                }
            }
        });
        puntero.connect_leave({
            let yo = Rc::downgrade(&yo);
            move |_| {
                if let Some(yo) = yo.upgrade() {
                    yo.dentro.set(false);
                    yo.decidir();
                }
            }
        });
        yo.ventana.add_controller(puntero);

        // Al terminar de esconderse, la capa se encoge hasta quedar en la franja.
        yo.revelador.connect_child_revealed_notify({
            let yo = Rc::downgrade(&yo);
            move |r| {
                if let Some(yo) = yo.upgrade()
                    && !r.is_child_revealed()
                {
                    yo.ventana.set_default_size(1, 1);
                }
            }
        });

        ventanas.oir({
            let yo = Rc::downgrade(&yo);
            move |estado| {
                if let Some(yo) = yo.upgrade() {
                    yo.pintar(estado);
                }
            }
        });
        yo.ventana.present();
        crate::ajustes::oir({
            let yo = Rc::downgrade(&yo);
            move |a| {
                if let Some(yo) = yo.upgrade() {
                    yo.ventana.set_visible(a.dock);
                    yo.fijado.set(a.dock_fijo);
                    yo.rejilla.set_visible(a.dock_rejilla);
                    clase(&yo.ventana, "sin-puntos", !a.dock_puntos);
                    // Cambió el tamaño o las fijadas: se rehacen los botones.
                    let clave = (a.dock_iconos, a.dock_fijadas.clone());
                    if *yo.hechos_con.borrow() != clave {
                        *yo.hechos_con.borrow_mut() = clave;
                        for f in yo.fichas.borrow_mut().drain(..) {
                            yo.apps.remove(&f.boton);
                        }
                        yo.repintar();
                    }
                    yo.decidir();
                }
            }
        });
        yo
    }

    /// Deja el dock siempre a la vista, o lo devuelve a esconderse solo.
    pub fn alternar(self: &Rc<Self>) {
        self.fijado.set(!self.fijado.get());
        self.decidir();
    }

    fn decidir(self: &Rc<Self>) {
        let turno = self.turno.get().wrapping_add(1);
        self.turno.set(turno);
        if self.dentro.get() || self.en_menu.get() {
            self.revelador.set_reveal_child(true);
            return;
        }
        if (self.fijado.get() || self.vacio.get()) && self.menu.borrow().is_none() {
            self.revelador.set_reveal_child(true);
            return;
        }
        // Un momento de gracia: salirse un instante no lo esconde.
        let yo = Rc::downgrade(self);
        let espera = crate::ajustes::actual().dock_retardo as u64;
        glib::timeout_add_local_once(Duration::from_millis(espera), move || {
            if let Some(yo) = yo.upgrade()
                && yo.turno.get() == turno
            {
                // El menú se cierra al alejarse, igual que se esconde el dock.
                yo.cerrar_menu();
                if !(yo.fijado.get() || yo.vacio.get()) {
                    yo.revelador.set_reveal_child(false);
                }
            }
        });
    }

    fn cerrar_menu(&self) {
        // Se saca antes de cerrarlo: «closed» vuelve a mirar `menu`.
        let abierto = self.menu.borrow_mut().take();
        if let Some(g) = abierto {
            g.popdown();
        }
    }

    fn pintar(self: &Rc<Self>, estado: &niri::Estado) {
        let mut todas: Vec<_> = estado
            .windows
            .windows
            .values()
            .map(|v| Vista {
                id: v.id,
                app: v.app_id.clone().unwrap_or_default(),
                titulo: v.title.clone().unwrap_or_default(),
                enfocada: v.is_focused,
                momento: v.focus_timestamp.map_or((0, 0), |t| (t.secs, t.nanos)),
            })
            .collect();
        todas.sort_by_key(|v| v.id);
        *self.vistas.borrow_mut() = todas;
        self.repintar();

        // Con el escritorio activo vacío (o en la vista general) el dock se queda a la vista.
        let activo = estado.workspaces.workspaces.values().find(|w| w.is_focused).map(|w| w.id);
        let vacio = estado.overview.is_open
            || !estado.windows.windows.values().any(|v| v.workspace_id == activo);
        if self.vacio.replace(vacio) != vacio {
            self.decidir();
        }
    }

    /// Rehace la fila de aplicaciones con las últimas ventanas conocidas.
    fn repintar(self: &Rc<Self>) {
        // Primero las fijadas, en su orden; luego el resto, en el orden en que se abrieron.
        let mut grupos: Vec<Grupo> = crate::ajustes::actual()
            .fijadas()
            .into_iter()
            .map(|id| Grupo {
                app: id.trim_end_matches(".desktop").to_string(),
                clave: id,
                fijada: true,
                ..Default::default()
            })
            .collect();
        let mut recientes: Vec<(u64, u32)> = vec![(0, 0); grupos.len()];
        let vistas = self.vistas.borrow();
        for v in vistas.iter() {
            let remota = false;
            let mut clave = self
                .info(&v.app)
                .and_then(|i| i.id())
                .map(|i| i.to_string())
                .unwrap_or_else(|| v.app.clone());
            if remota {
                clave = format!("remota:{clave}");
            }
            let i = grupos.iter().position(|g| g.clave == clave).unwrap_or_else(|| {
                grupos.push(Grupo {
                    app: v.app.clone(),
                    clave,
                    remota,
                    ..Default::default()
                });
                recientes.push((0, 0));
                grupos.len() - 1
            });
            let g = &mut grupos[i];
            g.ventanas.push(v.id);
            if g.reciente.is_none() || v.momento >= recientes[i] {
                recientes[i] = v.momento;
                g.reciente = Some(v.id);
                if !v.enfocada && g.enfocada.is_none() {
                    g.titulo = v.titulo.clone();
                }
            }
            if v.enfocada {
                g.enfocada = Some(v.id);
                g.titulo = v.titulo.clone();
            }
        }
        drop(vistas);

        // Los botones solo se rehacen si cambia la lista de aplicaciones.
        let mismas = {
            let fichas = self.fichas.borrow();
            fichas.len() == grupos.len()
                && fichas.iter().zip(&grupos).all(|(f, g)| f.grupo.borrow().clave == g.clave)
        };
        if !mismas {
            for f in self.fichas.borrow_mut().drain(..) {
                self.apps.remove(&f.boton);
            }
            for g in &grupos {
                let ficha = self.ficha(g);
                self.apps.append(&ficha.boton);
                self.fichas.borrow_mut().push(ficha);
            }
            self.separador.set_visible(!grupos.is_empty());
        }
        for (f, g) in self.fichas.borrow().iter().zip(grupos) {
            clase(&f.boton, "enfocada", g.enfocada.is_some());
            clase(&f.boton, "abierta", !g.ventanas.is_empty());
            clase(&f.boton, "varias", g.ventanas.len() > 1);
            let mut nombre = self.info(&g.app).map(|a| a.display_name().to_string());
            if g.remota {
                // El nombre de la app de aquí si la hay; si no, el título sin el prefijo.
                let t = g.titulo.clone();
                nombre = Some(format!("{EN_REMOTA}: {}", nombre.unwrap_or(t)));
            }
            let ayuda = match (nombre, g.ventanas.len()) {
                (Some(n), 1) if !g.titulo.is_empty() => format!("{n} — {}", g.titulo),
                (Some(n), 0 | 1) => n,
                (Some(n), k) => format!("{n} ({k} ventanas)"),
                (None, _) if !g.titulo.is_empty() => g.titulo.clone(),
                (None, _) => g.app.clone(),
            };
            f.boton.set_tooltip_text(Some(&ayuda));
            *f.grupo.borrow_mut() = g;
        }
    }

    /// La aplicación instalada que corresponde a un `app_id` de ventana.
    fn info(&self, app: &str) -> Option<gio::AppInfo> {
        if let Some(a) = self.conocidas.borrow().get(app) {
            return a.clone();
        }
        let buscar = |lista: &[gio::AppInfo]| {
            let buscado = app.to_lowercase();
            let id = |a: &gio::AppInfo| {
                a.id()
                    .map(|i| i.to_lowercase().trim_end_matches(".desktop").to_string())
                    .unwrap_or_default()
            };
            lista
                .iter()
                .find(|a| id(a) == buscado)
                .or_else(|| lista.iter().find(|a| id(a).rsplit('.').next() == Some(buscado.as_str())))
                .or_else(|| {
                    // Por el nombre del programa. Se lee de `commandline`: `executable`
                    // aborta si la aplicación no declara ejecutable.
                    lista.iter().find(|a| {
                        a.commandline().is_some_and(|orden| {
                            let orden = orden.to_string_lossy().to_lowercase();
                            let programa = orden.split_whitespace().next().unwrap_or("");
                            programa.rsplit('/').next() == Some(buscado.as_str())
                        })
                    })
                })
                .or_else(|| lista.iter().find(|a| a.display_name().to_lowercase() == buscado))
                .cloned()
        };
        let mut hallada = buscar(&self.instaladas.borrow());
        if hallada.is_none() {
            // Puede ser una aplicación recién instalada: se relee la lista.
            *self.instaladas.borrow_mut() = gio::AppInfo::all();
            hallada = buscar(&self.instaladas.borrow());
        }
        self.conocidas.borrow_mut().insert(app.to_string(), hallada.clone());
        hallada
    }

    fn ficha(self: &Rc<Self>, g: &Grupo) -> Ficha {
        let info_icono = self.info(&g.app);
        let imagen = match info_icono.as_ref().and_then(|a| a.icon()) {
            Some(icono) => gtk::Image::from_gicon(&icono),
            None => {
                let tema = gdk::Display::default().map(|d| gtk::IconTheme::for_display(&d));
                let nombre = if tema.as_ref().is_some_and(|t| t.has_icon(&g.app)) {
                    g.app.as_str()
                } else if g.remota {
                    ICONO_REMOTA
                } else {
                    "application-x-executable"
                };
                gtk::Image::from_icon_name(nombre)
            }
        };
        // Las remotas no abren nada de aquí (clic central, «Nueva ventana»):
        // la app que se abriría sería la de este equipo.
        let info = if g.remota { None } else { info_icono };
        imagen.set_pixel_size(crate::ajustes::actual().dock_iconos as i32);
        let marca = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        marca.add_css_class("dock-marca");
        marca.set_halign(gtk::Align::Center);
        let columna = gtk::Box::new(gtk::Orientation::Vertical, 3);
        if g.remota {
            let encima = gtk::Overlay::new();
            encima.set_child(Some(&imagen));
            let etiqueta = gtk::Label::new(Some(ETIQUETA_REMOTA));
            etiqueta.add_css_class("dock-remota-etiqueta");
            etiqueta.set_halign(gtk::Align::Center);
            etiqueta.set_valign(gtk::Align::End);
            encima.add_overlay(&etiqueta);
            columna.append(&encima);
        } else {
            columna.append(&imagen);
        }
        columna.append(&marca);
        let boton = gtk::Button::new();
        boton.set_child(Some(&columna));
        boton.add_css_class("dock-app");
        if g.remota {
            boton.add_css_class("remota");
        }

        let grupo = Rc::new(RefCell::new(g.clone()));
        // Clic: ir a la ventana; si ya es la activa, pasar a la siguiente de la misma
        // aplicación; si es una fijada sin ventanas, abrirla.
        boton.connect_clicked({
            let (grupo, yo, info) = (grupo.clone(), Rc::downgrade(self), info.clone());
            move |_| {
                if let Some(yo) = yo.upgrade() {
                    yo.cerrar_menu();
                }
                let g = grupo.borrow();
                let destino = match g.enfocada {
                    Some(actual) => {
                        let i = g.ventanas.iter().position(|v| *v == actual).unwrap_or(0);
                        g.ventanas.get((i + 1) % g.ventanas.len().max(1)).copied()
                    }
                    None => g.reciente.or(g.ventanas.first().copied()),
                };
                match destino {
                    Some(id) => niri::enfocar(id),
                    None => lanzar(info.as_ref()),
                }
            }
        });

        let otros = gtk::GestureClick::new();
        otros.set_button(0);
        otros.connect_pressed({
            let (yo, grupo, info, boton) = (Rc::downgrade(self), grupo.clone(), info.clone(), boton.downgrade());
            move |gesto, _, _, _| {
                let (Some(yo), Some(boton)) = (yo.upgrade(), boton.upgrade()) else {
                    return;
                };
                match gesto.current_button() {
                    gdk::BUTTON_MIDDLE => {
                        gesto.set_state(gtk::EventSequenceState::Claimed);
                        lanzar(info.as_ref());
                    }
                    gdk::BUTTON_SECONDARY => {
                        gesto.set_state(gtk::EventSequenceState::Claimed);
                        yo.menu(&boton, &grupo, info.as_ref());
                    }
                    _ => {}
                }
            }
        });
        boton.add_controller(otros);
        Ficha { boton, grupo }
    }

    fn menu(self: &Rc<Self>, boton: &gtk::Button, grupo: &Rc<RefCell<Grupo>>, info: Option<&gio::AppInfo>) {
        let globo = gtk::Popover::new();
        globo.add_css_class("globo");
        globo.add_css_class("menu");
        globo.set_has_arrow(false);
        globo.set_position(gtk::PositionType::Top);
        globo.set_offset(0, -8);
        let lista = gtk::Box::new(gtk::Orientation::Vertical, 2);
        let opcion = |texto: &str| {
            let b = gtk::Button::new();
            let t = gtk::Label::new(Some(texto));
            t.set_halign(gtk::Align::Start);
            b.set_child(Some(&t));
            b.add_css_class("plano");
            b.add_css_class("menu-opcion");
            lista.append(&b);
            b
        };
        if let Some(info) = info {
            let nueva = opcion("Nueva ventana");
            nueva.connect_clicked({
                let (globo, info) = (globo.downgrade(), info.clone());
                move |_| {
                    if let Some(g) = globo.upgrade() {
                        g.popdown();
                    }
                    lanzar(Some(&info));
                }
            });
        }
        if let Some(id) = info.and_then(|i| i.id()) {
            let id = id.to_string();
            let fijada = crate::ajustes::actual().fijadas().contains(&id);
            let fijar = opcion(if fijada { "Quitar del dock" } else { "Fijar en el dock" });
            fijar.connect_clicked({
                let globo = globo.downgrade();
                move |_| {
                    if let Some(g) = globo.upgrade() {
                        g.popdown();
                    }
                    crate::ajustes::alternar_fijada(&id);
                }
            });
        }
        let cuantas = grupo.borrow().ventanas.len();
        let varias = cuantas > 1;
        let cerrar = opcion(if varias { "Cerrar todas" } else { "Cerrar" });
        cerrar.set_visible(cuantas > 0);
        // Débil: si el botón (hijo del globo) lo sujetara, el globo no se soltaría nunca.
        cerrar.connect_clicked({
            let (globo, grupo) = (globo.downgrade(), grupo.clone());
            move |_| {
                if let Some(g) = globo.upgrade() {
                    g.popdown();
                }
                for id in grupo.borrow().ventanas.iter() {
                    niri::cerrar(*id);
                }
            }
        });
        globo.set_child(Some(&lista));
        globo.set_parent(boton);

        // El menú no captura el puntero (eso deja a GTK sin saber dónde está
        // después): se cierra al elegir algo o al alejarse de él y del dock.
        globo.set_autohide(false);
        let sobre = gtk::EventControllerMotion::new();
        sobre.connect_enter({
            let yo = Rc::downgrade(self);
            move |_, _, _| {
                if let Some(yo) = yo.upgrade() {
                    yo.en_menu.set(true);
                    yo.decidir();
                }
            }
        });
        sobre.connect_leave({
            let yo = Rc::downgrade(self);
            move |_| {
                if let Some(yo) = yo.upgrade() {
                    yo.en_menu.set(false);
                    yo.decidir();
                }
            }
        });
        globo.add_controller(sobre);
        globo.connect_closed({
            let yo = Rc::downgrade(self);
            move |g| {
                if let Some(yo) = yo.upgrade() {
                    yo.en_menu.set(false);
                    let mio = yo.menu.borrow().as_ref() == Some(g);
                    if mio {
                        yo.menu.borrow_mut().take();
                    }
                    yo.decidir();
                }
                // Se suelta en el siguiente ciclo: GTK aún lo está usando en este.
                let g = g.clone();
                glib::idle_add_local_once(move || g.unparent());
            }
        });
        self.cerrar_menu();
        *self.menu.borrow_mut() = Some(globo.clone());
        globo.popup();
    }
}

fn lanzar(info: Option<&gio::AppInfo>) {
    let Some(info) = info else { return };
    let ctx = crate::grupos::contexto();
    if let Err(e) = info.launch(&[], ctx.as_ref()) {
        eprintln!("lumen: no pude abrir {}: {e}", info.display_name());
    }
}
