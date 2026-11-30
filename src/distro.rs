//! Qué distribución hay debajo (por /etc/os-release), para los textos y las
//! órdenes que cambian entre CachyOS/Arch y Fedora.

use std::sync::OnceLock;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Distro {
    Arch,
    Fedora,
    Otra,
}

fn leer(texto: &str) -> Distro {
    let mut id = String::new();
    let mut like = String::new();
    for l in texto.lines() {
        if let Some((k, v)) = l.split_once('=') {
            let v = v.trim().trim_matches('"').to_lowercase();
            match k.trim() {
                "ID" => id = v,
                "ID_LIKE" => like = v,
                _ => {}
            }
        }
    }
    let es = |n: &str| id == n || like.split_whitespace().any(|x| x == n);
    if es("fedora") {
        Distro::Fedora
    } else if es("arch") {
        Distro::Arch
    } else {
        Distro::Otra
    }
}

pub fn actual() -> Distro {
    static D: OnceLock<Distro> = OnceLock::new();
    *D.get_or_init(|| {
        let t = std::fs::read_to_string("/etc/os-release")
            .or_else(|_| std::fs::read_to_string("/usr/lib/os-release"))
            .unwrap_or_default();
        leer(&t)
    })
}

pub fn es_fedora() -> bool {
    actual() == Distro::Fedora
}

/// Orden para instalar un paquete del sistema.
pub fn instalar(paquete: &str) -> String {
    match actual() {
        Distro::Fedora => format!("sudo dnf install {paquete}"),
        Distro::Arch => format!("sudo pacman -S {paquete}"),
        Distro::Otra => format!("instala el paquete {paquete}"),
    }
}

/// Orden para actualizar todo el sistema.
pub fn actualizar() -> &'static str {
    match actual() {
        Distro::Fedora => "sudo dnf upgrade --refresh",
        Distro::Arch => "sudo pacman -Syu",
        Distro::Otra => "actualiza el sistema con su gestor de paquetes",
    }
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn detecta() {
        assert_eq!(leer("NAME=\"Fedora Linux\"\nID=fedora\n"), Distro::Fedora);
        assert_eq!(leer("ID=cachyos\nID_LIKE=arch\n"), Distro::Arch);
        assert_eq!(leer("ID=\"nobara\"\nID_LIKE=\"rhel centos fedora\"\n"), Distro::Fedora);
        assert_eq!(leer("ID=debian\n"), Distro::Otra);
    }
}
