//! Selector de fondo de pantalla: miniaturas de las carpetas de imágenes.

use crate::fondo;
use crate::panel::{Opciones, Panel};
use gtk::prelude::*;
use gtk::{gdk, gdk_pixbuf, gio, glib};
use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;

const ANCHO: i32 = 208;
const ALTO: i32 = 117;
const MAX: usize = 300;

pub struct Fondos {
    panel: Panel,
    rejilla: gtk::FlowBox,
    estado: gtk::Label,
    cargado: Cell<bool>,
}

/// Donde se buscan imágenes (dos niveles de subcarpetas).
fn carpetas() -> Vec<PathBuf> {
    let mut c = vec![fondo::dir_config().join("fondos")];
    if let Some(p) = glib::user_special_dir(glib::UserDirectory::Pictures) {
        c.push(p);
    }
    c.push("/usr/share/backgrounds".into());
    c.push("/usr/share/wallpapers".into());
    c
}

fn buscar(dir: &Path, nivel: u8, hallados: &mut Vec<PathBuf>) {
    let Ok(entradas) = std::fs::read_dir(dir) else {
        return;
    };
    let mut entradas: Vec<PathBuf> = entradas.flatten().map(|e| e.path()).collect();
    entradas.sort();
    for p in entradas {
        if hallados.len() >= MAX {
            return;
        }
        if p.is_dir() {
            if nivel > 0 {
                buscar(&p, nivel - 1, hallados);
            }
        } else if fondo::es_imagen(&p) {
            hallados.push(p);
        }
    }
}

/// Píxeles de una miniatura, listos para cruzar de hilo.
struct Mini {
    ruta: PathBuf,
    ancho: i32,
    alto: i32,
    paso: usize,
    alfa: bool,
    bytes: glib::Bytes,
}

fn miniatura(ruta: PathBuf) -> Option<Mini> {
    // Al doble de tamaño: se ve nítida también en pantallas densas.
    let p = gdk_pixbuf::Pixbuf::from_file_at_scale(&ruta, ANCHO * 2, ALTO * 2, true).ok()?;
    Some(Mini {
        ruta,
        ancho: p.width(),
        alto: p.height(),
        paso: p.rowstride() as usize,
        alfa: p.has_alpha(),
        bytes: p.read_pixel_bytes(),
    })
}

impl Fondos {
    pub fn nuevo(app: &gtk::Application) -> Rc<Self> {
        let tarjeta = gtk::Box::new(gtk::Orientation::Vertical, 12);
        tarjeta.add_css_class("tarjeta");
        tarjeta.add_css_class("fondos");
        let cabecera = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        let titulo = gtk::Label::new(Some("Fondo de pantalla"));
        titulo.add_css_class("subtitulo");
        titulo.set_halign(gtk::Align::Start);
        titulo.set_hexpand(true);
        cabecera.append(&titulo);
        let estado = gtk::Label::new(None);
        estado.add_css_class("tenue");
        cabecera.append(&estado);
        tarjeta.append(&cabecera);

        let rejilla = gtk::FlowBox::new();
        rejilla.set_selection_mode(gtk::SelectionMode::None);
        rejilla.set_homogeneous(true);
        rejilla.set_min_children_per_line(3);
        rejilla.set_max_children_per_line(3);
        rejilla.set_row_spacing(10);
        rejilla.set_column_spacing(10);
        rejilla.set_valign(gtk::Align::Start);
        let rollo = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .min_content_height(500)
            .max_content_height(500)
            .min_content_width(3 * ANCHO + 44)
            .child(&rejilla)
            .build();
        tarjeta.append(&rollo);
        let pie = gtk::Label::new(Some(
            "Se muestran tus Imágenes, ~/.config/lumen/fondos y los fondos del sistema. Con «Elegir archivo…» vale cualquier carpeta.",
        ));
        pie.add_css_class("tenue");
        pie.set_halign(gtk::Align::Start);
        tarjeta.append(&pie);

        let panel = Panel::nuevo(
            app,
            Opciones {
                nombre: "fondos",
                halign: gtk::Align::Center,
                valign: gtk::Align::Center,
                transicion: gtk::RevealerTransitionType::Crossfade,
                velo: true,
            },
            &tarjeta,
        );
        Rc::new(Self {
            panel,
            rejilla,
            estado,
            cargado: Cell::new(false),
        })
    }

    pub fn alternar(self: &Rc<Self>) {
        if self.panel.alternar() && !self.cargado.replace(true) {
            self.cargar();
        }
    }

    fn casilla(self: &Rc<Self>, contenido: &impl IsA<gtk::Widget>, ayuda: &str, ruta: Option<PathBuf>) {
        let b = gtk::Button::new();
        b.add_css_class("miniatura");
        b.set_child(Some(contenido));
        b.set_tooltip_text(Some(ayuda));
        b.set_size_request(ANCHO, ALTO);
        b.set_overflow(gtk::Overflow::Hidden);
        b.connect_clicked({
            let yo = Rc::downgrade(self);
            move |_| {
                fondo::cambiar(ruta.as_deref());
                if let Some(yo) = yo.upgrade() {
                    yo.panel.cerrar();
                }
            }
        });
        self.rejilla.append(&b);
    }

    /// Casilla «Elegir archivo…»: cualquier imagen de cualquier carpeta, sin copiarla.
    fn boton_archivo(self: &Rc<Self>) {
        let caja = gtk::Box::new(gtk::Orientation::Vertical, 6);
        caja.set_valign(gtk::Align::Center);
        let icono = gtk::Image::from_icon_name("document-open-symbolic");
        icono.set_pixel_size(32);
        caja.append(&icono);
        caja.append(&gtk::Label::new(Some("Elegir archivo…")));
        let b = gtk::Button::new();
        b.add_css_class("miniatura");
        b.set_child(Some(&caja));
        b.set_tooltip_text(Some("Una imagen de cualquier carpeta (se usa donde está, no se copia)"));
        b.set_size_request(ANCHO, ALTO);
        b.connect_clicked({
            let yo = Rc::downgrade(self);
            move |_| {
                let Some(yo) = yo.upgrade() else { return };
                // El panel se cierra antes: si no, el velo taparía el diálogo.
                yo.panel.cerrar();
                let filtro = gtk::FileFilter::new();
                filtro.set_name(Some("Imágenes"));
                for ext in fondo::EXTENSIONES {
                    filtro.add_suffix(ext);
                }
                let filtros = gio::ListStore::new::<gtk::FileFilter>();
                filtros.append(&filtro);
                let mut dialogo = gtk::FileDialog::builder()
                    .title("Fondo de pantalla")
                    .modal(true)
                    .filters(&filtros)
                    .default_filter(&filtro);
                if let Some(p) = glib::user_special_dir(glib::UserDirectory::Pictures) {
                    dialogo = dialogo.initial_folder(&gio::File::for_path(p));
                }
                dialogo.build().open(None::<&gtk::Window>, None::<&gio::Cancellable>, |r| {
                    if let Ok(archivo) = r
                        && let Some(ruta) = archivo.path()
                    {
                        fondo::cambiar(Some(&ruta));
                    }
                });
            }
        });
        self.rejilla.append(&b);
    }

    fn cargar(self: &Rc<Self>) {
        let degradado = gtk::Label::new(Some("Degradado"));
        degradado.add_css_class("degradado");
        self.casilla(&degradado, "El degradado de LUMEN", None);
        self.boton_archivo();
        self.estado.set_text("Buscando imágenes…");

        // Las miniaturas se decodifican en un hilo y van llegando de una en una.
        let (tx, rx) = async_channel::unbounded::<Option<Mini>>();
        std::thread::spawn(move || {
            let mut rutas = Vec::new();
            for c in carpetas() {
                buscar(&c, 2, &mut rutas);
            }
            for ruta in rutas {
                if let Some(m) = miniatura(ruta)
                    && tx.send_blocking(Some(m)).is_err()
                {
                    return;
                }
            }
            let _ = tx.send_blocking(None);
        });
        let yo = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let mut total = 0;
            while let Ok(Some(m)) = rx.recv().await {
                let Some(yo) = yo.upgrade() else { return };
                let formato = if m.alfa {
                    gdk::MemoryFormat::R8g8b8a8
                } else {
                    gdk::MemoryFormat::R8g8b8
                };
                let textura = gdk::MemoryTexture::new(m.ancho, m.alto, formato, &m.bytes, m.paso);
                let foto = gtk::Picture::for_paintable(&textura);
                foto.set_content_fit(gtk::ContentFit::Cover);
                foto.set_can_shrink(true);
                let nombre = m.ruta.file_name().unwrap_or_default().to_string_lossy().into_owned();
                yo.casilla(&foto, &nombre, Some(m.ruta));
                total += 1;
                yo.estado.set_text(&format!("{total} imágenes"));
            }
            if let Some(yo) = yo.upgrade() {
                yo.estado.set_text(&match total {
                    0 => "No encontré imágenes".to_string(),
                    n => format!("{n} imágenes"),
                });
            }
        });
    }
}
