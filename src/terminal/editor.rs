//! Editor de órdenes (como Warp): una tarjeta abajo del panel donde se
//! escribe la orden con ratón, varias líneas, colores, sugerencia gris del
//! historial (→ la acepta), Tab para completar y ↑/↓ para el historial.
//!
//! Solo está mientras el shell espera una orden (lo dicen las marcas de la
//! fase 3). En cuanto algo corre (ssh, python, la contraseña de sudo…), se
//! esconde y las teclas van directas al programa, como siempre.

use super::completar::{self, Candidato};
use super::situacion;
use gtk::prelude::*;
use gtk::{gdk, glib};
use sourceview5::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::BTreeSet;
use std::path::PathBuf;
use std::rc::Rc;

const MAX_HISTORIAL: usize = 2000;
const MAX_LISTA: usize = 60;

type Llamada<T> = RefCell<Option<Rc<dyn Fn(T)>>>;

pub struct Editor {
    pub raiz: gtk::Box,
    pub vista: sourceview5::View,
    buf: sourceview5::Buffer,
    sombra: gtk::Label,
    carpeta: gtk::Label,
    rama: gtk::Label,
    globo: gtk::Popover,
    lista: gtk::ListBox,
    candidatos: RefCell<Vec<Candidato>>,
    /// Dónde empieza (en bytes) la palabra que se completa.
    inicio_palabra: Cell<usize>,
    historial: RefCell<Vec<String>>,
    /// Lo mandado en esta sesión, tal cual (bash guarda las de varias líneas partidas).
    enviados: RefCell<Vec<String>>,
    pos_historial: Cell<Option<usize>>,
    borrador: RefCell<String>,
    sugerida: RefCell<Option<String>>,
    programas: RefCell<Option<Rc<BTreeSet<String>>>>,
    carpeta_actual: RefCell<Option<String>>,
    /// Lo cambia el propio editor (historial, completar): no es la persona.
    cambiando: Cell<bool>,
    /// La orden que se manda al shell.
    pub al_enviar: Llamada<String>,
    /// Teclas que van al shell aunque se esté en el editor (Ctrl+C, Ctrl+D, Ctrl+L).
    pub al_shell: Llamada<&'static [u8]>,
    /// Ctrl+R: buscar en el historial.
    pub al_buscar: Llamada<()>,
    /// «# lo que quiero» + Intro: se le pregunta a BIA en vez de ejecutar.
    pub al_preguntar: Llamada<String>,
    /// El editor recibió el foco.
    pub al_foco: Llamada<()>,
}

fn llamar<T>(f: &Llamada<T>, x: T) {
    let f = f.borrow().clone();
    if let Some(f) = f {
        f(x);
    }
}

impl Editor {
    pub fn nuevo() -> Rc<Editor> {
        let buf = sourceview5::Buffer::new(None::<&gtk::TextTagTable>);
        buf.set_highlight_syntax(true);
        buf.set_highlight_matching_brackets(true);
        if let Some(l) = sourceview5::LanguageManager::default().language("sh") {
            buf.set_language(Some(&l));
        }
        if let Some(e) = super::colores::esquema_editor() {
            buf.set_style_scheme(Some(&e));
        }
        {
            let b = buf.downgrade();
            super::colores::al_cambiar_tema(move || {
                if let (Some(b), Some(e)) = (b.upgrade(), super::colores::esquema_editor()) {
                    b.set_style_scheme(Some(&e));
                }
            });
        }
        let vista = sourceview5::View::with_buffer(&buf);
        vista.add_css_class("terminal-editor-vista");
        vista.set_monospace(true);
        vista.set_wrap_mode(gtk::WrapMode::WordChar);
        vista.set_accepts_tab(false);
        vista.set_hexpand(true);
        vista.set_top_margin(2);
        vista.set_bottom_margin(2);

        // La sugerencia gris va encima, justo detrás del texto.
        let sombra = gtk::Label::new(None);
        sombra.add_css_class("terminal-editor-sombra");
        sombra.set_halign(gtk::Align::Start);
        sombra.set_valign(gtk::Align::Start);
        sombra.set_can_target(false);
        sombra.set_visible(false);
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .max_content_height(220)
            .child(&vista)
            .hexpand(true)
            .build();
        let encima = gtk::Overlay::new();
        encima.set_child(Some(&rollo));
        encima.add_overlay(&sombra);
        encima.set_hexpand(true);

        let flecha = gtk::Label::new(Some("❯"));
        flecha.add_css_class("terminal-editor-flecha");
        flecha.set_valign(gtk::Align::Start);
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        fila.append(&flecha);
        fila.append(&encima);

        let carpeta = gtk::Label::new(None);
        carpeta.add_css_class("terminal-editor-carpeta");
        carpeta.set_ellipsize(gtk::pango::EllipsizeMode::Start);
        let rama = gtk::Label::new(None);
        rama.add_css_class("terminal-editor-rama");
        let ayuda = gtk::Label::new(Some("Intro ejecuta · Mayús+Intro, otra línea · Tab completa · Ctrl+R historial · # pregunta a BIA"));
        ayuda.add_css_class("terminal-editor-ayuda");
        ayuda.set_hexpand(true);
        ayuda.set_xalign(1.0);
        ayuda.set_ellipsize(gtk::pango::EllipsizeMode::End);
        let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 10);
        cabeza.append(&carpeta);
        cabeza.append(&rama);
        cabeza.append(&ayuda);

        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 2);
        raiz.add_css_class("terminal-editor");
        raiz.append(&cabeza);
        raiz.append(&fila);
        raiz.set_visible(false);

        // Lista de candidatos al completar.
        let lista = gtk::ListBox::new();
        lista.add_css_class("terminal-editor-lista");
        lista.set_selection_mode(gtk::SelectionMode::Single);
        lista.set_can_focus(false);
        let rollo_lista = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .propagate_natural_height(true)
            .propagate_natural_width(true)
            .max_content_height(260)
            .child(&lista)
            .build();
        let globo = gtk::Popover::new();
        globo.add_css_class("globo");
        globo.add_css_class("terminal-editor-globo");
        globo.set_autohide(false);
        globo.set_has_arrow(false);
        globo.set_position(gtk::PositionType::Top);
        globo.set_can_focus(false);
        globo.set_child(Some(&rollo_lista));
        // Cuelga de la tarjeta (una caja) y no del TextView: al destruirse, el
        // TextView no sabe soltar hijos ajenos y se queda en un bucle de avisos.
        globo.set_parent(&raiz);

        let e = Rc::new(Editor {
            raiz,
            vista,
            buf,
            sombra,
            carpeta,
            rama,
            globo,
            lista,
            candidatos: RefCell::default(),
            inicio_palabra: Cell::new(0),
            historial: RefCell::default(),
            enviados: RefCell::default(),
            pos_historial: Cell::new(None),
            borrador: RefCell::default(),
            sugerida: RefCell::default(),
            programas: RefCell::default(),
            carpeta_actual: RefCell::default(),
            cambiando: Cell::new(false),
            al_enviar: RefCell::default(),
            al_shell: RefCell::default(),
            al_buscar: RefCell::default(),
            al_preguntar: RefCell::default(),
            al_foco: RefCell::default(),
        });
        e.conectar();
        e
    }

    fn conectar(self: &Rc<Self>) {
        let debil = Rc::downgrade(self);
        let teclas = gtk::EventControllerKey::new();
        // Antes que el TextView, que se quedaría Intro, Tab y las flechas.
        teclas.set_propagation_phase(gtk::PropagationPhase::Capture);
        teclas.connect_key_pressed({
            let e = debil.clone();
            move |_, tecla, _, estado| {
                let Some(e) = e.upgrade() else { return glib::Propagation::Proceed };
                if e.tecla(tecla, estado) { glib::Propagation::Stop } else { glib::Propagation::Proceed }
            }
        });
        self.vista.add_controller(teclas);

        self.buf.connect_changed({
            let e = debil.clone();
            move |_| {
                if let Some(e) = e.upgrade() {
                    if !e.cambiando.get() {
                        e.pos_historial.set(None);
                        e.globo.popdown();
                    }
                    e.sugerir();
                }
            }
        });
        // Mover el cursor fuera del final quita la sugerencia.
        self.buf.connect_notify_local(Some("cursor-position"), {
            let e = debil.clone();
            move |_, _| {
                if let Some(e) = e.upgrade() {
                    e.sugerir();
                }
            }
        });
        self.lista.connect_row_activated({
            let e = debil.clone();
            move |_, fila| {
                if let Some(e) = e.upgrade() {
                    e.aceptar(fila.index() as usize);
                }
            }
        });
        let foco = gtk::EventControllerFocus::new();
        foco.connect_enter({
            let e = debil.clone();
            move |_| {
                if let Some(e) = e.upgrade() {
                    llamar(&e.al_foco, ());
                }
            }
        });
        foco.connect_leave({
            let e = debil;
            move |_| {
                if let Some(e) = e.upgrade() {
                    e.globo.popdown();
                }
            }
        });
        self.vista.add_controller(foco);
    }

    // ── Lo que pide el panel ─────────────────────────────────────────

    pub fn visible(&self) -> bool {
        self.raiz.is_visible()
    }

    pub fn mostrar(&self, si: bool) {
        if !si {
            self.globo.popdown();
        }
        self.raiz.set_visible(si);
    }

    pub fn enfocar(&self) {
        self.vista.grab_focus();
    }

    pub fn tiene_foco(&self) -> bool {
        self.vista.is_focus()
    }

    /// Carpeta y rama del shell (para la cabecera y para completar rutas).
    pub fn poner_contexto(&self, carpeta: Option<String>, rama: Option<String>) {
        self.carpeta.set_text(&carpeta.as_deref().map(situacion::ruta_bonita).unwrap_or_default());
        self.rama.set_visible(rama.is_some());
        self.rama.set_text(&rama.map(|r| format!("⎇ {r}")).unwrap_or_default());
        *self.carpeta_actual.borrow_mut() = carpeta;
    }

    /// Relee el historial del shell (más nuevo primero).
    pub fn cargar_historial(&self) {
        let mut h = situacion::historial(&super::situacion::shell(), MAX_HISTORIAL);
        for e in self.enviados.borrow().iter() {
            h.retain(|x| x != e);
            h.insert(0, e.clone());
        }
        *self.historial.borrow_mut() = h;
    }

    pub fn texto(&self) -> String {
        let (a, b) = self.buf.bounds();
        self.buf.text(&a, &b, false).to_string()
    }

    fn poner_texto(&self, texto: &str) {
        self.cambiando.set(true);
        self.buf.set_text(texto);
        self.buf.place_cursor(&self.buf.end_iter());
        self.cambiando.set(false);
    }

    /// Mete texto donde está el cursor (desde la barra lateral, por ejemplo).
    pub fn insertar(&self, texto: &str) {
        self.buf.insert_at_cursor(texto);
        self.enfocar();
    }

    pub fn pegar(&self) {
        self.vista.emit_paste_clipboard();
    }

    /// Copia lo seleccionado en el editor; `false` si no había nada.
    pub fn copiar(&self) -> bool {
        if self.buf.has_selection() {
            self.vista.emit_copy_clipboard();
            true
        } else {
            false
        }
    }

    // ── Teclas ───────────────────────────────────────────────────────

    fn tecla(&self, tecla: gdk::Key, estado: gdk::ModifierType) -> bool {
        let ctrl = estado.contains(gdk::ModifierType::CONTROL_MASK);
        let mayus = estado.contains(gdk::ModifierType::SHIFT_MASK);
        let alt = estado.contains(gdk::ModifierType::ALT_MASK);
        let lista = self.globo.is_visible();
        if ctrl && mayus {
            // Los atajos de la ventana (Ctrl+Mayús+…) no son del editor.
            return false;
        }
        match tecla {
            gdk::Key::Return | gdk::Key::KP_Enter => {
                if lista {
                    self.aceptar(self.elegido());
                } else if mayus || self.texto_hasta_cursor().ends_with('\\') {
                    return false;
                } else {
                    self.enviar();
                }
            }
            gdk::Key::Tab if !ctrl => {
                if lista {
                    self.mover_lista(1);
                } else {
                    self.completar();
                }
            }
            gdk::Key::ISO_Left_Tab if lista => self.mover_lista(-1),
            gdk::Key::Up if lista => self.mover_lista(-1),
            gdk::Key::Down if lista => self.mover_lista(1),
            gdk::Key::Up if !ctrl && !alt && self.en_primera_linea() => self.historial_paso(true),
            gdk::Key::Down if !ctrl && !alt && self.en_ultima_linea() => self.historial_paso(false),
            gdk::Key::Escape if lista => self.globo.popdown(),
            gdk::Key::Right | gdk::Key::End if !ctrl && !alt && self.sugerida.borrow().is_some() && self.al_final() => {
                self.aceptar_sugerencia()
            }
            gdk::Key::c if ctrl => {
                if self.buf.has_selection() {
                    return false;
                }
                if self.texto().is_empty() {
                    llamar(&self.al_shell, b"\x03".as_slice());
                } else {
                    self.poner_texto("");
                }
            }
            gdk::Key::d if ctrl && self.texto().is_empty() => llamar(&self.al_shell, b"\x04".as_slice()),
            gdk::Key::l if ctrl => llamar(&self.al_shell, b"\x0c".as_slice()),
            gdk::Key::r if ctrl => llamar(&self.al_buscar, ()),
            // Las de readline de siempre.
            gdk::Key::a if ctrl => self.ir(true),
            gdk::Key::e if ctrl => self.ir(false),
            gdk::Key::u if ctrl => self.borrar_hasta(true),
            gdk::Key::k if ctrl => self.borrar_hasta(false),
            gdk::Key::w if ctrl => self.borrar_palabra(),
            _ => {
                if lista && !teclas_neutras(tecla) {
                    self.globo.popdown();
                }
                return false;
            }
        }
        true
    }

    fn cursor(&self) -> gtk::TextIter {
        self.buf.iter_at_mark(&self.buf.get_insert())
    }

    fn texto_hasta_cursor(&self) -> String {
        self.buf.text(&self.buf.start_iter(), &self.cursor(), false).to_string()
    }

    fn al_final(&self) -> bool {
        self.cursor().is_end()
    }

    /// ¿El cursor está en la primera fila que se ve (con el texto partido por el ancho)?
    fn en_primera_linea(&self) -> bool {
        self.vista.iter_location(&self.cursor()).y() == self.vista.iter_location(&self.buf.start_iter()).y()
    }

    fn en_ultima_linea(&self) -> bool {
        self.vista.iter_location(&self.cursor()).y() == self.vista.iter_location(&self.buf.end_iter()).y()
    }

    /// Ctrl+A / Ctrl+E: principio o final de la línea.
    fn ir(&self, principio: bool) {
        let mut c = self.cursor();
        if principio {
            c.set_line_offset(0);
        } else if !c.ends_line() {
            c.forward_to_line_end();
        }
        self.buf.place_cursor(&c);
    }

    fn borrar_hasta(&self, principio: bool) {
        let c = self.cursor();
        let mut otro = c;
        if principio {
            otro.set_line_offset(0);
        } else if !otro.ends_line() {
            otro.forward_to_line_end();
        }
        let (mut a, mut b) = if principio { (otro, c) } else { (c, otro) };
        self.buf.delete(&mut a, &mut b);
    }

    fn borrar_palabra(&self) {
        let mut fin = self.cursor();
        let mut ini = fin;
        // Espacios de detrás y luego la palabra (hasta el espacio anterior).
        while ini.backward_char() {
            if !ini.char().is_whitespace() {
                ini.forward_char();
                break;
            }
        }
        while ini.backward_char() {
            if ini.char().is_whitespace() {
                ini.forward_char();
                break;
            }
        }
        self.buf.delete(&mut ini, &mut fin);
    }

    // ── Enviar ───────────────────────────────────────────────────────

    fn enviar(&self) {
        let texto = self.texto();
        // «# …»: una pregunta para BIA, no una orden.
        if let Some(deseo) = texto.trim_start().strip_prefix('#')
            && !deseo.trim().is_empty()
            && self.al_preguntar.borrow().is_some()
        {
            self.poner_texto("");
            llamar(&self.al_preguntar, deseo.trim().to_string());
            return;
        }
        if !texto.trim().is_empty() {
            let mut h = self.historial.borrow_mut();
            h.retain(|x| *x != texto);
            h.insert(0, texto.clone());
            let mut e = self.enviados.borrow_mut();
            e.retain(|x| *x != texto);
            e.push(texto.clone());
            if e.len() > 200 {
                e.remove(0);
            }
        }
        self.poner_texto("");
        self.pos_historial.set(None);
        llamar(&self.al_enviar, texto);
    }

    // ── Historial ────────────────────────────────────────────────────

    /// ↑ (más viejo) o ↓ (más nuevo), entre las que empiezan como lo escrito.
    fn historial_paso(&self, atras: bool) {
        let h = self.historial.borrow();
        if self.pos_historial.get().is_none() {
            if !atras {
                return;
            }
            *self.borrador.borrow_mut() = self.texto();
        }
        let filtro = self.borrador.borrow().clone();
        let vale = |i: &usize| h[*i].starts_with(&filtro) && h[*i] != filtro;
        let nuevo = match (self.pos_historial.get(), atras) {
            (None, _) => (0..h.len()).find(vale),
            (Some(p), true) => (p + 1..h.len()).find(vale),
            (Some(p), false) => (0..p).rev().find(vale),
        };
        match nuevo {
            Some(i) => {
                let t = h[i].clone();
                drop(h);
                self.pos_historial.set(Some(i));
                self.poner_texto(&t);
            }
            None if !atras => {
                // Más allá de la más nueva: lo que se estaba escribiendo.
                drop(h);
                let b = self.borrador.borrow().clone();
                self.pos_historial.set(None);
                self.poner_texto(&b);
            }
            None => {}
        }
    }

    // ── Sugerencia gris ──────────────────────────────────────────────

    fn sugerir(&self) {
        let texto = self.texto();
        let sug = if self.al_final() {
            completar::sugerencia(&texto, &self.historial.borrow()).map(str::to_string)
        } else {
            None
        };
        *self.sugerida.borrow_mut() = sug.clone();
        let Some(s) = sug else {
            self.sombra.set_visible(false);
            return;
        };
        self.sombra.set_text(&s);
        // Se coloca cuando el texto ya está medido.
        let vista = self.vista.clone();
        let sombra = self.sombra.clone();
        let buf = self.buf.clone();
        glib::idle_add_local_once(move || {
            let r = vista.iter_location(&buf.end_iter());
            let (x, y) = vista.buffer_to_window_coords(gtk::TextWindowType::Widget, r.x(), r.y());
            sombra.set_margin_start(x.max(0));
            sombra.set_margin_top(y.max(0));
            sombra.set_visible(true);
        });
    }

    fn aceptar_sugerencia(&self) {
        let s = self.sugerida.borrow().clone();
        if let Some(s) = s {
            self.buf.insert(&mut self.buf.end_iter(), &s);
            self.buf.place_cursor(&self.buf.end_iter());
        }
    }

    // ── Completar ────────────────────────────────────────────────────

    fn completar(&self) {
        let texto = self.texto();
        let cursor = self.texto_hasta_cursor().len();
        let carpeta = self
            .carpeta_actual
            .borrow()
            .clone()
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(std::env::var("HOME").unwrap_or_default()));
        let programas = self
            .programas
            .borrow_mut()
            .get_or_insert_with(|| Rc::new(completar::programas_del_path()))
            .clone();
        let ramas = completar::ramas_git(&carpeta);
        let entorno = completar::Entorno { carpeta: &carpeta, programas: &programas, ramas: &ramas };
        let (inicio, v) = completar::candidatos(&texto, cursor, &entorno);
        if v.is_empty() {
            self.vista.error_bell();
            return;
        }
        self.inicio_palabra.set(inicio);
        if v.len() == 1 {
            let c = &v[0];
            let fin = if c.carpeta { "/" } else { " " };
            self.reemplazar(inicio, cursor, &format!("{}{fin}", c.texto));
            return;
        }
        let comun = completar::prefijo_comun(&v);
        if comun.len() > cursor - inicio {
            self.reemplazar(inicio, cursor, &comun);
            return;
        }
        self.enseñar_lista(v);
    }

    /// Cambia los bytes `ini..fin` del texto por `nuevo`.
    fn reemplazar(&self, ini: usize, fin: usize, nuevo: &str) {
        let texto = self.texto();
        let a = texto[..ini].chars().count() as i32;
        let b = texto[..fin].chars().count() as i32;
        let mut ia = self.buf.iter_at_offset(a);
        let mut ib = self.buf.iter_at_offset(b);
        self.cambiando.set(true);
        self.buf.delete(&mut ia, &mut ib);
        self.buf.insert(&mut ia, nuevo);
        self.buf.place_cursor(&ia);
        self.cambiando.set(false);
        self.sugerir();
    }

    fn enseñar_lista(&self, v: Vec<Candidato>) {
        self.lista.remove_all();
        for c in v.iter().take(MAX_LISTA) {
            let etiqueta = gtk::Label::new(Some(&c.nombre));
            etiqueta.set_xalign(0.0);
            etiqueta.add_css_class("monospace");
            let fila = gtk::ListBoxRow::new();
            fila.set_child(Some(&etiqueta));
            fila.set_can_focus(false);
            self.lista.append(&fila);
        }
        if v.len() > MAX_LISTA {
            let mas = gtk::Label::new(Some(&format!("… y {} más", v.len() - MAX_LISTA)));
            mas.add_css_class("tenue");
            let fila = gtk::ListBoxRow::new();
            fila.set_child(Some(&mas));
            fila.set_selectable(false);
            fila.set_activatable(false);
            self.lista.append(&fila);
        }
        self.lista.select_row(self.lista.row_at_index(0).as_ref());
        let r = self.vista.iter_location(&self.cursor());
        let (x, y) = self.vista.buffer_to_window_coords(gtk::TextWindowType::Widget, r.x(), r.y());
        // Coordenadas de la tarjeta, que es de quien cuelga la lista.
        let p = self
            .vista
            .compute_point(&self.raiz, &gtk::graphene::Point::new(x as f32, y as f32))
            .unwrap_or_else(|| gtk::graphene::Point::new(x as f32, y as f32));
        self.globo
            .set_pointing_to(Some(&gdk::Rectangle::new(p.x() as i32, p.y() as i32, 1, r.height())));
        *self.candidatos.borrow_mut() = v.into_iter().take(MAX_LISTA).collect();
        self.globo.popup();
        // Que el teclado siga en el editor.
        self.vista.grab_focus();
    }

    fn elegido(&self) -> usize {
        self.lista.selected_row().map_or(0, |f| f.index() as usize)
    }

    fn mover_lista(&self, paso: i32) {
        let n = self.candidatos.borrow().len() as i32;
        if n == 0 {
            return;
        }
        let i = (self.elegido() as i32 + paso).rem_euclid(n);
        if let Some(f) = self.lista.row_at_index(i) {
            self.lista.select_row(Some(&f));
        }
    }

    fn aceptar(&self, i: usize) {
        let c = self.candidatos.borrow().get(i).cloned();
        self.globo.popdown();
        let Some(c) = c else { return };
        let cursor = self.texto_hasta_cursor().len();
        let fin = if c.carpeta { "/" } else { " " };
        self.reemplazar(self.inicio_palabra.get(), cursor, &format!("{}{fin}", c.texto));
        self.enfocar();
    }
}

/// Teclas que no cierran la lista de candidatos.
fn teclas_neutras(t: gdk::Key) -> bool {
    matches!(
        t,
        gdk::Key::Shift_L | gdk::Key::Shift_R | gdk::Key::Control_L | gdk::Key::Control_R | gdk::Key::Alt_L | gdk::Key::Alt_R
    )
}
