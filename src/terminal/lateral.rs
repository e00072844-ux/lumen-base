//! Barra lateral: archivos de la carpeta del panel activo, historial de
//! órdenes y carpetas favoritas. Doble clic (o Intro) hace lo natural; el
//! clic derecho enseña todo lo que se puede hacer.

use super::{guardadas, situacion};
use crate::menu::Menu;
use gtk::prelude::*;
use gtk::{gio, pango};
use std::cell::RefCell;
use std::rc::Rc;

/// Lo que la barra le pide a la ventana.
pub enum Accion {
    /// `cd` a esa carpeta en el panel activo.
    IrA(String),
    /// Escribir el texto en la línea de órdenes, sin ejecutarlo.
    Insertar(String),
    /// Escribir y ejecutar.
    Ejecutar(String),
    /// Abrir el archivo con su aplicación.
    Abrir(String),
    AbrirEnArchivos(String),
    /// Usar una orden guardada (rellenando sus huecos).
    UsarGuardada(String),
    NuevaGuardada,
    EditarGuardadas,
}

const MAX_ARCHIVOS: usize = 2000;
const MAX_HISTORIAL: usize = 500;

pub struct Lateral {
    pub raiz: gtk::Box,
    pila: gtk::Stack,
    // Archivos
    ruta: gtk::Label,
    ocultos: gtk::ToggleButton,
    archivos: gtk::ListBox,
    entradas: RefCell<Vec<(String, bool)>>,
    carpeta: RefCell<Option<String>>,
    // Historial
    filtro: gtk::SearchEntry,
    historial: gtk::ListBox,
    ordenes: Rc<RefCell<Vec<String>>>,
    // Órdenes guardadas
    guardadas: gtk::ListBox,
    lista_guardadas: RefCell<Vec<guardadas::Guardada>>,
    // Favoritos
    favoritos: gtk::ListBox,
    lista_favoritos: RefCell<Vec<String>>,
    anadir: gtk::Button,
    accion: RefCell<Option<Rc<dyn Fn(Accion)>>>,
    pestanas: RefCell<Vec<(String, gtk::ToggleButton)>>,
}

fn lista() -> gtk::ListBox {
    let l = gtk::ListBox::new();
    l.set_activate_on_single_click(false);
    l.set_selection_mode(gtk::SelectionMode::Single);
    l.add_css_class("terminal-lateral-lista");
    l
}

fn desliza(hijo: &impl IsA<gtk::Widget>) -> gtk::ScrolledWindow {
    gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(hijo)
        .build()
}

/// `ruta`: el detalle es una ruta y se corta por el principio (si no, por el final).
fn fila_con(icono: &gtk::Image, texto: &str, detalle: Option<&str>, mono: bool, ruta: bool) -> gtk::ListBoxRow {
    let etiqueta = gtk::Label::new(Some(texto));
    etiqueta.set_xalign(0.0);
    etiqueta.set_hexpand(true);
    etiqueta.set_ellipsize(pango::EllipsizeMode::End);
    // Una etiqueta con «…» pide igualmente el ancho del texto entero: se limita
    // para que una orden larga no ensanche la barra.
    etiqueta.set_max_width_chars(24);
    if mono {
        etiqueta.add_css_class("monospace");
    }
    let caja = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    caja.append(icono);
    if let Some(d) = detalle {
        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        col.set_hexpand(true);
        col.append(&etiqueta);
        let sub = gtk::Label::new(Some(d));
        sub.set_xalign(0.0);
        sub.set_ellipsize(if ruta { pango::EllipsizeMode::Start } else { pango::EllipsizeMode::End });
        sub.set_max_width_chars(24);
        sub.add_css_class("terminal-lateral-detalle");
        col.append(&sub);
        caja.append(&col);
    } else {
        caja.append(&etiqueta);
    }
    let f = gtk::ListBoxRow::new();
    f.set_child(Some(&caja));
    f.set_tooltip_text(Some(detalle.unwrap_or(texto)));
    f
}

fn fila(icono: &gtk::Image, texto: &str, detalle: Option<&str>, mono: bool) -> gtk::ListBoxRow {
    fila_con(icono, texto, detalle, mono, true)
}

fn icono_de_archivo(nombre: &str, carpeta: bool) -> gtk::Image {
    let img = if carpeta {
        gtk::Image::from_icon_name("folder-symbolic")
    } else {
        let (tipo, _) = gio::content_type_guess(Some(nombre), None);
        gtk::Image::from_gicon(&gio::content_type_get_symbolic_icon(&tipo))
    };
    img.add_css_class("terminal-lateral-icono");
    img
}

fn vaciar(l: &gtk::ListBox) {
    l.remove_all();
}

impl Lateral {
    pub fn nuevo() -> Rc<Lateral> {
        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 6);
        raiz.add_css_class("terminal-lateral");
        raiz.set_size_request(250, -1);
        // Lo de dentro pide expandirse; la barra no: ancho fijo.
        raiz.set_hexpand(false);

        // Pestañas de la barra.
        let pila = gtk::Stack::new();
        pila.set_transition_type(gtk::StackTransitionType::Crossfade);
        let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        cabeza.add_css_class("terminal-lateral-cabeza");
        cabeza.set_homogeneous(true);

        // ── Archivos ──
        let ruta = gtk::Label::new(None);
        ruta.set_xalign(0.0);
        ruta.set_hexpand(true);
        ruta.set_ellipsize(pango::EllipsizeMode::Start);
        ruta.set_max_width_chars(20);
        ruta.add_css_class("terminal-lateral-ruta");
        let ocultos = gtk::ToggleButton::new();
        ocultos.set_icon_name("view-reveal-symbolic");
        ocultos.set_tooltip_text(Some("Mostrar ocultos"));
        ocultos.add_css_class("mini");
        let en_archivos = crate::barra::boton_icono("folder-open-symbolic", "Abrir en Archivos");
        en_archivos.add_css_class("mini");
        let barra_archivos = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        barra_archivos.append(&ruta);
        barra_archivos.append(&ocultos);
        barra_archivos.append(&en_archivos);
        let archivos = lista();
        let pagina_archivos = gtk::Box::new(gtk::Orientation::Vertical, 4);
        pagina_archivos.append(&barra_archivos);
        pagina_archivos.append(&desliza(&archivos));
        pila.add_named(&pagina_archivos, Some("archivos"));

        // ── Historial ──
        let filtro = gtk::SearchEntry::new();
        filtro.set_placeholder_text(Some("Buscar en el historial…"));
        let historial = lista();
        let pagina_historial = gtk::Box::new(gtk::Orientation::Vertical, 4);
        pagina_historial.append(&filtro);
        pagina_historial.append(&desliza(&historial));
        pila.add_named(&pagina_historial, Some("historial"));

        // ── Órdenes guardadas ──
        let nueva = gtk::Button::new();
        let contenido = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        contenido.append(&gtk::Image::from_icon_name("list-add-symbolic"));
        contenido.append(&gtk::Label::new(Some("Nueva orden guardada")));
        nueva.set_child(Some(&contenido));
        nueva.set_hexpand(true);
        nueva.add_css_class("terminal-lateral-anadir");
        let editar = crate::barra::boton_icono("document-edit-symbolic", "Editar el archivo de órdenes guardadas");
        editar.add_css_class("mini");
        let fila_guardadas = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        fila_guardadas.append(&nueva);
        fila_guardadas.append(&editar);
        let guardadas_lista = lista();
        let pagina_guardadas = gtk::Box::new(gtk::Orientation::Vertical, 4);
        pagina_guardadas.append(&fila_guardadas);
        pagina_guardadas.append(&desliza(&guardadas_lista));
        pila.add_named(&pagina_guardadas, Some("guardadas"));

        // ── Favoritos ──
        let anadir = gtk::Button::new();
        let contenido = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        contenido.append(&gtk::Image::from_icon_name("starred-symbolic"));
        contenido.append(&gtk::Label::new(Some("Añadir esta carpeta")));
        anadir.set_child(Some(&contenido));
        anadir.add_css_class("terminal-lateral-anadir");
        let favoritos = lista();
        let pagina_favoritos = gtk::Box::new(gtk::Orientation::Vertical, 4);
        pagina_favoritos.append(&anadir);
        pagina_favoritos.append(&desliza(&favoritos));
        pila.add_named(&pagina_favoritos, Some("favoritos"));

        let mut grupo: Option<gtk::ToggleButton> = None;
        let mut pestanas = Vec::new();
        for (nombre, icono, ayuda) in [
            ("archivos", "folder-symbolic", "Archivos"),
            ("historial", "document-open-recent-symbolic", "Historial"),
            ("guardadas", "user-bookmarks-symbolic", "Órdenes guardadas"),
            ("favoritos", "starred-symbolic", "Favoritos"),
        ] {
            let b = gtk::ToggleButton::new();
            b.set_icon_name(icono);
            b.set_tooltip_text(Some(ayuda));
            b.add_css_class("terminal-lateral-pestana");
            if let Some(g) = &grupo {
                b.set_group(Some(g));
            } else {
                b.set_active(true);
                grupo = Some(b.clone());
            }
            b.connect_toggled({
                let pila = pila.clone();
                move |b| {
                    if b.is_active() {
                        pila.set_visible_child_name(nombre);
                    }
                }
            });
            cabeza.append(&b);
            pestanas.push((nombre.to_string(), b));
        }
        raiz.append(&cabeza);
        raiz.append(&pila);

        let l = Rc::new(Lateral {
            raiz,
            pila,
            ruta,
            ocultos,
            archivos,
            entradas: RefCell::default(),
            carpeta: RefCell::default(),
            filtro,
            historial,
            ordenes: Rc::default(),
            guardadas: guardadas_lista,
            lista_guardadas: RefCell::default(),
            favoritos,
            lista_favoritos: RefCell::default(),
            anadir,
            accion: RefCell::default(),
            pestanas: RefCell::new(pestanas),
        });
        l.conectar(&en_archivos);
        l.recargar_favoritos();
        l.recargar_guardadas();
        nueva.connect_clicked({
            let l = Rc::downgrade(&l);
            move |_| {
                if let Some(l) = l.upgrade() {
                    l.pedir(Accion::NuevaGuardada);
                }
            }
        });
        editar.connect_clicked({
            let l = Rc::downgrade(&l);
            move |_| {
                if let Some(l) = l.upgrade() {
                    l.pedir(Accion::EditarGuardadas);
                }
            }
        });
        l
    }

    pub fn al_pedir(&self, f: impl Fn(Accion) + 'static) {
        *self.accion.borrow_mut() = Some(Rc::new(f));
    }

    fn pedir(&self, a: Accion) {
        let f = self.accion.borrow().clone();
        if let Some(f) = f {
            f(a);
        }
    }

    fn conectar(self: &Rc<Self>, en_archivos: &gtk::Button) {
        let debil = Rc::downgrade(self);

        self.ocultos.connect_toggled({
            let l = debil.clone();
            move |_| {
                if let Some(l) = l.upgrade() {
                    l.cargar_archivos();
                }
            }
        });
        en_archivos.connect_clicked({
            let l = debil.clone();
            move |_| {
                if let Some(l) = l.upgrade()
                    && let Some(c) = l.carpeta.borrow().clone()
                {
                    l.pedir(Accion::AbrirEnArchivos(c));
                }
            }
        });

        // Archivos: doble clic entra en la carpeta o abre el archivo.
        self.archivos.connect_row_activated({
            let l = debil.clone();
            move |_, fila| {
                let Some(l) = l.upgrade() else { return };
                let entrada = l.entradas.borrow().get(fila.index() as usize).cloned();
                if let Some((ruta, carpeta)) = entrada {
                    l.pedir(if carpeta { Accion::IrA(ruta) } else { Accion::Abrir(ruta) });
                }
            }
        });
        menu_contextual(&self.archivos, &self.raiz, {
            let l = debil.clone();
            move |m, i| {
                let Some(l) = l.upgrade() else { return false };
                let Some((ruta, carpeta)) = l.entradas.borrow().get(i).cloned() else {
                    return false;
                };
                if carpeta {
                    l.opcion(m, "Ir a esta carpeta", Accion::IrA(ruta.clone()));
                    l.opcion(m, "Abrir en Archivos", Accion::AbrirEnArchivos(ruta.clone()));
                } else {
                    l.opcion(m, "Abrir", Accion::Abrir(ruta.clone()));
                }
                m.separador();
                l.opcion(m, "Escribir la ruta en la terminal", Accion::Insertar(situacion::citar(&ruta) + " "));
                let r = ruta.clone();
                let raiz = l.raiz.clone();
                m.opcion("Copiar la ruta", "", move || raiz.clipboard().set_text(&r));
                true
            }
        });

        // Historial: doble clic la escribe (sin ejecutarla).
        self.historial.connect_row_activated({
            let l = debil.clone();
            move |_, fila| {
                let Some(l) = l.upgrade() else { return };
                let orden = l.ordenes.borrow().get(fila.index() as usize).cloned();
                if let Some(o) = orden {
                    l.pedir(Accion::Insertar(o));
                }
            }
        });
        menu_contextual(&self.historial, &self.raiz, {
            let l = debil.clone();
            move |m, i| {
                let Some(l) = l.upgrade() else { return false };
                let Some(orden) = l.ordenes.borrow().get(i).cloned() else {
                    return false;
                };
                l.opcion(m, "Escribir en la terminal", Accion::Insertar(orden.clone()));
                l.opcion(m, "Ejecutar", Accion::Ejecutar(orden.clone()));
                let raiz = l.raiz.clone();
                m.opcion("Copiar", "", move || raiz.clipboard().set_text(&orden));
                true
            }
        });
        let ordenes = self.ordenes.clone();
        let filtro = self.filtro.clone();
        self.historial.set_filter_func(move |fila| {
            let texto = filtro.text().to_lowercase();
            texto.is_empty()
                || ordenes
                    .borrow()
                    .get(fila.index() as usize)
                    .is_some_and(|o| o.to_lowercase().contains(&texto))
        });
        self.filtro.connect_search_changed({
            let l = debil.clone();
            move |_| {
                if let Some(l) = l.upgrade() {
                    l.historial.invalidate_filter();
                }
            }
        });
        self.filtro.connect_activate({
            let l = debil.clone();
            move |_| {
                // Intro en el buscador: la primera que se ve.
                let Some(l) = l.upgrade() else { return };
                let mut i = 0;
                while let Some(fila) = l.historial.row_at_index(i) {
                    if fila.is_child_visible() {
                        let orden = l.ordenes.borrow().get(i as usize).cloned();
                        if let Some(o) = orden {
                            l.pedir(Accion::Insertar(o));
                        }
                        break;
                    }
                    i += 1;
                }
            }
        });

        // Órdenes guardadas: doble clic la usa.
        self.guardadas.connect_row_activated({
            let l = debil.clone();
            move |_, fila| {
                let Some(l) = l.upgrade() else { return };
                let g = l.lista_guardadas.borrow().get(fila.index() as usize).cloned();
                if let Some(g) = g {
                    l.pedir(Accion::UsarGuardada(g.nombre));
                }
            }
        });
        menu_contextual(&self.guardadas, &self.raiz, {
            let l = debil.clone();
            move |m, i| {
                let Some(l) = l.upgrade() else { return false };
                let Some(g) = l.lista_guardadas.borrow().get(i).cloned() else {
                    return false;
                };
                l.opcion(m, "Usar", Accion::UsarGuardada(g.nombre.clone()));
                let raiz = l.raiz.clone();
                let orden = g.orden.clone();
                m.opcion("Copiar la orden", "", move || raiz.clipboard().set_text(&orden));
                l.opcion(m, "Editar el archivo", Accion::EditarGuardadas);
                m.separador();
                let debil = Rc::downgrade(&l);
                m.opcion("Quitar", "", move || {
                    guardadas::quitar(&g.nombre);
                    if let Some(l) = debil.upgrade() {
                        l.recargar_guardadas();
                    }
                });
                true
            }
        });

        // Favoritos: doble clic va a la carpeta.
        self.favoritos.connect_row_activated({
            let l = debil.clone();
            move |_, fila| {
                let Some(l) = l.upgrade() else { return };
                let c = l.lista_favoritos.borrow().get(fila.index() as usize).cloned();
                if let Some(c) = c {
                    l.pedir(Accion::IrA(c));
                }
            }
        });
        menu_contextual(&self.favoritos, &self.raiz, {
            let l = debil.clone();
            move |m, i| {
                let Some(l) = l.upgrade() else { return false };
                let Some(c) = l.lista_favoritos.borrow().get(i).cloned() else {
                    return false;
                };
                l.opcion(m, "Ir a esta carpeta", Accion::IrA(c.clone()));
                l.opcion(m, "Abrir en Archivos", Accion::AbrirEnArchivos(c.clone()));
                m.separador();
                let debil = Rc::downgrade(&l);
                m.opcion("Quitar de favoritos", "", move || {
                    if let Some(l) = debil.upgrade() {
                        let mut lista = situacion::favoritos();
                        lista.retain(|x| *x != c);
                        situacion::guardar_favoritos(&lista);
                        l.recargar_favoritos();
                    }
                });
                true
            }
        });
        self.anadir.connect_clicked({
            let l = debil;
            move |_| {
                let Some(l) = l.upgrade() else { return };
                let Some(c) = l.carpeta.borrow().clone() else { return };
                let mut lista = situacion::favoritos();
                if !lista.contains(&c) {
                    lista.push(c);
                    situacion::guardar_favoritos(&lista);
                }
                l.recargar_favoritos();
            }
        });
    }

    /// Una opción de menú que pide `accion` a la ventana.
    fn opcion(self: &Rc<Self>, m: &Menu, texto: &str, accion: Accion) {
        let l = Rc::downgrade(self);
        let accion = RefCell::new(Some(accion));
        m.opcion(texto, "", move || {
            if let (Some(l), Some(a)) = (l.upgrade(), accion.borrow_mut().take()) {
                l.pedir(a);
            }
        });
    }

    /// El panel activo está en `carpeta`: la lista de archivos la sigue.
    pub fn poner_carpeta(&self, carpeta: Option<String>) {
        if *self.carpeta.borrow() == carpeta {
            return;
        }
        *self.carpeta.borrow_mut() = carpeta;
        self.cargar_archivos();
        self.marcar_favorito();
    }

    pub fn cargar_archivos(&self) {
        vaciar(&self.archivos);
        let mut entradas = Vec::new();
        let Some(carpeta) = self.carpeta.borrow().clone() else {
            self.entradas.replace(entradas);
            return;
        };
        self.ruta.set_text(&situacion::ruta_bonita(&carpeta));
        self.ruta.set_tooltip_text(Some(&carpeta));
        let ocultos = self.ocultos.is_active();
        let mut hijos: Vec<(String, bool)> = std::fs::read_dir(&carpeta)
            .map(|d| {
                d.flatten()
                    .filter_map(|e| {
                        let nombre = e.file_name().to_string_lossy().into_owned();
                        if !ocultos && nombre.starts_with('.') {
                            return None;
                        }
                        // Los enlaces a carpetas cuentan como carpetas.
                        let es_carpeta = std::fs::metadata(e.path()).is_ok_and(|m| m.is_dir());
                        Some((nombre, es_carpeta))
                    })
                    .take(MAX_ARCHIVOS)
                    .collect()
            })
            .unwrap_or_default();
        hijos.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        let base = std::path::Path::new(&carpeta);
        if let Some(padre) = base.parent() {
            let icono = gtk::Image::from_icon_name("go-up-symbolic");
            icono.add_css_class("terminal-lateral-icono");
            self.archivos.append(&fila(&icono, "..", None, false));
            entradas.push((padre.to_string_lossy().into_owned(), true));
        }
        for (nombre, es_carpeta) in hijos {
            let icono = icono_de_archivo(&nombre, es_carpeta);
            self.archivos.append(&fila(&icono, &nombre, None, false));
            entradas.push((base.join(&nombre).to_string_lossy().into_owned(), es_carpeta));
        }
        self.entradas.replace(entradas);
    }

    pub fn recargar_historial(&self) {
        vaciar(&self.historial);
        let ordenes = situacion::historial(&super::situacion::shell(), MAX_HISTORIAL);
        for o in &ordenes {
            let icono = gtk::Image::from_icon_name("utilities-terminal-symbolic");
            icono.add_css_class("terminal-lateral-icono");
            let primera = o.lines().next().unwrap_or_default();
            let f = fila(&icono, primera, None, true);
            f.set_tooltip_text(Some(o));
            self.historial.append(&f);
        }
        self.ordenes.replace(ordenes);
    }

    pub fn recargar_favoritos(&self) {
        vaciar(&self.favoritos);
        let lista = situacion::favoritos();
        for c in &lista {
            let icono = gtk::Image::from_icon_name("folder-symbolic");
            icono.add_css_class("terminal-lateral-icono");
            let bonita = situacion::ruta_bonita(c);
            self.favoritos
                .append(&fila(&icono, &situacion::carpeta_corta(c), Some(&bonita), false));
        }
        self.lista_favoritos.replace(lista);
        self.marcar_favorito();
    }

    pub fn recargar_guardadas(&self) {
        vaciar(&self.guardadas);
        let lista = guardadas::todas();
        for g in &lista {
            let icono = gtk::Image::from_icon_name("user-bookmarks-symbolic");
            icono.add_css_class("terminal-lateral-icono");
            let primera = g.orden.lines().next().unwrap_or_default();
            let f = fila_con(&icono, &g.nombre, Some(primera), false, false);
            f.set_tooltip_text(Some(&g.orden));
            self.guardadas.append(&f);
        }
        self.lista_guardadas.replace(lista);
    }

    /// El botón de añadir solo vale si la carpeta aún no es favorita.
    fn marcar_favorito(&self) {
        let c = self.carpeta.borrow().clone();
        let ya = c.as_ref().is_some_and(|c| self.lista_favoritos.borrow().contains(c));
        self.anadir.set_sensitive(c.is_some() && !ya);
    }

    /// Ctrl+R: el historial, releído, con el buscador listo para escribir.
    pub fn buscar_historial(&self) {
        if let Some((_, b)) = self.pestanas.borrow().iter().find(|(n, _)| n == "historial") {
            b.set_active(true);
        }
        self.recargar_historial();
        self.filtro.set_text("");
        self.filtro.grab_focus();
    }

    /// Al abrir la barra o cambiar a su historial, se relee.
    pub fn al_mostrar(&self) {
        self.recargar_guardadas();
        if self.pila.visible_child_name().as_deref() == Some("historial") || self.ordenes.borrow().is_empty() {
            self.recargar_historial();
        }
    }
}

/// Clic derecho en una lista: selecciona la fila y abre el menú que llene `llenar`.
/// El menú cuelga de `padre` (no de la lista, que solo admite filas).
fn menu_contextual(l: &gtk::ListBox, padre: &gtk::Box, llenar: impl Fn(&Menu, usize) -> bool + 'static) {
    let clic = gtk::GestureClick::new();
    clic.set_button(gtk::gdk::BUTTON_SECONDARY);
    let lista = l.clone();
    let padre = padre.clone();
    clic.connect_pressed(move |g, _, x, y| {
        let Some(fila) = lista.row_at_y(y as i32) else { return };
        g.set_state(gtk::EventSequenceState::Claimed);
        lista.select_row(Some(&fila));
        let Some(p) = lista.compute_point(&padre, &gtk::graphene::Point::new(x as f32, y as f32)) else {
            return;
        };
        let m = Menu::nuevo(&padre);
        if llenar(&m, fila.index() as usize) {
            m.abrir(p.x() as f64, p.y() as f64);
        }
    });
    l.add_controller(clic);
}
