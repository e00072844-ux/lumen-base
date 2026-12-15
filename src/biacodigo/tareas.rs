//! Tareas del proyecto (Ctrl+Mayús+B): compilar, probar, ejecutar…
//!
//! Se detectan solas por los archivos del proyecto (Cargo.toml, pyproject,
//! Makefile, package.json) y se añaden las propias de `.lumen/tareas`, con el
//! mismo formato que las órdenes guardadas de la terminal (huecos
//! `{{nombre:valor}}` que se rellenan al usarla):
//!
//! ```text
//! [Probar solo el parser]
//! cargo test parser -- --nocapture
//! ```
//!
//! Se ejecutan en la terminal de abajo, a la vista: así se ven los colores, se
//! puede escribir si el programa pregunta, y al terminar Código de Lumen lee la
//! salida para sacar los problemas.

use crate::terminal::guardadas;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Debug, PartialEq)]
pub struct Tarea {
    pub nombre: String,
    pub orden: String,
    /// De dónde sale («Cargo», «Python», «Propias»…).
    pub grupo: String,
}

fn t(nombre: &str, orden: &str, grupo: &str) -> Tarea {
    Tarea { nombre: nombre.into(), orden: orden.into(), grupo: grupo.into() }
}

fn hay(programa: &str, args: &[&str]) -> bool {
    Command::new(programa).args(args).output().is_ok_and(|s| s.status.success())
}

pub fn ruta_propias(raiz: &Path) -> PathBuf {
    raiz.join(".lumen").join("tareas")
}

/// Las tareas del proyecto: las propias primero, luego las detectadas.
pub fn del_proyecto(raiz: &Path) -> Vec<Tarea> {
    let mut v: Vec<Tarea> = std::fs::read_to_string(ruta_propias(raiz))
        .map(|t| guardadas::leer_texto(&t))
        .unwrap_or_default()
        .into_iter()
        .map(|g| Tarea { nombre: g.nombre, orden: g.orden, grupo: "Propias".into() })
        .collect();
    v.extend(detectar(raiz, &|p, a| hay(p, a)));
    v
}

/// Lo que se puede hacer según los archivos que hay. `hay` dice si un
/// programa responde (se pasa aparte para poder probarlo).
pub fn detectar(raiz: &Path, hay: &dyn Fn(&str, &[&str]) -> bool) -> Vec<Tarea> {
    let mut v = Vec::new();
    if raiz.join("Cargo.toml").is_file() {
        v.push(t("Compilar", "cargo build", "Cargo"));
        v.push(t("Comprobar (rápido, sin compilar del todo)", "cargo check", "Cargo"));
        v.push(t("Probar", "cargo test", "Cargo"));
        v.push(t("Ejecutar", "cargo run", "Cargo"));
        v.push(t("Compilar optimizado", "cargo build --release", "Cargo"));
        if hay("cargo", &["clippy", "--version"]) {
            v.push(t("Revisar con clippy", "cargo clippy", "Cargo"));
        }
    }
    let python = raiz.join("pyproject.toml").is_file()
        || raiz.join("setup.py").is_file()
        || raiz.join("tests").is_dir() && tiene_py(&raiz.join("tests"));
    // Con entorno virtual (.venv), su Python.
    let py = if raiz.join(".venv/bin/python").exists() { ".venv/bin/python" } else { "python3" };
    let py_real = if py == "python3" { py.to_string() } else { raiz.join(py).to_string_lossy().into_owned() };
    if python {
        if hay(&py_real, &["-c", "import pytest"]) {
            v.push(t("Probar", &format!("{py} -m pytest"), "Python"));
            v.push(t("Probar hasta el primer fallo", &format!("{py} -m pytest -x"), "Python"));
        } else {
            let carpeta = if raiz.join("tests").is_dir() { "tests" } else { "." };
            v.push(t("Probar", &format!("{py} -m unittest discover -s {carpeta} -v"), "Python"));
        }
    }
    for nombre in ["main.py", "app.py", "__main__.py"] {
        if raiz.join(nombre).is_file() {
            v.push(t(&format!("Ejecutar {nombre}"), &format!("{py} {nombre}"), "Python"));
        }
    }
    if let Ok(texto) = std::fs::read_to_string(raiz.join("Makefile")) {
        for objetivo in objetivos_make(&texto) {
            v.push(t(&format!("make {objetivo}"), &format!("make {objetivo}"), "Make"));
        }
    }
    if let Ok(texto) = std::fs::read_to_string(raiz.join("package.json"))
        && let Ok(j) = serde_json::from_str::<serde_json::Value>(&texto)
        && let Some(scripts) = j["scripts"].as_object()
    {
        for nombre in scripts.keys() {
            v.push(t(&format!("npm run {nombre}"), &format!("npm run {nombre}"), "npm"));
        }
    }
    v
}

fn tiene_py(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|l| l.flatten().any(|e| e.file_name().to_string_lossy().ends_with(".py")))
}

/// Los objetivos de un Makefile (sin los especiales ni los de variables).
fn objetivos_make(texto: &str) -> Vec<String> {
    let mut v = Vec::new();
    for l in texto.lines() {
        if l.starts_with(['\t', ' ', '.', '#']) {
            continue;
        }
        let Some((objetivo, resto)) = l.split_once(':') else { continue };
        // «A := b» es una variable, no un objetivo.
        if resto.starts_with('=') || objetivo.contains(['$', '%', '=']) {
            continue;
        }
        for o in objetivo.split_whitespace() {
            if !v.iter().any(|x| x == o) {
                v.push(o.to_string());
            }
        }
    }
    v.truncate(20);
    v
}

/// Lo que va de muestra en `.lumen/tareas` al crearlo.
pub const MUESTRA: &str = "\
# Tareas propias de este proyecto para Código de Lumen (Ctrl+Mayús+B).
# Cada una: [nombre] y debajo la orden (puede ocupar varias líneas).
# Huecos para rellenar al usarla: {{nombre}} o {{nombre:valor de siempre}}.
# Se ejecutan en la terminal de abajo, en la carpeta del proyecto.

[Probar una sola prueba]
cargo test {{nombre de la prueba}} -- --nocapture
";

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn detectar_por_archivos() {
        let d = std::env::temp_dir().join(format!("lumen-tareas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("tests")).unwrap();
        std::fs::write(d.join("Cargo.toml"), "").unwrap();
        std::fs::write(d.join("tests/test_x.py"), "").unwrap();
        std::fs::write(d.join("Makefile"), "CC := gcc\n.PHONY: all\nall: prog\n\t$(CC) x\ninstall:\n\tcp\n%.o: %.c\n").unwrap();
        std::fs::write(d.join("package.json"), r#"{"scripts": {"dev": "vite"}}"#).unwrap();
        let nada = |_: &str, _: &[&str]| false;
        let v = detectar(&d, &nada);
        let ordenes: Vec<&str> = v.iter().map(|t| t.orden.as_str()).collect();
        assert!(ordenes.contains(&"cargo build") && ordenes.contains(&"cargo test"));
        assert!(!ordenes.contains(&"cargo clippy"));
        assert!(ordenes.contains(&"python3 -m unittest discover -s tests -v"));
        assert!(ordenes.contains(&"make all") && ordenes.contains(&"make install"));
        assert!(!ordenes.iter().any(|o| o.contains("CC") || o.contains('%')));
        assert!(ordenes.contains(&"npm run dev"));
        // Con pytest y clippy.
        let todo = |_: &str, _: &[&str]| true;
        let v = detectar(&d, &todo);
        assert!(v.iter().any(|t| t.orden == "python3 -m pytest"));
        assert!(v.iter().any(|t| t.orden == "cargo clippy"));
        // Las propias van primero.
        std::fs::create_dir_all(d.join(".lumen")).unwrap();
        std::fs::write(ruta_propias(&d), MUESTRA).unwrap();
        let v = del_proyecto(&d);
        assert_eq!(v[0].grupo, "Propias");
        assert_eq!(v[0].orden, "cargo test {{nombre de la prueba}} -- --nocapture");
        // Con .venv, su Python.
        std::fs::create_dir_all(d.join(".venv/bin")).unwrap();
        std::fs::write(d.join(".venv/bin/python"), "").unwrap();
        std::fs::write(d.join("main.py"), "").unwrap();
        let v = detectar(&d, &nada);
        assert!(v.iter().any(|t| t.orden == ".venv/bin/python main.py"));
        assert!(v.iter().any(|t| t.orden == ".venv/bin/python -m unittest discover -s tests -v"));
        let _ = std::fs::remove_dir_all(&d);
    }
}
