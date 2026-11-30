//! Paleta de órdenes (Ctrl+Mayús+P): un buscador en medio de la ventana con
//! todo lo que se puede hacer. La búsqueda perdona: «dvd» encuentra «Dividir
//! a la derecha» y da igual poner o no los acentos.
//!
//! También sirve de formulario corto (rellenar los huecos de una orden
//! guardada, ponerle nombre a una orden que se guarda).

use gtk::prelude::*;
use gtk::{gdk, glib, pango};
use std::cell::RefCell;
use std::rc::Rc;

/// Quita acentos y pasa a minúsculas.
fn normal(c: char) -> char {
    let c = c.to_lowercase().next().unwrap_or(c);
    match c {
        'á' | 'à' | 'ä' | 'â' => 'a',
        'é' | 'è' | 'ë' | 'ê' => 'e',
        'í' | 'ì' | 'ï' | 'î' => 'i',
        'ó' | 'ò' | 'ö' | 'ô' => 'o',
        'ú' | 'ù' | 'ü' | 'û' => 'u',
        'ñ' => 'n',
        _ => c,
    }
}

/// ¿Encaja `consulta` con `texto` (sus letras, en orden)? Más puntos si van
/// seguidas o al principio de palabra. `None` si no encaja.
pub fn puntuar(consulta: &str, texto: &str) -> Option<i32> {
    let q: Vec<char> = consulta.chars().filter(|c| !c.is_whitespace()).map(normal).collect();
    if q.is_empty() {
        return Some(0);
    }
    let t: Vec<char> = texto.chars().map(normal).collect();
    let mut puntos = 0;
    let mut j = 0;
    let mut anterior: Option<usize> = None;
    for (i, &c) in t.iter().enumerate() {
        if j < q.len() && c == q[j] {
            puntos += 10;
            if anterior == Some(i.wrapping_sub(1)) {
                puntos += 15;
            }
            if i == 0 || !t[i - 1].is_alphanumeric() {
                puntos += 20;
            }
            if let Some(a) = anterior {
                puntos -= (i - a - 1).min(10) as i32;
            }
            anterior = Some(i);
            j += 1;
        }
    }
    if j < q.len() {
        return None;
    }
    // Lo escrito tal cual al principio: lo mejor.
    let qs: String = q.iter().collect();
    let ts: String = t.iter().collect();
    if ts.starts_with(&qs) {
        puntos += 40;
    } else if ts.contains(&qs) {
        puntos += 20;
    }
    Some(puntos)
}

/// Un elemento de la lista.
#[derive(Clone)]
pub struct Elemento {
    pub titulo: String,
    pub detalle: String,
    pub atajo: String,
    pub icono: &'static str,
    /// Orden de los grupos cuando no se ha escrito nada (o empatan).
    pub grupo: u8,
    /// Solo sale al escribir algo (el historial, por ejemplo).
    pub solo_buscando: bool,
    pub hacer: Rc<dyn Fn()>,
}

type AlAceptar = Rc<dyn Fn(Vec<(String, String)>, bool)>;

pub struct Paleta {
    pub raiz: gtk::Box,
    pila: gtk::Stack,
    buscador: gtk::SearchEntry,
    lista: gtk::ListBox,
    rollo: gtk::ScrolledWindow,
    elementos: RefCell<Vec<Elemento>>,
    visibles: RefCell<Vec<usize>>,
    /// Lo que estaba escrito la última vez que se filtró.
    filtrado: RefCell<String>,
    // Formulario
    titulo: gtk::Label,
    detalle: gtk::Label,
    campos: gtk::Box,
    entradas: RefCell<Vec<(String, gtk::Entry)>>,
    aceptar: gtk::Button,
    ejecutar: gtk::Button,
    al_aceptar: RefCell<Option<AlAceptar>>,
    /// Al cerrarse (para devolver el foco al panel).
    pub al_cerrar: RefCell<Option<Rc<dyn Fn()>>>,
}

const MAX_FILAS: usize = 80;

impl Paleta {
    pub fn nueva() -> Rc<Paleta> {
        let buscador = gtk::SearchEntry::new();
        buscador.set_placeholder_text(Some("¿Qué quieres hacer? (acciones, órdenes guardadas, historial, temas…)"));
        buscador.set_hexpand(true);
        buscador.set_search_delay(40);
        let lista = gtk::ListBox::new();
        lista.add_css_class("terminal-paleta-lista");
        lista.set_selection_mode(gtk::SelectionMode::Single);
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(380)
            .child(&lista)
            .build();
        let pagina_lista = gtk::Box::new(gtk::Orientation::Vertical, 6);
        pagina_lista.append(&buscador);
        pagina_lista.append(&rollo);
        let rollo = rollo.clone();

        let titulo = gtk::Label::new(None);
        titulo.add_css_class("terminal-paleta-titulo");
        titulo.set_xalign(0.0);
        let detalle = gtk::Label::new(None);
        detalle.add_css_class("terminal-paleta-detalle");
        detalle.set_xalign(0.0);
        detalle.set_wrap(true);
        detalle.set_wrap_mode(pango::WrapMode::WordChar);
        detalle.set_selectable(false);
        let campos = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let aceptar = gtk::Button::with_label("Escribir en la terminal");
        aceptar.add_css_class("terminal-paleta-boton");
        aceptar.add_css_class("destacado");
        let ejecutar = gtk::Button::with_label("Ejecutar");
        ejecutar.add_css_class("terminal-paleta-boton");
        ejecutar.set_tooltip_text(Some("Ctrl+Intro"));
        let cancelar = gtk::Button::with_label("Cancelar");
        cancelar.add_css_class("terminal-paleta-boton");
        let botones = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        botones.set_halign(gtk::Align::End);
        botones.append(&cancelar);
        botones.append(&ejecutar);
        botones.append(&aceptar);
        let pagina_form = gtk::Box::new(gtk::Orientation::Vertical, 8);
        pagina_form.append(&titulo);
        pagina_form.append(&detalle);
        pagina_form.append(&campos);
        pagina_form.append(&botones);

        let pila = gtk::Stack::new();
        pila.add_named(&pagina_lista, Some("lista"));
        pila.add_named(&pagina_form, Some("formulario"));
        pila.set_vhomogeneous(false);
        pila.set_interpolate_size(true);

        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 0);
        raiz.add_css_class("terminal-paleta");
        raiz.set_halign(gtk::Align::Center);
        raiz.set_valign(gtk::Align::Start);
        raiz.set_margin_top(52);
        raiz.set_size_request(560, -1);
        raiz.append(&pila);
        raiz.set_visible(false);

        let p = Rc::new(Paleta {
            raiz,
            pila,
            buscador,
            lista,
            rollo,
            elementos: RefCell::default(),
            visibles: RefCell::default(),
            filtrado: RefCell::default(),
            titulo,
            detalle,
            campos,
            entradas: RefCell::default(),
            aceptar,
            ejecutar,
            al_aceptar: RefCell::default(),
            al_cerrar: RefCell::default(),
        });
        p.conectar(&cancelar);
        p
    }

    fn conectar(self: &Rc<Self>, cancelar: &gtk::Button) {
        let debil = Rc::downgrade(self);
        self.buscador.connect_search_changed({
            let p = debil.clone();
            move |_| {
                if let Some(p) = p.upgrade() {
                    p.filtrar();
                }
            }
        });
        self.buscador.connect_activate({
            let p = debil.clone();
            move |b| {
                if let Some(p) = p.upgrade() {
                    // Un Intro rápido llega antes que el filtro (que espera un poco):
                    // filtrar ya, para no hacer lo primero de la lista sin filtrar.
                    if *p.filtrado.borrow() != b.text().as_str() {
                        p.filtrar();
                    }
                    p.elegir(p.lista.selected_row().map_or(0, |f| f.index() as usize));
                }
            }
        });
        self.buscador.connect_stop_search({
            let p = debil.clone();
            move |_| {
                if let Some(p) = p.upgrade() {
                    p.cerrar();
                }
            }
        });
        let teclas = gtk::EventControllerKey::new();
        teclas.set_propagation_phase(gtk::PropagationPhase::Capture);
        teclas.connect_key_pressed({
            let p = debil.clone();
            move |_, tecla, _, _| {
                let Some(p) = p.upgrade() else { return glib::Propagation::Proceed };
                let paso = match tecla {
                    gdk::Key::Down | gdk::Key::Tab => 1,
                    gdk::Key::Up | gdk::Key::ISO_Left_Tab => -1,
                    gdk::Key::Page_Down => 8,
                    gdk::Key::Page_Up => -8,
                    _ => return glib::Propagation::Proceed,
                };
                p.mover(paso);
                glib::Propagation::Stop
            }
        });
        self.buscador.add_controller(teclas);
        self.lista.connect_row_activated({
            let p = debil.clone();
            move |_, fila| {
                if let Some(p) = p.upgrade() {
                    p.elegir(fila.index() as usize);
                }
            }
        });

        // Formulario
        let aceptar = {
            let p = debil.clone();
            move |ejecutar: bool| {
                let Some(p) = p.upgrade() else { return };
                let valores: Vec<(String, String)> =
                    p.entradas.borrow().iter().map(|(n, e)| (n.clone(), e.text().to_string())).collect();
                let f = p.al_aceptar.borrow().clone();
                p.cerrar();
                if let Some(f) = f {
                    f(valores, ejecutar);
                }
            }
        };
        self.aceptar.connect_clicked({
            let a = aceptar.clone();
            move |_| a(false)
        });
        self.ejecutar.connect_clicked({
            let a = aceptar.clone();
            move |_| a(true)
        });
        cancelar.connect_clicked({
            let p = debil.clone();
            move |_| {
                if let Some(p) = p.upgrade() {
                    p.cerrar();
                }
            }
        });
        // Esc cierra en cualquier página.
        let teclas = gtk::EventControllerKey::new();
        teclas.connect_key_pressed({
            let p = debil.clone();
            move |_, tecla, _, _| {
                if tecla == gdk::Key::Escape
                    && let Some(p) = p.upgrade()
                {
                    p.cerrar();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            }
        });
        self.raiz.add_controller(teclas);
        // Si el foco se va a otra parte (clic fuera), se cierra.
        let foco = gtk::EventControllerFocus::new();
        foco.connect_leave({
            let p = debil;
            move |_| {
                let p = p.clone();
                glib::idle_add_local_once(move || {
                    if let Some(p) = p.upgrade()
                        && p.raiz.is_visible()
                        && !p.raiz.has_focus()
                        && p.raiz.focus_child().is_none()
                    {
                        p.cerrar();
                    }
                });
            }
        });
        self.raiz.add_controller(foco);
    }

    /// Lo que dice el buscador vacío.
    pub fn poner_ayuda(&self, texto: &str) {
        self.buscador.set_placeholder_text(Some(texto));
    }

    pub fn abierta(&self) -> bool {
        self.raiz.is_visible()
    }

    pub fn cerrar(&self) {
        if !self.raiz.is_visible() {
            return;
        }
        self.raiz.set_visible(false);
        self.elementos.borrow_mut().clear();
        *self.al_aceptar.borrow_mut() = None;
        let f = self.al_cerrar.borrow().clone();
        if let Some(f) = f {
            f();
        }
    }

    /// Abre la lista con estos elementos.
    pub fn abrir_lista(&self, elementos: Vec<Elemento>) {
        *self.elementos.borrow_mut() = elementos;
        self.pila.set_visible_child_name("lista");
        self.raiz.set_visible(true);
        self.buscador.set_text("");
        self.filtrar();
        self.buscador.grab_focus();
    }

    fn filtrar(&self) {
        let consulta = self.buscador.text().to_string();
        *self.filtrado.borrow_mut() = consulta.clone();
        let buscando = !consulta.trim().is_empty();
        let elementos = self.elementos.borrow();
        let mut puestos: Vec<(i32, u8, usize)> = elementos
            .iter()
            .enumerate()
            .filter(|(_, e)| buscando || !e.solo_buscando)
            .filter_map(|(i, e)| {
                let p = puntuar(&consulta, &e.titulo).or_else(|| puntuar(&consulta, &e.detalle).map(|p| p / 3))?;
                Some((p, e.grupo, i))
            })
            .collect();
        if buscando {
            puestos.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
        } else {
            puestos.sort_by(|a, b| a.1.cmp(&b.1).then(a.2.cmp(&b.2)));
        }
        puestos.truncate(MAX_FILAS);
        self.lista.remove_all();
        for &(_, _, i) in &puestos {
            self.lista.append(&fila(&elementos[i]));
        }
        *self.visibles.borrow_mut() = puestos.into_iter().map(|(_, _, i)| i).collect();
        self.lista.select_row(self.lista.row_at_index(0).as_ref());
    }

    fn mover(&self, paso: i32) {
        let n = self.visibles.borrow().len() as i32;
        if n == 0 {
            return;
        }
        let i = self.lista.selected_row().map_or(0, |f| f.index());
        let nuevo = (i + paso).clamp(0, n - 1);
        if let Some(f) = self.lista.row_at_index(nuevo) {
            self.lista.select_row(Some(&f));
            // Que la fila elegida se vea.
            let adj = self.rollo.vadjustment();
            if let Some(b) = f.compute_bounds(&self.lista) {
                let (y, h) = (b.y() as f64, b.height() as f64);
                if y < adj.value() {
                    adj.set_value(y);
                } else if y + h > adj.value() + adj.page_size() {
                    adj.set_value(y + h - adj.page_size());
                }
            }
        }
    }

    fn elegir(&self, i: usize) {
        let hacer = {
            let visibles = self.visibles.borrow();
            let Some(&e) = visibles.get(i) else { return };
            self.elementos.borrow().get(e).map(|e| e.hacer.clone())
        };
        self.cerrar();
        if let Some(h) = hacer {
            h();
        }
    }

    /// Un formulario: `campos` = (nombre, valor inicial). Con `ejecutar`,
    /// sale también el botón de ejecutar (Ctrl+Intro).
    pub fn abrir_formulario(
        &self,
        titulo: &str,
        detalle: &str,
        campos: Vec<(String, String)>,
        boton: &str,
        con_ejecutar: bool,
        al_aceptar: impl Fn(Vec<(String, String)>, bool) + 'static,
    ) {
        self.titulo.set_text(titulo);
        self.detalle.set_text(detalle);
        self.detalle.set_visible(!detalle.is_empty());
        self.aceptar.set_label(boton);
        self.ejecutar.set_visible(con_ejecutar);
        while let Some(h) = self.campos.first_child() {
            self.campos.remove(&h);
        }
        let mut entradas = Vec::new();
        let n = campos.len();
        for (i, (nombre, valor)) in campos.into_iter().enumerate() {
            let etiqueta = gtk::Label::new(Some(&nombre));
            etiqueta.set_xalign(0.0);
            etiqueta.add_css_class("terminal-paleta-campo");
            let entrada = gtk::Entry::new();
            entrada.set_text(&valor);
            entrada.set_hexpand(true);
            let ultimo = i + 1 == n;
            let aceptar = self.aceptar.clone();
            let ejecutar = self.ejecutar.clone();
            // Intro pasa al siguiente; en el último, acepta.
            entrada.connect_activate({
                let aceptar = aceptar.clone();
                move |e| {
                    if ultimo {
                        aceptar.emit_clicked();
                        return;
                    }
                    let mut sig = e.next_sibling();
                    while let Some(s) = sig {
                        if s.is::<gtk::Entry>() {
                            s.grab_focus();
                            break;
                        }
                        sig = s.next_sibling();
                    }
                }
            });
            // Ctrl+Intro ejecuta (antes de que la entrada se quede el Intro).
            let teclas = gtk::EventControllerKey::new();
            teclas.set_propagation_phase(gtk::PropagationPhase::Capture);
            teclas.connect_key_pressed(move |_, tecla, _, estado| {
                if matches!(tecla, gdk::Key::Return | gdk::Key::KP_Enter)
                    && estado.contains(gdk::ModifierType::CONTROL_MASK)
                    && ejecutar.is_visible()
                {
                    ejecutar.emit_clicked();
                    return glib::Propagation::Stop;
                }
                glib::Propagation::Proceed
            });
            entrada.add_controller(teclas);
            self.campos.append(&etiqueta);
            self.campos.append(&entrada);
            entradas.push((nombre, entrada));
        }
        *self.al_aceptar.borrow_mut() = Some(Rc::new(al_aceptar));
        self.pila.set_visible_child_name("formulario");
        self.raiz.set_visible(true);
        match entradas.first() {
            Some((_, e)) => {
                e.grab_focus();
                e.select_region(0, -1);
            }
            None => {
                self.aceptar.grab_focus();
            }
        }
        *self.entradas.borrow_mut() = entradas;
    }
}

fn fila(e: &Elemento) -> gtk::ListBoxRow {
    let icono = gtk::Image::from_icon_name(e.icono);
    icono.add_css_class("terminal-paleta-icono");
    let titulo = gtk::Label::new(Some(&e.titulo));
    titulo.set_xalign(0.0);
    titulo.set_ellipsize(pango::EllipsizeMode::End);
    titulo.set_max_width_chars(40);
    let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    col.set_hexpand(true);
    col.append(&titulo);
    if !e.detalle.is_empty() {
        let d = gtk::Label::new(Some(e.detalle.lines().next().unwrap_or("")));
        d.set_xalign(0.0);
        d.set_ellipsize(pango::EllipsizeMode::End);
        d.set_max_width_chars(48);
        d.add_css_class("terminal-paleta-detalle");
        col.append(&d);
    }
    let caja = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    caja.append(&icono);
    caja.append(&col);
    if !e.atajo.is_empty() {
        let a = gtk::Label::new(Some(&e.atajo));
        a.add_css_class("terminal-paleta-atajo");
        caja.append(&a);
    }
    let f = gtk::ListBoxRow::new();
    f.set_child(Some(&caja));
    f
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn busqueda_que_perdona() {
        assert!(puntuar("dvd", "Dividir a la derecha").is_some());
        assert!(puntuar("dividir", "Dividir hacia abajo").is_some());
        assert!(puntuar("pestana", "Nueva pestaña").is_some());
        assert!(puntuar("TEMA", "Tema: Nord").is_some());
        assert_eq!(puntuar("xyz", "Nueva pestaña"), None);
        assert_eq!(puntuar("", "lo que sea"), Some(0));
        // Lo que empieza igual gana a lo que solo tiene las letras sueltas.
        let a = puntuar("nue", "Nueva pestaña").unwrap();
        let b = puntuar("nue", "Abrir una ventana nueva").unwrap();
        assert!(a > b, "{a} {b}");
        // Letras al principio de palabra puntúan más que sueltas.
        let a = puntuar("np", "Nueva pestaña").unwrap();
        let b = puntuar("np", "Ningún pago").unwrap();
        assert!(a >= b);
    }
}
