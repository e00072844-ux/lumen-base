//! Bloques (█ ▀ ▄ ░ ▒ ▓ ▌…) y líneas de cajas (─ │ ┌ ╔ ╭…) dibujados a mano.
//!
//! Con la fuente quedan rendijas entre celdas (el logo de fastfetch, los
//! marcos de btop); dibujados como rectángulos que llenan la celda justa,
//! encajan sin costuras, como en VTE o Alacritty.

use gtk::prelude::*;
use gtk::{gdk, graphene, gsk};

/// Peso de cada brazo de una línea de caja: 0 nada, 1 fina, 2 gruesa, 3 doble.
/// En el orden arriba, derecha, abajo, izquierda.
const LINEAS: [&str; 0x4D] = [
    "0101", "0202", "1010", "2020", "0101", "0202", "1010", "2020", // 2500–2507
    "0101", "0202", "1010", "2020", "0110", "0210", "0120", "0220", // 2508–250F
    "0011", "0012", "0021", "0022", "1100", "1200", "2100", "2200", // 2510–2517
    "1001", "1002", "2001", "2002", "1110", "1210", "2110", "1120", // 2518–251F
    "2120", "2210", "1220", "2220", "1011", "1012", "2011", "1021", // 2520–2527
    "2021", "2012", "1022", "2022", "0111", "0112", "0211", "0212", // 2528–252F
    "0121", "0122", "0221", "0222", "1101", "1102", "1201", "1202", // 2530–2537
    "2101", "2102", "2201", "2202", "1111", "1112", "1211", "1212", // 2538–253F
    "2111", "1121", "2121", "2112", "2211", "1122", "1221", "2212", // 2540–2547
    "1222", "2122", "2221", "2222", "0101", //                         2548–254C
];

/// 2550–256C: las dobles y sus mezclas con las finas.
const DOBLES: [&str; 0x1D] = [
    "0303", "3030", "0310", "0130", "0330", "0013", "0031", "0033", // 2550–2557
    "1300", "3100", "3300", "1003", "3001", "3003", "1310", "3130", // 2558–255F
    "3330", "1013", "3031", "3033", "0313", "0131", "0333", "1303", // 2560–2567
    "3101", "3303", "1313", "3131", "3333", //                         2568–256C
];

/// 2574–257F: medias líneas.
const MEDIAS: [&str; 12] = [
    "0001", "1000", "0100", "0010", "0002", "2000", "0200", "0020", "0201", "1020", "0102", "2010",
];

fn pesos(c: char) -> Option<[u8; 4]> {
    let n = c as u32;
    let texto = match n {
        0x2500..=0x254C => LINEAS[(n - 0x2500) as usize],
        0x254D => "0202",
        0x254E => "1010",
        0x254F => "2020",
        0x2550..=0x256C => DOBLES[(n - 0x2550) as usize],
        0x2574..=0x257F => MEDIAS[(n - 0x2574) as usize],
        _ => return None,
    };
    let b = texto.as_bytes();
    Some([b[0] - b'0', b[1] - b'0', b[2] - b'0', b[3] - b'0'])
}

/// ¿Lo dibujamos nosotros?
pub fn es_propia(c: char) -> bool {
    matches!(c as u32, 0x2580..=0x259F | 0x256D..=0x2570) || pesos(c).is_some()
}

struct Lienzo<'a> {
    nodos: &'a mut Vec<gsk::RenderNode>,
    color: gdk::RGBA,
}

impl Lienzo<'_> {
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32) {
        let (x0, y0, x1, y1) = (x0.round(), y0.round(), x1.round(), y1.round());
        if x1 > x0 && y1 > y0 {
            let r = graphene::Rect::new(x0, y0, x1 - x0, y1 - y0);
            self.nodos.push(gsk::ColorNode::new(&self.color, &r).upcast());
        }
    }
}

/// Dibuja `c` en la celda (x0, y0)–(x1, y1). `false` si no es de las nuestras.
pub fn dibujar(c: char, x0: f32, y0: f32, x1: f32, y1: f32, color: gdk::RGBA, nodos: &mut Vec<gsk::RenderNode>) -> bool {
    let (w, h) = (x1 - x0, y1 - y0);
    let n = c as u32;
    let mut l = Lienzo { nodos, color };
    match n {
        // ── Bloques ──
        0x2580 => l.rect(x0, y0, x1, y0 + h / 2.0),
        0x2581..=0x2588 => {
            let octavos = (n - 0x2580) as f32;
            l.rect(x0, y1 - h * octavos / 8.0, x1, y1);
        }
        0x2589..=0x258F => {
            let octavos = (0x2590 - n) as f32;
            l.rect(x0, y0, x0 + w * octavos / 8.0, y1);
        }
        0x2590 => l.rect(x0 + w / 2.0, y0, x1, y1),
        0x2591..=0x2593 => {
            let mut sombra = color;
            sombra.set_alpha(color.alpha() * (n - 0x2590) as f32 / 4.0);
            l.color = sombra;
            l.rect(x0, y0, x1, y1);
        }
        0x2594 => l.rect(x0, y0, x1, y0 + h / 8.0),
        0x2595 => l.rect(x1 - w / 8.0, y0, x1, y1),
        0x2596..=0x259F => {
            // Cuadrantes: arriba-izq, arriba-der, abajo-izq, abajo-der.
            let [ai, ad, bi, bd] = match n {
                0x2596 => [false, false, true, false],
                0x2597 => [false, false, false, true],
                0x2598 => [true, false, false, false],
                0x2599 => [true, false, true, true],
                0x259A => [true, false, false, true],
                0x259B => [true, true, true, false],
                0x259C => [true, true, false, true],
                0x259D => [false, true, false, false],
                0x259E => [false, true, true, false],
                _ => [false, true, true, true],
            };
            let (mx, my) = (x0 + w / 2.0, y0 + h / 2.0);
            if ai {
                l.rect(x0, y0, mx, my);
            }
            if ad {
                l.rect(mx, y0, x1, my);
            }
            if bi {
                l.rect(x0, my, mx, y1);
            }
            if bd {
                l.rect(mx, my, x1, y1);
            }
        }
        // ── Esquinas redondeadas ──
        0x256D..=0x2570 => {
            let fina = grosor(h);
            let (cx, cy) = (centro(x0, w, fina), centro(y0, h, fina));
            let (mx, my) = (cx + fina / 2.0, cy + fina / 2.0);
            let (ax, ay, bx, by) = match n {
                0x256D => (mx, y1, x1, my), // ╭
                0x256E => (mx, y1, x0, my), // ╮
                0x256F => (mx, y0, x0, my), // ╯
                _ => (mx, y0, x1, my),      // ╰
            };
            let camino = gsk::PathBuilder::new();
            camino.move_to(ax, ay);
            camino.quad_to(mx, my, bx, by);
            let fondo = gsk::ColorNode::new(&color, &graphene::Rect::new(x0 - 1.0, y0 - 1.0, w + 2.0, h + 2.0));
            let trazo = gsk::Stroke::new(fina);
            l.nodos.push(gsk::StrokeNode::new(fondo, &camino.to_path(), &trazo).upcast());
        }
        _ => {
            let Some(p) = pesos(c) else { return false };
            lineas(&mut l, p, x0, y0, x1, y1);
        }
    }
    true
}

/// Grosor de una línea fina para una celda de `alto` píxeles.
fn grosor(alto: f32) -> f32 {
    (alto / 16.0).round().max(1.0)
}

/// Dónde empieza una línea de grosor `g` centrada en el tramo (a, a+largo).
fn centro(a: f32, largo: f32, g: f32) -> f32 {
    (a + (largo - g) / 2.0).round()
}

fn lineas(l: &mut Lienzo, [arriba, derecha, abajo, izquierda]: [u8; 4], x0: f32, y0: f32, x1: f32, y1: f32) {
    let (w, h) = (x1 - x0, y1 - y0);
    let fina = grosor(h);
    let g = |p: u8| if p == 2 { fina * 2.0 } else { fina };
    // Las dos rayas de una doble van a ±d del centro.
    let d = fina * 2.0;
    let (cx, cy) = (centro(x0, w, fina), centro(y0, h, fina));
    let doble_v = arriba == 3 || abajo == 3;
    let doble_h = derecha == 3 || izquierda == 3;
    // Grosor de los brazos sencillos de cada dirección: por ahí se cruzan.
    let ancho = |a: u8, b: u8| [a, b].iter().filter(|p| matches!(p, 1 | 2)).map(|&p| g(p)).fold(0.0, f32::max);
    let (gv, gh) = (ancho(arriba, abajo), ancho(derecha, izquierda));

    // Brazos horizontales
    for (peso, der) in [(derecha, true), (izquierda, false)] {
        match peso {
            0 => {}
            3 => {
                // La raya de fuera rodea la esquina; la de dentro se para en la otra.
                for (y, brazo) in [(cy - d, arriba != 0), (cy + d, abajo != 0)] {
                    if der {
                        l.rect(if brazo { cx + d } else { cx - d }, y, x1, y + fina);
                    } else {
                        l.rect(x0, y, if brazo { cx - d + fina } else { cx + d + fina }, y + fina);
                    }
                }
            }
            p => {
                let gr = g(p);
                let y = centro(y0, h, gr);
                if doble_v {
                    if der {
                        l.rect(cx + d, y, x1, y + gr);
                    } else {
                        l.rect(x0, y, cx - d + fina, y + gr);
                    }
                } else {
                    let a = gv.max(gr);
                    let c = centro(x0, w, a);
                    if der {
                        l.rect(c, y, x1, y + gr);
                    } else {
                        l.rect(x0, y, c + a, y + gr);
                    }
                }
            }
        }
    }
    // Brazos verticales
    for (peso, baja) in [(abajo, true), (arriba, false)] {
        match peso {
            0 => {}
            3 => {
                for (x, brazo) in [(cx - d, izquierda != 0), (cx + d, derecha != 0)] {
                    if baja {
                        l.rect(x, if brazo { cy + d } else { cy - d }, x + fina, y1);
                    } else {
                        l.rect(x, y0, x + fina, if brazo { cy - d + fina } else { cy + d + fina });
                    }
                }
            }
            p => {
                let gr = g(p);
                let x = centro(x0, w, gr);
                if doble_h {
                    if baja {
                        l.rect(x, cy + d, x + gr, y1);
                    } else {
                        l.rect(x, y0, x + gr, cy - d + fina);
                    }
                } else {
                    let a = gh.max(gr);
                    let c = centro(y0, h, a);
                    if baja {
                        l.rect(x, c, x + gr, y1);
                    } else {
                        l.rect(x, y0, x + gr, c + a);
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn tablas_de_lineas() {
        assert_eq!(pesos('─'), Some([0, 1, 0, 1]));
        assert_eq!(pesos('┼'), Some([1, 1, 1, 1]));
        assert_eq!(pesos('┏'), Some([0, 2, 2, 0]));
        assert_eq!(pesos('╋'), Some([2, 2, 2, 2]));
        assert_eq!(pesos('╔'), Some([0, 3, 3, 0]));
        assert_eq!(pesos('╬'), Some([3, 3, 3, 3]));
        assert_eq!(pesos('╡'), Some([1, 0, 1, 3]));
        assert_eq!(pesos('╿'), Some([2, 0, 1, 0]));
        assert!(es_propia('█') && es_propia('╭') && es_propia('▒'));
        assert!(!es_propia('a') && !es_propia('╱'));
    }
}
