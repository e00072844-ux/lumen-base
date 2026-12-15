//! Recetas: scripts pequeños de bash o Python para automatizar cosas, con
//! nombre, descripción y huecos que se rellenan al usarlos.
//!
//! Viven en `~/.config/lumen/recetas/` (para todo) y en `.lumen/recetas/` de
//! cada proyecto. Son scripts normales que funcionan solos; lo de Lumen va en
//! los comentarios de arriba:
//!
//! ```text
//! #!/usr/bin/env bash
//! # receta: Renombrar fotos por fecha
//! # descripción: Pone delante de cada foto la fecha en que se hizo
//! # hueco: CARPETA | Carpeta con las fotos | .
//! # hueco: PROBAR | ¿Solo enseñar lo que haría? (sí/no) | sí
//! ```
//!
//! Cada hueco es una variable de entorno (`$CARPETA` en bash,
//! `os.environ.get("CARPETA")` en Python): así el script se puede ejecutar a
//! mano sin Lumen. Al usarla desde Código de Lumen o la terminal se piden los
//! huecos y se ejecuta `CARPETA='…' bash receta.sh` a la vista, en la terminal.

use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Lenguaje {
    Bash,
    Python,
}

impl Lenguaje {
    pub fn extension(self) -> &'static str {
        match self {
            Lenguaje::Bash => "sh",
            Lenguaje::Python => "py",
        }
    }

    pub fn programa(self) -> &'static str {
        match self {
            Lenguaje::Bash => "bash",
            Lenguaje::Python => "python3",
        }
    }

    /// «bash», «sh», «python», «py»… (para lo que escribe el usuario).
    pub fn de_texto(t: &str) -> Option<Lenguaje> {
        match t.trim().to_lowercase().as_str() {
            "bash" | "sh" | "shell" => Some(Lenguaje::Bash),
            "python" | "python3" | "py" => Some(Lenguaje::Python),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Hueco {
    /// La variable de entorno (CARPETA).
    pub var: String,
    /// Lo que se pregunta («Carpeta con las fotos»).
    pub pregunta: String,
    pub defecto: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Receta {
    pub nombre: String,
    pub descripcion: String,
    pub ruta: PathBuf,
    pub lenguaje: Lenguaje,
    pub huecos: Vec<Hueco>,
    /// Del proyecto (`.lumen/recetas`) o de todos.
    pub de_proyecto: bool,
}

/// `~/.config/lumen/recetas`.
pub fn carpeta_global() -> PathBuf {
    let config = std::env::var("XDG_CONFIG_HOME")
        .ok()
        .filter(|c| !c.is_empty())
        .unwrap_or_else(|| format!("{}/.config", std::env::var("HOME").unwrap_or_default()));
    PathBuf::from(config).join("lumen/recetas")
}

pub fn carpeta_proyecto(raiz: &Path) -> PathBuf {
    raiz.join(".lumen").join("recetas")
}

/// La carpeta de recetas del proyecto que contiene `dir` (buscando hacia
/// arriba), para la terminal, que no sabe de proyectos.
pub fn carpeta_proyecto_de(dir: &Path) -> Option<PathBuf> {
    let home = std::env::var("HOME").map(PathBuf::from).ok();
    for d in dir.ancestors() {
        // La de casa es la global (si XDG_CONFIG_HOME no se ha movido), no de un proyecto.
        if home.as_deref() == Some(d) {
            break;
        }
        let c = carpeta_proyecto(d);
        if c.is_dir() {
            return Some(c);
        }
    }
    None
}

/// ¿Es una ruta de una carpeta de recetas?
pub fn es_de_recetas(ruta: &Path) -> bool {
    let Some(dir) = ruta.parent() else { return false };
    dir == carpeta_global() || dir.ends_with(".lumen/recetas")
}

fn lenguaje_de(ruta: &Path, texto: &str) -> Option<Lenguaje> {
    match ruta.extension().and_then(|e| e.to_str()).unwrap_or("") {
        "sh" | "bash" => return Some(Lenguaje::Bash),
        "py" => return Some(Lenguaje::Python),
        "" => {}
        _ => return None,
    }
    let primera = texto.lines().next().unwrap_or("");
    if !primera.starts_with("#!") {
        return None;
    }
    if primera.contains("python") {
        Some(Lenguaje::Python)
    } else if primera.contains("sh") {
        Some(Lenguaje::Bash)
    } else {
        None
    }
}

/// «renombrar-fotos_por fecha» → «Renombrar fotos por fecha».
fn nombre_de_archivo(ruta: &Path) -> String {
    let base = ruta.file_stem().map(|s| s.to_string_lossy().replace(['-', '_'], " ")).unwrap_or_default();
    let mut c = base.trim().chars();
    match c.next() {
        Some(p) => p.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Lee la cabecera de una receta. `None` si no es bash ni Python.
pub fn leer(ruta: &Path, texto: &str, de_proyecto: bool) -> Option<Receta> {
    let lenguaje = lenguaje_de(ruta, texto)?;
    let mut r = Receta {
        nombre: String::new(),
        descripcion: String::new(),
        ruta: ruta.to_path_buf(),
        lenguaje,
        huecos: Vec::new(),
        de_proyecto,
    };
    for linea in texto.lines() {
        let t = linea.trim();
        if t.is_empty() || t.starts_with("#!") {
            continue;
        }
        // La cabecera acaba en la primera línea que no es comentario
        // (en Python, también vale un comentario dentro de la docstring: no).
        let Some(c) = t.strip_prefix('#') else { break };
        let c = c.trim();
        let Some((clave, valor)) = c.split_once(':') else { continue };
        let valor = valor.trim();
        match clave.trim().to_lowercase().as_str() {
            "receta" => r.nombre = valor.to_string(),
            "descripción" | "descripcion" => r.descripcion = valor.to_string(),
            // «hueco: VAR | pregunta | valor». El modelo pequeño a veces
            // pone otra palabra («# carpeta: CARPETA | …»): si el valor tiene
            // esa forma, con la variable en mayúsculas, también vale.
            clave => {
                let mut partes = valor.splitn(3, '|').map(str::trim);
                let var = partes.next().unwrap_or("");
                let forma = clave == "hueco" || valor.contains('|') && clave.chars().all(char::is_alphabetic) && var.chars().all(|c| !c.is_ascii_lowercase());
                if forma && es_variable(var) {
                    let pregunta = partes.next().filter(|p| !p.is_empty()).unwrap_or(var).to_string();
                    let defecto = partes.next().unwrap_or("").to_string();
                    if !r.huecos.iter().any(|h| h.var == var) {
                        r.huecos.push(Hueco { var: var.to_string(), pregunta, defecto });
                    }
                }
            }
        }
    }
    // Variables que el script lee y la cabecera no dice: también son huecos.
    for (var, defecto) in variables_leidas(texto, lenguaje) {
        if !r.huecos.iter().any(|h| h.var == var) {
            r.huecos.push(Hueco { pregunta: var.clone(), var, defecto });
        }
    }
    if r.nombre.is_empty() {
        r.nombre = nombre_de_archivo(ruta);
    } else if !r.nombre.contains(' ') && r.nombre.contains(['-', '_']) {
        // «convertir-png-a-jpg» → «Convertir png a jpg».
        r.nombre = nombre_de_archivo(Path::new(&r.nombre.clone()));
    }
    Some(r)
}

fn es_variable(var: &str) -> bool {
    !var.is_empty() && var.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') && !var.starts_with(|c: char| c.is_ascii_digit())
}

/// Las variables de entorno que lee el script con un valor por defecto:
/// `"${CARPETA:-.}"` en bash, `os.environ.get("CARPETA", ".")` en Python.
/// Solo las de mayúsculas (las de minúsculas suelen ser internas).
fn variables_leidas(texto: &str, l: Lenguaje) -> Vec<(String, String)> {
    let mut v: Vec<(String, String)> = Vec::new();
    let mut anadir = |var: &str, defecto: &str| {
        if es_variable(var) && var.chars().any(|c| c.is_ascii_uppercase()) && var.chars().all(|c| !c.is_ascii_lowercase()) && !v.iter().any(|(n, _)| n == var) {
            v.push((var.to_string(), defecto.to_string()));
        }
    };
    match l {
        Lenguaje::Bash => {
            let mut resto = texto;
            while let Some(i) = resto.find("${") {
                let dentro = &resto[i + 2..];
                let Some(f) = dentro.find('}') else { break };
                if let Some((var, defecto)) = dentro[..f].split_once(":-") {
                    anadir(var, defecto.trim_matches(['"', '\'']));
                }
                resto = &dentro[f..];
            }
        }
        Lenguaje::Python => {
            for marca in ["os.environ.get(", "os.getenv("] {
                let mut resto = texto;
                while let Some(i) = resto.find(marca) {
                    let dentro = &resto[i + marca.len()..];
                    let fin = dentro.find(')').unwrap_or(dentro.len());
                    let args: Vec<&str> = dentro[..fin].splitn(2, ',').map(|a| a.trim().trim_matches(['"', '\''])).collect();
                    // Solo con valor por defecto (sin él, suele ser del sistema: HOME…).
                    if let [var, defecto] = args[..] {
                        anadir(var, defecto);
                    }
                    resto = &dentro[fin..];
                }
            }
        }
    }
    v
}

fn de_carpeta(dir: &Path, de_proyecto: bool) -> Vec<Receta> {
    let Ok(lista) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut v: Vec<Receta> = lista
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && !p.file_name().is_some_and(|n| n.to_string_lossy().starts_with('.')))
        .filter_map(|p| {
            // Solo la cabecera: no hace falta leer scripts enteros.
            let texto = leer_principio(&p)?;
            leer(&p, &texto, de_proyecto)
        })
        .collect();
    v.sort_by_key(|r| r.nombre.to_lowercase());
    v
}

fn leer_principio(ruta: &Path) -> Option<String> {
    use std::io::Read;
    let mut f = std::fs::File::open(ruta).ok()?;
    let mut buf = vec![0u8; 8192];
    let n = f.read(&mut buf).ok()?;
    buf.truncate(n);
    if buf.contains(&0) {
        return None;
    }
    Some(String::from_utf8_lossy(&buf).into_owned())
}

/// Las recetas: las del proyecto (si se da su carpeta) primero, luego las de
/// todos. La primera vez se crea la carpeta global con unos ejemplos.
pub fn todas(carpeta_proyecto: Option<&Path>) -> Vec<Receta> {
    let global = carpeta_global();
    if !global.exists() {
        crear_ejemplos(&global);
    }
    let mut v = carpeta_proyecto.map(|c| de_carpeta(c, true)).unwrap_or_default();
    v.extend(de_carpeta(&global, false));
    v
}

fn crear_ejemplos(dir: &Path) {
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    for (nombre, texto) in EJEMPLOS {
        let r = dir.join(nombre);
        if std::fs::write(&r, texto).is_ok() {
            hacer_ejecutable(&r);
        }
    }
}

pub fn hacer_ejecutable(ruta: &Path) {
    use std::os::unix::fs::PermissionsExt;
    if let Ok(m) = std::fs::metadata(ruta) {
        let mut p = m.permissions();
        p.set_mode(p.mode() | 0o111);
        let _ = std::fs::set_permissions(ruta, p);
    }
}

/// Una ruta para la terminal: con `~` y sin comillas si no hacen falta.
fn ruta_para_shell(ruta: &Path) -> String {
    let s = ruta.to_string_lossy();
    let segura = |t: &str| !t.is_empty() && t.chars().all(|c| c.is_alphanumeric() || "/._-+,@%=".contains(c));
    if let Ok(home) = std::env::var("HOME")
        && let Some(resto) = s.strip_prefix(&format!("{home}/"))
        && segura(resto)
    {
        return format!("~/{resto}");
    }
    if segura(&s) { s.into_owned() } else { crate::terminal::situacion::citar(&s) }
}

/// La orden que la ejecuta, con los huecos como variables:
/// `CARPETA='fotos' PROBAR='sí' bash ~/.config/lumen/recetas/fotos.sh`.
/// Los huecos vacíos se quedan con su valor de siempre.
pub fn orden(r: &Receta, valores: &[(String, String)]) -> String {
    let mut partes: Vec<String> = Vec::new();
    for h in &r.huecos {
        let valor = valores.iter().find(|(n, _)| n == &h.var).map(|(_, v)| v.as_str()).filter(|v| !v.is_empty()).unwrap_or(&h.defecto);
        partes.push(format!("{}={}", h.var, crate::terminal::situacion::citar(valor)));
    }
    partes.push(r.lenguaje.programa().to_string());
    partes.push(ruta_para_shell(&r.ruta));
    partes.join(" ")
}

/// «Renombrar las fotos por fecha» → «renombrar-las-fotos-por-fecha».
pub fn nombre_de_archivo_para(nombre: &str) -> String {
    let mut s = String::new();
    for c in nombre.to_lowercase().chars() {
        let c = match c {
            'á' | 'à' | 'ä' | 'â' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            c => c,
        };
        if c.is_ascii_alphanumeric() {
            s.push(c);
        } else if !s.is_empty() && !s.ends_with('-') {
            s.push('-');
        }
    }
    let s: String = s.trim_end_matches('-').chars().take(40).collect();
    let s = s.trim_end_matches('-').to_string();
    if s.is_empty() { "receta".into() } else { s }
}

/// Una ruta que no existe aún: `dir/base.ext`, `dir/base-2.ext`…
pub fn ruta_libre(dir: &Path, base: &str, ext: &str) -> PathBuf {
    let mut r = dir.join(format!("{base}.{ext}"));
    let mut n = 2;
    while r.exists() {
        r = dir.join(format!("{base}-{n}.{ext}"));
        n += 1;
    }
    r
}

/// Una receta vacía para empezar a mano.
pub fn plantilla(nombre: &str, descripcion: &str, l: Lenguaje) -> String {
    match l {
        Lenguaje::Bash => format!(
            "#!/usr/bin/env bash\n\
# receta: {nombre}\n\
# descripción: {descripcion}\n\
# hueco: CARPETA | ¿En qué carpeta? | .\n\
#\n\
# Cada «hueco» es una variable que Código de Lumen te pregunta al usarla\n\
# (formato: VARIABLE | pregunta | valor de siempre). También se puede\n\
# ejecutar a mano: CARPETA=fotos bash este-archivo.sh\n\
set -euo pipefail\n\
\n\
CARPETA=\"${{CARPETA:-.}}\"\n\
\n\
echo \"Trabajando en $CARPETA…\"\n\
ls -la -- \"$CARPETA\"\n"
        ),
        Lenguaje::Python => format!(
            "#!/usr/bin/env python3\n\
# receta: {nombre}\n\
# descripción: {descripcion}\n\
# hueco: CARPETA | ¿En qué carpeta? | .\n\
#\n\
# Cada «hueco» es una variable que Código de Lumen te pregunta al usarla\n\
# (formato: VARIABLE | pregunta | valor de siempre). También se puede\n\
# ejecutar a mano: CARPETA=fotos python3 este-archivo.py\n\
import os\n\
from pathlib import Path\n\
\n\
CARPETA = Path(os.environ.get(\"CARPETA\", \".\"))\n\
\n\
\n\
def main():\n\
    print(f\"Trabajando en {{CARPETA}}…\")\n\
    for archivo in sorted(CARPETA.iterdir()):\n\
        print(archivo.name)\n\
\n\
\n\
if __name__ == \"__main__\":\n\
    main()\n"
        ),
    }
}

const EJEMPLOS: &[(&str, &str)] = &[
    (
        "lineas-de-codigo.sh",
        "#!/usr/bin/env bash
# receta: Contar líneas de código
# descripción: Cuántas líneas hay de cada lenguaje en una carpeta (sin .git, target ni node_modules)
# hueco: CARPETA | ¿Qué carpeta? | .
set -euo pipefail

CARPETA=\"${CARPETA:-.}\"

find \"$CARPETA\" \\( -name .git -o -name target -o -name node_modules -o -name .venv -o -name __pycache__ \\) -prune -o -type f -print0 \\
  | while IFS= read -r -d '' f; do
      ext=\"${f##*.}\"
      [[ \"$f\" == */* && \"$ext\" != \"$f\" ]] || ext=\"(sin extensión)\"
      printf '%s\\t%s\\n' \"$ext\" \"$(wc -l < \"$f\")\"
    done \\
  | awk -F'\\t' '{ n[$1] += $2; a[$1]++ } END { for (e in n) printf \"%8d líneas  %5d %s  .%s\\n\", n[e], a[e], (a[e] == 1 ? \"archivo \" : \"archivos\"), e }' \\
  | sort -rn | head -20
",
    ),
    (
        "renombrar-por-fecha.sh",
        "#!/usr/bin/env bash
# receta: Renombrar archivos por fecha
# descripción: Pone delante de cada archivo su fecha de modificación (2026-11-23_foto.jpg)
# hueco: CARPETA | ¿Qué carpeta? | .
# hueco: PATRON | ¿Qué archivos? | *.jpg
# hueco: PROBAR | ¿Solo enseñar lo que haría? (sí/no) | sí
set -euo pipefail

CARPETA=\"${CARPETA:-.}\"
PATRON=\"${PATRON:-*.jpg}\"
PROBAR=\"${PROBAR:-sí}\"

shopt -s nullglob nocaseglob
cd -- \"$CARPETA\"
n=0
for f in $PATRON; do
  [[ -f \"$f\" ]] || continue
  # Ya lleva fecha delante: se deja.
  [[ \"$f\" =~ ^[0-9]{4}-[0-9]{2}-[0-9]{2}_ ]] && continue
  nuevo=\"$(date -r \"$f\" +%F)_$f\"
  if [[ \"$PROBAR\" == \"sí\" || \"$PROBAR\" == \"si\" ]]; then
    echo \"(prueba) $f → $nuevo\"
  else
    mv -n -- \"$f\" \"$nuevo\" && echo \"$f → $nuevo\"
  fi
  n=$((n + 1))
done
echo \"$n archivos.\"
[[ \"$PROBAR\" == \"sí\" || \"$PROBAR\" == \"si\" ]] && echo \"Era una prueba: no se ha tocado nada. Para hacerlo, contesta «no» a PROBAR.\"
exit 0
",
    ),
    (
        "duplicados.py",
        "#!/usr/bin/env python3
# receta: Buscar archivos duplicados
# descripción: Archivos con el mismo contenido en una carpeta (solo los enseña, no borra nada)
# hueco: CARPETA | ¿Qué carpeta? | .
# hueco: MINIMO | Tamaño mínimo en KB | 1
import hashlib
import os
from collections import defaultdict
from pathlib import Path

CARPETA = Path(os.environ.get(\"CARPETA\", \".\")).expanduser()
MINIMO = int(os.environ.get(\"MINIMO\", \"1\") or 1) * 1024

def resumen(ruta):
    h = hashlib.sha256()
    with open(ruta, \"rb\") as f:
        for trozo in iter(lambda: f.read(1 << 20), b\"\"):
            h.update(trozo)
    return h.hexdigest()

def main():
    por_tamano = defaultdict(list)
    for raiz, dirs, archivos in os.walk(CARPETA):
        dirs[:] = [d for d in dirs if not d.startswith(\".\")]
        for nombre in archivos:
            ruta = Path(raiz) / nombre
            try:
                tam = ruta.stat().st_size
            except OSError:
                continue
            if tam >= MINIMO and not ruta.is_symlink():
                por_tamano[tam].append(ruta)
    grupos = 0
    for tam, rutas in sorted(por_tamano.items(), reverse=True):
        if len(rutas) < 2:
            continue
        por_resumen = defaultdict(list)
        for r in rutas:
            por_resumen[resumen(r)].append(r)
        for iguales in por_resumen.values():
            if len(iguales) > 1:
                grupos += 1
                print(f\"{tam // 1024} KB:\")
                for r in iguales:
                    print(f\"   {r}\")
    print(f\"{grupos} grupos de duplicados.\" if grupos else \"No hay duplicados.\")

if __name__ == \"__main__\":
    main()
",
    ),
];

#[cfg(test)]
mod pruebas {
    use super::*;

    #[test]
    fn leer_cabecera() {
        let t = "#!/usr/bin/env bash\n# receta: Fotos por fecha\n# descripción: Renombra\n# hueco: CARPETA | Carpeta con las fotos | .\n# hueco: PROBAR | ¿Probar? | sí\n# hueco: mal nombre | x\n# hueco: SOLO\nset -e\n# hueco: TARDE | no cuenta | x\n";
        let r = leer(Path::new("/x/fotos.sh"), t, false).unwrap();
        assert_eq!(r.nombre, "Fotos por fecha");
        assert_eq!(r.descripcion, "Renombra");
        assert_eq!(r.lenguaje, Lenguaje::Bash);
        let vars: Vec<&str> = r.huecos.iter().map(|h| h.var.as_str()).collect();
        assert_eq!(vars, ["CARPETA", "PROBAR", "SOLO"]);
        assert_eq!(r.huecos[0].pregunta, "Carpeta con las fotos");
        assert_eq!(r.huecos[1].defecto, "sí");
        assert_eq!(r.huecos[2].pregunta, "SOLO");
        // Sin cabecera: el nombre del archivo; sin extensión, por el shebang.
        let r = leer(Path::new("/x/copia_de-fotos"), "#!/usr/bin/python3\nprint(1)\n", true).unwrap();
        assert_eq!((r.nombre.as_str(), r.lenguaje, r.de_proyecto), ("Copia de fotos", Lenguaje::Python, true));
        assert!(leer(Path::new("/x/notas.txt"), "# receta: x", false).is_none());
        assert!(leer(Path::new("/x/sin"), "hola", false).is_none());
        // Lo que escriben los modelos a veces: otra palabra en vez de «hueco», y
        // variables que se leen sin declararlas.
        let qwen = "#!/usr/bin/env bash\n# receta: convertir-png-a-jpg\n# carpeta: CARPETA | Carpeta de origen | .\n# calidad: CALIDAD | Calidad (0-100) | 85\n# nota: algo | con barra\nset -e\nCARPETA=\"${CARPETA:-.}\"\nCALIDAD=\"${CALIDAD:-85}\"\nPROBAR=\"${PROBAR:-sí}\"\nx=\"${img%.png}\" y=\"${minus:-1}\"\n";
        let r = leer(Path::new("/x/c.sh"), qwen, false).unwrap();
        assert_eq!(r.nombre, "Convertir png a jpg");
        let h: Vec<(&str, &str, &str)> = r.huecos.iter().map(|h| (h.var.as_str(), h.pregunta.as_str(), h.defecto.as_str())).collect();
        assert_eq!(h, [("CARPETA", "Carpeta de origen", "."), ("CALIDAD", "Calidad (0-100)", "85"), ("PROBAR", "PROBAR", "sí")]);
        let py = "import os\nA = os.environ.get(\"CARPETA\", \".\")\nB = int(os.getenv('MAXIMO', '3'))\nc = os.environ.get('HOME')\n";
        let r = leer(Path::new("/x/p.py"), py, false).unwrap();
        let h: Vec<(&str, &str)> = r.huecos.iter().map(|h| (h.var.as_str(), h.defecto.as_str())).collect();
        assert_eq!(h, [("CARPETA", "."), ("MAXIMO", "3")]);
    }

    #[test]
    fn la_orden() {
        let r = leer(Path::new("/tmp/mis recetas/a.py"), "# hueco: A | a | uno\n# hueco: B | b | it's\n", false).unwrap();
        let o = orden(&r, &[("A".into(), "dos tres".into()), ("B".into(), String::new())]);
        assert_eq!(o, "A='dos tres' B='it'\\''s' python3 '/tmp/mis recetas/a.py'");
        let r = leer(Path::new("/tmp/b.sh"), "echo\n", false).unwrap();
        assert_eq!(orden(&r, &[]), "bash /tmp/b.sh");
    }

    #[test]
    fn nombres_de_archivo() {
        assert_eq!(nombre_de_archivo_para("Renombrar las fotos por año (rápido)"), "renombrar-las-fotos-por-ano-rapido");
        assert_eq!(nombre_de_archivo_para("¿¿??"), "receta");
        let d = std::env::temp_dir().join(format!("lumen-recetas-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        assert_eq!(ruta_libre(&d, "x", "sh"), d.join("x.sh"));
        std::fs::write(d.join("x.sh"), "").unwrap();
        assert_eq!(ruta_libre(&d, "x", "sh"), d.join("x-2.sh"));
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn ejemplos_y_plantillas_validos() {
        for (nombre, texto) in EJEMPLOS {
            let r = leer(Path::new(nombre), texto, false).unwrap();
            assert!(!r.descripcion.is_empty() && !r.huecos.is_empty(), "{nombre}");
        }
        for l in [Lenguaje::Bash, Lenguaje::Python] {
            let t = plantilla("Prueba", "Algo", l);
            let r = leer(Path::new(&format!("p.{}", l.extension())), &t, false).unwrap();
            assert_eq!((r.nombre.as_str(), r.huecos.len()), ("Prueba", 1));
        }
    }

}
