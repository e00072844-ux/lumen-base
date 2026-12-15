//! Integración con el shell: un guion que avisa a la terminal de dónde
//! empieza el prompt, la orden y su salida, y con qué código acaba
//! (OSC 133). La terminal lo escribe en `~/.config/lumen/shell/` y lo carga
//! al arrancar el shell; no hace falta tocar `~/.bashrc`.

use std::path::PathBuf;

const BASH: &str = r#"# Integración de la terminal nueva de Lumen con bash.
# La escribe y la carga «lumen terminal» (bash --rcfile); no hace falta
# tocar ~/.bashrc. Si se borra, se vuelve a escribir.
#
# Avisa a la terminal (OSC 133) de dónde empieza el prompt (A), dónde acaba
# (B), cuándo empieza la salida de una orden (C) y con qué código termina
# (D). Además guarda cada orden en el historial al momento (history -a).

# Primero, lo de siempre. Las terminales de Código de Lumen (LUMEN_SIN_FASTFETCH)
# no saludan con fastfetch: se tapa mientras se lee ~/.bashrc y luego se
# destapa (a mano sigue funcionando).
if [ -n "$LUMEN_SIN_FASTFETCH" ]; then
    fastfetch() { :; }
fi
if [ -f ~/.bashrc ]; then
    . ~/.bashrc
fi
if [ -n "$LUMEN_SIN_FASTFETCH" ]; then
    unset -f fastfetch
    unset LUMEN_SIN_FASTFETCH
fi

if [ -z "$__lumen_integrado" ]; then
    __lumen_integrado=1
    __lumen_hay_orden=

    __lumen_antes() {
        local codigo=$?
        if [ -n "$__lumen_hay_orden" ]; then
            printf '\033]133;D;%s\007' "$codigo"
            __lumen_hay_orden=
        fi
        history -a
        return $codigo
    }

    __lumen_despues() {
        local codigo=$?
        printf '\033]133;A\007'
        # El final del prompt, aunque algo cambie PS1 por el camino.
        case "$PS1" in
            *'133;B'*) ;;
            *) PS1="$PS1"'\[\033]133;B\007\]' ;;
        esac
        return $codigo
    }

    # PS0 se escribe al pulsar Intro, justo antes de ejecutar la orden. El
    # subíndice apunta en este mismo shell que hay una orden en marcha.
    PS0='${__lumen_nada[__lumen_hay_orden=1]}\033]133;C\007'"$PS0"

    if [[ "$(declare -p PROMPT_COMMAND 2>/dev/null)" == "declare -a"* ]]; then
        PROMPT_COMMAND=(__lumen_antes "${PROMPT_COMMAND[@]}" __lumen_despues)
    else
        PROMPT_COMMAND=(__lumen_antes ${PROMPT_COMMAND:+"$PROMPT_COMMAND"} __lumen_despues)
    fi
fi
"#;

const FISH: &str = r#"# Integración de la terminal nueva de Lumen con fish.
# La escribe y la carga «lumen terminal-nueva» (fish --init-command).
# Avisa a la terminal (OSC 133) de dónde empieza el prompt, la orden y su
# salida, y con qué código termina. Desde fish 4 lo hace fish solo: entonces
# este guion no añade nada.

if not set -q __lumen_integrado; and test (string split . -- $version)[1] -lt 4
    set -g __lumen_integrado 1

    function __lumen_prompt --on-event fish_prompt
        printf '\e]133;A\a'
    end

    function __lumen_preexec --on-event fish_preexec
        printf '\e]133;C\a'
    end

    function __lumen_postexec --on-event fish_postexec
        printf '\e]133;D;%s\a' $status
    end

    # El final del prompt: detrás del prompt de siempre.
    if functions -q fish_prompt
        functions -c fish_prompt __lumen_prompt_original
        function fish_prompt
            __lumen_prompt_original
            printf '\e]133;B\a'
        end
    end
end
"#;

/// Lo que Código de Lumen pone a sus terminales: sin el saludo de fastfetch.
pub const SIN_FASTFETCH: (&str, &str) = ("LUMEN_SIN_FASTFETCH", "1");

fn carpeta() -> PathBuf {
    let config = std::env::var("XDG_CONFIG_HOME")
        .unwrap_or_else(|_| format!("{}/.config", std::env::var("HOME").unwrap_or_default()));
    PathBuf::from(config).join("lumen/shell")
}

/// Escribe el guion si no está o si cambió; devuelve su ruta.
fn escribir(nombre: &str, contenido: &str) -> Option<PathBuf> {
    let dir = carpeta();
    let ruta = dir.join(nombre);
    if std::fs::read_to_string(&ruta).ok().as_deref() != Some(contenido) {
        std::fs::create_dir_all(&dir).ok()?;
        std::fs::write(&ruta, contenido).ok()?;
    }
    Some(ruta)
}

/// La orden para arrancar `shell` con la integración, si se sabe hacer.
pub fn orden(shell: &str) -> Vec<String> {
    let nombre = shell.rsplit('/').next().unwrap_or(shell);
    let integrada = match nombre {
        "bash" => escribir("lumen.bash", BASH)
            .map(|r| vec![shell.to_string(), "--rcfile".into(), r.to_string_lossy().into_owned()]),
        "fish" => escribir("lumen.fish", FISH).map(|r| {
            let cita = format!("'{}'", r.to_string_lossy().replace('\'', "\\'"));
            vec![shell.to_string(), "--init-command".into(), format!("source {cita}")]
        }),
        _ => None,
    };
    integrada.unwrap_or_else(|| vec![shell.to_string()])
}

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn otros_shells_van_tal_cual() {
        assert_eq!(orden("/bin/zsh"), vec!["/bin/zsh"]);
    }

    /// El guion de bash, en un bash de verdad: manda A, B, C y D con el código.
    #[test]
    fn el_guion_de_bash_marca_las_ordenes() {
        let dir = std::env::temp_dir().join(format!("lumen-integracion-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let guion = dir.join("lumen.bash");
        std::fs::write(&guion, BASH).unwrap();
        // HOME aparte: ni el ~/.bashrc ni el historial de verdad.
        let salida = std::process::Command::new("bash")
            .args(["--rcfile", guion.to_str().unwrap(), "-i"])
            .env("HOME", &dir)
            .env("HISTFILE", dir.join("historial"))
            .env("PS1", "$ ")
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .and_then(|mut h| {
                use std::io::Write;
                h.stdin.take().unwrap().write_all(b"true\nfalse\nexit\n")?;
                h.wait_with_output()
            })
            .unwrap();
        let todo = String::from_utf8_lossy(&salida.stdout).into_owned() + &String::from_utf8_lossy(&salida.stderr);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(todo.contains("\x1b]133;A\x07"), "{todo:?}");
        assert!(todo.contains("\x1b]133;B\x07"), "{todo:?}");
        assert!(todo.contains("\x1b]133;C\x07"), "{todo:?}");
        assert!(todo.contains("\x1b]133;D;0\x07"), "{todo:?}");
        assert!(todo.contains("\x1b]133;D;1\x07"), "{todo:?}");
    }

    /// Con LUMEN_SIN_FASTFETCH (terminales de Código de Lumen), ~/.bashrc no lanza
    /// fastfetch; sin ella, sí; y a mano sigue funcionando.
    #[test]
    fn sin_fastfetch_en_biacodigo() {
        let dir = std::env::temp_dir().join(format!("lumen-fastfetch-{}", std::process::id()));
        let bin = dir.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        let guion = dir.join("lumen.bash");
        std::fs::write(&guion, BASH).unwrap();
        let falso = bin.join("fastfetch");
        std::fs::write(&falso, "#!/bin/sh\necho SALUDO-FASTFETCH\n").unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&falso, std::fs::Permissions::from_mode(0o755)).unwrap();
        // Como ~/.bashrc.d/fastfetch.sh, pero sin pedir una terminal de verdad.
        std::fs::write(dir.join(".bashrc"), "[[ $- == *i* ]] && command -v fastfetch >/dev/null && fastfetch\n").unwrap();
        let correr = |sin: bool, entrada: &[u8]| {
            let mut c = std::process::Command::new("bash");
            c.args(["--rcfile", guion.to_str().unwrap(), "-i"])
                .env("HOME", &dir)
                .env("HISTFILE", dir.join("historial"))
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env_remove("LUMEN_SIN_FASTFETCH")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            if sin {
                c.env(SIN_FASTFETCH.0, SIN_FASTFETCH.1);
            }
            let s = c
                .spawn()
                .and_then(|mut h| {
                    use std::io::Write;
                    h.stdin.take().unwrap().write_all(entrada)?;
                    h.wait_with_output()
                })
                .unwrap();
            String::from_utf8_lossy(&s.stdout).into_owned() + &String::from_utf8_lossy(&s.stderr)
        };
        let normal = correr(false, b"exit\n");
        let biacodigo = correr(true, b"exit\n");
        let a_mano = correr(true, b"fastfetch\necho \"var:$LUMEN_SIN_FASTFETCH:\"\nexit\n");
        let _ = std::fs::remove_dir_all(&dir);
        assert!(normal.contains("SALUDO-FASTFETCH"), "{normal}");
        assert!(!biacodigo.contains("SALUDO-FASTFETCH"), "{biacodigo}");
        assert_eq!(a_mano.matches("SALUDO-FASTFETCH").count(), 1, "{a_mano}");
        assert!(a_mano.contains("var::"), "la variable no pasa a lo que se lance: {a_mano}");
    }
}
