//! Calculadora del lanzador: evalúa expresiones aritméticas sencillas.
//! Descenso recursivo propio, sin dependencias.
//!
//! Admite + − × ÷ * / ^ (o **), mod, paréntesis, porcentaje (`200*15%`),
//! coma o punto decimal, constantes (pi, π, e) y funciones (raiz/sqrt,
//! sin, cos, tan, asin, acos, atan, ln, log, abs, redondear/round,
//! floor, ceil). Los ángulos van en radianes.

/// Devuelve el resultado si `texto` parece una cuenta (tiene algún operador,
/// función o empieza por `=`) y se puede evaluar. Un número suelto no cuenta.
/// Ninguna cuenta real es más larga; más allá ni se intenta.
const LARGO_MAX: usize = 300;

pub fn evaluar(texto: &str) -> Option<f64> {
    let texto = texto.trim();
    let (texto, forzado) = match texto.strip_prefix('=') {
        Some(r) => (r.trim(), true),
        None => (texto, false),
    };
    // El analizador es recursivo: un texto enorme pegado en el lanzador
    // («((((…» o «----…») desbordaría la pila y tumbaría toda la interfaz.
    if texto.is_empty() || texto.len() > LARGO_MAX {
        return None;
    }
    let fichas = trocear(texto)?;
    let es_cuenta = forzado
        || fichas.iter().any(|f| {
            matches!(f, Ficha::Op(_) | Ficha::Abre | Ficha::Porc)
                || matches!(f, Ficha::Nombre(n) if funcion(n).is_some() || constante(n).is_some())
        });
    // Con una sola ficha («pi», «e») solo si va forzado con «=».
    if !es_cuenta || (fichas.len() == 1 && !forzado) {
        return None;
    }
    // Para no confundir con nombres de aplicaciones: «-» solo al principio
    // de un texto sin números no es cuenta (p. ej. «gnome-tweaks»).
    if !fichas.iter().any(|f| matches!(f, Ficha::Num(_)))
        && !fichas.iter().any(|f| matches!(f, Ficha::Nombre(n) if constante(n).is_some()))
    {
        return None;
    }
    let mut p = Analizador { fichas, pos: 0 };
    let v = p.suma()?;
    if p.pos != p.fichas.len() || !v.is_finite() {
        return None;
    }
    Some(v)
}

/// Escribe el resultado de forma legible: enteros sin decimales y el resto
/// con hasta 10 cifras decimales, sin ceros sobrantes.
pub fn formatear(v: f64) -> String {
    let v = if v == 0.0 { 0.0 } else { v }; // sin «-0»
    if v.fract() == 0.0 && v.abs() < 1e15 {
        return format!("{}", v as i64);
    }
    if v.abs() >= 1e15 || v.abs() < 1e-9 {
        return format!("{v:e}");
    }
    let s = format!("{v:.10}");
    s.trim_end_matches('0').trim_end_matches('.').to_string()
}

#[derive(Debug, Clone, PartialEq)]
enum Ficha {
    Num(f64),
    Nombre(String),
    Op(char),
    Porc,
    Abre,
    Cierra,
}

fn trocear(t: &str) -> Option<Vec<Ficha>> {
    let cs: Vec<char> = t.chars().collect();
    let mut v = Vec::new();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        if c.is_whitespace() {
            i += 1;
        } else if c.is_ascii_digit() || ((c == '.' || c == ',') && cs.get(i + 1).is_some_and(|d| d.is_ascii_digit())) {
            let mut s = String::new();
            while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '.' || cs[i] == ',' || cs[i] == '_') {
                match cs[i] {
                    ',' => s.push('.'),
                    '_' => {}
                    d => s.push(d),
                }
                i += 1;
            }
            // Notación científica: 1e3, 2.5E-4
            if i < cs.len() && (cs[i] == 'e' || cs[i] == 'E') {
                let mut j = i + 1;
                if j < cs.len() && (cs[j] == '+' || cs[j] == '-') {
                    j += 1;
                }
                if j < cs.len() && cs[j].is_ascii_digit() {
                    s.push('e');
                    s.extend(&cs[i + 1..j]);
                    i = j;
                    while i < cs.len() && cs[i].is_ascii_digit() {
                        s.push(cs[i]);
                        i += 1;
                    }
                }
            }
            v.push(Ficha::Num(s.parse().ok()?));
        } else if c.is_alphabetic() {
            let mut s = String::new();
            while i < cs.len() && cs[i].is_alphanumeric() {
                s.push(cs[i]);
                i += 1;
            }
            let s = s.to_lowercase();
            if s == "mod" {
                v.push(Ficha::Op('%'));
            } else if s == "x" {
                v.push(Ficha::Op('*'));
            } else {
                v.push(Ficha::Nombre(s));
            }
        } else {
            let f = match c {
                '+' => Ficha::Op('+'),
                '-' | '−' => Ficha::Op('-'),
                '*' if cs.get(i + 1) == Some(&'*') => {
                    i += 1;
                    Ficha::Op('^')
                }
                '*' | '×' | '·' => Ficha::Op('*'),
                '/' | '÷' | ':' => Ficha::Op('/'),
                '^' => Ficha::Op('^'),
                '%' => Ficha::Porc,
                '(' | '[' => Ficha::Abre,
                ')' | ']' => Ficha::Cierra,
                '√' => Ficha::Nombre("sqrt".into()),
                'π' => Ficha::Nombre("pi".into()),
                _ => return None,
            };
            v.push(f);
            i += 1;
        }
    }
    Some(v)
}

fn constante(n: &str) -> Option<f64> {
    match n {
        "pi" => Some(std::f64::consts::PI),
        "e" => Some(std::f64::consts::E),
        "tau" => Some(std::f64::consts::TAU),
        _ => None,
    }
}

fn funcion(n: &str) -> Option<fn(f64) -> f64> {
    Some(match n {
        "sqrt" | "raiz" | "raíz" => f64::sqrt,
        "cbrt" => f64::cbrt,
        "sin" | "sen" => f64::sin,
        "cos" => f64::cos,
        "tan" => f64::tan,
        "asin" | "asen" => f64::asin,
        "acos" => f64::acos,
        "atan" => f64::atan,
        "ln" => f64::ln,
        "log" => f64::log10,
        "log2" => f64::log2,
        "exp" => f64::exp,
        "abs" => f64::abs,
        "round" | "redondear" => f64::round,
        "floor" | "suelo" => f64::floor,
        "ceil" | "techo" => f64::ceil,
        _ => return None,
    })
}

struct Analizador {
    fichas: Vec<Ficha>,
    pos: usize,
}

impl Analizador {
    fn ver(&self) -> Option<&Ficha> {
        self.fichas.get(self.pos)
    }

    fn suma(&mut self) -> Option<f64> {
        let mut v = self.producto()?;
        while let Some(Ficha::Op(o @ ('+' | '-'))) = self.ver().cloned() {
            self.pos += 1;
            // «200 + 10%» suma el 10 % de 200, como en las calculadoras.
            let (d, porc) = self.producto_porc()?;
            let d = if porc { v * d } else { d };
            v = if o == '+' { v + d } else { v - d };
        }
        Some(v)
    }

    /// Un producto; dice si terminó en «%» suelto (para la regla de la suma).
    fn producto_porc(&mut self) -> Option<(f64, bool)> {
        let inicio = self.pos;
        let v = self.producto()?;
        let porc = self.pos == inicio + 2 && self.fichas[self.pos - 1] == Ficha::Porc;
        Some((v, porc))
    }

    fn producto(&mut self) -> Option<f64> {
        let mut v = self.unario()?;
        loop {
            match self.ver().cloned() {
                Some(Ficha::Op(o @ ('*' | '/' | '%'))) => {
                    self.pos += 1;
                    let d = self.unario()?;
                    v = match o {
                        '*' => v * d,
                        '/' => v / d,
                        _ => v.rem_euclid(d),
                    };
                }
                // Multiplicación implícita: 2pi, 3(4+1), 2 sqrt 9
                Some(Ficha::Abre | Ficha::Nombre(_) | Ficha::Num(_)) => {
                    v *= self.unario()?;
                }
                _ => return Some(v),
            }
        }
    }

    fn unario(&mut self) -> Option<f64> {
        match self.ver() {
            Some(Ficha::Op('-')) => {
                self.pos += 1;
                Some(-self.unario()?)
            }
            Some(Ficha::Op('+')) => {
                self.pos += 1;
                self.unario()
            }
            _ => self.potencia(),
        }
    }

    fn potencia(&mut self) -> Option<f64> {
        let base = self.sufijo()?;
        if let Some(Ficha::Op('^')) = self.ver() {
            self.pos += 1;
            // Asociativa a la derecha y admite signo: 2^-1, 2^3^2
            let exp = self.unario()?;
            return Some(base.powf(exp));
        }
        Some(base)
    }

    fn sufijo(&mut self) -> Option<f64> {
        let mut v = self.atomo()?;
        while let Some(Ficha::Porc) = self.ver() {
            self.pos += 1;
            v /= 100.0;
        }
        Some(v)
    }

    fn atomo(&mut self) -> Option<f64> {
        let f = self.ver()?.clone();
        self.pos += 1;
        match f {
            Ficha::Num(n) => Some(n),
            Ficha::Abre => {
                let v = self.suma()?;
                // Paréntesis sin cerrar al final: se da por cerrado.
                match self.ver() {
                    Some(Ficha::Cierra) => self.pos += 1,
                    None => {}
                    _ => return None,
                }
                Some(v)
            }
            Ficha::Nombre(n) => {
                if let Some(c) = constante(&n) {
                    return Some(c);
                }
                let fun = funcion(&n)?;
                Some(fun(self.potencia()?))
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    fn r(t: &str) -> Option<String> {
        evaluar(t).map(formatear)
    }

    #[test]
    fn calculo_basico() {
        assert_eq!(r("2+2").as_deref(), Some("4"));
        assert_eq!(r("2 + 3 * 4").as_deref(), Some("14"));
        assert_eq!(r("(2+3)*4").as_deref(), Some("20"));
        assert_eq!(r("10/4").as_deref(), Some("2.5"));
        assert_eq!(r("1,5 × 2").as_deref(), Some("3"));
        assert_eq!(r("7 ÷ 2").as_deref(), Some("3.5"));
        assert_eq!(r("-3^2").as_deref(), Some("-9"));
        assert_eq!(r("2^3^2").as_deref(), Some("512"));
        assert_eq!(r("2**10").as_deref(), Some("1024"));
        assert_eq!(r("2^-1").as_deref(), Some("0.5"));
        assert_eq!(r("17 mod 5").as_deref(), Some("2"));
        assert_eq!(r("(1+2").as_deref(), Some("3"));
        assert_eq!(r("1e3+1").as_deref(), Some("1001"));
        assert_eq!(r("0.1+0.2").as_deref(), Some("0.3"));
    }

    #[test]
    fn calculo_porcentajes() {
        assert_eq!(r("200*15%").as_deref(), Some("30"));
        assert_eq!(r("200 + 10%").as_deref(), Some("220"));
        assert_eq!(r("200 - 25%").as_deref(), Some("150"));
        assert_eq!(r("50%").as_deref(), Some("0.5"));
    }

    #[test]
    fn calculo_funciones() {
        assert_eq!(r("sqrt 16").as_deref(), Some("4"));
        assert_eq!(r("raiz(2)*raiz(2)").as_deref(), Some("2"));
        assert_eq!(r("√9+1").as_deref(), Some("4"));
        assert_eq!(r("2pi").as_deref(), Some("6.2831853072"));
        assert_eq!(r("= pi").as_deref(), Some("3.1415926536"));
        assert_eq!(r("log(1000)").as_deref(), Some("3"));
        assert_eq!(r("3(4+1)").as_deref(), Some("15"));
    }

    #[test]
    fn calculo_texto_enorme_no_revienta() {
        assert_eq!(evaluar(&format!("{}1", "(".repeat(200_000))), None);
        assert_eq!(evaluar(&format!("{}1", "-".repeat(200_000))), None);
        assert_eq!(evaluar(&format!("{}1)", "(".repeat(140))).map(formatear), Some("1".into()));
    }

    #[test]
    fn calculo_no_es_cuenta() {
        for t in ["", "42", "firefox", "gnome-tweaks", "pi", "e", "2+", "1/0", "x", "visual studio", "sqrt(-1)", "abc*2"] {
            assert_eq!(r(t), None, "{t:?}");
        }
    }
}

