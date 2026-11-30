//! Páginas «Pantalla y brillo» y «Protector de la vista» de los ajustes.
//!
//! Las pantallas se leen de niri (`Request::Outputs`) y se guardan en
//! `Ajustes::pantallas`, que `niri_conf` convierte en bloques `output`. Como
//! un modo equivocado puede dejar la pantalla en negro, cada cambio pide
//! confirmación y se deshace solo a los 15 segundos.

use crate::ajustes::{self, Ajustes};
use crate::ajustes_ui::{boton, cambiar, desplegable, fila, grupo, interruptor, nota, opciones, opciones_txt, pagina, ventana};
use crate::centro::Deslizador;
use crate::formulario::Dialogo;
use crate::niri_conf::{self, Salida};
use crate::sistema::{self, en_hilo};
use gtk::glib;
use gtk::prelude::*;
use niri_ipc::{Output, Request, Response, Transform};
use std::cell::Cell;
use std::rc::Rc;
use std::time::Duration;

fn leer_salidas() -> Vec<Output> {
    let Ok(mut s) = niri_ipc::socket::Socket::connect() else {
        return Vec::new();
    };
    match s.send(Request::Outputs) {
        Ok(Ok(Response::Outputs(m))) => {
            let mut v: Vec<Output> = m.into_values().collect();
            v.sort_by(|a, b| a.name.cmp(&b.name));
            v
        }
        _ => Vec::new(),
    }
}

fn texto_modo(w: u16, h: u16, mhz: u32) -> String {
    format!("{w}x{h}@{}.{:03}", mhz / 1000, mhz % 1000)
}

fn texto_giro(t: Transform) -> &'static str {
    match t {
        Transform::Normal => "normal",
        Transform::_90 => "90",
        Transform::_180 => "180",
        Transform::_270 => "270",
        Transform::Flipped => "flipped",
        Transform::Flipped90 => "flipped-90",
        Transform::Flipped180 => "flipped-180",
        Transform::Flipped270 => "flipped-270",
    }
}

/// Lo que está puesto ahora en una pantalla, como `Salida`.
fn como_esta(o: &Output, a: &Ajustes) -> Salida {
    if let Some(s) = niri_conf::salidas(a).into_iter().find(|s| s.nombre == o.name) {
        return s;
    }
    let modo = o
        .current_mode
        .and_then(|i| o.modes.get(i))
        .map(|m| texto_modo(m.width, m.height, m.refresh_rate))
        .unwrap_or_default();
    Salida {
        nombre: o.name.clone(),
        modo,
        escala: o.logical.as_ref().map(|l| format!("{:?}", l.scale)).unwrap_or_default(),
        giro: o.logical.as_ref().map_or("normal", |l| texto_giro(l.transform)).into(),
        vrr: o.vrr_enabled,
        encendida: o.current_mode.is_some(),
        lado: String::new(),
        pos: String::new(),
    }
}

/// La pantalla de referencia para colocar las demás: la del portátil si la
/// hay, si no la primera.
fn base(salidas: &[Output]) -> Option<&str> {
    salidas
        .iter()
        .find(|o| o.name.starts_with("eDP") || o.name.starts_with("LVDS") || o.name.starts_with("DSI"))
        .or(salidas.first())
        .map(|o| o.name.as_str())
}

/// Tamaño lógico (en puntos) que tendrá `o` con la configuración `s`.
fn tam_logico(o: &Output, s: &Salida) -> (i32, i32) {
    let modo = s
        .modo
        .split('@')
        .next()
        .and_then(|m| m.split_once('x'))
        .and_then(|(w, h)| Some((w.parse::<f64>().ok()?, h.parse::<f64>().ok()?)))
        .or_else(|| {
            o.current_mode
                .or_else(|| o.modes.iter().position(|m| m.is_preferred))
                .or((!o.modes.is_empty()).then_some(0))
                .and_then(|i| o.modes.get(i))
                .map(|m| (m.width as f64, m.height as f64))
        })
        .unwrap_or((1920.0, 1080.0));
    let escala = s
        .escala
        .parse::<f64>()
        .ok()
        .or(o.logical.as_ref().map(|l| l.scale))
        .filter(|e| *e > 0.0)
        .unwrap_or(1.0);
    let (w, h) = if matches!(s.giro.as_str(), "90" | "270" | "flipped-90" | "flipped-270") {
        (modo.1, modo.0)
    } else {
        modo
    };
    ((w / escala).round() as i32, (h / escala).round() as i32)
}

/// Recalcula la posición de las pantallas colocadas a un lado de la base
/// (cambiar la escala o la resolución cambia su tamaño).
fn recolocar(lista: &mut Vec<Salida>, salidas: &[Output], a: &Ajustes) {
    let Some(nombre_base) = base(salidas).map(String::from) else { return };
    if !lista.iter().any(|s| niri_conf::LADOS.contains(&s.lado.as_str())) {
        return;
    }
    if !lista.iter().any(|s| s.nombre == nombre_base) {
        if let Some(o) = salidas.iter().find(|o| o.name == nombre_base) {
            lista.push(como_esta(o, a));
        }
    }
    let Some(ob) = salidas.iter().find(|o| o.name == nombre_base) else { return };
    let Some(sb) = lista.iter_mut().find(|s| s.nombre == nombre_base) else { return };
    sb.lado = "base".into();
    sb.pos = "0,0".into();
    let tam_base = tam_logico(ob, sb);
    for s in lista.iter_mut() {
        let Some(o) = salidas.iter().find(|o| o.name == s.nombre) else { continue };
        if let Some((x, y)) = niri_conf::posicion_en(&s.lado, tam_base, tam_logico(o, s)) {
            s.pos = format!("{x},{y}");
        }
    }
}

/// Cuántas salidas de vídeo tienen algo enchufado (para notar el HDMI).
fn conectadas() -> usize {
    std::fs::read_dir("/sys/class/drm")
        .map(|d| {
            d.flatten()
                .filter(|e| {
                    std::fs::read_to_string(e.path().join("status")).is_ok_and(|t| t.trim() == "connected")
                })
                .count()
        })
        .unwrap_or(0)
}

// ── Pantalla y brillo ──────────────────────────────────────────────────────

pub fn pantalla() -> gtk::Widget {
    let p = pagina();
    let monitores = gtk::Box::new(gtk::Orientation::Vertical, 10);
    p.append(&monitores);
    pintar_monitores(&monitores);
    // Al enchufar o quitar una pantalla (HDMI, USB-C) se vuelve a pintar.
    let enchufadas = Cell::new(conectadas());
    let debil = monitores.downgrade();
    glib::timeout_add_seconds_local(2, move || {
        let Some(m) = debil.upgrade() else {
            return glib::ControlFlow::Break;
        };
        let n = conectadas();
        if n != enchufadas.replace(n) {
            // niri tarda un poco en dar de alta la pantalla nueva.
            glib::timeout_add_local_once(Duration::from_millis(1200), move || pintar_monitores(&m));
        }
        glib::ControlFlow::Continue
    });

    tono(&p);

    if sistema::hay_brillo() {
        let t = grupo(&p, "Brillo");
        let brillo = Deslizador::nuevo("display-brightness-symbolic", sistema::brillo);
        brillo.boton.set_can_target(false);
        brillo.fijar(sistema::brillo_actual());
        brillo.caja.add_css_class("ajustes-deslizador");
        t.append(&brillo.caja);
        let brillo = Rc::new(brillo);
        let rapidos = opciones(
            &[(10u32, "10 %"), (25, "25 %"), (50, "50 %"), (75, "75 %"), (100, "100 %")],
            0,
            {
                let brillo = brillo.clone();
                move |v| {
                    sistema::brillo(v);
                    brillo.fijar(v);
                }
            },
        );
        fila(&t, "Niveles rápidos", "También con las teclas de brillo del teclado.", &rapidos);
        // Se sigue al brillo real (las teclas lo cambian por fuera).
        let debil = p.downgrade();
        glib::timeout_add_seconds_local(2, move || {
            let Some(p) = debil.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if p.is_mapped() {
                brillo.fijar(sistema::brillo_actual());
            }
            glib::ControlFlow::Continue
        });
    }

    if let Some((led, maximo, actual)) = luz_teclado() {
        let t = grupo(&p, "Luz del teclado");
        let niveles: Vec<(u32, String)> = (0..=maximo)
            .map(|i| (i, if i == 0 { "Apagada".to_string() } else { format!("Nivel {i}") }))
            .collect();
        let refs: Vec<(u32, &str)> = niveles.iter().map(|(i, n)| (*i, n.as_str())).collect();
        fila(
            &t,
            "Intensidad",
            "",
            &opciones(&refs, actual, move |v| {
                sistema::ejecutar("brightnessctl", &["-q", "-d", &led, "set", &v.to_string()])
            }),
        );
    }
    p.upcast()
}

/// Modos Frío / Neutro / Cálido: el color de la luz, no el brillo.
fn tono(p: &gtk::Box) {
    use crate::vista::{TONOS, temperatura_tono};
    let a = ajustes::actual();
    let t = grupo(p, "Tono de color");
    let detalle = gtk::Label::new(None);
    let pintar_detalle = {
        let detalle = detalle.clone();
        move |a: &ajustes::Ajustes| {
            let k = temperatura_tono(&a.tono);
            detalle.set_text(&match a.tono.as_str() {
                "frio" => format!("{k} K · luz bien azulada, más viva y nítida."),
                "calido" => format!("{k} K · luz amarillenta, más suave."),
                _ => format!("{k} K · blanco equilibrado, ni azul ni amarillo."),
            });
        }
    };
    pintar_detalle(&a);
    let modos = opciones_txt(&TONOS, &a.tono, |v| {
        if ajustes::actual().tono != v {
            cambiar(|a| a.tono = v.into());
        }
    });
    let f = fila(&t, "Modo", "", &modos);
    // El detalle bajo el título se pone a mano para poder cambiarlo.
    detalle.add_css_class("tenue");
    detalle.set_halign(gtk::Align::Start);
    detalle.set_xalign(0.0);
    detalle.set_wrap(true);
    if let Some(textos) = f.first_child().and_downcast::<gtk::Box>() {
        textos.append(&detalle);
    }
    nota(
        p,
        "Cambia el color de la luz, no el brillo. De noche, si el protector de la vista está \
         encendido, manda el protector. También desde el centro de control o con «lumen msg tono».",
    );
    // Si se cambia desde el centro de control o por orden, los botones lo siguen.
    ajustes::oir({
        let modos = modos.downgrade();
        move |a| {
            let Some(modos) = modos.upgrade() else { return };
            pintar_detalle(a);
            let i = TONOS.iter().position(|m| m.0 == a.tono).unwrap_or(1);
            let mut hijo = modos.first_child();
            for _ in 0..i {
                hijo = hijo.and_then(|h| h.next_sibling());
            }
            if let Some(b) = hijo.and_downcast::<gtk::ToggleButton>() {
                b.set_active(true);
            }
        }
    });
}

/// (nombre del led, nivel máximo, nivel actual) de la luz del teclado.
fn luz_teclado() -> Option<(String, u32, u32)> {
    let e = std::fs::read_dir("/sys/class/leds")
        .ok()?
        .flatten()
        .find(|e| e.file_name().to_string_lossy().contains("kbd_backlight"))?;
    let leer = |f: &str| {
        std::fs::read_to_string(e.path().join(f))
            .ok()
            .and_then(|t| t.trim().parse::<u32>().ok())
    };
    let maximo = leer("max_brightness")?.min(10);
    Some((e.file_name().to_string_lossy().into_owned(), maximo, leer("brightness").unwrap_or(0)))
}

fn pintar_monitores(caja: &gtk::Box) {
    let caja = caja.clone();
    en_hilo(leer_salidas, move |salidas| {
        while let Some(h) = caja.first_child() {
            caja.remove(&h);
        }
        if salidas.is_empty() {
            let t = gtk::Label::new(Some("Solo se pueden ver las pantallas dentro de una sesión de niri."));
            t.add_css_class("tenue");
            t.set_halign(gtk::Align::Start);
            caja.append(&t);
            return;
        }
        let varias = salidas.len() > 1;
        if !varias {
            nota(&caja, "Conecta una pantalla por HDMI o USB-C y aparecerá aquí para elegir dónde queda.");
        }
        let nombre_base = base(&salidas).unwrap_or_default().to_string();
        let a = ajustes::actual();
        for o in &salidas {
            let ahora = como_esta(o, &a);
            let nombre = format!("{} {} ({})", o.make, o.model, o.name).trim().to_string();
            let t = grupo(&caja, &nombre);

            if varias || !ahora.encendida {
                let n = o.name.clone();
                let caja2 = caja.clone();
                fila(
                    &t,
                    "Encendida",
                    "Apagar una pantalla mueve sus ventanas a las demás.",
                    &interruptor(ahora.encendida, move |v| {
                        probar(&caja2, &n, move |s| s.encendida = v)
                    }),
                );
            }
            if !ahora.encendida {
                continue;
            }

            if varias && o.name != nombre_base {
                let n = o.name.clone();
                let c = caja.clone();
                let actual = if niri_conf::LADOS.contains(&ahora.lado.as_str()) { ahora.lado.as_str() } else { "derecha" };
                fila(
                    &t,
                    "Posición",
                    &format!("Dónde queda respecto a {nombre_base}: el ratón pasa por ese borde."),
                    &opciones_txt(
                        &[("izquierda", "Izquierda"), ("derecha", "Derecha"), ("arriba", "Arriba"), ("abajo", "Abajo")],
                        actual,
                        move |v| probar(&c, &n, move |s| s.lado = v.into()),
                    ),
                );
            }

            // Modos sin repetir, del más grande al más pequeño.
            let mut modos: Vec<(String, String)> = Vec::new();
            let mut vistos = Vec::new();
            for m in &o.modes {
                let valor = texto_modo(m.width, m.height, m.refresh_rate);
                if vistos.contains(&valor) {
                    continue;
                }
                vistos.push(valor.clone());
                let hz = (m.refresh_rate as f64 / 1000.0).round();
                let extra = if m.is_preferred { " (recomendada)" } else { "" };
                modos.push((valor, format!("{} × {} · {hz} Hz{extra}", m.width, m.height)));
            }
            let n = o.name.clone();
            let c = caja.clone();
            fila(
                &t,
                "Resolución",
                "",
                &desplegable(modos, &ahora.modo, move |v| probar(&c, &n, move |s| s.modo = v.clone())),
            );

            let escalas: [(&'static str, &str); 6] = [
                ("1.0", "100 %"),
                ("1.25", "125 %"),
                ("1.5", "150 %"),
                ("1.75", "175 %"),
                ("2.0", "200 %"),
                ("2.5", "250 %"),
            ];
            let escala_actual = ahora
                .escala
                .parse::<f64>()
                .ok()
                .and_then(|e| escalas.iter().find(|(v, _)| (v.parse::<f64>().unwrap_or(0.0) - e).abs() < 0.01))
                .map_or("", |(v, _)| *v);
            let n = o.name.clone();
            let c = caja.clone();
            fila(
                &t,
                "Escala",
                "Hace más grande todo lo que se ve (texto, ventanas, barra).",
                &opciones_txt(&escalas, escala_actual, move |v| probar(&c, &n, move |s| s.escala = v.into())),
            );

            let n = o.name.clone();
            let c = caja.clone();
            fila(
                &t,
                "Giro",
                "",
                &opciones_txt(
                    &[("normal", "Normal"), ("90", "90°"), ("180", "180°"), ("270", "270°")],
                    &ahora.giro,
                    move |v| probar(&c, &n, move |s| s.giro = v.into()),
                ),
            );

            if o.vrr_supported {
                let n = o.name.clone();
                let c = caja.clone();
                fila(
                    &t,
                    "Frecuencia variable (VRR)",
                    "Evita tirones en juegos y vídeo si la pantalla lo admite.",
                    &interruptor(ahora.vrr, move |v| probar(&c, &n, move |s| s.vrr = v)),
                );
            }
            if let (Some(l), Some((mm_w, _))) = (&o.logical, o.physical_size) {
                let pulgadas = o.physical_size.map(|(w, h)| ((w * w + h * h) as f64).sqrt() / 25.4);
                let detalle = format!(
                    "{} × {} puntos{}",
                    l.width,
                    l.height,
                    pulgadas.filter(|_| mm_w > 0).map_or(String::new(), |p| format!(" · {p:.1}\""))
                );
                crate::ajustes_ui::dato(&t, "Espacio útil", &detalle);
            }
        }
        if salidas.iter().any(|o| niri_conf::salidas(&ajustes::actual()).iter().any(|s| s.nombre == o.name)) {
            let c = caja.clone();
            let restablecer = boton("Volver a lo automático", move |_| {
                cambiar(|a| a.pantallas.clear());
                let c = c.clone();
                glib::timeout_add_local_once(Duration::from_millis(900), move || pintar_monitores(&c));
            });
            restablecer.set_halign(gtk::Align::Start);
            caja.append(&restablecer);
        }
    });
}

/// Aplica un cambio en una pantalla y pide confirmarlo; si no se confirma
/// en 15 s (o se pulsa «Deshacer») vuelve a lo de antes.
fn probar(caja: &gtk::Box, nombre: &str, cambio: impl FnOnce(&mut Salida) + 'static) {
    let antes = ajustes::actual().pantallas;
    let nombre = nombre.to_string();
    let caja = caja.clone();
    en_hilo(leer_salidas, move |salidas| {
        let a = ajustes::actual();
        let mut lista = niri_conf::salidas(&a);
        if !lista.iter().any(|s| s.nombre == nombre) {
            match salidas.iter().find(|o| o.name == nombre) {
                Some(o) => lista.push(como_esta(o, &a)),
                None => return,
            }
        }
        if let Some(s) = lista.iter_mut().find(|s| s.nombre == nombre) {
            cambio(s);
        }
        recolocar(&mut lista, &salidas, &a);
        // Nunca se apagan todas.
        let encendidas = salidas
            .iter()
            .filter(|o| lista.iter().find(|s| s.nombre == o.name).map_or(o.current_mode.is_some(), |s| s.encendida))
            .count();
        if encendidas == 0 {
            pintar_monitores(&caja);
            return;
        }
        cambiar(|a| niri_conf::poner_salidas(a, &lista));
        let Some(v) = ventana() else { return };
        glib::spawn_future_local(async move {
            let d = Dialogo::nuevo(&v, "¿Se ve bien?", "", "Mantener", false);
            let cuenta = Dialogo::texto("Si no contestas, se vuelve a lo de antes en 15 segundos.", "");
            d.caja.append(&cuenta);
            let quedan = Rc::new(Cell::new(15u32));
            let ventana_d = d.ventana.downgrade();
            glib::timeout_add_seconds_local(1, move || {
                let Some(w) = ventana_d.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                let n = quedan.get().saturating_sub(1);
                quedan.set(n);
                if n == 0 {
                    w.close();
                    return glib::ControlFlow::Break;
                }
                cuenta.set_text(&format!("Si no contestas, se vuelve a lo de antes en {n} segundos."));
                glib::ControlFlow::Continue
            });
            if !d.esperar().await {
                cambiar(|a| a.pantallas = antes);
            }
            // niri tarda un momento en aplicar la configuración nueva.
            let caja = caja.clone();
            glib::timeout_add_local_once(Duration::from_millis(900), move || pintar_monitores(&caja));
        });
    });
}

// ── Protector de la vista ──────────────────────────────────────────────────

fn wlsunset_activo() -> bool {
    let uid = unsafe { libc::getuid() };
    let Ok(dir) = std::fs::read_dir("/proc") else { return false };
    dir.flatten().any(|e| {
        use std::os::unix::fs::MetadataExt;
        std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == "wlsunset")
            && e.metadata().is_ok_and(|m| m.uid() == uid)
    })
}

fn horas(desde: u32, hasta: u32) -> Vec<(String, String)> {
    let mut v = Vec::new();
    let mut m = desde * 60;
    while m <= hasta * 60 {
        let t = format!("{:02}:{:02}", m / 60, m % 60);
        v.push((t.clone(), t));
        m += 30;
    }
    v
}

pub fn vista() -> gtk::Widget {
    let a = ajustes::actual();
    let p = pagina();
    nota(
        &p,
        "Quita luz azul de la pantalla: cuanto más baja la temperatura, más cálida (naranja) se ve. \
         De noche cansa menos la vista y cuesta menos dormirse después.",
    );

    let t = grupo(&p, "Protector");
    let horario = gtk::Box::new(gtk::Orientation::Vertical, 0);
    const MODOS: [(&str, &str); 3] = [("apagado", "Apagado"), ("horario", "Con horario"), ("siempre", "Siempre")];
    let modos = opciones_txt(&MODOS, &a.vista_modo, {
        let horario = horario.clone();
        move |v| {
            horario.set_sensitive(v == "horario");
            // Solo si cambia de verdad: al seguir al panel (abajo) también se
            // activa el botón, y eso no debe volver a guardar.
            if ajustes::actual().vista_modo != v {
                cambiar(|a| a.vista_modo = v.into());
            }
        }
    });
    fila(&t, "Modo", "También desde el centro de control («Luz nocturna»).", &modos);
    // Si se enciende o apaga desde el panel, los botones lo siguen.
    ajustes::oir({
        let modos = modos.downgrade();
        move |a| {
            let Some(modos) = modos.upgrade() else { return };
            let i = MODOS.iter().position(|m| m.0 == a.vista_modo).unwrap_or(0);
            let mut hijo = modos.first_child();
            for _ in 0..i {
                hijo = hijo.and_then(|h| h.next_sibling());
            }
            if let Some(b) = hijo.and_downcast::<gtk::ToggleButton>() {
                b.set_active(true);
            }
        }
    });
    fila(
        &t,
        "Intensidad",
        "La temperatura de color de noche.",
        &opciones(
            &[(5000u32, "Suave"), (4000, "Media"), (3300, "Fuerte"), (2500, "Muy fuerte")],
            a.vista_noche,
            |v| cambiar(|a| a.vista_noche = v),
        ),
    );
    t.append(&horario);
    horario.set_sensitive(a.vista_modo == "horario");
    fila(
        &horario,
        "Se activa a las",
        "",
        &desplegable(horas(16, 23), &a.vista_desde, |v| cambiar(|a| a.vista_desde = v)),
    );
    fila(
        &horario,
        "Se quita a las",
        "",
        &desplegable(horas(4, 10), &a.vista_hasta, |v| cambiar(|a| a.vista_hasta = v)),
    );
    fila(
        &horario,
        "Transición",
        "Lo que tarda en pasar del color de día al de noche.",
        &opciones(
            &[(1u32, "Inmediata"), (15, "15 min"), (30, "30 min"), (60, "1 h"), (120, "2 h")],
            a.vista_transicion,
            |v| cambiar(|a| a.vista_transicion = v),
        ),
    );

    let t = grupo(&p, "Avanzado");
    fila(
        &t,
        "Gamma",
        "Si con el filtro la pantalla se ve lavada o demasiado oscura, prueba otra.",
        &opciones(
            &[(90u32, "0,9 · más clara"), (100, "1,0 · normal"), (110, "1,1 · más contraste")],
            a.vista_gamma,
            |v| cambiar(|a| a.vista_gamma = v),
        ),
    );

    let estado = nota(&p, "");
    let pintar = move || {
        let a = ajustes::actual();
        let vivo = wlsunset_activo();
        estado.set_text(&match (a.vista_modo.as_str(), vivo) {
            ("apagado", _) if crate::vista::temperatura_tono(&a.tono) != 6500 => format!(
                "El protector está apagado (el tono {} sigue puesto).",
                crate::vista::nombre_tono(&a.tono).to_lowercase()
            ),
            ("apagado", _) => "El protector está apagado.".to_string(),
            ("siempre", true) => format!("Activo ahora, a {} K.", a.vista_noche),
            ("horario", true) => format!(
                "Activo de {} a {}; de día, tono {}.",
                a.vista_desde,
                a.vista_hasta,
                crate::vista::nombre_tono(&a.tono).to_lowercase()
            ),
            (_, false) if which("wlsunset") => {
                "wlsunset no está en marcha: lo arranca la interfaz de Lumen (¿estás en la sesión Lumen?).".into()
            }
            _ => format!("Falta wlsunset: {}", crate::distro::instalar("wlsunset")),
        });
    };
    pintar();
    let debil = p.downgrade();
    glib::timeout_add_seconds_local(2, move || {
        if debil.upgrade().is_none() {
            return glib::ControlFlow::Break;
        }
        pintar();
        glib::ControlFlow::Continue
    });
    p.upcast()
}

fn which(prog: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(prog).is_file()))
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn modo_como_niri() {
        assert_eq!(texto_modo(1920, 1080, 60001), "1920x1080@60.001");
        assert_eq!(texto_modo(2560, 1440, 144000), "2560x1440@144.000");
    }

    #[test]
    fn lista_de_horas() {
        let h = horas(19, 20);
        assert_eq!(h.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["19:00", "19:30", "20:00"]);
    }
}
