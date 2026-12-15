//! La vista de diferencias de un archivo, en el centro de la ventana (en el
//! sitio de las pestañas; Escape o ✕ vuelve). Lo sin preparar (índice →
//! disco) o lo preparado (último commit → índice), partido en trozos: cada
//! trozo se prepara, se quita o se descarta por separado. Doble clic en una
//! línea abre el archivo en ella.
//!
//! Más adelante (fase 7) esta misma vista enseñará los cambios que proponga
//! BIA para aceptarlos o rechazarlos por trozos.

use super::Ventana;
use super::git::{self, DiffArchivo, Entrada};
use crate::barra::boton_icono;
use crate::dialogo::{self, Tono};
use gtk::prelude::*;
use gtk::{gdk, gio, glib, pango};
use std::cell::RefCell;
use std::rc::{Rc, Weak};

/// Tope de líneas que se pintan de un archivo (uno nuevo enorme, por ejemplo).
const MAX_LINEAS: usize = 4000;

pub struct VistaDiff {
    pub raiz: gtk::Box,
    titulo: gtk::Label,
    modo: gtk::Label,
    botones: gtk::Box,
    cuerpo: gtk::Box,
    rollo: gtk::ScrolledWindow,
    /// Lo que se está viendo: el archivo y si es lo preparado.
    pub actual: RefCell<Option<(Entrada, bool)>>,
    diff: RefCell<DiffArchivo>,
    pub ventana: RefCell<Weak<Ventana>>,
}

impl VistaDiff {
    pub fn nueva() -> Rc<Self> {
        let titulo = gtk::Label::new(None);
        titulo.set_xalign(0.0);
        titulo.set_ellipsize(pango::EllipsizeMode::Middle);
        titulo.add_css_class("biacodigo-diff-titulo");
        let modo = gtk::Label::new(None);
        modo.add_css_class("terminal-lateral-detalle");
        let hueco = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        hueco.set_hexpand(true);
        let botones = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        let b_cerrar = boton_icono("window-close-symbolic", "Volver al editor (Escape)");
        b_cerrar.add_css_class("mini");
        let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        cabeza.add_css_class("biacodigo-diff-cabeza");
        cabeza.append(&titulo);
        cabeza.append(&modo);
        cabeza.append(&hueco);
        cabeza.append(&botones);
        cabeza.append(&b_cerrar);
        let cuerpo = gtk::Box::new(gtk::Orientation::Vertical, 10);
        cuerpo.add_css_class("biacodigo-diff-cuerpo");
        let rollo = gtk::ScrolledWindow::builder().vexpand(true).hexpand(true).child(&cuerpo).build();
        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 0);
        raiz.add_css_class("biacodigo-diff");
        raiz.append(&cabeza);
        raiz.append(&rollo);
        let d = Rc::new(Self {
            raiz,
            titulo,
            modo,
            botones,
            cuerpo,
            rollo,
            actual: RefCell::new(None),
            diff: RefCell::default(),
            ventana: RefCell::new(Weak::new()),
        });
        let w = Rc::downgrade(&d);
        b_cerrar.connect_clicked(move |_| {
            if let Some(v) = w.upgrade().and_then(|d| d.ventana.borrow().upgrade()) {
                v.cerrar_diff();
            }
        });
        d
    }

    fn boton(&self, texto: &str, ayuda: &str, f: impl Fn(&Rc<Ventana>) + 'static) -> gtk::Button {
        let b = gtk::Button::with_label(texto);
        b.add_css_class("ajustes-boton");
        b.set_tooltip_text(Some(ayuda));
        let w = self.ventana.borrow().clone();
        b.connect_clicked(move |_| {
            if let Some(v) = w.upgrade() {
                f(&v);
            }
        });
        b
    }

    /// Pinta las diferencias de `e` (`preparado`: las del índice).
    fn poner(&self, e: &Entrada, preparado: bool, a: DiffArchivo) {
        let arriba = self.actual.borrow().as_ref().is_some_and(|(x, p)| x.ruta == e.ruta && *p == preparado);
        let pos = self.rollo.vadjustment().value();
        *self.actual.borrow_mut() = Some((e.clone(), preparado));
        self.titulo.set_text(&e.ruta);
        let letra = e.letra(preparado);
        self.modo.set_text(&format!(
            "{} · {}",
            if preparado { "preparado (lo que entra en el commit)" } else if e.sin_seguir() { "nuevo" } else { "sin preparar" },
            git::que_es(letra)
        ));
        while let Some(h) = self.botones.first_child() {
            self.botones.remove(&h);
        }
        while let Some(h) = self.cuerpo.first_child() {
            self.cuerpo.remove(&h);
        }
        let ruta = e.ruta.clone();
        let r2 = ruta.clone();
        self.botones.append(&self.boton("Abrir", "Abrir el archivo en una pestaña", move |v| {
            if let Some(r) = v.raiz() {
                v.abrir(r.join(&r2), None);
            }
        }));
        if preparado {
            let r = ruta.clone();
            self.botones.append(&self.boton("Quitar el archivo", "Sacarlo entero de lo preparado", move |v| v.quitar(vec![r.clone()])));
        } else {
            if !e.conflicto {
                let x = e.clone();
                self.botones.append(&self.boton("Descartar…", "Perder todos los cambios sin preparar de este archivo", move |v| v.descartar(vec![x.clone()])));
            }
            let r = ruta.clone();
            self.botones.append(&self.boton("Preparar el archivo", "Prepararlo entero", move |v| v.preparar(vec![r.clone()])));
        }
        if a.binario {
            self.cuerpo.append(&nota("Es un archivo binario: no se pueden enseñar sus diferencias."));
        } else if a.vacio() {
            let otro = if preparado { e.sin_preparar() } else { e.preparada() };
            let texto = if preparado { "No queda nada preparado en este archivo." } else { "No quedan cambios sin preparar en este archivo." };
            self.cuerpo.append(&nota(texto));
            if otro {
                let x = e.clone();
                let b = self.boton(if preparado { "Ver lo sin preparar" } else { "Ver lo preparado" }, "", move |v| v.ver_diff(&x, !preparado));
                b.set_halign(gtk::Align::Center);
                self.cuerpo.append(&b);
            }
        }
        let por_trozos = a.por_trozos() && !e.conflicto;
        let mut pintadas = 0;
        for (i, t) in a.trozos.iter().enumerate() {
            if pintadas > MAX_LINEAS {
                self.cuerpo.append(&nota(&format!("… y {} trozos más que no se enseñan.", a.trozos.len() - i)));
                break;
            }
            pintadas += t.lineas.len();
            self.cuerpo.append(&self.trozo(i, t, por_trozos, preparado, &ruta));
        }
        *self.diff.borrow_mut() = a;
        // Tras preparar un trozo, la vista se queda más o menos donde estaba.
        let adj = self.rollo.vadjustment();
        glib::idle_add_local_once(move || adj.set_value(if arriba { pos } else { 0.0 }));
    }

    fn trozo(&self, i: usize, t: &git::Trozo, por_trozos: bool, preparado: bool, ruta: &str) -> gtk::Box {
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 0);
        caja.add_css_class("biacodigo-trozo");
        let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        cabeza.add_css_class("biacodigo-trozo-cabeza");
        // «@@ -10,4 +12,6 @@ fn algo()» → «Línea 12 · fn algo()».
        let contexto = t.cabecera.splitn(3, "@@").nth(2).map(str::trim).unwrap_or("");
        let mut texto = format!("Línea {}", t.primera_cambiada());
        if !contexto.is_empty() {
            texto.push_str(&format!(" · {contexto}"));
        }
        let l = gtk::Label::new(Some(&texto));
        l.set_xalign(0.0);
        l.set_hexpand(true);
        l.set_ellipsize(pango::EllipsizeMode::End);
        l.add_css_class("terminal-lateral-detalle");
        cabeza.append(&l);
        if por_trozos {
            if preparado {
                cabeza.append(&self.boton("Quitar", "Sacar este trozo de lo preparado", move |v| v.trozo_diff(i, Accion::Quitar)));
            } else {
                cabeza.append(&self.boton("Descartar…", "Perder este trozo (vuelve a como estaba)", move |v| v.trozo_diff(i, Accion::Descartar)));
                cabeza.append(&self.boton("Preparar", "Preparar solo este trozo", move |v| v.trozo_diff(i, Accion::Preparar)));
            }
        }
        caja.append(&cabeza);

        let (vista, destinos) = vista_lineas(t);
        let doble = gtk::GestureClick::new();
        let (w, ruta) = (self.ventana.borrow().clone(), ruta.to_string());
        let v2 = vista.clone();
        doble.connect_pressed(move |_, n, x, y| {
            if n != 2 {
                return;
            }
            let (bx, by) = v2.window_to_buffer_coords(gtk::TextWindowType::Widget, x as i32, y as i32);
            let Some(it) = v2.iter_at_location(bx, by) else { return };
            let destino = destinos.get(it.line() as usize).copied().unwrap_or(1);
            if let (Some(v), Some(r)) = (w.upgrade(), w.upgrade().and_then(|v| v.raiz())) {
                v.cerrar_diff();
                v.abrir(r.join(&ruta), Some((destino as i32, 1)));
            }
        });
        vista.add_controller(doble);
        caja.append(&vista);
        caja
    }
}

/// Las líneas de un trozo: «viejo nuevo  ±texto», con fondo verde o rojo. Con
/// la línea del archivo nuevo a la que lleva cada fila (para el doble clic).
pub(super) fn vista_lineas(t: &git::Trozo) -> (gtk::TextView, Vec<u32>) {
    // Las líneas: «viejo nuevo  ±texto», con fondo verde o rojo.
    let vista = gtk::TextView::new();
    vista.set_editable(false);
    vista.set_cursor_visible(false);
    vista.set_monospace(true);
    vista.add_css_class("biacodigo-trozo-texto");
    vista.set_wrap_mode(gtk::WrapMode::None);
    let buf = vista.buffer();
    let tabla = buf.tag_table();
    let etiqueta = |nombre: &str, fondo: Option<&str>, color: Option<&str>| {
        let e = gtk::TextTag::new(Some(nombre));
        if let Some(f) = fondo.and_then(|f| gdk::RGBA::parse(f).ok()) {
            e.set_paragraph_background_rgba(Some(&f));
        }
        if let Some(c) = color.and_then(|c| gdk::RGBA::parse(c).ok()) {
            e.set_foreground_rgba(Some(&c));
        }
        tabla.add(&e);
    };
    etiqueta("mas", Some("rgba(46,194,126,0.16)"), None);
    etiqueta("menos", Some("rgba(237,51,59,0.16)"), None);
    etiqueta("num", None, Some("rgba(150,150,160,0.75)"));
    let (mut viejo, mut nuevo) = (t.viejo, t.nuevo);
    // A qué línea del archivo lleva cada fila (doble clic).
    let mut destinos: Vec<u32> = Vec::new();
    for (n, linea) in t.lineas.iter().enumerate() {
        let (signo, resto) = linea.split_at(linea.chars().next().map_or(0, char::len_utf8));
        let (izq, der, clase, destino) = match signo {
            "+" => {
                nuevo += 1;
                (String::new(), (nuevo - 1).to_string(), Some("mas"), nuevo - 1)
            }
            "-" => {
                viejo += 1;
                (String::new() + &(viejo - 1).to_string(), String::new(), Some("menos"), nuevo.max(1))
            }
            "\\" => (String::new(), String::new(), Some("num"), nuevo.max(1)),
            _ => {
                viejo += 1;
                nuevo += 1;
                ((viejo - 1).to_string(), (nuevo - 1).to_string(), None, nuevo - 1)
            }
        };
        destinos.push(destino);
        let mut fin = buf.end_iter();
        let inicio = fin.offset();
        buf.insert(&mut fin, &format!("{izq:>5} {der:>5} "));
        let a = buf.iter_at_offset(inicio);
        buf.apply_tag_by_name("num", &a, &buf.end_iter());
        let mut fin = buf.end_iter();
        let texto = if signo == "\\" { "(sin salto de línea al final)".to_string() } else { format!("{signo}{resto}") };
        buf.insert(&mut fin, &texto);
        if n + 1 < t.lineas.len() {
            let mut fin = buf.end_iter();
            buf.insert(&mut fin, "\n");
        }
        if let Some(c) = clase {
            let a = buf.iter_at_line(n as i32).unwrap_or(buf.start_iter());
            let mut b = a;
            b.forward_line();
            buf.apply_tag_by_name(c, &a, &b);
        }
    }
    (vista, destinos)
}

fn nota(t: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(t));
    l.add_css_class("terminal-lateral-detalle");
    l.set_wrap(true);
    l.set_margin_top(20);
    l
}

#[derive(Clone, Copy, PartialEq)]
pub enum Accion {
    Preparar,
    Quitar,
    Descartar,
}

impl Ventana {
    /// Enseña las diferencias de un archivo en el centro.
    pub(super) fn ver_diff(self: &Rc<Self>, e: &Entrada, preparado: bool) {
        let Some(raiz) = self.raiz() else { return };
        let (e, w) = (e.clone(), Rc::downgrade(self));
        glib::spawn_future_local(async move {
            let (r, ruta, sin) = (raiz.clone(), e.ruta.clone(), e.sin_seguir());
            let res = gio::spawn_blocking(move || git::diff(&r, &ruta, preparado, sin)).await.unwrap_or_else(|_| Err("git se cortó.".into()));
            let Some(v) = w.upgrade() else { return };
            match res {
                Ok(a) => {
                    v.diferencias.poner(&e, preparado, a);
                    v.pila.set_visible_child(&v.diferencias.raiz);
                    v.win.set_title(Some(&format!("Cambios de {} — {}", e.ruta, super::NOMBRE)));
                }
                Err(m) => v.avisar(&m),
            }
        });
    }

    pub(super) fn diff_visible(&self) -> bool {
        self.pila.visible_child_name().as_deref() == Some("diferencias")
    }

    /// Vuelve a la pestaña de antes (o a «sin pestañas»).
    pub(super) fn cerrar_diff(self: &Rc<Self>) {
        if !self.diff_visible() {
            return;
        }
        self.diferencias.actual.borrow_mut().take();
        let actual = self.actual.borrow().clone();
        match actual {
            Some(p) => self.mostrar(&p),
            None => self.pila.set_visible_child_name(if self.raiz().is_some() { "vacio" } else { "inicio" }),
        }
        self.pintar_titulo();
    }

    /// Con el estado nuevo, la vista de diferencias al día (si está abierta).
    pub(super) fn refrescar_diff(self: &Rc<Self>) {
        if !self.diff_visible() {
            return;
        }
        let Some((viejo, preparado)) = self.diferencias.actual.borrow().clone() else { return };
        // La entrada con sus letras nuevas; si ya no tiene cambios, la de antes
        // (sale «no quedan cambios»).
        let e = self.git.borrow().as_ref().and_then(|g| g.de(&viejo.ruta).cloned()).unwrap_or(Entrada { indice: '.', arbol: '.', ..viejo });
        self.ver_diff(&e, preparado);
    }

    pub(super) fn trozo_diff(self: &Rc<Self>, i: usize, accion: Accion) {
        let Some((e, _)) = self.diferencias.actual.borrow().clone() else { return };
        let parche = git::parche_de(&self.diferencias.diff.borrow(), i);
        let v = self.clone();
        glib::spawn_future_local(async move {
            if accion == Accion::Descartar {
                if !v.sin_guardar_de(&e.ruta) {
                    let (r, _) = dialogo::preguntar(&v.win, "¿Descartar este trozo?", "Lo de este trozo vuelve a como estaba y se pierde.", &[("Cancelar", Tono::Normal), ("Descartar", Tono::Peligro)], None).await;
                    if r != Some(1) {
                        return;
                    }
                } else {
                    v.avisar(&format!("«{}» tiene cambios sin guardar: guárdalos o deshazlos antes.", e.ruta));
                    return;
                }
            }
            let (texto, intento, indice, revertir) = match accion {
                Accion::Preparar => ("Trozo preparado.", "preparar el trozo", true, false),
                Accion::Quitar => ("Trozo quitado de lo preparado.", "quitar el trozo", true, true),
                Accion::Descartar => ("Trozo descartado.", "descartar el trozo", false, true),
            };
            v.con_git(texto, intento, move |r| git::aplicar(r, &parche, indice, revertir).map(|_| String::new()));
        });
    }

    fn sin_guardar_de(&self, rel: &str) -> bool {
        let raiz = self.raiz_o_vacia();
        self.pestanas.borrow().iter().any(|p| p.doc.buf.is_modified() && p.doc.ruta().is_some_and(|r| super::proyecto::relativa(&raiz, &r) == rel))
    }
}
