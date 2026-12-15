//! El margen de git de una pestaña: una raya junto al texto en las líneas
//! que cambiaron respecto al último commit (verde: nuevas, azul: cambiadas,
//! rojo: debajo se borró algo). Se recalcula sobre lo que hay en la pestaña,
//! guardado o no, un momento después de dejar de escribir. Al pulsar la raya
//! se ve lo que había antes y se puede deshacer ese cambio (en la pestaña:
//! Ctrl+Z lo vuelve a poner).
//!
//! También guarda la autoría de cada línea (`git blame`) para el pie.

use super::git::{self, Autoria, Cambio, Linea};
use crate::documento::Documento;
use gtk::prelude::*;
use gtk::glib;
use gtk::subclass::prelude::ObjectSubclassIsExt;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};
use std::sync::Arc;

type Marcas = Rc<RefCell<Vec<Option<Linea>>>>;

/// La raya del margen: un renderizador propio que pinta rectángulos (con un
/// carácter de texto la raya salía corta o finísima según la fuente).
mod imp {
    use super::{Linea, Marcas};
    use gtk::prelude::*;
    use gtk::subclass::prelude::*;
    use gtk::{gdk, glib, graphene};
    use sourceview5::subclass::prelude::*;
    use std::cell::RefCell;
    use std::rc::Rc;

    #[derive(Default)]
    pub struct Raya {
        pub marcas: RefCell<Marcas>,
        pub al_pulsar: RefCell<Option<Rc<dyn Fn(usize)>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Raya {
        const NAME: &'static str = "LumenRayaGit";
        type Type = super::Raya;
        type ParentType = sourceview5::GutterRenderer;
    }

    impl ObjectImpl for Raya {}

    impl WidgetImpl for Raya {
        fn measure(&self, o: gtk::Orientation, _: i32) -> (i32, i32, i32, i32) {
            if o == gtk::Orientation::Horizontal { (6, 6, -1, -1) } else { (0, 0, -1, -1) }
        }
    }

    impl GutterRendererImpl for Raya {
        fn snapshot_line(&self, s: &gtk::Snapshot, lines: &sourceview5::GutterLines, linea: u32) {
            let m = self.marcas.borrow().borrow().get(linea as usize).copied().flatten();
            let Some(m) = m else { return };
            let (y, alto) = lines.line_yrange(linea, sourceview5::GutterRendererAlignmentMode::Cell);
            let (y, alto) = (y as f32, alto as f32);
            let (color, r) = match m {
                Linea::Anadida => ("#2ec27e", graphene::Rect::new(1.0, y, 3.0, alto)),
                Linea::Cambiada => ("#62a0ea", graphene::Rect::new(1.0, y, 3.0, alto)),
                Linea::BorradoDebajo => ("#ed333b", graphene::Rect::new(0.0, y + alto - 2.0, 6.0, 4.0)),
                Linea::BorradoEncima => ("#ed333b", graphene::Rect::new(0.0, y - 1.0, 6.0, 4.0)),
            };
            if let Ok(c) = gdk::RGBA::parse(color) {
                s.append_color(&c, &r);
            }
        }

        fn query_activatable(&self, it: &gtk::TextIter, _: &gdk::Rectangle) -> bool {
            self.marcas.borrow().borrow().get(it.line() as usize).copied().flatten().is_some()
        }

        fn activate(&self, it: &gtk::TextIter, _: &gdk::Rectangle, _: u32, _: gdk::ModifierType, _: i32) {
            let f = self.al_pulsar.borrow().clone();
            if let Some(f) = f {
                f(it.line() as usize);
            }
        }
    }
}

glib::wrapper! {
    pub struct Raya(ObjectSubclass<imp::Raya>)
        @extends sourceview5::GutterRenderer, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

pub struct Margen {
    pub renderer: Raya,
    /// El archivo en el último commit (`None`: no está en git, o no es texto).
    base: RefCell<Option<Rc<String>>>,
    pub cambios: RefCell<Vec<Cambio>>,
    marcas: Marcas,
    vuelta: Cell<u64>,
    /// Autoría por línea; `vieja` si el texto cambió desde que se calculó.
    pub autoria: RefCell<Option<Vec<Arc<Autoria>>>>,
    pub autoria_vieja: Cell<bool>,
    pub vuelta_autoria: Cell<u64>,
    doc: Weak<Documento>,
}

impl Margen {
    pub fn nuevo(doc: &Rc<Documento>) -> Rc<Self> {
        let renderer: Raya = glib::Object::new();
        renderer.set_tooltip_text(Some("Cambios desde el último commit (pulsa para verlos)"));
        let marcas: Marcas = Rc::default();
        *renderer.imp().marcas.borrow_mut() = marcas.clone();
        // Junto al texto: después de los números (-30) y de los iconos (-20).
        sourceview5::prelude::ViewExt::gutter(&doc.vista, gtk::TextWindowType::Left).insert(&renderer, -10);
        let m = Rc::new(Self {
            renderer,
            base: RefCell::new(None),
            cambios: RefCell::default(),
            marcas,
            vuelta: Cell::new(0),
            autoria: RefCell::new(None),
            autoria_vieja: Cell::new(true),
            vuelta_autoria: Cell::new(0),
            doc: Rc::downgrade(doc),
        });
        doc.buf.connect_changed({
            let w = Rc::downgrade(&m);
            move |_| {
                if let Some(m) = w.upgrade() {
                    m.autoria_vieja.set(true);
                    m.programar();
                }
            }
        });
        m
    }

    /// Lo del último commit (o nada) y se recalcula ya.
    /// Al pulsar la raya de una línea (desde 0).
    pub fn al_pulsar(&self, f: impl Fn(usize) + 'static) {
        *self.renderer.imp().al_pulsar.borrow_mut() = Some(Rc::new(f));
    }

    pub fn poner_base(&self, base: Option<String>) {
        *self.base.borrow_mut() = base.map(Rc::new);
        self.recalcular();
    }

    pub fn tiene_base(&self) -> bool {
        self.base.borrow().is_some()
    }

    /// Tras escribir: se recalcula cuando se deja de teclear un momento.
    fn programar(self: &Rc<Self>) {
        if self.base.borrow().is_none() {
            return;
        }
        let vuelta = self.vuelta.get() + 1;
        self.vuelta.set(vuelta);
        let w = Rc::downgrade(self);
        glib::timeout_add_local_once(std::time::Duration::from_millis(250), move || {
            if let Some(m) = w.upgrade()
                && m.vuelta.get() == vuelta
            {
                m.recalcular();
            }
        });
    }

    pub fn recalcular(&self) {
        let Some(doc) = self.doc.upgrade() else { return };
        let (cambios, marcas) = match self.base.borrow().as_ref() {
            Some(base) => {
                let c = git::cambios(base, &doc.texto());
                let m = git::marcas(&c, doc.buf.line_count().max(0) as usize);
                (c, m)
            }
            None => (Vec::new(), Vec::new()),
        };
        *self.cambios.borrow_mut() = cambios;
        *self.marcas.borrow_mut() = marcas;
        self.renderer.queue_draw();
    }

    pub fn cambio_en(&self, linea: usize) -> Option<Cambio> {
        git::cambio_en(&self.cambios.borrow(), linea).cloned()
    }

    /// Lo que había antes en ese cambio (las líneas del commit).
    pub fn texto_antes(&self, c: &Cambio) -> String {
        let base = self.base.borrow();
        let Some(b) = base.as_ref() else { return String::new() };
        let l = git::lineas(b);
        l.get(c.viejo.clone()).map(|x| x.join("\n")).unwrap_or_default()
    }

    /// Vuelve a poner en la pestaña lo que había en el commit (un paso de Ctrl+Z).
    pub fn deshacer(&self, c: &Cambio) {
        let Some(doc) = self.doc.upgrade() else { return };
        let antes = self.texto_antes(c);
        let buf = &doc.buf;
        let n = buf.line_count().max(1) as usize;
        let (s, e) = (c.nuevo.start.min(n), c.nuevo.end.min(n));
        let hay_antes = !c.viejo.is_empty();
        buf.begin_user_action();
        if e < n {
            // Del principio de la línea s al principio de la e (con su salto).
            let (Some(mut a), Some(mut b)) = (buf.iter_at_line(s as i32), buf.iter_at_line(e as i32)) else {
                buf.end_user_action();
                return;
            };
            buf.delete(&mut a, &mut b);
            if hay_antes {
                buf.insert(&mut a, &format!("{antes}\n"));
            }
        } else if s > 0 {
            // Hasta el final: desde el final de la línea de encima.
            let Some(mut a) = buf.iter_at_line(s as i32 - 1) else {
                buf.end_user_action();
                return;
            };
            if !a.ends_line() {
                a.forward_to_line_end();
            }
            let mut b = buf.end_iter();
            buf.delete(&mut a, &mut b);
            if hay_antes {
                buf.insert(&mut a, &format!("\n{antes}"));
            }
        } else {
            let (mut a, mut b) = (buf.start_iter(), buf.end_iter());
            buf.delete(&mut a, &mut b);
            buf.insert(&mut a, &antes);
        }
        buf.end_user_action();
        let linea = c.nuevo.start as i32 + 1;
        doc.ir_a(linea, 1);
        self.recalcular();
    }

    /// El cambio siguiente (o anterior) a la línea `desde` (desde 0), dando la vuelta.
    pub fn vecino(&self, desde: usize, adelante: bool) -> Option<Cambio> {
        let cambios = self.cambios.borrow();
        if cambios.is_empty() {
            return None;
        }
        let linea = |c: &Cambio| c.nuevo.start.saturating_sub(usize::from(c.borrado()));
        let c = if adelante {
            cambios.iter().find(|c| linea(c) > desde).or(cambios.first())
        } else {
            cambios.iter().rev().find(|c| linea(c) < desde).or(cambios.last())
        };
        c.cloned()
    }
}
