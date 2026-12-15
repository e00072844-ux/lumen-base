//! Órdenes guardadas (como los «Workflows» de Warp): un nombre y una orden,
//! con huecos `{{nombre}}` o `{{nombre:lo de siempre}}` que se rellenan al
//! usarla. Viven en `~/.config/lumen/terminal-ordenes`, un archivo de texto
//! fácil de editar a mano:
//!
//! ```text
//! [Buscar texto en archivos]
//! grep -rn "{{texto}}" {{carpeta:.}}
//! ```

use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq)]
pub struct Guardada {
    pub nombre: String,
    pub orden: String,
}

/// Un hueco de una orden: su nombre y lo que trae puesto.
#[derive(Debug, Clone, PartialEq)]
pub struct Hueco {
    pub nombre: String,
    pub defecto: String,
}

const CABECERA: &str = "\
# Órdenes guardadas de la terminal de Lumen (Ctrl+Mayús+P o la barra lateral).
# Cada una: [nombre] y debajo la orden (puede ocupar varias líneas).
# Huecos para rellenar al usarla: {{nombre}} o {{nombre:valor de siempre}}.
";

const DE_INICIO: &str = "\
[Actualizar el sistema]
sudo dnf upgrade --refresh

[Buscar texto en archivos]
grep -rn --color=always \"{{texto}}\" {{carpeta:.}}

[Buscar archivos por nombre]
find {{carpeta:.}} -iname \"*{{nombre}}*\"

[Qué ocupa más en esta carpeta]
du -sh -- * .[!.]* 2>/dev/null | sort -rh | head -{{cuántos:15}}

[Qué programa usa un puerto]
ss -tulpn | grep :{{puerto}}

[Registro de un servicio]
journalctl -u {{servicio}} -n {{líneas:100}} --no-pager

[Últimos commits]
git log --oneline --graph -{{cuántos:15}}

[Deshacer el último commit (dejando los cambios)]
git reset --soft HEAD~1
";

fn archivo() -> PathBuf {
    let config = std::env::var("XDG_CONFIG_HOME")
        .unwrap_or_else(|_| format!("{}/.config", std::env::var("HOME").unwrap_or_default()));
    PathBuf::from(config).join("lumen/terminal-ordenes")
}

pub fn ruta() -> PathBuf {
    archivo()
}

/// Lee el archivo de texto.
pub fn leer_texto(texto: &str) -> Vec<Guardada> {
    let mut v: Vec<Guardada> = Vec::new();
    let mut actual: Option<Guardada> = None;
    for linea in texto.lines() {
        if linea.trim_start().starts_with('#') && actual.as_ref().is_none_or(|g| g.orden.is_empty()) {
            continue;
        }
        let t = linea.trim();
        if t.starts_with('[') && t.ends_with(']') && t.len() > 2 {
            if let Some(g) = actual.take() {
                v.push(g);
            }
            actual = Some(Guardada { nombre: t[1..t.len() - 1].trim().to_string(), orden: String::new() });
        } else if let Some(g) = actual.as_mut() {
            if !g.orden.is_empty() {
                g.orden.push('\n');
            }
            g.orden.push_str(linea);
        }
    }
    if let Some(g) = actual {
        v.push(g);
    }
    for g in &mut v {
        g.orden = g.orden.trim_end().trim_start_matches('\n').to_string();
    }
    v.retain(|g| !g.nombre.is_empty() && !g.orden.trim().is_empty());
    v
}

pub fn escribir_texto(lista: &[Guardada]) -> String {
    let mut s = String::from(CABECERA);
    for g in lista {
        s.push_str(&format!("\n[{}]\n{}\n", g.nombre, g.orden.trim_end()));
    }
    s
}

/// Las órdenes guardadas (la primera vez, unas cuantas de ejemplo).
pub fn todas() -> Vec<Guardada> {
    match std::fs::read_to_string(archivo()) {
        Ok(t) => leer_texto(&t),
        Err(_) => {
            let lista = leer_texto(DE_INICIO);
            guardar(&lista);
            lista
        }
    }
}

pub fn guardar(lista: &[Guardada]) {
    let a = archivo();
    if let Some(d) = a.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&a, escribir_texto(lista)) {
        eprintln!("lumen terminal: no pude guardar {}: {e}", a.display());
    }
}

/// Añade (o sustituye la del mismo nombre).
pub fn anadir(g: Guardada) {
    let mut lista = todas();
    lista.retain(|x| x.nombre != g.nombre);
    lista.push(g);
    guardar(&lista);
}

pub fn quitar(nombre: &str) {
    let mut lista = todas();
    lista.retain(|x| x.nombre != nombre);
    guardar(&lista);
}

/// Los huecos de una orden, en orden y sin repetir.
pub fn huecos(orden: &str) -> Vec<Hueco> {
    let mut v: Vec<Hueco> = Vec::new();
    let mut resto = orden;
    while let Some(i) = resto.find("{{") {
        let Some(f) = resto[i + 2..].find("}}") else { break };
        let dentro = &resto[i + 2..i + 2 + f];
        let (nombre, defecto) = match dentro.split_once(':') {
            Some((n, d)) => (n.trim(), d.to_string()),
            None => (dentro.trim(), String::new()),
        };
        if !nombre.is_empty() && !v.iter().any(|h| h.nombre == nombre) {
            v.push(Hueco { nombre: nombre.to_string(), defecto });
        }
        resto = &resto[i + 2 + f + 2..];
    }
    v
}

/// La orden con los huecos rellenos (los que falten, con lo de siempre).
pub fn rellenar(orden: &str, valores: &[(String, String)]) -> String {
    let mut s = String::with_capacity(orden.len());
    let mut resto = orden;
    while let Some(i) = resto.find("{{") {
        let Some(f) = resto[i + 2..].find("}}") else { break };
        s.push_str(&resto[..i]);
        let dentro = &resto[i + 2..i + 2 + f];
        let (nombre, defecto) = match dentro.split_once(':') {
            Some((n, d)) => (n.trim(), d),
            None => (dentro.trim(), ""),
        };
        let valor = valores
            .iter()
            .find(|(n, _)| n == nombre)
            .map(|(_, v)| v.as_str())
            .filter(|v| !v.is_empty())
            .unwrap_or(defecto);
        s.push_str(valor);
        resto = &resto[i + 2 + f + 2..];
    }
    s.push_str(resto);
    s
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn leer_y_escribir() {
        let lista = leer_texto(DE_INICIO);
        assert!(lista.len() >= 6);
        assert_eq!(lista[0].nombre, "Actualizar el sistema");
        assert_eq!(lista[0].orden, "sudo dnf upgrade --refresh");
        // Ida y vuelta: lo escrito se lee igual.
        assert_eq!(leer_texto(&escribir_texto(&lista)), lista);
        let varias = leer_texto("# hola\n[Dos líneas]\necho uno\n# no es comentario\necho dos\n\n[Vacía]\n\n");
        assert_eq!(varias, vec![Guardada { nombre: "Dos líneas".into(), orden: "echo uno\n# no es comentario\necho dos".into() }]);
    }

    #[test]
    fn huecos_y_rellenar() {
        let o = "grep -rn \"{{texto}}\" {{carpeta:.}} | head -{{n:10}} # {{texto}}";
        assert_eq!(
            huecos(o),
            vec![
                Hueco { nombre: "texto".into(), defecto: "".into() },
                Hueco { nombre: "carpeta".into(), defecto: ".".into() },
                Hueco { nombre: "n".into(), defecto: "10".into() },
            ]
        );
        let v = vec![("texto".to_string(), "hola".to_string()), ("n".to_string(), String::new())];
        assert_eq!(rellenar(o, &v), "grep -rn \"hola\" . | head -10 # hola");
        assert_eq!(rellenar("sin huecos {{", &[]), "sin huecos {{");
        assert!(huecos("ls").is_empty());
    }
}
