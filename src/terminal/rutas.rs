//! Carpetas que aparecen en una orden (o en una salida de una sola línea,
//! como la de `pwd`), para ofrecer «Abrir en Archivos» en la cabecera del
//! bloque y en su menú. Solo se ofrecen las que existen; si la ruta es un
//! archivo, se ofrece la carpeta que lo contiene.

use std::path::{Component, Path, PathBuf};

/// Como mucho se ofrecen estas (un `rm *.log` expandido traería cientos).
const MAXIMO: usize = 4;

/// Programas a los que se les suele dar una carpeta o un archivo por su
/// nombre a secas (`cd Proyectos`, `ls fotos`). En los demás solo cuenta lo
/// que se ve que es una ruta (`./x`, `~/x`, `/x`, `..`): así `cargo build` no
/// ofrece la carpeta `build` ni `git log` una carpeta `log`.
const CON_RUTAS: &[&str] = &[
    "cd", "pushd", "ls", "ll", "la", "l", "tree", "du", "df", "find", "fd", "mkdir", "cp", "mv", "ln", "touch",
    "cat", "bat", "less", "more", "head", "tail", "wc", "file", "stat", "realpath", "readlink", "nano", "vim",
    "nvim", "vi", "chmod", "chown", "tar", "bsdtar", "unzip", "zip", "7z", "rsync", "xdg-open", "lumen", "code",
    "git", "make", "cmake", "meson", "python3", "python", "bash", "sh", "fish", "source", ".",
];

/// Lo que va delante del programa de verdad (`sudo ls x`, `time cp a b`).
const ENVOLTORIOS: &[&str] = &["sudo", "doas", "time", "nice", "nohup", "env", "command", "builtin", "exec"];

#[derive(Debug, PartialEq)]
enum Trozo {
    /// Una palabra ya sin comillas. `false` si lleva algo que el shell
    /// cambiaría y no sabemos cómo (`$VAR`, `$(…)`, comodines): no se usa.
    Palabra(String, bool),
    /// `|`, `&&`, `;`, `>`…: lo que sigue es otra orden (o el destino de `>`).
    Operador,
}

/// Parte la orden como lo haría el shell: comillas, `\`, `~` y `$HOME` al
/// principio, operadores aparte y un `#` suelto empieza un comentario.
fn trozos(orden: &str) -> Vec<Trozo> {
    let casa = std::env::var("HOME").unwrap_or_default();
    let mut v = Vec::new();
    let mut actual = String::new();
    let mut hay = false;
    let mut literal = true;
    let mut cs = orden.chars().peekable();
    fn cerrar(v: &mut Vec<Trozo>, actual: &mut String, hay: &mut bool, literal: &mut bool) {
        if *hay {
            v.push(Trozo::Palabra(std::mem::take(actual), *literal));
        }
        actual.clear();
        *hay = false;
        *literal = true;
    }
    // ¿Sigue un final de palabra? (para `~` y `$HOME` sueltos o con `/`)
    let fin_de_palabra = |c: Option<&char>| c.is_none_or(|c| c.is_whitespace() || "/|&;<>()".contains(*c));
    while let Some(c) = cs.next() {
        match c {
            c if c.is_whitespace() => cerrar(&mut v, &mut actual, &mut hay, &mut literal),
            '\'' => {
                hay = true;
                for d in cs.by_ref() {
                    if d == '\'' {
                        break;
                    }
                    actual.push(d);
                }
            }
            '"' => {
                hay = true;
                while let Some(d) = cs.next() {
                    match d {
                        '"' => break,
                        '\\' => {
                            if let Some(e) = cs.next() {
                                if !matches!(e, '"' | '\\' | '$' | '`') {
                                    actual.push('\\');
                                }
                                actual.push(e);
                            }
                        }
                        '$' | '`' => {
                            literal = false;
                            actual.push(d);
                        }
                        _ => actual.push(d),
                    }
                }
            }
            '\\' => {
                hay = true;
                if let Some(d) = cs.next()
                    && d != '\n'
                {
                    actual.push(d);
                }
            }
            '|' | '&' | ';' | '<' | '>' | '(' | ')' => {
                cerrar(&mut v, &mut actual, &mut hay, &mut literal);
                while cs.next_if(|d| "|&;<>".contains(*d)).is_some() {}
                v.push(Trozo::Operador);
            }
            '#' if !hay => break,
            '~' if !hay && fin_de_palabra(cs.peek()) && !casa.is_empty() => {
                hay = true;
                actual.push_str(&casa);
            }
            '$' if !hay && !casa.is_empty() => {
                let resto: String = cs.clone().take(6).collect();
                let largo = if resto.starts_with("{HOME}") {
                    6
                } else if resto.starts_with("HOME") {
                    4
                } else {
                    0
                };
                let mut tras = cs.clone().skip(largo);
                if largo > 0 && fin_de_palabra(tras.next().as_ref()) {
                    for _ in 0..largo {
                        cs.next();
                    }
                    actual.push_str(&casa);
                } else {
                    literal = false;
                    actual.push('$');
                }
                hay = true;
            }
            '$' | '`' | '*' | '?' | '[' | '{' => {
                hay = true;
                literal = false;
                actual.push(c);
            }
            _ => {
                hay = true;
                actual.push(c);
            }
        }
    }
    cerrar(&mut v, &mut actual, &mut hay, &mut literal);
    v
}

/// Quita `.` y `..` sin mirar el disco (como hace `cd`).
fn normalizar(r: &Path) -> PathBuf {
    let mut n = PathBuf::new();
    for c in r.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if n.parent().is_some() {
                    n.pop();
                }
            }
            otro => n.push(otro),
        }
    }
    n
}

/// ¿Se ve que es una ruta, aunque el programa no sea de los de `CON_RUTAS`?
fn parece_ruta(p: &str) -> bool {
    p.contains('/') || p == "." || p == ".."
}

/// La carpeta que se ofrecería para esa ruta (ella misma, o la que contiene el archivo).
fn carpeta_de(r: PathBuf, solo_carpetas: bool) -> Option<PathBuf> {
    if r.is_dir() {
        Some(r)
    } else if !solo_carpetas && r.exists() {
        r.parent().map(Path::to_path_buf)
    } else {
        None
    }
}

/// Las carpetas que menciona `orden`, escrita en `carpeta`.
pub fn de_orden(orden: &str, carpeta: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = Vec::new();
    // El programa de la orden actual (`None`: aún no ha salido).
    let mut programa: Option<String> = None;
    for t in trozos(orden) {
        let (p, literal) = match t {
            Trozo::Operador => {
                programa = None;
                continue;
            }
            Trozo::Palabra(p, l) => (p, l),
        };
        let es_programa = programa.is_none();
        if es_programa {
            // `VAR=valor orden`, `sudo orden` y las opciones de `sudo`/`env`:
            // el programa viene después.
            let asignacion = p
                .split_once('=')
                .is_some_and(|(n, _)| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'));
            if asignacion || ENVOLTORIOS.contains(&p.as_str()) || p.starts_with('-') {
                continue;
            }
            programa = Some(p.rsplit('/').next().unwrap_or(&p).to_string());
        }
        if !literal || p.is_empty() {
            continue;
        }
        // `--opcion=/ruta`: lo de después del igual; las demás opciones, no.
        let p = if p.starts_with('-') {
            match p.split_once('=') {
                Some((_, r)) if parece_ruta(r) => r.to_string(),
                _ => continue,
            }
        } else {
            p
        };
        let vale = if es_programa {
            // El programa solo si es una carpeta escrita tal cual (`~/Proyectos`).
            parece_ruta(&p)
        } else {
            parece_ruta(&p) || programa.as_deref().is_some_and(|g| CON_RUTAS.contains(&g))
        };
        if !vale {
            continue;
        }
        let r = Path::new(&p);
        let r = normalizar(&if r.is_absolute() { r.to_path_buf() } else { carpeta.join(r) });
        if let Some(c) = carpeta_de(r, es_programa)
            && !v.contains(&c)
        {
            v.push(c);
            if v.len() >= MAXIMO {
                break;
            }
        }
    }
    v
}

/// Una salida que es solo una ruta absoluta (`pwd`, `realpath x`, `mktemp -d`).
pub fn de_salida(salida: &str) -> Option<PathBuf> {
    let linea = salida.trim();
    if !linea.starts_with('/') || linea.contains('\n') {
        return None;
    }
    carpeta_de(normalizar(Path::new(linea)), false)
}

#[cfg(test)]
mod pruebas {
    use super::*;

    /// Una carpeta de prueba con `sub/` y `sub/nota.txt`.
    fn sitio() -> PathBuf {
        let d = std::env::temp_dir().join(format!("lumen-rutas-{}", std::process::id()));
        std::fs::create_dir_all(d.join("sub")).unwrap();
        std::fs::create_dir_all(d.join("con espacio")).unwrap();
        std::fs::create_dir_all(d.join("build")).unwrap();
        std::fs::write(d.join("sub/nota.txt"), "x").unwrap();
        d
    }

    #[test]
    fn parte_como_el_shell() {
        let t = trozos(r#"cp 'a b' "c \"d\"" e\ f | grep -v x && ls $(pwd) *.rs # nada"#);
        assert_eq!(
            t,
            vec![
                Trozo::Palabra("cp".into(), true),
                Trozo::Palabra("a b".into(), true),
                Trozo::Palabra("c \"d\"".into(), true),
                Trozo::Palabra("e f".into(), true),
                Trozo::Operador,
                Trozo::Palabra("grep".into(), true),
                Trozo::Palabra("-v".into(), true),
                Trozo::Palabra("x".into(), true),
                Trozo::Operador,
                Trozo::Palabra("ls".into(), true),
                Trozo::Palabra("$".into(), false),
                Trozo::Operador,
                Trozo::Palabra("pwd".into(), true),
                Trozo::Operador,
                Trozo::Palabra("*.rs".into(), false),
            ]
        );
    }

    #[test]
    fn la_casa_con_tilde_y_home() {
        let casa = std::env::var("HOME").unwrap();
        for orden in ["cd ~", "cd ~/", "cd $HOME", "cd ${HOME}/", "cd \"$HOME\""] {
            let r = de_orden(orden, Path::new("/"));
            if orden.contains('"') {
                // Entre comillas dobles `$HOME` lo cambia el shell: no lo adivinamos.
                assert!(r.is_empty(), "{orden}");
            } else {
                assert_eq!(r, vec![PathBuf::from(&casa)], "{orden}");
            }
        }
        // `~usuario` no es la casa.
        assert!(de_orden("ls ~root2", Path::new("/")).is_empty());
    }

    #[test]
    fn carpetas_y_archivos_de_la_orden() {
        let d = sitio();
        let sub = d.join("sub");
        assert_eq!(de_orden("cd sub", &d), vec![sub.clone()]);
        assert_eq!(de_orden("cd ..", &sub), vec![d.clone()]);
        assert_eq!(de_orden("cat sub/nota.txt", &d), vec![sub.clone()]);
        assert_eq!(de_orden("ls 'con espacio'", &d), vec![d.join("con espacio")]);
        assert_eq!(de_orden(&format!("{}", sub.display()), &d), vec![sub.clone()], "una carpeta escrita sola");
        assert_eq!(de_orden(&format!("cp ./sub/nota.txt {}", d.display()), &d), vec![sub.clone(), d.clone()]);
        assert_eq!(de_orden("sudo ls sub", &d), vec![sub.clone()]);
        assert_eq!(de_orden("rsync -a --exclude=x ./sub/ /nada/de/nada", &d), vec![sub.clone()]);
        assert_eq!(de_orden("make --directory=./sub", &d), vec![sub.clone()]);
    }

    #[test]
    fn lo_que_no_se_ofrece() {
        let d = sitio();
        // Un nombre a secas para un programa cualquiera: `cargo build` no es la carpeta build.
        assert!(de_orden("cargo build", &d).is_empty());
        assert_eq!(de_orden("cargo build ./build", &d), vec![d.join("build")]);
        // Lo que no existe, variables, comodines y opciones.
        assert!(de_orden("cd no-existe", &d).is_empty());
        assert!(de_orden("ls $CARPETA", &d).is_empty());
        assert!(de_orden("ls s*b", &d).is_empty());
        assert!(de_orden("cd -", &d).is_empty());
        assert!(de_orden("echo hola # cd sub", &d).is_empty());
        // Un archivo como programa (`./script.sh`) no ofrece su carpeta.
        assert!(de_orden("./sub/nota.txt", &d).is_empty());
    }

    #[test]
    fn salidas_de_una_ruta() {
        let d = sitio();
        assert_eq!(de_salida(&format!("{}\n", d.join("sub").display())), Some(d.join("sub")));
        assert_eq!(de_salida(&d.join("sub/nota.txt").display().to_string()), Some(d.join("sub")));
        assert_eq!(de_salida("hola"), None);
        assert_eq!(de_salida("/no/existe"), None);
        assert_eq!(de_salida(&format!("{0}\n{0}", d.display())), None);
    }
}
