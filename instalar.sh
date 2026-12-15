#!/bin/sh
# Compila LUMEN y lo deja listo para iniciar sesión. No necesita root,
# salvo el último paso (opcional), que te lo muestra para que lo ejecutes tú.
#
#   ./instalar.sh              instala (o actualiza) como la vez anterior
#   ./instalar.sh --basico     en el lanzador, solo Ajustes, Terminal y Archivos
#   ./instalar.sh --completo   en el lanzador, todas las apps (lo normal)
#
# Lumen es el mismo en los dos casos: --basico solo esconde del lanzador
# Visor, Texto, Pulso, Discos y Código. La elección se recuerda.
set -e
cd "$(dirname "$0")"

BIN="$HOME/.local/bin"
CFG="${XDG_CONFIG_HOME:-$HOME/.config}/lumen"

TIPO=
for opcion in "$@"; do
    case $opcion in
        --basico | --básico) TIPO=basico ;;
        --completo) TIPO=completo ;;
        -h | --help | --ayuda)
            sed -n '2,10p' "$0" | sed 's/^# \{0,1\}//'
            exit 0
            ;;
        *)
            echo "Opción desconocida: $opcion (mira ./instalar.sh --ayuda)" >&2
            exit 1
            ;;
    esac
done
if [ -z "$TIPO" ]; then
    TIPO=$(cat "$CFG/instalacion" 2>/dev/null || echo completo)
    [ "$TIPO" = basico ] || TIPO=completo
fi

# Antes de compilar: si falta algo, decir qué en vez de fallar a medias.
falta=
command -v cargo >/dev/null 2>&1 || falta="$falta
  · Rust (cargo y rustc)"
if command -v rustc >/dev/null 2>&1; then
    version=$(rustc --version | cut -d' ' -f2)
    mayor=$(echo "$version" | cut -d. -f1)
    menor=$(echo "$version" | cut -d. -f2)
    if [ "$mayor" -eq 1 ] && [ "$menor" -lt 92 ]; then
        falta="$falta
  · Rust 1.92 o más nuevo (tienes $version: instálalo con rustup, https://rustup.rs)"
    fi
fi
if command -v pkg-config >/dev/null 2>&1; then
    for par in gtk4:"GTK 4" gtk4-layer-shell-0:gtk4-layer-shell gtksourceview-5:"GtkSourceView 5" \
        poppler-glib:"poppler-glib (Visor)" sqlite3:SQLite polkit-agent-1:polkit pam:PAM; do
        modulo=${par%%:*}
        if ! pkg-config --exists "$modulo"; then
            # Algunas distribuciones no traen pam.pc: basta con que la biblioteca esté.
            if [ "$modulo" = pam ] && printf 'int main(void){return 0;}' |
                cc -x c - -lpam -o /dev/null 2>/dev/null; then
                continue
            fi
            falta="$falta
  · ${par#*:} (para compilar; $modulo)"
        fi
    done
else
    falta="$falta
  · pkg-config (o pkgconf)"
fi
if [ -n "$falta" ]; then
    echo "Para compilar Lumen falta:$falta" >&2
    echo "Mira DEPENDENCIAS.md: tiene la lista de paquetes de tu distribución." >&2
    exit 1
fi

cargo build --release
install -Dm755 target/release/lumen "$BIN/lumen"

# Configuración de niri propia de LUMEN (no toca ~/.config/niri).
mkdir -p "$CFG"
# Lo que se cambia desde Ajustes (teclado, ventanas, pantallas…) va en ajustes.kdl,
# que niri.kdl incluye. Se genera antes para que niri nunca arranque sin él.
"$BIN/lumen" niri-conf
if [ -e "$CFG/niri.kdl" ] && ! grep -q 'include optional=true "ajustes.kdl"' "$CFG/niri.kdl"; then
    echo "· OJO: $CFG/niri.kdl no incluye ajustes.kdl: los ajustes de ventanas y teclado no se aplicarán."
    echo "  Compáralo con $CFG/niri.kdl.nuevo."
fi
if [ -e "$CFG/niri.kdl" ]; then
    # El tuyo no se toca. Si el nuevo trae cambios, se dice cuáles.
    sed "s|\"lumen\"|\"$BIN/lumen\"|g; s|'lumen msg|'$BIN/lumen msg|g" niri/lumen.kdl > "$CFG/niri.kdl.nuevo"
    if cmp -s "$CFG/niri.kdl" "$CFG/niri.kdl.nuevo"; then
        rm -f "$CFG/niri.kdl.nuevo"
    else
        echo "· Tu $CFG/niri.kdl no lo cambio, pero la versión nueva es distinta"
        echo "  (está en niri.kdl.nuevo). Las diferencias:"
        diff -u "$CFG/niri.kdl" "$CFG/niri.kdl.nuevo" | grep '^[-+][^-+]' | head -n 20 | sed 's/^/      /'
        echo "  Si nunca lo cambiaste a mano, usa el nuevo:"
        echo "      mv $CFG/niri.kdl.nuevo $CFG/niri.kdl"
    fi
else
    sed "s|\"lumen\"|\"$BIN/lumen\"|g; s|'lumen msg|'$BIN/lumen msg|g" niri/lumen.kdl > "$CFG/niri.kdl"
fi

# Lanzador de la sesión: niri con la configuración de LUMEN (niri/lumen-sesion).
sed "s|@NIRI_CONFIG@|$CFG/niri.kdl|" niri/lumen-sesion > "$BIN/lumen-sesion"
chmod 755 "$BIN/lumen-sesion"

# Iconos propios (iconos/generar.py): no dependen del tema de iconos del sistema.
ICONOS="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps"
mkdir -p "$ICONOS"
cp iconos/dev.lumen.*.svg "$ICONOS/"
gtk4-update-icon-cache -qtf "${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor" 2>/dev/null || true

# Entrada «Ajustes» en el lanzador.
mkdir -p "$HOME/.local/share/applications"
cat > "$HOME/.local/share/applications/dev.lumen.Ajustes.desktop" <<FIN
[Desktop Entry]
Type=Application
Name=Ajustes de Lumen
Comment=Red, pantalla, apariencia, barra, dock, ventanas, teclado, sonido y energía
Exec=$BIN/lumen ajustes
Icon=dev.lumen.Ajustes
Categories=Settings;
FIN

cat > "$HOME/.local/share/applications/dev.lumen.Terminal.desktop" <<FIN
[Desktop Entry]
Type=Application
Name=Terminal de Lumen
Comment=Terminal con pestañas
Exec=$BIN/lumen terminal
Icon=dev.lumen.Terminal
Categories=System;TerminalEmulator;
FIN
cat > "$HOME/.local/share/applications/dev.lumen.Archivos.desktop" <<FIN
[Desktop Entry]
Type=Application
Name=Archivos de Lumen
Comment=Gestor de archivos
Exec=$BIN/lumen archivos %U
Icon=dev.lumen.Archivos
Categories=System;FileManager;
MimeType=inode/directory;
FIN
# El resto de apps: solo en la instalación completa. En la básica se quitan
# del lanzador (si estaban de antes); Lumen las sigue teniendo dentro.
EXTRAS="Visor Pulso Disco Texto Código de Lumen Anotar"
if [ "$TIPO" = basico ]; then
    for app in $EXTRAS; do
        rm -f "$HOME/.local/share/applications/dev.lumen.$app.desktop"
    done
else
cat > "$HOME/.local/share/applications/dev.lumen.Visor.desktop" <<FIN
[Desktop Entry]
Type=Application
Name=Visor de Lumen
Comment=Imágenes y PDF
Exec=$BIN/lumen visor %F
Icon=dev.lumen.Visor
Categories=Graphics;Viewer;
MimeType=image/png;image/jpeg;image/gif;image/webp;image/bmp;image/tiff;image/avif;image/heic;image/heif;image/jxl;image/svg+xml;image/x-icon;image/qoi;image/x-tga;application/pdf;
FIN
cat > "$HOME/.local/share/applications/dev.lumen.Pulso.desktop" <<FIN
[Desktop Entry]
Type=Application
Name=Pulso de Lumen
Comment=Monitor del sistema: procesador, memoria, procesos y red
Exec=$BIN/lumen pulso
Icon=dev.lumen.Pulso
Categories=System;Monitor;
FIN
cat > "$HOME/.local/share/applications/dev.lumen.Disco.desktop" <<FIN
[Desktop Entry]
Type=Application
Name=Discos de Lumen
Comment=Discos y particiones: montar, formatear, particionar y ver qué ocupa espacio
Exec=$BIN/lumen disco
Icon=dev.lumen.Disco
Categories=System;
FIN
cat > "$HOME/.local/share/applications/dev.lumen.Texto.desktop" <<FIN
[Desktop Entry]
Type=Application
Name=Texto de Lumen
GenericName=Editor de texto
Comment=Editor de texto y código
Exec=$BIN/lumen texto %F
Icon=dev.lumen.Texto
Categories=Utility;TextEditor;
Keywords=editor;código;notas;txt;
StartupWMClass=dev.lumen.Texto
MimeType=text/plain;text/markdown;text/x-python;text/rust;text/x-csrc;text/x-chdr;text/x-c++src;text/css;text/html;text/x-log;application/x-shellscript;application/json;application/toml;application/xml;application/x-yaml;text/x-ini;application/x-desktop;
FIN

cat > "$HOME/.local/share/applications/dev.lumen.BIAcodigo.desktop" <<FIN
[Desktop Entry]
Type=Application
Name=Código de Lumen
GenericName=Editor de proyectos
Comment=Editor de código con árbol de archivos, búsqueda, git y terminal
Exec=$BIN/lumen biacodigo %F
Icon=dev.lumen.BIAcodigo
Categories=Development;IDE;TextEditor;
Keywords=código;programar;proyecto;ide;editor;rust;python;
StartupWMClass=dev.lumen.BIAcodigo
FIN

cat > "$HOME/.local/share/applications/dev.lumen.Anotar.desktop" <<FIN
[Desktop Entry]
Type=Application
Name=Anotar imagen
Comment=Flechas, recuadros, texto, pixelar y recortar
Exec=$BIN/lumen anotar %f
Icon=dev.lumen.Anotar
NoDisplay=true
MimeType=image/png;image/jpeg;image/webp;image/bmp;
FIN
fi

update-desktop-database "$HOME/.local/share/applications" 2>/dev/null || true

cat > lumen.desktop <<FIN
[Desktop Entry]
Name=Lumen
Comment=niri con la interfaz LUMEN
Exec=$BIN/lumen-sesion
Type=Application
DesktopNames=niri
FIN

echo "$TIPO" >"$CFG/instalacion"

# Para usar Lumen (no para compilar): solo se avisa.
faltan=
for orden in niri nmcli wpctl pactl upower brightnessctl swayidle wl-copy wf-recorder slurp \
    wtype wlsunset playerctl bsdtar udisksctl gio ffmpegthumbnailer; do
    command -v "$orden" >/dev/null 2>&1 || faltan="$faltan $orden"
done
if [ -n "$faltan" ]; then
    echo
    echo "· OJO: para usar Lumen faltan estos programas:$faltan"
    echo "  Lumen funciona sin ellos, pero lo que los usa no. Mira DEPENDENCIAS.md."
fi

echo
if [ "$TIPO" = basico ]; then
    echo "Listo (básico: en el lanzador, Ajustes, Terminal y Archivos): $BIN/lumen"
    echo "Para tener todas las apps: ./instalar.sh --completo"
else
    echo "Listo: $BIN/lumen"
fi
echo "Probar en una ventana, sin salir de tu sesión:"
echo "    niri -c $CFG/niri.kdl"
echo "Entrar desde una consola de texto:"
case ":$PATH:" in
    *":$BIN:"*) echo "    lumen-sesion" ;;
    *)
        # Void, por ejemplo, no pone ~/.local/bin en el PATH: «lumen-sesion» solo no se encuentra.
        echo "    $BIN/lumen-sesion"
        echo "  ($BIN no está en tu PATH. Para escribir solo «lumen-sesion», añade a"
        echo "   ~/.profile esta línea y vuelve a entrar:  export PATH=\"\$HOME/.local/bin:\$PATH\")"
        ;;
esac
echo "Para que las carpetas se abran con Archivos de Lumen (ahora no lo cambio):"
echo "    xdg-mime default dev.lumen.Archivos.desktop inode/directory"
[ "$TIPO" = basico ] ||
    echo "    xdg-mime default dev.lumen.Texto.desktop text/plain text/markdown application/json application/toml application/x-shellscript"
echo "Para que aparezca en la pantalla de inicio de sesión:"
echo "    sudo install -m644 $(pwd)/lumen.desktop /usr/share/wayland-sessions/lumen.desktop"
