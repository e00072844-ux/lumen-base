//! Ventana de preferencias (`lumen ajustes [PÁGINA]`). Es un programa aparte de
//! la interfaz: guarda en ajustes.conf (y ajustes.kdl para niri) y le avisa
//! con la orden «recargar».
//!
//! Aquí están el armazón, las piezas comunes y las páginas sencillas; la red
//! está en `ajustes_red` y las pantallas y el protector de la vista en
//! `ajustes_pantalla`.

use crate::ajustes::{self, ACENTOS, Ajustes, TEMAS};
use crate::barra::clase;
use crate::centro::Deslizador;
use crate::sistema::{self, Audio};
use gtk::prelude::*;
use gtk::{gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

/// (id, nombre, icono). El id sirve para abrir una página con `lumen ajustes ID`.
const PAGINAS: &[(&str, &str, &str)] = &[
    ("red", "Red", "network-wireless-symbolic"),
    ("pantalla", "Pantalla y brillo", "video-display-symbolic"),
    ("vista", "Protector de la vista", "night-light-symbolic"),
    ("apariencia", "Apariencia", "preferences-desktop-appearance-symbolic"),
    ("barra", "Barra y avisos", "view-continuous-symbolic"),
    ("accesos", "Accesos rápidos", "view-paged-symbolic"),
    ("dock", "Dock", "view-app-grid-symbolic"),
    ("ventanas", "Ventanas", "view-grid-symbolic"),
    ("entrada", "Teclado y ratón", "input-keyboard-symbolic"),
    ("sonido", "Sonido", "audio-volume-high-symbolic"),
    ("energia", "Energía y bloqueo", "battery-level-80-symbolic"),
    ("acerca", "Acerca de", "help-about-symbolic"),
];

thread_local! {
    static VENTANA: RefCell<Option<gtk::ApplicationWindow>> = const { RefCell::new(None) };
}

/// La ventana de ajustes, para colgar de ella los diálogos.
pub fn ventana() -> Option<gtk::ApplicationWindow> {
    VENTANA.with(|v| v.borrow().clone())
}

pub fn ejecutar(args: &[String]) -> glib::ExitCode {
    let inicial = args.first().cloned().unwrap_or_default();
    // Sin NON_UNIQUE: abrirla dos veces trae al frente la que ya hay.
    let app = gtk::Application::builder()
        .application_id("dev.lumen.Ajustes")
        .flags(gio::ApplicationFlags::empty())
        .build();
    app.connect_activate(move |app| {
        if let Some(abierta) = app.active_window() {
            abierta.present();
            return;
        }
        crate::estilo();
        montar(app, &inicial);
    });
    app.run_with_args::<&str>(&[])
}

/// Cambia una preferencia, la guarda y avisa a la interfaz.
pub fn cambiar(f: impl FnOnce(&mut Ajustes)) {
    ajustes::modificar(f);
    crate::orden("recargar");
}

fn montar(app: &gtk::Application, inicial: &str) {
    let ventana = gtk::ApplicationWindow::new(app);
    ventana.set_title(Some("Ajustes"));
    ventana.set_default_size(960, 700);
    ventana.add_css_class("ajustes");
    VENTANA.with(|v| *v.borrow_mut() = Some(ventana.clone()));
    // Lo que se cambie fuera de esta ventana (el panel, el dock, otra
    // instancia) también llega aquí: leer el archivo es barato.
    glib::timeout_add_seconds_local(2, || {
        ajustes::recargar();
        glib::ControlFlow::Continue
    });

    let pila = gtk::Stack::new();
    pila.set_transition_type(gtk::StackTransitionType::Crossfade);
    pila.set_transition_duration(140);
    pila.set_hexpand(true);

    let lateral = gtk::ListBox::new();
    lateral.add_css_class("lateral");
    lateral.set_selection_mode(gtk::SelectionMode::Browse);
    let rollo_lateral = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .child(&lateral)
        .width_request(230)
        .build();
    rollo_lateral.add_css_class("lateral");

    // Las páginas se construyen la primera vez que se abren: algunas leen el
    // equipo (redes, pantallas) y así la ventana aparece enseguida.
    let hechas: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    for &(_, nombre, icono) in PAGINAS {
        let fila = gtk::Box::new(gtk::Orientation::Horizontal, 12);
        fila.append(&gtk::Image::from_icon_name(icono));
        fila.append(&gtk::Label::new(Some(nombre)));
        lateral.append(&fila);
    }
    let abrir = {
        let (pila, hechas) = (pila.clone(), hechas.clone());
        move |id: &'static str| {
            if !hechas.borrow().contains(&id) {
                hechas.borrow_mut().push(id);
                let nombre = PAGINAS.iter().find(|p| p.0 == id).map_or("", |p| p.1);
                let contenido = match id {
                    "red" => crate::ajustes_red::pagina(),
                    "pantalla" => crate::ajustes_pantalla::pantalla(),
                    "vista" => crate::ajustes_pantalla::vista(),
                    "apariencia" => apariencia(),
                    "barra" => barra(),
                    "accesos" => accesos(),
                    "dock" => dock(),
                    "ventanas" => ventanas(),
                    "entrada" => entrada(),
                    "sonido" => sonido(),
                    "energia" => energia(),
                    _ => acerca(),
                };
                let titulo = gtk::Label::new(Some(nombre));
                titulo.add_css_class("ajustes-titulo");
                titulo.set_halign(gtk::Align::Start);
                let columna = gtk::Box::new(gtk::Orientation::Vertical, 18);
                columna.add_css_class("ajustes-pagina");
                columna.append(&titulo);
                columna.append(&contenido);
                let rollo = gtk::ScrolledWindow::builder()
                    .hscrollbar_policy(gtk::PolicyType::Never)
                    .child(&columna)
                    .build();
                pila.add_named(&rollo, Some(id));
            }
            pila.set_visible_child_name(id);
        }
    };
    lateral.connect_row_selected(move |_, fila| {
        if let Some(p) = fila.and_then(|f| PAGINAS.get(f.index() as usize)) {
            abrir(p.0);
        }
    });
    // GTK no recalcula el estilo de una página que no está a la vista; si el
    // acento cambió mientras tanto, saldría con el color viejo. Alternar una
    // clase al mostrarla le obliga a recalcularlo.
    pila.connect_visible_child_notify(|pila| {
        if let Some(hoja) = pila.visible_child() {
            if hoja.has_css_class("refresco") {
                hoja.remove_css_class("refresco");
            } else {
                hoja.add_css_class("refresco");
            }
        }
    });
    let primera = PAGINAS.iter().position(|p| p.0 == inicial).unwrap_or(3);
    lateral.select_row(lateral.row_at_index(primera as i32).as_ref());

    let cuerpo = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    cuerpo.append(&rollo_lateral);
    cuerpo.append(&pila);
    ventana.set_child(Some(&cuerpo));
    ventana.present();
}

// ── Piezas ─────────────────────────────────────────────────────────────────

/// Un grupo con título y una tarjeta donde van las filas.
pub fn grupo(pagina: &gtk::Box, titulo: &str) -> gtk::Box {
    if !titulo.is_empty() {
        let t = gtk::Label::new(Some(titulo));
        t.add_css_class("ajustes-grupo");
        t.set_halign(gtk::Align::Start);
        pagina.append(&t);
    }
    let tarjeta = gtk::Box::new(gtk::Orientation::Vertical, 0);
    tarjeta.add_css_class("ajustes-tarjeta");
    pagina.append(&tarjeta);
    tarjeta
}

/// Texto explicativo bajo un grupo.
pub fn nota(pagina: &gtk::Box, texto: &str) -> gtk::Label {
    let n = gtk::Label::new(Some(texto));
    n.add_css_class("tenue");
    n.add_css_class("ajustes-nota");
    n.set_wrap(true);
    n.set_xalign(0.0);
    n.set_halign(gtk::Align::Start);
    pagina.append(&n);
    n
}

/// Una fila: nombre y explicación a la izquierda, el control a la derecha.
pub fn fila(tarjeta: &gtk::Box, titulo: &str, detalle: &str, control: &impl IsA<gtk::Widget>) -> gtk::Box {
    let caja = gtk::Box::new(gtk::Orientation::Horizontal, 16);
    caja.add_css_class("ajustes-fila");
    let textos = gtk::Box::new(gtk::Orientation::Vertical, 2);
    textos.set_hexpand(true);
    textos.set_valign(gtk::Align::Center);
    let t = gtk::Label::new(Some(titulo));
    t.set_halign(gtk::Align::Start);
    t.set_wrap(true);
    t.set_xalign(0.0);
    textos.append(&t);
    if !detalle.is_empty() {
        let d = gtk::Label::new(Some(detalle));
        d.add_css_class("tenue");
        d.set_halign(gtk::Align::Start);
        d.set_wrap(true);
        d.set_xalign(0.0);
        textos.append(&d);
    }
    caja.append(&textos);
    control.set_valign(gtk::Align::Center);
    caja.append(control);
    tarjeta.append(&caja);
    caja
}

/// Una fila que solo enseña un dato.
pub fn dato(tarjeta: &gtk::Box, titulo: &str, valor: &str) -> gtk::Label {
    let v = gtk::Label::new(Some(valor));
    v.add_css_class("tenue");
    v.set_selectable(true);
    v.set_ellipsize(pango::EllipsizeMode::End);
    v.set_max_width_chars(44);
    fila(tarjeta, titulo, "", &v);
    v
}

pub fn interruptor(activo: bool, al_cambiar: impl Fn(bool) + 'static) -> gtk::Switch {
    let s = gtk::Switch::new();
    s.set_active(activo);
    s.connect_active_notify(move |s| al_cambiar(s.is_active()));
    s
}

pub fn boton(texto: &str, al_pulsar: impl Fn(&gtk::Button) + 'static) -> gtk::Button {
    let b = gtk::Button::with_label(texto);
    b.add_css_class("ajustes-boton");
    b.connect_clicked(al_pulsar);
    b
}

/// Botones unidos de los que solo uno está elegido.
pub fn opciones<T: Copy + PartialEq + 'static>(
    valores: &[(T, &str)],
    actual: T,
    al_cambiar: impl Fn(T) + 'static,
) -> gtk::Box {
    let caja = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    caja.add_css_class("opciones");
    let al_cambiar = Rc::new(al_cambiar);
    let mut primero: Option<gtk::ToggleButton> = None;
    for (valor, texto) in valores {
        let b = gtk::ToggleButton::with_label(texto);
        if let Some(p) = &primero {
            b.set_group(Some(p));
        }
        b.set_active(*valor == actual);
        let (valor, al_cambiar) = (*valor, al_cambiar.clone());
        b.connect_toggled(move |b| {
            if b.is_active() {
                al_cambiar(valor);
            }
        });
        caja.append(&b);
        primero.get_or_insert(b);
    }
    caja
}

/// `opciones` para valores de texto guardados en los ajustes.
pub fn opciones_txt(
    valores: &[(&'static str, &str)],
    actual: &str,
    al_cambiar: impl Fn(&'static str) + 'static,
) -> gtk::Box {
    let actual = valores.iter().map(|v| v.0).find(|v| *v == actual).unwrap_or(valores[0].0);
    opciones(valores, actual, al_cambiar)
}

/// Lista desplegable de (valor, nombre visible).
pub fn desplegable(valores: Vec<(String, String)>, actual: &str, al_cambiar: impl Fn(String) + 'static) -> gtk::DropDown {
    let nombres: Vec<&str> = valores.iter().map(|v| v.1.as_str()).collect();
    let d = gtk::DropDown::from_strings(&nombres);
    if let Some(i) = valores.iter().position(|v| v.0 == actual) {
        d.set_selected(i as u32);
    }
    d.connect_selected_notify(move |d| {
        if let Some(v) = valores.get(d.selected() as usize) {
            al_cambiar(v.0.clone());
        }
    });
    d
}

/// Barra numérica que avisa cuando se deja de mover (no a cada píxel: cada
/// aviso reescribe la configuración de niri).
pub fn barra_num(min: f64, max: f64, paso: f64, valor: f64, al_cambiar: impl Fn(f64) + 'static) -> gtk::Scale {
    let s = gtk::Scale::with_range(gtk::Orientation::Horizontal, min, max, paso);
    s.set_value(valor);
    s.set_draw_value(false);
    s.set_size_request(240, -1);
    s.add_css_class("ajustes-barra");
    let turno = Rc::new(Cell::new(0u32));
    let al_cambiar = Rc::new(al_cambiar);
    s.connect_value_changed(move |s| {
        let t = turno.get().wrapping_add(1);
        turno.set(t);
        let (v, turno, f) = (s.value(), turno.clone(), al_cambiar.clone());
        glib::timeout_add_local_once(Duration::from_millis(350), move || {
            if turno.get() == t {
                f(v);
            }
        });
    });
    s
}

/// Barra de porcentaje que se arrastra, como la del volumen, con el valor
/// al lado (se actualiza al momento; el ajuste se guarda al soltar).
fn barra_pct(min: u32, valor: u32, al_cambiar: impl Fn(u32) + 'static) -> gtk::Box {
    let caja = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let cifra = gtk::Label::new(None);
    cifra.set_width_chars(5);
    cifra.set_xalign(1.0);
    cifra.add_css_class("dim-label");
    let poner = {
        let cifra = cifra.clone();
        move |v: u32| {
            cifra.set_text(&match v {
                0 => "Nada".to_string(),
                100 => "Opaca".to_string(),
                _ => format!("{v} %"),
            })
        }
    };
    poner(valor);
    let barra = barra_num(min as f64, 100.0, 1.0, valor.clamp(min, 100) as f64, move |v| {
        al_cambiar(v.round() as u32)
    });
    barra.connect_value_changed(move |b| poner(b.value().round() as u32));
    caja.append(&barra);
    caja.append(&cifra);
    caja
}

pub fn pagina() -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, 10)
}

/// Cambia una clave de org.gnome.desktop.interface (la leen las apps GTK y el portal).
fn gsettings(clave: &str, valor: &str) {
    sistema::ejecutar("gsettings", &["set", "org.gnome.desktop.interface", clave, valor]);
}

// ── Apariencia ─────────────────────────────────────────────────────────────

/// Miniatura de un tema: el fondo, una barra y un punto del acento.
fn muestra_tema(id: &'static str) -> gtk::DrawingArea {
    let lienzo = gtk::DrawingArea::new();
    lienzo.set_content_width(132);
    lienzo.set_content_height(78);
    lienzo.set_draw_func(move |_, cr, ancho, alto| {
        let (_, _, base, degradado) = *ajustes::tema(id);
        let (w, h) = (ancho as f64, alto as f64);
        let color = |hex: &str| {
            let (r, g, b) = ajustes::rgb(hex);
            (r as f64 / 255.0, g as f64 / 255.0, b as f64 / 255.0)
        };
        redondeo(cr, 0.0, 0.0, w, h, 10.0);
        cr.clip();
        let grad = gtk::cairo::LinearGradient::new(0.0, 0.0, w, h);
        for (i, c) in degradado.iter().enumerate() {
            let (r, g, b) = color(c);
            grad.add_color_stop_rgb(i as f64 / 3.0, r, g, b);
        }
        let _ = cr.set_source(&grad);
        let _ = cr.paint();
        // La muestra enseña la superficie del modo elegido.
        let base = if ajustes::actual().modo == "claro" { ajustes::mezclar(base, 0.95) } else { base.to_string() };
        let (r, g, b) = color(&base);
        cr.set_source_rgba(r, g, b, 0.92);
        redondeo(cr, 6.0, 6.0, w - 12.0, 12.0, 6.0);
        let _ = cr.fill();
        redondeo(cr, w - 58.0, 24.0, 52.0, h - 30.0, 8.0);
        let _ = cr.fill();
        let (r, g, b) = color(ajustes::color_acento(&ajustes::actual().acento));
        cr.set_source_rgb(r, g, b);
        cr.arc(14.0, 12.0, 3.0, 0.0, std::f64::consts::TAU);
        let _ = cr.fill();
        redondeo(cr, w - 52.0, 30.0, 30.0, 6.0, 3.0);
        let _ = cr.fill();
    });
    lienzo
}

fn redondeo(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    use std::f64::consts::FRAC_PI_2;
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -FRAC_PI_2, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, FRAC_PI_2);
    cr.arc(x + r, y + h - r, r, FRAC_PI_2, 2.0 * FRAC_PI_2);
    cr.arc(x + r, y + r, r, 2.0 * FRAC_PI_2, 3.0 * FRAC_PI_2);
    cr.close_path();
}

/// Temas de puntero instalados.
fn temas_cursor() -> Vec<String> {
    let casa = glib::home_dir();
    let mut dirs = vec![
        std::path::PathBuf::from("/usr/share/icons"),
        casa.join(".local/share/icons"),
        casa.join(".icons"),
    ];
    dirs.dedup();
    let mut temas: Vec<String> = dirs
        .iter()
        .filter_map(|d| std::fs::read_dir(d).ok())
        .flatten()
        .flatten()
        .filter(|e| e.path().join("cursors").is_dir())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    temas.sort();
    temas.dedup();
    temas
}

fn apariencia() -> gtk::Widget {
    let a = ajustes::actual();
    let p = pagina();

    let t = grupo(&p, "Tema");
    let rejilla = gtk::FlowBox::new();
    rejilla.set_selection_mode(gtk::SelectionMode::None);
    rejilla.set_max_children_per_line(6);
    rejilla.set_min_children_per_line(3);
    rejilla.set_column_spacing(10);
    rejilla.set_row_spacing(10);
    rejilla.add_css_class("ajustes-fila");
    let tarjetas: Rc<RefCell<Vec<(&'static str, gtk::Button, gtk::DrawingArea)>>> = Rc::default();
    for (id, nombre, _, _) in TEMAS {
        let b = gtk::Button::new();
        b.add_css_class("tema");
        clase(&b, "elegida", a.tema == id);
        let col = gtk::Box::new(gtk::Orientation::Vertical, 6);
        let lienzo = muestra_tema(id);
        col.append(&lienzo);
        col.append(&gtk::Label::new(Some(nombre)));
        b.set_child(Some(&col));
        b.connect_clicked({
            let tarjetas = tarjetas.clone();
            move |_| {
                cambiar(|a| a.tema = id.to_string());
                for (n, b, _) in tarjetas.borrow().iter() {
                    clase(b, "elegida", *n == id);
                }
            }
        });
        rejilla.insert(&b, -1);
        tarjetas.borrow_mut().push((id, b, lienzo));
    }
    t.append(&rejilla);

    fila(
        &t,
        "Modo",
        "Barra, paneles y aplicaciones de Lumen. La terminal y el bloqueo siguen oscuros.",
        &opciones_txt(&[("oscuro", "Oscuro"), ("claro", "Claro")], &a.modo, {
            let tarjetas = tarjetas.clone();
            move |v| {
                cambiar(|a| a.modo = v.into());
                for (_, _, lienzo) in tarjetas.borrow().iter() {
                    lienzo.queue_draw();
                }
            }
        }),
    );

    let elegir = boton("Elegir…", |b| {
        if !crate::orden("fondos") {
            b.set_label("Solo dentro de la sesión Lumen");
        }
    });
    fila(&t, "Fondo de pantalla", "Sin imagen, el escritorio usa el degradado del tema.", &elegir);

    let muestras = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    let botones: Rc<RefCell<Vec<(String, gtk::Button)>>> = Rc::default();
    for (nombre, _) in ACENTOS {
        let b = gtk::Button::new();
        b.add_css_class("muestra");
        b.add_css_class(&format!("muestra-{nombre}"));
        b.set_tooltip_text(Some(nombre));
        clase(&b, "elegida", a.acento == nombre);
        b.connect_clicked({
            let (botones, tarjetas) = (botones.clone(), tarjetas.clone());
            move |_| {
                cambiar(|a| a.acento = nombre.to_string());
                for (n, b) in botones.borrow().iter() {
                    clase(b, "elegida", n == nombre);
                }
                for (_, _, lienzo) in tarjetas.borrow().iter() {
                    lienzo.queue_draw();
                }
            }
        });
        muestras.append(&b);
        botones.borrow_mut().push((nombre.to_string(), b));
    }
    fila(&t, "Color de acento", "También el borde de la ventana activa.", &muestras);
    fila(
        &t,
        "Opacidad de la barra",
        "Arrastra hasta el principio para que sea transparente.",
        &barra_pct(0, a.barra_opacidad, |v| cambiar(|a| a.barra_opacidad = v)),
    );
    fila(
        &t,
        "Opacidad del dock",
        "Arrastra hasta el principio para que sea transparente.",
        &barra_pct(0, a.dock_opacidad, |v| cambiar(|a| a.dock_opacidad = v)),
    );
    fila(
        &t,
        "Opacidad de paneles y menús",
        "Con menos opacidad se ve más el desenfoque del fondo.",
        &barra_pct(40, a.opacidad, |v| cambiar(|a| a.opacidad = v)),
    );

    let t = grupo(&p, "Otras aplicaciones");
    fila(
        &t,
        "Estilo",
        "Lo que piden a las apps GTK, Qt y Flatpak que siguen la preferencia del sistema.",
        &opciones_txt(
            &[("oscuro", "Oscuro"), ("claro", "Claro"), ("sistema", "Sin preferencia")],
            &a.apps_estilo,
            |v| {
                cambiar(|a| a.apps_estilo = v.into());
                let esquema = match v {
                    "oscuro" => "prefer-dark",
                    "claro" => "prefer-light",
                    _ => "default",
                };
                gsettings("color-scheme", esquema);
            },
        ),
    );
    fila(
        &t,
        "Tamaño del texto",
        "Escala el texto de las aplicaciones (no el de la interfaz de Lumen).",
        &opciones(
            &[(90, "90 %"), (100, "100 %"), (110, "110 %"), (125, "125 %"), (150, "150 %")],
            a.texto_escala,
            |v| {
                cambiar(|a| a.texto_escala = v);
                gsettings("text-scaling-factor", &format!("{:.2}", v as f64 / 100.0));
            },
        ),
    );

    let t = grupo(&p, "Puntero");
    let mut lista = vec![(String::new(), "Adwaita (del sistema)".to_string())];
    lista.extend(
        temas_cursor()
            .into_iter()
            .filter(|n| n != "Adwaita" && n != "default")
            .map(|n| (n.clone(), n)),
    );
    fila(
        &t,
        "Tema",
        "",
        &desplegable(lista, &a.cursor_tema, |v| {
            cambiar(|a| a.cursor_tema = v.clone());
            gsettings("cursor-theme", if v.is_empty() { "Adwaita" } else { &v });
        }),
    );
    fila(
        &t,
        "Tamaño",
        "Las ventanas ya abiertas lo toman al volver a abrirlas.",
        &opciones(
            &[(16, "Pequeño"), (24, "Normal"), (32, "Grande"), (48, "Enorme")],
            a.cursor_tam,
            |v| {
                cambiar(|a| a.cursor_tam = v);
                gsettings("cursor-size", &v.to_string());
            },
        ),
    );
    p.upcast()
}

// ── Barra y avisos ─────────────────────────────────────────────────────────

fn barra() -> gtk::Widget {
    let a = ajustes::actual();
    let p = pagina();

    let t = grupo(&p, "Barra");
    fila(
        &t,
        "Posición",
        "",
        &opciones_txt(
            &[("arriba", "Arriba"), ("abajo", "Abajo"), ("izquierda", "Izquierda"), ("derecha", "Derecha")],
            &a.barra_posicion,
            |v| {
                cambiar(|a| a.barra_posicion = v.into())
            },
        ),
    );
    fila(
        &t,
        "Estilo",
        "Flotante deja un margen alrededor y esquinas redondeadas.",
        &opciones_txt(&[("flotante", "Flotante"), ("pegada", "Pegada al borde")], &a.barra_estilo, |v| {
            cambiar(|a| a.barra_estilo = v.into())
        }),
    );
    fila(
        &t,
        "Alto",
        "",
        &opciones_txt(
            &[("compacta", "Compacta"), ("normal", "Normal"), ("amplia", "Amplia")],
            &a.barra_alto,
            |v| cambiar(|a| a.barra_alto = v.into()),
        ),
    );

    let t = grupo(&p, "Qué enseña");
    fila(
        &t,
        "Escritorios",
        "",
        &interruptor(a.barra_escritorios, |v| cambiar(|a| a.barra_escritorios = v)),
    );
    fila(
        &t,
        "Escritorios con número",
        "En vez de puntos.",
        &interruptor(a.barra_numeros, |v| cambiar(|a| a.barra_numeros = v)),
    );
    fila(
        &t,
        "Título de la ventana activa",
        "",
        &interruptor(a.barra_titulo, |v| cambiar(|a| a.barra_titulo = v)),
    );
    fila(
        &t,
        "Porcentaje de batería",
        "",
        &interruptor(a.barra_porcentaje, |v| cambiar(|a| a.barra_porcentaje = v)),
    );
    fila(
        &t,
        "Iconos de la bandeja",
        "Los de las aplicaciones en segundo plano.",
        &interruptor(a.barra_bandeja, |v| cambiar(|a| a.barra_bandeja = v)),
    );
    fila(
        &t,
        "Medidor de recursos",
        "CPU, memoria, red y discos; se elige qué ver desde su globo.",
        &interruptor(a.barra_recursos, |v| cambiar(|a| a.barra_recursos = v)),
    );
    fila(
        &t,
        "Música",
        "Un botón con lo que suena y sus controles. Solo sale mientras hay algo puesto.",
        &interruptor(a.barra_musica, |v| cambiar(|a| a.barra_musica = v)),
    );

    let t = grupo(&p, "Reloj");
    fila(
        &t,
        "Formato de hora",
        "",
        &opciones(&[(false, "24 horas"), (true, "12 horas")], a.reloj_12h, |v| {
            cambiar(|a| a.reloj_12h = v)
        }),
    );
    fila(
        &t,
        "Mostrar la fecha",
        "",
        &interruptor(a.reloj_fecha, |v| cambiar(|a| a.reloj_fecha = v)),
    );
    fila(
        &t,
        "Mostrar segundos",
        "",
        &interruptor(a.reloj_segundos, |v| cambiar(|a| a.reloj_segundos = v)),
    );

    let t = grupo(&p, "Avisos");
    fila(
        &t,
        "Dónde salen",
        "",
        &opciones_txt(
            &[
                ("arriba-derecha", "Arriba a la derecha"),
                ("arriba-centro", "Arriba al centro"),
                ("abajo-derecha", "Abajo a la derecha"),
            ],
            &a.aviso_posicion,
            |v| cambiar(|a| a.aviso_posicion = v.into()),
        ),
    );
    fila(
        &t,
        "Tiempo en pantalla",
        "Lo que dura un aviso que no pide otro tiempo.",
        &opciones(
            &[(3, "3 s"), (5, "5 s"), (8, "8 s"), (12, "12 s"), (20, "20 s")],
            a.aviso_segundos,
            |v| cambiar(|a| a.aviso_segundos = v),
        ),
    );
    fila(
        &t,
        "Discos USB",
        "Avisa al conectar o quitar un USB o disco externo, con botones para abrirlo o expulsarlo.",
        &interruptor(a.aviso_usb, |v| cambiar(|a| a.aviso_usb = v)),
    );
    p.upcast()
}

// ── Accesos rápidos ────────────────────────────────────────────────────────

/// Qué botones salen en el panel de accesos rápidos y en qué orden. Es el mismo
/// editor que abre el lápiz del propio panel.
fn accesos() -> gtk::Widget {
    let p = pagina();
    nota(
        &p,
        "Los botones del panel de la barra (Wi-Fi, Bluetooth, No molestar…). Sube, baja, quita o \
         añade; el panel cambia al momento. También se puede desde el lápiz del propio panel.",
    );
    let editor = crate::accesos::editor(|lista| cambiar(|a| a.centro_teclas = lista));
    p.append(&editor.caja);
    p.upcast()
}

// ── Dock ───────────────────────────────────────────────────────────────────

fn dock() -> gtk::Widget {
    let a = ajustes::actual();
    let p = pagina();

    let t = grupo(&p, "Dock");
    fila(&t, "Mostrar el dock", "", &interruptor(a.dock, |v| cambiar(|a| a.dock = v)));
    fila(
        &t,
        "Siempre a la vista",
        "Si está apagado, se esconde y vuelve al llevar el puntero al borde inferior. También con Super+Mayús+D.",
        &interruptor(a.dock_fijo, |v| cambiar(|a| a.dock_fijo = v)),
    );
    fila(
        &t,
        "Espera antes de esconderse",
        "",
        &opciones(
            &[(200, "Corta"), (450, "Normal"), (1000, "1 s"), (2000, "2 s")],
            a.dock_retardo,
            |v| cambiar(|a| a.dock_retardo = v),
        ),
    );

    let t = grupo(&p, "Aspecto");
    fila(
        &t,
        "Tamaño de los iconos",
        "",
        &opciones(
            &[(32, "Pequeño"), (40, "Normal"), (48, "Grande"), (56, "Enorme")],
            a.dock_iconos,
            |v| cambiar(|a| a.dock_iconos = v),
        ),
    );
    fila(
        &t,
        "Botón de aplicaciones",
        "",
        &interruptor(a.dock_rejilla, |v| cambiar(|a| a.dock_rejilla = v)),
    );
    fila(
        &t,
        "Indicadores de ventanas abiertas",
        "La raya bajo cada icono.",
        &interruptor(a.dock_puntos, |v| cambiar(|a| a.dock_puntos = v)),
    );

    let t = grupo(&p, "Aplicaciones fijadas");
    let lista = gtk::Box::new(gtk::Orientation::Vertical, 0);
    t.append(&lista);
    let pintar: Rc<dyn Fn()> = Rc::new({
        let lista = lista.clone();
        move || {
            while let Some(h) = lista.first_child() {
                lista.remove(&h);
            }
            let fijadas = ajustes::actual().fijadas();
            if fijadas.is_empty() {
                let v = gtk::Label::new(Some(
                    "Ninguna. Usa «Añadir aplicación», o clic derecho sobre una aplicación en el dock o en el lanzador → «Fijar en el dock».",
                ));
                v.add_css_class("tenue");
                v.add_css_class("ajustes-fila");
                v.set_wrap(true);
                v.set_xalign(0.0);
                lista.append(&v);
            }
            for (i, id) in fijadas.iter().enumerate() {
                let info = gio::AppInfo::all().into_iter().find(|a| a.id().is_some_and(|i| i == id.as_str()));
                let nombre = info.as_ref().map_or(id.clone(), |i| i.display_name().to_string());
                let controles = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                let mover = |icono: &str, ayuda: &str, delta: isize| {
                    let b = gtk::Button::from_icon_name(icono);
                    b.add_css_class("ajustes-boton");
                    b.set_tooltip_text(Some(ayuda));
                    let id = id.clone();
                    b.connect_clicked(move |_| {
                        cambiar(|a| {
                            let mut l = a.fijadas();
                            if let Some(j) = l.iter().position(|x| *x == id) {
                                let k = j as isize + delta;
                                if k >= 0 && (k as usize) < l.len() {
                                    l.swap(j, k as usize);
                                }
                            }
                            a.dock_fijadas = l.join(",");
                        });
                    });
                    b
                };
                let arriba = mover("go-previous-symbolic", "Más a la izquierda", -1);
                arriba.set_sensitive(i > 0);
                let abajo = mover("go-next-symbolic", "Más a la derecha", 1);
                abajo.set_sensitive(i + 1 < fijadas.len());
                controles.append(&arriba);
                controles.append(&abajo);
                let quitar = gtk::Button::with_label("Quitar");
                quitar.add_css_class("ajustes-boton");
                quitar.connect_clicked({
                    let id = id.clone();
                    move |_| {
                        cambiar(|a| {
                            let l: Vec<String> = a.fijadas().into_iter().filter(|x| *x != id).collect();
                            a.dock_fijadas = l.join(",");
                        })
                    }
                });
                controles.append(&quitar);
                let caja = fila(&lista, &nombre, id, &controles);
                if let Some(icono) = info.as_ref().and_then(|i| i.icon()) {
                    let img = gtk::Image::from_gicon(&icono);
                    img.set_pixel_size(32);
                    caja.prepend(&img);
                }
            }
        }
    });
    pintar();
    let anadir = gtk::MenuButton::new();
    anadir.set_label("Añadir aplicación…");
    anadir.add_css_class("ajustes-boton");
    anadir.set_halign(gtk::Align::Start);
    anadir.set_margin_top(6);
    anadir.set_popover(Some(&elegir_app()));
    t.append(&anadir);
    // La lista se rehace al volver a la página (o tras mover y quitar).
    let debil = p.downgrade();
    let ultima = RefCell::new(ajustes::actual().dock_fijadas);
    glib::timeout_add_local(Duration::from_millis(400), move || {
        let Some(_p) = debil.upgrade() else {
            return glib::ControlFlow::Break;
        };
        // Cambia desde aquí o desde el menú del dock: se relee el archivo.
        let ahora = leer_fijadas();
        if *ultima.borrow() != ahora {
            *ultima.borrow_mut() = ahora;
            pintar();
        }
        glib::ControlFlow::Continue
    });
    p.upcast()
}

/// Globo con buscador y lista de las aplicaciones instaladas para fijarlas.
fn elegir_app() -> gtk::Popover {
    let globo = gtk::Popover::new();
    let caja = gtk::Box::new(gtk::Orientation::Vertical, 8);
    let buscar = gtk::SearchEntry::new();
    buscar.set_placeholder_text(Some("Buscar aplicación…"));
    caja.append(&buscar);
    let lista = gtk::ListBox::new();
    lista.set_selection_mode(gtk::SelectionMode::None);
    lista.set_activate_on_single_click(true);
    let rollo = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .min_content_height(320)
        .max_content_height(320)
        .min_content_width(320)
        .child(&lista)
        .build();
    caja.append(&rollo);
    globo.set_child(Some(&caja));

    let pintar = {
        let (lista, buscar) = (lista.clone(), buscar.clone());
        move || {
            lista.remove_all();
            let fijadas = ajustes::actual().fijadas();
            let texto = buscar.text().to_lowercase();
            let mut apps: Vec<gio::AppInfo> = gio::AppInfo::all()
                .into_iter()
                .filter(|a| a.should_show())
                .filter(|a| a.id().is_some_and(|i| !fijadas.iter().any(|f| *f == i.as_str())))
                .filter(|a| texto.is_empty() || a.display_name().to_lowercase().contains(&texto))
                .collect();
            apps.sort_by_key(|a| a.display_name().to_lowercase());
            for a in apps {
                let fila = gtk::Box::new(gtk::Orientation::Horizontal, 10);
                fila.set_margin_top(4);
                fila.set_margin_bottom(4);
                fila.set_margin_start(4);
                let img = match a.icon() {
                    Some(i) => gtk::Image::from_gicon(&i),
                    None => gtk::Image::from_icon_name("application-x-executable"),
                };
                img.set_pixel_size(24);
                fila.append(&img);
                let n = gtk::Label::new(Some(&a.display_name()));
                n.set_xalign(0.0);
                n.set_ellipsize(pango::EllipsizeMode::End);
                fila.append(&n);
                let r = gtk::ListBoxRow::new();
                r.set_child(Some(&fila));
                // SAFETY: el id se guarda como dato del propio objeto.
                unsafe { r.set_data("id", a.id().map(|i| i.to_string()).unwrap_or_default()) };
                lista.append(&r);
            }
        }
    };
    let pintar = Rc::new(pintar);
    buscar.connect_search_changed({
        let pintar = pintar.clone();
        move |_| pintar()
    });
    globo.connect_show({
        let (pintar, buscar) = (pintar.clone(), buscar.clone());
        move |_| {
            buscar.set_text("");
            pintar();
            buscar.grab_focus();
        }
    });
    lista.connect_row_activated({
        let globo = globo.downgrade();
        move |_, r| {
            // SAFETY: puesto arriba como String.
            let id = unsafe { r.data::<String>("id").map(|p| p.as_ref().clone()) };
            if let Some(id) = id.filter(|i| !i.is_empty()) {
                cambiar(|a| {
                    let mut l = a.fijadas();
                    if !l.contains(&id) {
                        l.push(id);
                    }
                    a.dock_fijadas = l.join(",");
                });
            }
            if let Some(g) = globo.upgrade() {
                g.popdown();
            }
        }
    });
    globo
}

/// Las fijadas tal como están en el archivo (el dock las cambia desde la interfaz).
fn leer_fijadas() -> String {
    let ruta = crate::fondo::dir_config().join("ajustes.conf");
    std::fs::read_to_string(ruta)
        .unwrap_or_default()
        .lines()
        .find_map(|l| l.strip_prefix("dock_fijadas").and_then(|r| r.trim_start().strip_prefix('=')))
        .map(|v| v.trim().to_string())
        .unwrap_or_default()
}

// ── Ventanas ───────────────────────────────────────────────────────────────

const ATAJOS: [(&str, &str); 16] = [
    ("Super + ← → / H L", "Ir a la columna de al lado"),
    ("Super + ↑ ↓ / K J", "Ventana de arriba o abajo, o escritorio"),
    ("Super + Mayús + ← →", "Mover la columna"),
    ("Super + R", "Cambiar el ancho (⅓, ½, ⅔)"),
    ("Super + − / =", "Estrechar o ensanchar un 10 %"),
    ("Super + F", "Maximizar la columna"),
    ("Super + Mayús + F", "Pantalla completa"),
    ("Super + , / .", "Meter o sacar la ventana de la columna"),
    ("Super + Mayús + V", "Ventana flotante"),
    ("Super + O", "Vista general"),
    ("Alt + Tab", "Cambiar de ventana (con Mayús, hacia atrás)"),
    ("Alt + ` (encima del Tab)", "Ventanas de la misma aplicación"),
    ("Super + Q", "Cerrar la ventana"),
    ("Super + 1…9", "Ir al escritorio"),
    ("Super + I", "Estos ajustes"),
    ("Super + Mayús + /", "Todos los atajos"),
];

fn ventanas() -> gtk::Widget {
    let a = ajustes::actual();
    let p = pagina();
    nota(
        &p,
        "niri coloca las ventanas en columnas sobre una cinta que se desplaza: no hay límite de ventanas \
         y ninguna tapa a otra. Los cambios se aplican al momento.",
    );

    let t = grupo(&p, "Mosaico");
    fila(
        &t,
        "Separación entre ventanas",
        "",
        &opciones(
            &[(0, "Ninguna"), (4, "4 px"), (8, "8 px"), (12, "12 px"), (16, "16 px"), (24, "24 px")],
            a.ven_huecos,
            |v| cambiar(|a| a.ven_huecos = v),
        ),
    );
    fila(
        &t,
        "Ancho de una ventana nueva",
        "",
        &opciones_txt(
            &[("0.33333", "⅓"), ("0.5", "½"), ("0.66667", "⅔"), ("1.0", "Completo")],
            &a.ven_ancho,
            |v| cambiar(|a| a.ven_ancho = v.into()),
        ),
    );
    fila(
        &t,
        "Centrar la ventana activa",
        "«Si no cabe» la centra solo cuando la de al lado no se vería entera.",
        &opciones_txt(
            &[("never", "Nunca"), ("on-overflow", "Si no cabe"), ("always", "Siempre")],
            &a.ven_centrar,
            |v| cambiar(|a| a.ven_centrar = v.into()),
        ),
    );
    fila(
        &t,
        "Centrar una ventana sola",
        "Cuando es la única del escritorio.",
        &interruptor(a.ven_centrar_unica, |v| cambiar(|a| a.ven_centrar_unica = v)),
    );

    let t = grupo(&p, "Aspecto");
    fila(
        &t,
        "Anillo de la ventana activa",
        "Un contorno del color de acento alrededor de la ventana con el foco.",
        &interruptor(a.ven_anillo, |v| cambiar(|a| a.ven_anillo = v)),
    );
    fila(
        &t,
        "Grosor del anillo",
        "",
        &opciones(&[(1, "1 px"), (2, "2 px"), (3, "3 px"), (4, "4 px"), (6, "6 px")], a.ven_anillo_ancho, |v| {
            cambiar(|a| a.ven_anillo_ancho = v)
        }),
    );
    fila(
        &t,
        "Borde en todas las ventanas",
        "Un borde fino que ocupa sitio dentro del mosaico.",
        &interruptor(a.ven_borde, |v| cambiar(|a| a.ven_borde = v)),
    );
    fila(
        &t,
        "Esquinas redondeadas",
        "",
        &opciones(
            &[(0, "Rectas"), (8, "8 px"), (14, "14 px"), (20, "20 px")],
            a.ven_esquinas,
            |v| cambiar(|a| a.ven_esquinas = v),
        ),
    );
    fila(&t, "Sombra", "", &interruptor(a.ven_sombra, |v| cambiar(|a| a.ven_sombra = v)));

    let t = grupo(&p, "Animaciones");
    fila(
        &t,
        "Animaciones",
        "Al abrir, cerrar y mover ventanas y al cambiar de escritorio.",
        &interruptor(a.ven_animaciones, |v| cambiar(|a| a.ven_animaciones = v)),
    );
    fila(
        &t,
        "Velocidad",
        "",
        &opciones_txt(
            &[("lenta", "Lenta"), ("normal", "Normal"), ("rapida", "Rápida")],
            &a.ven_anim_vel,
            |v| cambiar(|a| a.ven_anim_vel = v.into()),
        ),
    );

    let t = grupo(&p, "Cambiar de ventana (Alt+Tab)");
    fila(
        &t,
        "Alt+Tab",
        "Mantén Alt y pulsa Tab para ver las ventanas recientes con su vista previa.",
        &interruptor(a.ven_alttab, |v| cambiar(|a| a.ven_alttab = v)),
    );
    fila(
        &t,
        "Ventanas que recorre",
        "",
        &opciones_txt(
            &[("todas", "Todas"), ("pantalla", "Esta pantalla"), ("escritorio", "Este escritorio")],
            &a.ven_alttab_ambito,
            |v| cambiar(|a| a.ven_alttab_ambito = v.into()),
        ),
    );
    fila(
        &t,
        "Tamaño de las vistas previas",
        "",
        &opciones_txt(
            &[("pequena", "Pequeñas"), ("normal", "Normales"), ("grande", "Grandes")],
            &a.ven_alttab_vista,
            |v| cambiar(|a| a.ven_alttab_vista = v.into()),
        ),
    );

    let t = grupo(&p, "Comportamiento");
    fila(
        &t,
        "El foco sigue al puntero",
        "La ventana bajo el ratón recibe el teclado sin hacer clic.",
        &interruptor(a.ven_foco_raton, |v| cambiar(|a| a.ven_foco_raton = v)),
    );
    fila(
        &t,
        "Llevar el puntero a la ventana activa",
        "Al cambiar de ventana con el teclado.",
        &interruptor(a.ven_mover_raton, |v| cambiar(|a| a.ven_mover_raton = v)),
    );
    fila(
        &t,
        "Enseñar los atajos al entrar",
        "",
        &interruptor(a.ven_atajos_inicio, |v| cambiar(|a| a.ven_atajos_inicio = v)),
    );

    let t = grupo(&p, "Atajos");
    for (tecla, que) in ATAJOS {
        let k = gtk::Label::new(Some(tecla));
        k.add_css_class("tecla-atajo");
        fila(&t, que, "", &k);
    }
    p.upcast()
}

// ── Teclado y ratón ────────────────────────────────────────────────────────

const DISTRIBUCIONES: [(&str, &str); 8] = [
    ("", "La del sistema"),
    ("latam", "Español (Latinoamérica)"),
    ("es", "Español (España)"),
    ("us", "Inglés (EE. UU.)"),
    ("us:intl", "Inglés (EE. UU., internacional con teclas muertas)"),
    ("us:altgr-intl", "Inglés (EE. UU., internacional con AltGr)"),
    ("latam,us", "Latinoamérica + EE. UU. (cambiar con Alt+Mayús)"),
    ("es,us", "España + EE. UU. (cambiar con Alt+Mayús)"),
];

/// (opción xkb, nombre). Las que empiezan igual antes de «:» se excluyen entre sí.
const OPCIONES_XKB: [(&str, &str); 6] = [
    ("caps:escape", "Bloq Mayús hace de Esc"),
    ("caps:ctrl_modifier", "Bloq Mayús hace de Ctrl"),
    ("ctrl:swapcaps", "Cambiar Ctrl y Bloq Mayús"),
    ("compose:ralt", "Alt derecho = tecla de componer"),
    ("altwin:swap_lalt_lwin", "Cambiar Alt y Super"),
    ("grp:alt_shift_toggle", "Alt+Mayús cambia de distribución"),
];

fn hay_touchpad() -> bool {
    std::fs::read_to_string("/proc/bus/input/devices")
        .map(|t| {
            t.lines()
                .filter(|l| l.starts_with("N: Name="))
                .any(|l| l.to_lowercase().contains("touchpad"))
        })
        .unwrap_or(false)
}

fn entrada() -> gtk::Widget {
    let a = ajustes::actual();
    let p = pagina();

    let t = grupo(&p, "Teclado");
    let distros = DISTRIBUCIONES
        .iter()
        .map(|(v, n)| (v.to_string(), n.to_string()))
        .collect();
    fila(
        &t,
        "Distribución",
        "",
        &desplegable(distros, &a.kb_distribucion, |v| {
            cambiar(|a| {
                a.kb_distribucion = v.clone();
                // Con dos distribuciones hace falta una forma de cambiar.
                if v.contains(',') && !a.kb_opciones.contains("grp:") {
                    let mut o: Vec<&str> = a.kb_opciones.split(',').filter(|s| !s.is_empty()).collect();
                    o.push("grp:alt_shift_toggle");
                    a.kb_opciones = o.join(",");
                }
            })
        }),
    );
    let especiales = gtk::FlowBox::new();
    especiales.set_selection_mode(gtk::SelectionMode::None);
    especiales.set_max_children_per_line(2);
    especiales.set_column_spacing(8);
    especiales.set_row_spacing(8);
    especiales.add_css_class("ajustes-fila");
    let marcas: Rc<RefCell<Vec<(&'static str, gtk::ToggleButton)>>> = Rc::default();
    let activas: Vec<String> = a.kb_opciones.split(',').map(String::from).collect();
    for (op, nombre) in OPCIONES_XKB {
        let b = gtk::ToggleButton::with_label(nombre);
        b.add_css_class("ajustes-marca");
        b.set_active(activas.iter().any(|x| x == op));
        b.connect_toggled({
            let marcas = marcas.clone();
            move |b| {
                let encender = b.is_active();
                let familia = op.split(':').next().unwrap_or("");
                // Dos opciones de la misma familia no tienen sentido juntas.
                if encender {
                    for (otra, ob) in marcas.borrow().iter() {
                        if *otra != op && otra.split(':').next() == Some(familia) && ob.is_active() {
                            ob.set_active(false);
                        }
                    }
                }
                let lista: Vec<&str> = marcas
                    .borrow()
                    .iter()
                    .filter(|(_, ob)| ob.is_active())
                    .map(|(o, _)| *o)
                    .collect();
                cambiar(|a| a.kb_opciones = lista.join(","));
            }
        });
        especiales.insert(&b, -1);
        marcas.borrow_mut().push((op, b));
    }
    let titulo = gtk::Label::new(Some("Teclas especiales"));
    titulo.set_halign(gtk::Align::Start);
    titulo.add_css_class("ajustes-fila");
    titulo.set_margin_bottom(0);
    t.append(&titulo);
    t.append(&especiales);
    fila(
        &t,
        "Espera antes de repetir",
        "Lo que hay que mantener una tecla para que se repita.",
        &opciones(
            &[(250, "250 ms"), (400, "400 ms"), (600, "600 ms"), (800, "800 ms")],
            a.kb_retardo,
            |v| cambiar(|a| a.kb_retardo = v),
        ),
    );
    fila(
        &t,
        "Velocidad de repetición",
        "",
        &opciones(
            &[(15, "Lenta"), (25, "Normal"), (40, "Rápida"), (60, "Muy rápida")],
            a.kb_velocidad,
            |v| cambiar(|a| a.kb_velocidad = v),
        ),
    );
    fila(
        &t,
        "Bloq Num encendido al entrar",
        "",
        &interruptor(a.kb_numlock, |v| cambiar(|a| a.kb_numlock = v)),
    );
    let prueba = gtk::Entry::new();
    prueba.set_placeholder_text(Some("Escribe aquí para probar…"));
    prueba.add_css_class("ajustes-entrada");
    prueba.set_hexpand(true);
    let caja = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    caja.add_css_class("ajustes-fila");
    caja.append(&prueba);
    t.append(&caja);

    let t = grupo(&p, "Ratón");
    let vel = barra_num(-100.0, 100.0, 5.0, a.raton_vel as f64, |v| cambiar(|a| a.raton_vel = v as i32));
    vel.add_mark(0.0, gtk::PositionType::Bottom, None);
    fila(&t, "Velocidad del puntero", "", &vel);
    fila(
        &t,
        "Sin aceleración",
        "La misma distancia siempre, muevas rápido o despacio (para juegos y diseño).",
        &interruptor(a.raton_plano, |v| cambiar(|a| a.raton_plano = v)),
    );
    fila(
        &t,
        "Desplazamiento natural",
        "El contenido sigue a la rueda, como en el móvil.",
        &interruptor(a.raton_natural, |v| cambiar(|a| a.raton_natural = v)),
    );
    fila(
        &t,
        "Modo zurdo",
        "Cambia los botones izquierdo y derecho (ratón y touchpad).",
        &interruptor(a.raton_zurdo, |v| cambiar(|a| a.raton_zurdo = v)),
    );
    fila(
        &t,
        "Clic central con los dos botones",
        "",
        &interruptor(a.raton_central, |v| cambiar(|a| a.raton_central = v)),
    );

    if hay_touchpad() {
        let t = grupo(&p, "Touchpad");
        let vel = barra_num(-100.0, 100.0, 5.0, a.tp_vel as f64, |v| cambiar(|a| a.tp_vel = v as i32));
        vel.add_mark(0.0, gtk::PositionType::Bottom, None);
        fila(&t, "Velocidad del puntero", "", &vel);
        fila(
            &t,
            "Tocar para hacer clic",
            "",
            &interruptor(a.tp_tocar, |v| cambiar(|a| a.tp_tocar = v)),
        );
        fila(
            &t,
            "Tocar dos veces y arrastrar",
            "",
            &interruptor(a.tp_arrastrar, |v| cambiar(|a| a.tp_arrastrar = v)),
        );
        fila(
            &t,
            "Desplazamiento natural",
            "",
            &interruptor(a.tp_natural, |v| cambiar(|a| a.tp_natural = v)),
        );
        fila(
            &t,
            "Cómo desplazar",
            "",
            &opciones_txt(
                &[("two-finger", "Dos dedos"), ("edge", "Borde derecho")],
                &a.tp_desplazar,
                |v| cambiar(|a| a.tp_desplazar = v.into()),
            ),
        );
        fila(
            &t,
            "Clic derecho",
            "",
            &opciones_txt(
                &[
                    ("auto", "Automático"),
                    ("clickfinger", "Pulsar con dos dedos"),
                    ("button-areas", "Esquina inferior derecha"),
                ],
                &a.tp_clic,
                |v| cambiar(|a| a.tp_clic = v.into()),
            ),
        );
        fila(
            &t,
            "Apagarlo mientras escribes",
            "",
            &interruptor(a.tp_dwt, |v| cambiar(|a| a.tp_dwt = v)),
        );
        fila(
            &t,
            "Apagarlo si hay un ratón conectado",
            "",
            &interruptor(a.tp_sin_raton, |v| cambiar(|a| a.tp_sin_raton = v)),
        );
        fila(
            &t,
            "Sin aceleración",
            "",
            &interruptor(a.tp_plano, |v| cambiar(|a| a.tp_plano = v)),
        );
    }
    p.upcast()
}

// ── Sonido ─────────────────────────────────────────────────────────────────

struct Seccion {
    entrada: bool,
    lista: gtk::Box,
    volumen: Deslizador,
    /// Lo último pintado: la lista solo se rehace si cambia.
    pintado: RefCell<Vec<Audio>>,
}

impl Seccion {
    fn nueva(p: &gtk::Box, titulo: &str, entrada: bool) -> Rc<Self> {
        let t = grupo(p, titulo);
        let lista = gtk::Box::new(gtk::Orientation::Vertical, 0);
        t.append(&lista);
        let icono = if entrada {
            "audio-input-microphone-symbolic"
        } else {
            "audio-volume-high-symbolic"
        };
        let volumen = Deslizador::nuevo(icono, move |v| sistema::audio_volumen(entrada, v));
        volumen.caja.add_css_class("ajustes-deslizador");
        volumen.boton.set_tooltip_text(Some("Silenciar"));
        t.append(&volumen.caja);
        let yo = Rc::new(Self {
            entrada,
            lista,
            volumen,
            pintado: RefCell::default(),
        });
        yo.volumen.boton.connect_clicked({
            let yo = Rc::downgrade(&yo);
            move |_| {
                sistema::audio_mudo(entrada);
                if let Some(yo) = yo.upgrade() {
                    yo.leer_pronto();
                }
            }
        });
        yo
    }

    fn leer(self: &Rc<Self>) {
        let (yo, entrada) = (Rc::downgrade(self), self.entrada);
        sistema::en_hilo(
            move || sistema::audios(entrada),
            move |audios| {
                if let Some(yo) = yo.upgrade() {
                    yo.pintar(audios);
                }
            },
        );
    }

    /// Relee un momento después de haber cambiado algo (pactl tarda un instante).
    fn leer_pronto(self: &Rc<Self>) {
        let yo = Rc::downgrade(self);
        glib::timeout_add_local_once(Duration::from_millis(250), move || {
            if let Some(yo) = yo.upgrade() {
                yo.leer();
            }
        });
    }

    fn pintar(self: &Rc<Self>, audios: Vec<Audio>) {
        if let Some(elegido) = audios.iter().find(|a| a.elegido) {
            self.volumen.fijar(elegido.volumen);
            let icono = match (self.entrada, elegido.mudo) {
                (true, true) => "microphone-sensitivity-muted-symbolic",
                (true, false) => "audio-input-microphone-symbolic",
                (false, true) => "audio-volume-muted-symbolic",
                (false, false) => "audio-volume-high-symbolic",
            };
            self.volumen.icono.set_icon_name(Some(icono));
        }
        // El volumen cambia a menudo; la lista solo si cambian los dispositivos.
        let mismos = {
            let antes = self.pintado.borrow();
            antes.len() == audios.len()
                && antes.iter().zip(&audios).all(|(a, b)| a.id == b.id && a.elegido == b.elegido)
        };
        if mismos && !audios.is_empty() {
            return;
        }
        while let Some(hijo) = self.lista.first_child() {
            self.lista.remove(&hijo);
        }
        if audios.is_empty() {
            let vacio = gtk::Label::new(Some("No hay dispositivos"));
            vacio.add_css_class("tenue");
            vacio.add_css_class("ajustes-fila");
            vacio.set_halign(gtk::Align::Start);
            self.lista.append(&vacio);
        }
        for a in &audios {
            let b = gtk::Button::new();
            b.add_css_class("ajustes-eleccion");
            let caja = gtk::Box::new(gtk::Orientation::Horizontal, 12);
            let nombre = gtk::Label::new(Some(&a.nombre));
            nombre.set_halign(gtk::Align::Start);
            nombre.set_hexpand(true);
            nombre.set_ellipsize(pango::EllipsizeMode::End);
            caja.append(&nombre);
            let visto = gtk::Image::from_icon_name("object-select-symbolic");
            visto.add_css_class("acento");
            visto.set_opacity(if a.elegido { 1.0 } else { 0.0 });
            caja.append(&visto);
            b.set_child(Some(&caja));
            b.connect_clicked({
                let (yo, id, entrada) = (Rc::downgrade(self), a.id.clone(), self.entrada);
                move |_| {
                    sistema::audio_elegir(entrada, &id);
                    if let Some(yo) = yo.upgrade() {
                        yo.leer_pronto();
                    }
                }
            });
            self.lista.append(&b);
        }
        *self.pintado.borrow_mut() = audios;
    }
}

fn sonido() -> gtk::Widget {
    let p = pagina();
    let salida = Seccion::nueva(&p, "Salida", false);
    let probar = boton("Probar", |_| {
        sistema::ejecutar("pw-play", &["/usr/share/sounds/freedesktop/stereo/complete.oga"]);
    });
    probar.set_halign(gtk::Align::Start);
    let caja = gtk::Box::new(gtk::Orientation::Horizontal, 12);
    caja.add_css_class("ajustes-fila");
    let t = gtk::Label::new(Some("Suena un aviso corto por la salida elegida."));
    t.add_css_class("tenue");
    t.set_hexpand(true);
    t.set_halign(gtk::Align::Start);
    caja.append(&t);
    caja.append(&probar);
    if let Some(tarjeta) = p.last_child().and_downcast::<gtk::Box>() {
        tarjeta.append(&caja);
    }
    let entrada = Seccion::nueva(&p, "Entrada", true);
    salida.leer();
    entrada.leer();
    // Se vuelve a mirar mientras la página exista: auriculares que se conectan, etc.
    let debil = p.downgrade();
    glib::timeout_add_seconds_local(3, move || {
        let Some(p) = debil.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if p.is_mapped() {
            salida.leer();
            entrada.leer();
        }
        glib::ControlFlow::Continue
    });
    p.upcast()
}

// ── Energía y bloqueo ──────────────────────────────────────────────────────

/// Datos de la batería leídos de /sys: (nombre, valor).
fn bateria() -> Vec<(&'static str, String)> {
    let Ok(dir) = std::fs::read_dir("/sys/class/power_supply") else {
        return Vec::new();
    };
    for e in dir.flatten() {
        let p = e.path();
        let leer = |f: &str| std::fs::read_to_string(p.join(f)).map(|s| s.trim().to_string()).unwrap_or_default();
        if leer("type") != "Battery" {
            continue;
        }
        let num = |f: &str| leer(f).parse::<f64>().ok();
        let mut datos = Vec::new();
        datos.push(("Carga", format!("{} %", leer("capacity"))));
        let estado = match leer("status").as_str() {
            "Charging" => "Cargando",
            "Discharging" => "Descargando",
            "Full" => "Llena",
            "Not charging" => "En pausa (umbral de carga)",
            _ => "Desconocido",
        };
        datos.push(("Estado", estado.to_string()));
        if let Some(w) = num("power_now").filter(|w| *w > 0.0) {
            datos.push(("Consumo", format!("{:.1} W", w / 1e6)));
            if let Some(ahora) = num("energy_now") {
                let horas = if leer("status") == "Charging" {
                    num("energy_full").map(|f| (f - ahora) / w)
                } else {
                    Some(ahora / w)
                };
                if let Some(h) = horas.filter(|h| *h > 0.0 && *h < 48.0) {
                    let que = if leer("status") == "Charging" { "Para llenarse" } else { "Le queda" };
                    datos.push((que, format!("{} h {:02} min", h as u32, ((h.fract()) * 60.0) as u32)));
                }
            }
        }
        if let (Some(lleno), Some(diseno)) = (num("energy_full"), num("energy_full_design"))
            && diseno > 0.0
        {
            datos.push((
                "Salud",
                format!("{:.0} % ({:.1} de {:.1} Wh)", lleno * 100.0 / diseno, lleno / 1e6, diseno / 1e6),
            ));
        }
        let ciclos = leer("cycle_count");
        if !ciclos.is_empty() && ciclos != "0" {
            datos.push(("Ciclos de carga", ciclos));
        }
        let (ini, fin) = (leer("charge_control_start_threshold"), leer("charge_control_end_threshold"));
        if !fin.is_empty() {
            let texto = if ini.is_empty() {
                format!("hasta el {fin} %")
            } else {
                format!("vuelve a cargar bajo el {ini} %, para en el {fin} %")
            };
            datos.push(("Umbral de carga", texto));
        }
        let modelo = format!("{} {}", leer("manufacturer"), leer("model_name"));
        if !modelo.trim().is_empty() {
            datos.push(("Modelo", modelo.trim().to_string()));
        }
        return datos;
    }
    Vec::new()
}

fn energia() -> gtk::Widget {
    let a = ajustes::actual();
    let p = pagina();

    let t = grupo(&p, "Energía");
    // El perfil se lee aparte (tarda un instante) y entonces se pinta su fila.
    let hueco = gtk::Box::new(gtk::Orientation::Vertical, 0);
    t.append(&hueco);
    sistema::en_hilo(sistema::perfil_actual, {
        let hueco = hueco.clone();
        move |perfil| {
            if perfil.is_empty() {
                return;
            }
            let botones = opciones(
                &[
                    ("power-saver", "Ahorro"),
                    ("balanced", "Equilibrado"),
                    ("performance", "Rendimiento"),
                ],
                match perfil.as_str() {
                    "power-saver" => "power-saver",
                    "performance" => "performance",
                    _ => "balanced",
                },
                sistema::perfil,
            );
            fila(&hueco, "Perfil de energía", "", &botones);
        }
    });

    let minutos = [(0, "Nunca"), (2, "2 min"), (5, "5 min"), (10, "10 min"), (15, "15 min"), (30, "30 min")];
    let t = grupo(&p, "Inactividad");
    let aparte = gtk::Switch::new();
    aparte.set_active(a.bateria_aparte);
    fila(
        &t,
        "Tiempos aparte con batería",
        "Unos tiempos con el cargador puesto y otros cuando va solo con batería.",
        &aparte,
    );
    fila(
        &t,
        "Atenuar antes de apagar la pantalla",
        "Medio minuto antes baja el brillo, como aviso. Al mover el ratón vuelve.",
        &interruptor(a.atenuar, |v| cambiar(|a| a.atenuar = v)),
    );
    fila(
        &t,
        "Bloquear al suspender",
        "También al cerrar la tapa.",
        &interruptor(a.bloquear_al_suspender, |v| cambiar(|a| a.bloquear_al_suspender = v)),
    );
    let ahora = boton("Bloquear ahora", |b| {
        if !crate::orden("bloquear") {
            b.set_label("Solo dentro de la sesión Lumen");
        }
    });
    fila(&t, "Bloquear la sesión", "Super+Alt+L", &ahora);

    // Título propio (no el de `grupo`) para poder cambiarlo: «Con el cargador · ahora».
    let titulo = |texto: &str| {
        let l = gtk::Label::new(Some(texto));
        l.add_css_class("ajustes-grupo");
        l.set_halign(gtk::Align::Start);
        p.append(&l);
        l
    };
    let titulo_cargador = titulo("Tiempos de espera");
    let t = grupo(&p, "");
    fila(
        &t,
        "Apagar la pantalla",
        "",
        &opciones(&minutos, a.pantalla_min, |v| cambiar(|a| a.pantalla_min = v)),
    );
    fila(
        &t,
        "Bloquear",
        "",
        &opciones(&minutos, a.bloquear_min, |v| cambiar(|a| a.bloquear_min = v)),
    );
    fila(
        &t,
        "Suspender",
        "",
        &opciones(
            &[(0, "Nunca"), (15, "15 min"), (30, "30 min"), (60, "1 h"), (120, "2 h")],
            a.suspender_min,
            |v| cambiar(|a| a.suspender_min = v),
        ),
    );

    let titulo_bateria = titulo("Solo con batería");
    let t_bat = grupo(&p, "");
    fila(
        &t_bat,
        "Apagar la pantalla",
        "",
        &opciones(&minutos, a.bat_pantalla_min, |v| cambiar(|a| a.bat_pantalla_min = v)),
    );
    fila(
        &t_bat,
        "Bloquear",
        "",
        &opciones(&minutos, a.bat_bloquear_min, |v| cambiar(|a| a.bat_bloquear_min = v)),
    );
    fila(
        &t_bat,
        "Suspender",
        "",
        &opciones(
            &[(0, "Nunca"), (5, "5 min"), (10, "10 min"), (15, "15 min"), (30, "30 min"), (60, "1 h")],
            a.bat_suspender_min,
            |v| cambiar(|a| a.bat_suspender_min = v),
        ),
    );

    let aviso = nota(&p, "");
    // Títulos, grupo de batería y aviso según el interruptor y el cargador.
    let pintar = move |a: &Ajustes, con_bateria: bool| {
        titulo_bateria.set_visible(a.bateria_aparte);
        t_bat.set_visible(a.bateria_aparte);
        if a.bateria_aparte {
            let (cargador, bateria) = if con_bateria { ("", " · ahora") } else { (" · ahora", "") };
            titulo_cargador.set_text(&format!("Con el cargador{cargador}"));
            titulo_bateria.set_text(&format!("Solo con batería{bateria}"));
        } else {
            titulo_cargador.set_text("Tiempos de espera");
        }
        let (bloquear, _, _) = crate::reposo::tiempos(a, con_bateria);
        aviso.set_text(if bloquear == 0 {
            "Ahora no se bloquea sola: si te vas, cualquiera puede usar la sesión."
        } else {
            ""
        });
    };
    pintar(&a, crate::reposo::con_bateria());
    aparte.connect_active_notify(|s| {
        let v = s.is_active();
        cambiar(|a| a.bateria_aparte = v);
    });
    // Se repasa cada poco por si cambió desde la propia página o se enchufó el cargador.
    let debil = p.downgrade();
    glib::timeout_add_local(Duration::from_millis(600), move || {
        let Some(p) = debil.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if p.is_mapped() {
            pintar(&ajustes::actual(), crate::reposo::con_bateria());
        }
        glib::ControlFlow::Continue
    });

    let datos = bateria();
    if !datos.is_empty() {
        let t = grupo(&p, "Batería");
        let etiquetas: Vec<gtk::Label> = datos.iter().map(|(n, v)| dato(&t, n, v)).collect();
        // Se refresca mientras la página esté abierta.
        let debil = p.downgrade();
        glib::timeout_add_seconds_local(5, move || {
            let Some(p) = debil.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if p.is_mapped() {
                let nuevos = bateria();
                if nuevos.len() == etiquetas.len() {
                    for ((_, v), e) in nuevos.iter().zip(&etiquetas) {
                        e.set_text(v);
                    }
                }
            }
            glib::ControlFlow::Continue
        });
        // Proteger la batería: lo aplica UPower con los límites del sistema
        // (CHARGE_LIMIT, normalmente 75–80 %); polkit lo permite a la sesión
        // activa sin contraseña. El firmware lo recuerda.
        if let Some((ruta, activo, fin)) = sistema::limite_carga() {
            let aviso = nota(&p, "");
            let s = gtk::Switch::new();
            s.set_active(activo);
            s.set_valign(gtk::Align::Center);
            fila(
                &t,
                "Proteger la batería",
                &format!("Deja de cargar en el {fin} %. Alarga su vida si el portátil pasa mucho tiempo enchufado."),
                &s,
            );
            // Mientras UPower responde, y al devolver el interruptor tras un fallo.
            let ocupado = Rc::new(Cell::new(false));
            s.connect_state_set(move |s, quiere| {
                if ocupado.get() {
                    return glib::Propagation::Proceed;
                }
                ocupado.set(true);
                let (s, aviso, ocupado) = (s.clone(), aviso.clone(), ocupado.clone());
                let Ok(bus) = gio::bus_get_sync(gio::BusType::System, gio::Cancellable::NONE) else {
                    aviso.set_text("No se pudo hablar con UPower.");
                    ocupado.set(false);
                    return glib::Propagation::Stop;
                };
                bus.call(
                    Some("org.freedesktop.UPower"),
                    &ruta,
                    "org.freedesktop.UPower.Device",
                    "EnableChargeThreshold",
                    Some(&(quiere,).to_variant()),
                    None,
                    gio::DBusCallFlags::ALLOW_INTERACTIVE_AUTHORIZATION,
                    -1,
                    gio::Cancellable::NONE,
                    move |r| {
                        match r {
                            Ok(_) => {
                                s.set_state(quiere);
                                aviso.set_text("");
                            }
                            Err(e) => {
                                s.set_state(!quiere);
                                s.set_active(!quiere);
                                aviso.set_text(&format!("No se pudo cambiar: {}", e.message()));
                            }
                        }
                        ocupado.set(false);
                    },
                );
                glib::Propagation::Stop
            });
        }
    }
    p.upcast()
}

// ── Acerca de ──────────────────────────────────────────────────────────────

fn acerca() -> gtk::Widget {
    let p = pagina();
    let t = grupo(&p, "");
    let version = gtk::Label::new(Some(env!("CARGO_PKG_VERSION")));
    version.add_css_class("tenue");
    fila(&t, "Lumen", "Interfaz de escritorio para niri, escrita en Rust.", &version);

    let t = grupo(&p, "Este equipo");
    sistema::en_hilo(sistema::equipo, move |datos| {
        for (nombre, valor) in datos {
            if valor.is_empty() {
                continue;
            }
            dato(&t, nombre, &valor);
        }
    });

    let t = grupo(&p, "Archivos de configuración");
    dato(&t, "Preferencias", &crate::fondo::dir_config().join("ajustes.conf").to_string_lossy());
    dato(&t, "Para niri (se genera)", &crate::niri_conf::ruta().to_string_lossy());
    p.upcast()
}
