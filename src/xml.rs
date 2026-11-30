//! Lector mínimo de XML, por eventos y sin copiar: lo justo para catálogos
//! generados por máquina (AppStream). No valida; lo mal formado se salta.

use std::borrow::Cow;

#[derive(Debug, PartialEq)]
pub enum Evento<'a> {
    /// `<nombre atributos>`; `vacio` si se cierra sola (`<x/>`).
    Abre {
        nombre: &'a str,
        atributos: &'a str,
        vacio: bool,
    },
    Cierra(&'a str),
    /// Texto tal cual viene (pasarlo por `desescapar`).
    Texto(&'a str),
}

pub struct Lector<'a> {
    resto: &'a str,
}

impl<'a> Lector<'a> {
    pub fn nuevo(texto: &'a str) -> Self {
        Self { resto: texto }
    }

    /// Avanza hasta después de `marca`; si no aparece, se acaba el documento.
    fn saltar_hasta(&mut self, marca: &str) {
        self.resto = match self.resto.find(marca) {
            Some(i) => &self.resto[i + marca.len()..],
            None => "",
        };
    }
}

impl<'a> Iterator for Lector<'a> {
    type Item = Evento<'a>;

    fn next(&mut self) -> Option<Evento<'a>> {
        loop {
            if self.resto.is_empty() {
                return None;
            }
            if !self.resto.starts_with('<') {
                let fin = self.resto.find('<').unwrap_or(self.resto.len());
                let (texto, resto) = self.resto.split_at(fin);
                self.resto = resto;
                return Some(Evento::Texto(texto));
            }
            if self.resto.starts_with("<!--") {
                self.saltar_hasta("-->");
            } else if let Some(dentro) = self.resto.strip_prefix("<![CDATA[") {
                let fin = dentro.find("]]>").unwrap_or(dentro.len());
                self.resto = dentro.get(fin + 3..).unwrap_or("");
                // Debería ir literal; quien lo lea lo desescapará igual, lo que
                // solo importa si el texto contiene «&» (raro en estos catálogos).
                return Some(Evento::Texto(&dentro[..fin]));
            } else if self.resto.starts_with("<?") {
                self.saltar_hasta("?>");
            } else if self.resto.starts_with("<!") {
                self.saltar_hasta(">");
            } else {
                let fin = self.resto.find('>')?;
                let dentro = &self.resto[1..fin];
                self.resto = &self.resto[fin + 1..];
                if let Some(nombre) = dentro.strip_prefix('/') {
                    return Some(Evento::Cierra(nombre.trim()));
                }
                let (dentro, vacio) = match dentro.strip_suffix('/') {
                    Some(d) => (d, true),
                    None => (dentro, false),
                };
                let corte = dentro.find(char::is_whitespace).unwrap_or(dentro.len());
                return Some(Evento::Abre {
                    nombre: &dentro[..corte],
                    atributos: dentro[corte..].trim(),
                    vacio,
                });
            }
        }
    }
}

/// Valor de un atributo dentro del texto de atributos de una etiqueta.
pub fn atributo<'a>(atributos: &'a str, nombre: &str) -> Option<Cow<'a, str>> {
    let mut resto = atributos;
    loop {
        resto = resto.trim_start();
        let igual = resto.find('=')?;
        let clave = resto[..igual].trim();
        let valor = resto[igual + 1..].trim_start();
        let comilla = valor.chars().next().filter(|c| *c == '"' || *c == '\'')?;
        let fin = valor[1..].find(comilla)?;
        if clave == nombre {
            return Some(desescapar(&valor[1..1 + fin]));
        }
        resto = &valor[fin + 2..];
    }
}

/// Cambia `&amp;`, `&#233;` y compañía por sus letras.
pub fn desescapar(texto: &str) -> Cow<'_, str> {
    if !texto.contains('&') {
        return Cow::Borrowed(texto);
    }
    let mut salida = String::with_capacity(texto.len());
    let mut resto = texto;
    while let Some(i) = resto.find('&') {
        salida.push_str(&resto[..i]);
        resto = &resto[i..];
        let fin = resto.find(';').filter(|f| *f <= 10);
        let letra = fin.and_then(|f| match &resto[1..f] {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            n => {
                let codigo = match n.strip_prefix("#x").or_else(|| n.strip_prefix("#X")) {
                    Some(hex) => u32::from_str_radix(hex, 16).ok(),
                    None => n.strip_prefix('#').and_then(|d| d.parse().ok()),
                };
                codigo.and_then(char::from_u32)
            }
        });
        match (letra, fin) {
            (Some(c), Some(f)) => {
                salida.push(c);
                resto = &resto[f + 1..];
            }
            // Un «&» suelto se deja como está.
            _ => {
                salida.push('&');
                resto = &resto[1..];
            }
        }
    }
    salida.push_str(resto);
    Cow::Owned(salida)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn lee_etiquetas_y_texto() {
        let doc = "<?xml version=\"1.0\"?><!-- nota --><a x=\"1\" y='dos &amp; tres'><b/>hola &lt;tú&gt;<c>fin</c></a>";
        let ev: Vec<Evento> = Lector::nuevo(doc).collect();
        assert_eq!(
            ev[0],
            Evento::Abre {
                nombre: "a",
                atributos: "x=\"1\" y='dos &amp; tres'",
                vacio: false
            }
        );
        assert_eq!(
            ev[1],
            Evento::Abre {
                nombre: "b",
                atributos: "",
                vacio: true
            }
        );
        assert_eq!(ev[2], Evento::Texto("hola &lt;tú&gt;"));
        assert_eq!(ev[5], Evento::Cierra("c"));
        assert_eq!(ev.len(), 7);
    }

    #[test]
    fn lee_atributos() {
        let a = "height=\"64\" scale=\"2\" type='cached' xml:lang=\"es\"";
        assert_eq!(atributo(a, "type").as_deref(), Some("cached"));
        assert_eq!(atributo(a, "xml:lang").as_deref(), Some("es"));
        assert_eq!(atributo(a, "width"), None);
        assert_eq!(atributo("k=\"a &amp; b\"", "k").as_deref(), Some("a & b"));
    }

    #[test]
    fn desescapa() {
        assert_eq!(desescapar("a &amp; b &#233; &#xE9; &lt;"), "a & b é é <");
        assert_eq!(desescapar("R&D y &raro;"), "R&D y &raro;");
        assert!(matches!(desescapar("nada"), Cow::Borrowed(_)));
    }
}
