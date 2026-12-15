//! Árbol de archivos del proyecto (barra lateral izquierda).
//!
//! Cada carpeta es un `gtk::DirectoryList`: se lee sin bloquear la ventana,
//! solo al desplegarla, y vigila el disco (lo que se crea o borra fuera
//! aparece o desaparece solo). Lo que git ignora se ve atenuado. `.git` no se
//! enseña.

use super::proyecto;
use crate::dialogo::{self, Tono};
use crate::menu::Menu;
use gtk::prelude::*;
use gtk::{gio, glib, pango};
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::rc::Rc;

const ATRIBUTOS: &str = "standard::name,standard::display-name,standard::type,standard::symbolic-icon,standard::is-symlink";

/// Lo que la ventana tiene que saber del árbol.
#[derive(Default)]
pub struct Avisos {
    /// Abrir un archivo.
    pub abrir: Option<Rc<dyn Fn(PathBuf)>>,
    /// Un archivo o carpeta cambió de nombre (viejo, nuevo).
    pub renombrado: Option<Rc<dyn Fn(PathBuf, PathBuf)>>,
    /// Algo se fue a la papelera.
    pub borrado: Option<Rc<dyn Fn(PathBuf)>>,
    /// Contar algo en el pie.
    pub avisar: Option<Rc<dyn Fn(&str)>>,
}

pub struct Arbol {
    pub raiz: gtk::Box,
    lista: gtk::ListView,
    carpeta: PathBuf,
    ignorados: Rc<RefCell<HashSet<String>>>,
    /// Git: la letra de cada archivo con cambios y las carpetas con algo dentro.
    git: RefCell<(HashMap<String, char>, HashSet<String>)>,
    pub avisos: RefCell<Avisos>,
    ventana: glib::WeakRef<gtk::Window>,
}

fn archivo_de(info: &gio::FileInfo) -> Option<gio::File> {
    info.attribute_object("standard::file").and_downcast::<gio::File>()
}

fn es_carpeta(info: &gio::FileInfo) -> bool {
    info.file_type() == gio::FileType::Directory
}

/// Carpetas primero; dentro, por nombre sin mirar mayúsculas.
fn comparar(a: &gio::FileInfo, b: &gio::FileInfo) -> std::cmp::Ordering {
    es_carpeta(b)
        .cmp(&es_carpeta(a))
        .then_with(|| a.display_name().to_lowercase().cmp(&b.display_name().to_lowercase()))
}

/// Vigilantes de las carpetas desplegadas (uno por carpeta: al volver a
/// desplegarla, el nuevo sustituye al viejo).
type Vigilantes = Rc<RefCell<HashMap<PathBuf, gio::FileMonitor>>>;

fn nombre_de(info: &gio::FileInfo) -> PathBuf {
    info.name()
}

fn posicion(lista: &gio::ListStore, nombre: &Path) -> Option<u32> {
    (0..lista.n_items()).find(|&i| lista.item(i).and_downcast::<gio::FileInfo>().is_some_and(|f| nombre_de(&f) == nombre))
}

/// Añade `f` a la lista (si no está ya), con su `standard::file` como hace GTK.
fn anadir(lista: &gio::ListStore, f: gio::File) {
    let lista = lista.downgrade();
    let consulta = f.clone();
    consulta.query_info_async(ATRIBUTOS, gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT, gio::Cancellable::NONE, move |r| {
        let (Some(lista), Ok(info)) = (lista.upgrade(), r) else { return };
        // La consulta va en otro hilo: si mientras tanto se borró o renombró
        // (el temporal de sed), ese aviso ya pasó y no hay que añadirlo.
        // Si se renombra después de mirar, su aviso llega después y lo quita.
        if posicion(&lista, &nombre_de(&info)).is_some() || !f.query_exists(gio::Cancellable::NONE) {
            return;
        }
        info.set_attribute_object("standard::file", &f);
        lista.append(&info);
    });
}

fn quitar(lista: &gio::ListStore, f: &gio::File) {
    if let Some(n) = f.basename()
        && let Some(i) = posicion(lista, &n)
    {
        lista.remove(i);
    }
}

/// El modelo de una carpeta: su contenido (leído sin bloquear), al día con
/// lo que pase en el disco, sin `.git` y ordenado.
///
/// No se usa `gtk::DirectoryList` porque no entiende los renombrados: un
/// programa que guarda escribiendo un temporal y renombrándolo (sed, muchos
/// editores) dejaba el temporal en el árbol para siempre.
fn modelo_de(dir: &gio::File, vigilantes: &Vigilantes) -> gio::ListModel {
    let lista = gio::ListStore::new::<gio::FileInfo>();
    {
        let (d, l) = (dir.clone(), lista.downgrade());
        glib::spawn_future_local(async move {
            let Ok(e) = d.enumerate_children_future(ATRIBUTOS, gio::FileQueryInfoFlags::NONE, glib::Priority::DEFAULT).await else {
                return;
            };
            loop {
                let Ok(tanda) = e.next_files_future(256, glib::Priority::DEFAULT).await else { break };
                if tanda.is_empty() {
                    break;
                }
                let Some(lista) = l.upgrade() else { return };
                let mut nuevos = Vec::with_capacity(tanda.len());
                for info in tanda {
                    info.set_attribute_object("standard::file", &d.child(info.name()));
                    nuevos.push(info);
                }
                lista.extend_from_slice(&nuevos);
            }
        });
    }
    if let Ok(vigia) = dir.monitor_directory(gio::FileMonitorFlags::WATCH_MOVES, gio::Cancellable::NONE) {
        let l = lista.downgrade();
        vigia.connect_changed(move |_, f, otro, que| {
            let Some(lista) = l.upgrade() else { return };
            match que {
                gio::FileMonitorEvent::Created | gio::FileMonitorEvent::MovedIn => anadir(&lista, f.clone()),
                gio::FileMonitorEvent::Deleted | gio::FileMonitorEvent::MovedOut => quitar(&lista, f),
                gio::FileMonitorEvent::Renamed => {
                    quitar(&lista, f);
                    if let Some(o) = otro {
                        anadir(&lista, o.clone());
                    }
                }
                _ => {}
            }
        });
        if let Some(r) = dir.path() {
            vigilantes.borrow_mut().insert(r, vigia);
        }
    }
    let filtro = gtk::CustomFilter::new(|o| o.downcast_ref::<gio::FileInfo>().is_some_and(|i| i.name() != Path::new(".git")));
    let filtrada = gtk::FilterListModel::new(Some(lista), Some(filtro));
    let orden = gtk::CustomSorter::new(|a, b| {
        match (a.downcast_ref::<gio::FileInfo>(), b.downcast_ref::<gio::FileInfo>()) {
            (Some(a), Some(b)) => comparar(a, b).into(),
            _ => gtk::Ordering::Equal,
        }
    });
    gtk::SortListModel::new(Some(filtrada), Some(orden)).upcast()
}

impl Arbol {
    pub fn nuevo(carpeta: &Path, ventana: &impl IsA<gtk::Window>) -> Rc<Self> {
        let vigilantes: Vigilantes = Rc::default();
        let raiz_modelo = modelo_de(&gio::File::for_path(carpeta), &vigilantes);
        let vg = vigilantes.clone();
        let arbol = gtk::TreeListModel::new(raiz_modelo, false, false, move |o| {
            let info = o.downcast_ref::<gio::FileInfo>()?;
            if !es_carpeta(info) {
                return None;
            }
            // Los enlaces a carpetas no se despliegan: podrían dar vueltas.
            if info.is_symlink() {
                return None;
            }
            archivo_de(info).map(|f| modelo_de(&f, &vg))
        });
        let seleccion = gtk::SingleSelection::new(Some(arbol));
        seleccion.set_autoselect(false);
        seleccion.set_can_unselect(true);
        let fabrica = gtk::SignalListItemFactory::new();
        let lista = gtk::ListView::new(Some(seleccion), Some(fabrica.clone()));
        lista.set_single_click_activate(true);
        lista.add_css_class("terminal-lateral-lista");
        lista.add_css_class("biacodigo-arbol");

        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vexpand(true)
            .child(&lista)
            .build();

        let nombre = gtk::Label::new(Some(&carpeta.file_name().map(|n| n.to_string_lossy().to_uppercase()).unwrap_or_default()));
        nombre.set_xalign(0.0);
        nombre.set_hexpand(true);
        nombre.set_ellipsize(pango::EllipsizeMode::End);
        nombre.add_css_class("biacodigo-arbol-titulo");
        nombre.set_tooltip_text(Some(&carpeta.to_string_lossy()));
        let b_archivo = crate::barra::boton_icono("document-new-symbolic", "Archivo nuevo");
        let b_carpeta = crate::barra::boton_icono("folder-new-symbolic", "Carpeta nueva");
        let b_plegar = crate::barra::boton_icono("view-restore-symbolic", "Plegar todo");
        for b in [&b_archivo, &b_carpeta, &b_plegar] {
            b.add_css_class("mini");
        }
        let cabeza = gtk::Box::new(gtk::Orientation::Horizontal, 2);
        cabeza.add_css_class("biacodigo-arbol-cabeza");
        cabeza.append(&nombre);
        cabeza.append(&b_archivo);
        cabeza.append(&b_carpeta);
        cabeza.append(&b_plegar);

        // Los colores y bordes de la barra los pone la caja de fuera (lateral.rs).
        let raiz = gtk::Box::new(gtk::Orientation::Vertical, 4);
        raiz.append(&cabeza);
        raiz.append(&rollo);

        let a = Rc::new(Self {
            raiz,
            lista,
            carpeta: carpeta.to_path_buf(),
            ignorados: Rc::new(RefCell::new(HashSet::new())),
            git: RefCell::default(),
            avisos: RefCell::new(Avisos::default()),
            ventana: ventana.upcast_ref::<gtk::Window>().downgrade(),
        });

        // ── Filas ──
        fabrica.connect_setup({
            let w = Rc::downgrade(&a);
            move |_, o| {
                let Some(item) = o.downcast_ref::<gtk::ListItem>() else { return };
                let icono = gtk::Image::new();
                icono.add_css_class("terminal-lateral-icono");
                let texto = gtk::Label::new(None);
                texto.set_xalign(0.0);
                texto.set_ellipsize(pango::EllipsizeMode::Middle);
                texto.set_hexpand(true);
                let letra = gtk::Label::new(None);
                letra.add_css_class("biacodigo-git-letra");
                let caja = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                caja.append(&icono);
                caja.append(&texto);
                caja.append(&letra);
                let expansor = gtk::TreeExpander::new();
                expansor.set_indent_for_icon(true);
                expansor.set_child(Some(&caja));
                item.set_child(Some(&expansor));
                // Clic derecho: el menú de esa fila.
                let derecho = gtk::GestureClick::builder().button(3).build();
                let (wa, wi) = (w.clone(), item.downgrade());
                derecho.connect_pressed(move |g, _, x, y| {
                    let (Some(a), Some(item)) = (wa.upgrade(), wi.upgrade()) else { return };
                    let ruta = item
                        .item()
                        .and_downcast::<gtk::TreeListRow>()
                        .and_then(|r| r.item())
                        .and_downcast::<gio::FileInfo>()
                        .and_then(|i| archivo_de(&i))
                        .and_then(|f| f.path());
                    if let Some(w) = g.widget() {
                        a.menu(&w, x, y, ruta);
                    }
                    g.set_state(gtk::EventSequenceState::Claimed);
                });
                expansor.add_controller(derecho);
            }
        });
        fabrica.connect_bind({
            let w = Rc::downgrade(&a);
            move |_, o| {
                let (Some(a), Some(item)) = (w.upgrade(), o.downcast_ref::<gtk::ListItem>()) else { return };
                let Some(fila) = item.item().and_downcast::<gtk::TreeListRow>() else { return };
                let Some(expansor) = item.child().and_downcast::<gtk::TreeExpander>() else { return };
                expansor.set_list_row(Some(&fila));
                let Some(info) = fila.item().and_downcast::<gio::FileInfo>() else { return };
                let Some(caja) = expansor.child().and_downcast::<gtk::Box>() else { return };
                let Some(icono) = caja.first_child().and_downcast::<gtk::Image>() else { return };
                let Some(texto) = icono.next_sibling().and_downcast::<gtk::Label>() else { return };
                texto.set_text(&info.display_name());
                let carpeta = es_carpeta(&info);
                if carpeta {
                    icono.set_icon_name(Some("folder-symbolic"));
                } else if let Some(i) = info.symbolic_icon() {
                    icono.set_from_gicon(&i);
                } else {
                    icono.set_icon_name(Some("text-x-generic-symbolic"));
                }
                let ruta = archivo_de(&info).and_then(|f| f.path());
                let rel = ruta.as_deref().map(|r| proyecto::relativa(&a.carpeta, r)).unwrap_or_default();
                let tenue = proyecto::ignorado(&a.ignorados.borrow(), &rel);
                crate::barra::clase(&caja, "biacodigo-ignorado", tenue);
                // Git: letra y color (las carpetas, un punto si hay algo dentro).
                let Some(letra) = texto.next_sibling().and_downcast::<gtk::Label>() else { return };
                let git = a.git.borrow();
                let marca = if carpeta {
                    git.1.contains(&rel).then_some('•')
                } else {
                    git.0.get(&rel).copied()
                };
                for c in ["biacodigo-git-nuevo", "biacodigo-git-borrado", "biacodigo-git-renombrado", "biacodigo-git-cambiado", "biacodigo-git-carpeta"] {
                    texto.remove_css_class(c);
                    letra.remove_css_class(c);
                }
                let mut ayuda = rel.clone();
                if let Some(m) = marca {
                    let clase = if m == '•' { "biacodigo-git-carpeta" } else { super::cambios::clase_letra(m) };
                    texto.add_css_class(clase);
                    letra.add_css_class(clase);
                    if m != '•' {
                        ayuda.push_str(&format!(" — {}", super::git::que_es(m)));
                    }
                }
                letra.set_text(&marca.map(|m| m.to_string()).unwrap_or_default());
                caja.set_tooltip_text(Some(&ayuda));
            }
        });

        a.lista.connect_activate({
            let w = Rc::downgrade(&a);
            move |lista, pos| {
                let Some(a) = w.upgrade() else { return };
                let Some(fila) = lista.model().and_then(|m| m.item(pos)).and_downcast::<gtk::TreeListRow>() else { return };
                let Some(info) = fila.item().and_downcast::<gio::FileInfo>() else { return };
                if es_carpeta(&info) {
                    fila.set_expanded(!fila.is_expanded());
                } else if let Some(r) = archivo_de(&info).and_then(|f| f.path()) {
                    let abrir = a.avisos.borrow().abrir.clone();
                    if let Some(f) = abrir {
                        f(r);
                    }
                }
            }
        });

        // Clic derecho en el hueco de abajo: crear en la raíz.
        let derecho = gtk::GestureClick::builder().button(3).build();
        derecho.connect_pressed({
            let w = Rc::downgrade(&a);
            move |g, _, x, y| {
                if let (Some(a), Some(wd)) = (w.upgrade(), g.widget()) {
                    a.menu(&wd, x, y, None);
                }
            }
        });
        rollo.add_controller(derecho);

        b_archivo.connect_clicked({
            let w = Rc::downgrade(&a);
            move |_| {
                if let Some(a) = w.upgrade() {
                    let c = a.carpeta.clone();
                    a.crear(c, false);
                }
            }
        });
        b_carpeta.connect_clicked({
            let w = Rc::downgrade(&a);
            move |_| {
                if let Some(a) = w.upgrade() {
                    let c = a.carpeta.clone();
                    a.crear(c, true);
                }
            }
        });
        b_plegar.connect_clicked({
            let w = Rc::downgrade(&a);
            move |_| {
                if let Some(a) = w.upgrade() {
                    a.plegar_todo();
                }
            }
        });

        a.refrescar_ignorados();
        a
    }

    /// Vuelve a preguntar a git qué se ignora (en un hilo) y repinta.
    pub fn refrescar_ignorados(self: &Rc<Self>) {
        let carpeta = self.carpeta.clone();
        let w = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let ign = gio::spawn_blocking(move || proyecto::ignorados(&carpeta)).await.unwrap_or_default();
            if let Some(a) = w.upgrade() {
                *a.ignorados.borrow_mut() = ign;
                // Repintar las filas que se ven: basta con volver a poner la fábrica.
                let f = a.lista.factory();
                a.lista.set_factory(None::<&gtk::ListItemFactory>);
                a.lista.set_factory(f.as_ref());
            }
        });
    }

    /// Lo que dice git (de cambios.rs): se repintan las filas que se ven.
    pub fn poner_git(&self, letras: HashMap<String, char>, carpetas: HashSet<String>) {
        {
            let g = self.git.borrow();
            if g.0 == letras && g.1 == carpetas {
                return;
            }
        }
        *self.git.borrow_mut() = (letras, carpetas);
        let f = self.lista.factory();
        self.lista.set_factory(None::<&gtk::ListItemFactory>);
        self.lista.set_factory(f.as_ref());
    }

    /// Marca `ruta` en el árbol, desplegando sus carpetas. Las carpetas se
    /// leen sin bloquear: si aún no está, se vuelve a mirar en un momento.
    pub fn revelar(self: &Rc<Self>, ruta: &Path) {
        if ruta.strip_prefix(&self.carpeta).is_ok_and(|r| !r.as_os_str().is_empty()) {
            self.revelar_intento(ruta.to_path_buf(), 0);
        }
    }

    fn revelar_intento(self: &Rc<Self>, ruta: PathBuf, intento: u32) {
        let Some(m) = self.lista.model() else { return };
        for i in 0..m.n_items() {
            let Some(fila) = m.item(i).and_downcast::<gtk::TreeListRow>() else { continue };
            let Some(p) = fila.item().and_downcast::<gio::FileInfo>().and_then(|f| archivo_de(&f)).and_then(|f| f.path()) else {
                continue;
            };
            if p == ruta {
                if let Some(sel) = m.downcast_ref::<gtk::SingleSelection>() {
                    sel.set_selected(i);
                }
                // Sin FOCUS: el foco se queda en el editor.
                self.lista.scroll_to(i, gtk::ListScrollFlags::NONE, None);
                return;
            }
            if ruta.starts_with(&p) && fila.is_expandable() {
                if !fila.is_expanded() {
                    fila.set_expanded(true);
                    // Las filas de debajo cambian: se vuelve a empezar.
                    break;
                }
            }
        }
        if intento < 40 {
            let w = Rc::downgrade(self);
            glib::timeout_add_local_once(std::time::Duration::from_millis(50), move || {
                if let Some(a) = w.upgrade() {
                    a.revelar_intento(ruta, intento + 1);
                }
            });
        }
    }

    fn plegar_todo(&self) {
        let Some(m) = self.lista.model() else { return };
        // De abajo arriba: al plegar una carpeta desaparecen las filas de debajo.
        let mut i = m.n_items();
        while i > 0 {
            i -= 1;
            if let Some(f) = m.item(i).and_downcast::<gtk::TreeListRow>()
                && f.is_expanded()
            {
                f.set_expanded(false);
            }
        }
    }

    fn avisar(&self, t: &str) {
        let f = self.avisos.borrow().avisar.clone();
        if let Some(f) = f {
            f(t);
        }
    }

    /// Menú de una fila (o del hueco si `ruta` es `None`).
    fn menu(self: &Rc<Self>, sobre: &gtk::Widget, x: f64, y: f64, ruta: Option<PathBuf>) {
        let m = Menu::nuevo(sobre);
        let carpeta_destino = match &ruta {
            Some(r) if r.is_dir() => r.clone(),
            Some(r) => r.parent().map(Path::to_path_buf).unwrap_or_else(|| self.carpeta.clone()),
            None => self.carpeta.clone(),
        };
        macro_rules! opcion {
            ($texto:expr, $a:ident => $cuerpo:expr) => {{
                let w = Rc::downgrade(self);
                m.opcion($texto, "", move || {
                    if let Some($a) = w.upgrade() {
                        $cuerpo;
                    }
                });
            }};
        }
        {
            let d = carpeta_destino.clone();
            opcion!("Archivo nuevo…", a => a.crear(d.clone(), false));
        }
        {
            let d = carpeta_destino.clone();
            opcion!("Carpeta nueva…", a => a.crear(d.clone(), true));
        }
        if let Some(r) = ruta.clone() {
            m.separador();
            if r.is_file() {
                let r2 = r.clone();
                opcion!("Abrir", a => {
                    let f = a.avisos.borrow().abrir.clone();
                    if let Some(f) = f {
                        f(r2.clone());
                    }
                });
            }
            {
                let r2 = r.clone();
                opcion!("Cambiar el nombre…", a => a.renombrar(r2.clone()));
            }
            {
                let r2 = r.clone();
                opcion!("Mover a la papelera", a => a.papelera(r2.clone()));
            }
            m.separador();
            let abs = r.to_string_lossy().into_owned();
            let rel = proyecto::relativa(&self.carpeta, &r);
            m.opcion("Copiar la ruta", "", move || copiar(&abs));
            m.opcion("Copiar la ruta relativa", "", move || copiar(&rel));
        }
        m.separador();
        let dir = carpeta_destino.to_string_lossy().into_owned();
        let dir2 = dir.clone();
        m.opcion("Mostrar en Archivos", "", move || crate::abrir_modo(&["archivos", &dir]));
        m.opcion("Abrir una terminal aquí", "", move || crate::abrir_modo(&["terminal", "--carpeta", &dir2]));
        m.abrir(x, y);
    }

    fn crear(self: &Rc<Self>, en: PathBuf, carpeta: bool) {
        let Some(win) = self.ventana.upgrade() else { return };
        let a = self.clone();
        glib::spawn_future_local(async move {
            let titulo = if carpeta { "Nombre de la carpeta nueva" } else { "Nombre del archivo nuevo" };
            let Some(nombre) = dialogo::pedir_texto(&win, titulo, "Crear", "", 0).await else { return };
            // Se admiten subcarpetas («src/nuevo.rs»), pero no salir del sitio.
            if nombre.split('/').any(|p| p == "..") || nombre.starts_with('/') {
                a.avisar("Ese nombre no vale: no puede empezar por / ni llevar «..».");
                return;
            }
            let destino = en.join(&nombre);
            if destino.exists() {
                a.avisar(&format!("Ya existe «{nombre}»."));
                return;
            }
            let r = if carpeta {
                std::fs::create_dir_all(&destino)
            } else {
                destino.parent().map(std::fs::create_dir_all).unwrap_or(Ok(())).and_then(|_| {
                    std::fs::OpenOptions::new().write(true).create_new(true).open(&destino).map(|_| ())
                })
            };
            match r {
                Ok(()) if !carpeta => {
                    let f = a.avisos.borrow().abrir.clone();
                    if let Some(f) = f {
                        f(destino);
                    }
                }
                Ok(()) => {}
                Err(e) => a.avisar(&format!("No pude crear «{nombre}»: {e}")),
            }
        });
    }

    fn renombrar(self: &Rc<Self>, ruta: PathBuf) {
        let Some(win) = self.ventana.upgrade() else { return };
        let a = self.clone();
        glib::spawn_future_local(async move {
            let viejo = ruta.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            // Se selecciona el nombre sin la extensión.
            let hasta = if ruta.is_dir() { viejo.chars().count() } else { viejo.rfind('.').filter(|&i| i > 0).map_or(viejo.chars().count(), |i| viejo[..i].chars().count()) };
            let Some(nuevo) = dialogo::pedir_texto(&win, "Nuevo nombre", "Cambiar", &viejo, hasta).await else { return };
            if nuevo == viejo {
                return;
            }
            if nuevo.contains('/') || nuevo == ".." || nuevo == "." {
                a.avisar("El nombre no puede llevar «/».");
                return;
            }
            let destino = ruta.with_file_name(&nuevo);
            if destino.exists() {
                a.avisar(&format!("Ya existe «{nuevo}»."));
                return;
            }
            match std::fs::rename(&ruta, &destino) {
                Ok(()) => {
                    let f = a.avisos.borrow().renombrado.clone();
                    if let Some(f) = f {
                        f(ruta, destino);
                    }
                }
                Err(e) => a.avisar(&format!("No pude cambiar el nombre: {e}")),
            }
        });
    }

    fn papelera(self: &Rc<Self>, ruta: PathBuf) {
        let Some(win) = self.ventana.upgrade() else { return };
        let a = self.clone();
        glib::spawn_future_local(async move {
            let nombre = ruta.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let que = if ruta.is_dir() { "la carpeta" } else { "el archivo" };
            let (r, _) = dialogo::preguntar(
                &win,
                &format!("¿Mover {que} «{nombre}» a la papelera?"),
                "Se puede recuperar desde la papelera.",
                &[("Cancelar", Tono::Normal), ("Mover a la papelera", Tono::Peligro)],
                None,
            )
            .await;
            if r != Some(1) {
                return;
            }
            match gio::File::for_path(&ruta).trash(gio::Cancellable::NONE) {
                Ok(()) => {
                    a.avisar(&format!("«{nombre}» está en la papelera."));
                    let f = a.avisos.borrow().borrado.clone();
                    if let Some(f) = f {
                        f(ruta);
                    }
                }
                Err(e) => a.avisar(&format!("No pude moverlo a la papelera: {}", e.message())),
            }
        });
    }
}

fn copiar(texto: &str) {
    if let Some(d) = gtk::gdk::Display::default() {
        d.clipboard().set_text(texto);
    }
}
