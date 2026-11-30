//! Subpáginas del centro de control: redes Wi-Fi y dispositivos Bluetooth.

use crate::barra::boton_icono;
use crate::bluetooth::{Aparato, Bluez};
use crate::sistema::{self, RedWifi};
use gtk::prelude::*;
use gtk::{glib, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// Una subpágina: su contenido y la función que lo (re)carga al entrar.
pub struct Pagina {
    pub caja: gtk::Box,
    pub cargar: Rc<dyn Fn()>,
}

pub struct Piezas {
    pub caja: gtk::Box,
    pub lista: gtk::Box,
    pub estado: gtk::Label,
}

pub fn armazon(titulo: &str, volver: impl Fn() + 'static, recargar: Option<&gtk::Button>) -> Piezas {
    let caja = gtk::Box::new(gtk::Orientation::Vertical, 10);
    let cabecera = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let atras = boton_icono("go-previous-symbolic", "Volver");
    atras.add_css_class("relleno");
    atras.connect_clicked(move |_| volver());
    cabecera.append(&atras);
    let rotulo = gtk::Label::new(Some(titulo));
    rotulo.add_css_class("subtitulo");
    rotulo.set_hexpand(true);
    rotulo.set_halign(gtk::Align::Start);
    cabecera.append(&rotulo);
    if let Some(b) = recargar {
        cabecera.append(b);
    }
    caja.append(&cabecera);

    let lista = gtk::Box::new(gtk::Orientation::Vertical, 2);
    let rollo = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .min_content_height(120)
        .max_content_height(340)
        .child(&lista)
        .build();
    caja.append(&rollo);
    let estado = gtk::Label::new(None);
    estado.add_css_class("tenue");
    estado.set_wrap(true);
    estado.set_xalign(0.0);
    estado.set_margin_start(6);
    caja.append(&estado);
    Piezas { caja, lista, estado }
}

pub fn vaciar(lista: &gtk::Box) {
    while let Some(hijo) = lista.first_child() {
        lista.remove(&hijo);
    }
}

pub fn fila(icono: &str, texto: &str, detalle: &str, marcada: bool) -> gtk::Button {
    let b = gtk::Button::new();
    b.add_css_class("plano");
    b.add_css_class("fila");
    let caja = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    caja.append(&gtk::Image::from_icon_name(icono));
    let nombre = gtk::Label::new(Some(texto));
    nombre.set_halign(gtk::Align::Start);
    nombre.set_hexpand(true);
    nombre.set_ellipsize(pango::EllipsizeMode::End);
    if marcada {
        nombre.add_css_class("fuerte");
    }
    caja.append(&nombre);
    if !detalle.is_empty() {
        let d = gtk::Label::new(Some(detalle));
        d.add_css_class("tenue");
        caja.append(&d);
    }
    if marcada {
        let visto = gtk::Image::from_icon_name("object-select-symbolic");
        visto.add_css_class("acento");
        caja.append(&visto);
    }
    b.set_child(Some(&caja));
    b
}

// ── Wi-Fi ──────────────────────────────────────────────────────────────────

struct Wifi {
    piezas: Piezas,
    /// Formulario de contraseña para una red nueva.
    formulario: gtk::Box,
    rotulo_clave: gtk::Label,
    clave: gtk::PasswordEntry,
    pendiente: RefCell<Option<RedWifi>>,
}

pub fn wifi(volver: impl Fn() + 'static) -> Pagina {
    let recargar = boton_icono("view-refresh-symbolic", "Buscar redes");
    let piezas = armazon("Wi-Fi", volver, Some(&recargar));

    let formulario = gtk::Box::new(gtk::Orientation::Vertical, 6);
    formulario.add_css_class("formulario");
    formulario.set_visible(false);
    let rotulo_clave = gtk::Label::new(None);
    rotulo_clave.set_halign(gtk::Align::Start);
    rotulo_clave.set_ellipsize(pango::EllipsizeMode::End);
    let clave = gtk::PasswordEntry::new();
    clave.set_show_peek_icon(true);
    clave.set_placeholder_text(Some("Contraseña"));
    formulario.append(&rotulo_clave);
    formulario.append(&clave);
    piezas.caja.insert_child_after(&formulario, piezas.lista.parent().and_then(|p| p.parent()).as_ref());

    let w = Rc::new(Wifi {
        piezas,
        formulario,
        rotulo_clave,
        clave,
        pendiente: RefCell::default(),
    });

    w.clave.connect_activate({
        let w = Rc::downgrade(&w);
        move |entrada| {
            let Some(w) = w.upgrade() else { return };
            let texto = entrada.text().to_string();
            let red = w.pendiente.borrow().clone();
            if let Some(red) = red
                && !texto.is_empty()
            {
                w.conectar(red, Some(texto));
            }
        }
    });
    recargar.connect_clicked({
        let w = Rc::downgrade(&w);
        move |_| {
            if let Some(w) = w.upgrade() {
                w.cargar(true);
            }
        }
    });

    let caja = w.piezas.caja.clone();
    Pagina {
        caja,
        cargar: Rc::new(move || w.cargar(false)),
    }
}

impl Wifi {
    fn cargar(self: &Rc<Self>, buscar: bool) {
        self.formulario.set_visible(false);
        self.pendiente.borrow_mut().take();
        if buscar || self.piezas.lista.first_child().is_none() {
            self.piezas.estado.set_text("Buscando redes…");
        }
        let yo = Rc::downgrade(self);
        sistema::en_hilo(
            move || sistema::redes_wifi(buscar),
            move |redes| {
                if let Some(yo) = yo.upgrade() {
                    yo.pintar(&redes);
                }
            },
        );
    }

    fn pintar(self: &Rc<Self>, redes: &[RedWifi]) {
        vaciar(&self.piezas.lista);
        self.piezas.estado.set_text(if redes.is_empty() {
            "No hay redes a la vista (¿Wi-Fi apagado?)"
        } else {
            ""
        });
        for red in redes {
            let detalle = if red.activa {
                "Conectada"
            } else if red.conocida {
                "Guardada"
            } else if red.segura {
                "Con clave"
            } else {
                "Abierta"
            };
            let b = fila(sistema::icono_senal(red.senal), &red.nombre, detalle, red.activa);
            b.connect_clicked({
                let (yo, red) = (Rc::downgrade(self), red.clone());
                move |_| {
                    let Some(yo) = yo.upgrade() else { return };
                    if red.activa {
                        return;
                    }
                    if red.segura && !red.conocida {
                        yo.rotulo_clave.set_text(&format!("Contraseña de «{}»", red.nombre));
                        yo.clave.set_text("");
                        yo.formulario.set_visible(true);
                        yo.clave.grab_focus();
                        *yo.pendiente.borrow_mut() = Some(red.clone());
                    } else {
                        yo.conectar(red.clone(), None);
                    }
                }
            });
            self.piezas.lista.append(&b);
        }
    }

    fn conectar(self: &Rc<Self>, red: RedWifi, clave: Option<String>) {
        self.formulario.set_visible(false);
        self.piezas.estado.set_text(&format!("Conectando a «{}»…", red.nombre));
        self.piezas.lista.set_sensitive(false);
        let yo = Rc::downgrade(self);
        sistema::en_hilo(
            move || sistema::wifi_conectar(&red, clave.as_deref()),
            move |r| {
                let Some(yo) = yo.upgrade() else { return };
                yo.piezas.lista.set_sensitive(true);
                yo.cargar(false);
                if let Err(e) = r {
                    yo.piezas.estado.set_text(&format!("No se pudo conectar: {e}"));
                }
            },
        );
    }
}

// ── Bluetooth ──────────────────────────────────────────────────────────────

struct Azul {
    piezas: Piezas,
    bluez: Option<Rc<Bluez>>,
    /// Pregunta de emparejado (código a confirmar) con sus botones.
    cuadro: gtk::Box,
    rotulo: gtk::Label,
    botones: gtk::Box,
    buscando: Cell<bool>,
    /// Lo último pintado: la lista solo se rehace si cambia.
    pintado: RefCell<Vec<Aparato>>,
}

pub fn bluetooth(volver: impl Fn() + 'static) -> Pagina {
    let lupa = boton_icono("view-refresh-symbolic", "Buscar dispositivos nuevos");
    let piezas = armazon("Bluetooth", volver, Some(&lupa));

    let cuadro = gtk::Box::new(gtk::Orientation::Vertical, 8);
    cuadro.add_css_class("formulario");
    cuadro.set_visible(false);
    let rotulo = gtk::Label::new(None);
    rotulo.set_wrap(true);
    rotulo.set_xalign(0.0);
    cuadro.append(&rotulo);
    let botones = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    botones.set_halign(gtk::Align::End);
    let no = gtk::Button::with_label("No");
    no.add_css_class("ajustes-boton");
    let si = gtk::Button::with_label("Sí, coincide");
    si.add_css_class("ajustes-boton");
    si.add_css_class("destacado");
    botones.append(&no);
    botones.append(&si);
    cuadro.append(&botones);
    piezas.caja.insert_child_after(&cuadro, piezas.lista.parent().and_then(|p| p.parent()).as_ref());

    let a = Rc::new(Azul {
        piezas,
        bluez: Bluez::nuevo(),
        cuadro,
        rotulo,
        botones,
        buscando: Cell::new(false),
        pintado: RefCell::default(),
    });

    if let Some(bluez) = &a.bluez {
        bluez.oir_preguntas({
            let a = Rc::downgrade(&a);
            move |pregunta| {
                let Some(a) = a.upgrade() else { return };
                a.cuadro.set_visible(pregunta.is_some());
                if let Some(p) = pregunta {
                    a.rotulo.set_text(&p.texto);
                    a.botones.set_visible(p.decidir);
                }
            }
        });
        for (boton, respuesta) in [(&no, false), (&si, true)] {
            let bluez = bluez.clone();
            boton.connect_clicked(move |_| bluez.responder(respuesta));
        }
    }
    lupa.connect_clicked({
        let a = Rc::downgrade(&a);
        move |_| {
            if let Some(a) = a.upgrade() {
                a.buscar();
            }
        }
    });

    let caja = a.piezas.caja.clone();
    Pagina {
        caja,
        cargar: Rc::new(move || a.cargar()),
    }
}

impl Azul {
    fn cargar(self: &Rc<Self>) {
        let Some(bluez) = self.bluez.clone() else {
            self.piezas.estado.set_text("Bluetooth no está disponible.");
            return;
        };
        let yo = self.clone();
        glib::spawn_future_local(async move {
            let aparatos = bluez.aparatos().await;
            yo.pintar(aparatos);
        });
    }

    /// Busca dispositivos nuevos durante unos segundos, refrescando la lista.
    fn buscar(self: &Rc<Self>) {
        let Some(bluez) = self.bluez.clone() else { return };
        if self.buscando.replace(true) {
            return;
        }
        let yo = self.clone();
        glib::spawn_future_local(async move {
            match bluez.buscar(true).await {
                Ok(()) => {
                    for resto in (1..=8).rev() {
                        yo.piezas
                            .estado
                            .set_text(&format!("Buscando… pon el dispositivo en modo emparejar ({} s)", resto * 2));
                        glib::timeout_future_seconds(2).await;
                        yo.pintar(bluez.aparatos().await);
                    }
                    let _ = bluez.buscar(false).await;
                    yo.piezas.estado.set_text("");
                }
                Err(e) => yo.piezas.estado.set_text(&format!("No se pudo buscar: {e}")),
            }
            yo.buscando.set(false);
            yo.pintar(bluez.aparatos().await);
        });
    }

    fn pintar(self: &Rc<Self>, aparatos: Vec<Aparato>) {
        if *self.pintado.borrow() == aparatos && self.piezas.lista.first_child().is_some() {
            return;
        }
        vaciar(&self.piezas.lista);
        if aparatos.is_empty() {
            let vacio = gtk::Label::new(Some("Ningún dispositivo. Pulsa ⟳ para buscar."));
            vacio.add_css_class("tenue");
            vacio.add_css_class("vacio");
            self.piezas.lista.append(&vacio);
        }
        let mut seccion = None;
        for a in &aparatos {
            if seccion != Some(a.emparejado) {
                seccion = Some(a.emparejado);
                let t = gtk::Label::new(Some(if a.emparejado { "Mis dispositivos" } else { "Disponibles" }));
                t.add_css_class("menu-titulo");
                t.set_halign(gtk::Align::Start);
                self.piezas.lista.append(&t);
            }
            let icono = match a.icono.as_str() {
                i if i.starts_with("audio") => "audio-headphones-symbolic",
                "input-keyboard" => "input-keyboard-symbolic",
                "input-mouse" => "input-mouse-symbolic",
                "input-gaming" => "input-gaming-symbolic",
                "phone" => "phone-symbolic",
                "computer" => "computer-symbolic",
                _ => "bluetooth-active-symbolic",
            };
            let detalle = match (a.emparejado, a.conectado) {
                (_, true) => "Conectado",
                (true, false) => "",
                (false, false) => "Emparejar",
            };
            let principal = fila(icono, &a.nombre, detalle, a.conectado);
            principal.set_hexpand(true);
            principal.connect_clicked({
                let (yo, a) = (Rc::downgrade(self), a.clone());
                move |_| {
                    if let Some(yo) = yo.upgrade() {
                        yo.pulsar(&a);
                    }
                }
            });
            let renglon = gtk::Box::new(gtk::Orientation::Horizontal, 2);
            renglon.append(&principal);
            if a.emparejado {
                let olvidar = boton_icono("user-trash-symbolic", "Olvidar este dispositivo");
                olvidar.connect_clicked({
                    let (yo, a) = (Rc::downgrade(self), a.clone());
                    move |_| {
                        if let Some(yo) = yo.upgrade() {
                            yo.accion(format!("Olvidando «{}»…", a.nombre), a.ruta.clone(), Accion::Olvidar);
                        }
                    }
                });
                renglon.append(&olvidar);
            }
            self.piezas.lista.append(&renglon);
        }
        *self.pintado.borrow_mut() = aparatos;
    }

    fn pulsar(self: &Rc<Self>, a: &Aparato) {
        let (texto, accion) = match (a.emparejado, a.conectado) {
            (false, _) => ("Emparejando con", Accion::Emparejar),
            (true, false) => ("Conectando a", Accion::Conectar(true)),
            (true, true) => ("Desconectando de", Accion::Conectar(false)),
        };
        self.accion(format!("{texto} «{}»…", a.nombre), a.ruta.clone(), accion);
    }

    fn accion(self: &Rc<Self>, aviso: String, ruta: String, accion: Accion) {
        let Some(bluez) = self.bluez.clone() else { return };
        self.piezas.estado.set_text(&aviso);
        self.piezas.lista.set_sensitive(false);
        let yo = self.clone();
        glib::spawn_future_local(async move {
            let resultado = match accion {
                Accion::Emparejar => bluez.emparejar(&ruta).await,
                Accion::Conectar(c) => bluez.conectar(&ruta, c).await,
                Accion::Olvidar => bluez.olvidar(&ruta).await,
            };
            yo.piezas.lista.set_sensitive(true);
            yo.cuadro.set_visible(false);
            yo.piezas.estado.set_text(&match resultado {
                Ok(()) => String::new(),
                Err(e) => format!("No se pudo: {e}"),
            });
            yo.pintar(bluez.aparatos().await);
        });
    }
}

enum Accion {
    Emparejar,
    Conectar(bool),
    Olvidar,
}
