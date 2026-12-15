#!/bin/sh
# Mide el ancho mínimo de cada app de Lumen, para comprobar que caben en media
# pantalla (en una de 1280 px, unos 620 px). No abre nada en tu pantalla: las
# corre en un servidor gráfico invisible (broadway), con una carpeta personal
# vacía y otra sesión de D-Bus, así que no toca tus ajustes ni tus datos.
#
#   herramientas/medir-anchos.sh [--arbol] [--foto CARPETA [--ancho N]] [app…]
#   (sin apps: todas)
#
# --arbol enseña también qué piezas piden más ancho (ver src/medir.rs).
# --foto abre cada app con N px de ancho (600 si no se dice) y guarda una
# imagen en CARPETA, para ver cómo queda.
# Necesita gtk4-broadwayd (viene con GTK 4) y dbus-run-session.
set -eu
cd "$(dirname "$0")/.."

MODO=1
FOTO=
ANCHO=600
while [ $# -gt 0 ]; do
    case $1 in
        --arbol) MODO=arbol ;;
        --foto) FOTO=$(realpath "$2"); mkdir -p "$FOTO"; shift ;;
        --ancho) ANCHO=$2; shift ;;
        *) break ;;
    esac
    shift
done
APPS=${*:-ajustes terminal archivos texto biacodigo visor pulso disco anotar}

cargo build -q
BIN=$PWD/target/debug/lumen

TMP=$(mktemp -d)
trap 'kill "$BROADWAY" 2>/dev/null; rm -rf "$TMP"' EXIT
mkdir -p "$TMP/home" "$TMP/run"
chmod 700 "$TMP/run"
# Una imagen de prueba para el visor y para anotar.
cp /usr/share/icons/hicolor/48x48/apps/*.png "$TMP/home/prueba.png" 2>/dev/null ||
    cp "$(find /usr/share/icons -name '*.png' -size +2k | head -n 1)" "$TMP/home/prueba.png"

unset WAYLAND_DISPLAY DISPLAY NIRI_SOCKET XDG_CONFIG_HOME XDG_DATA_HOME XDG_STATE_HOME XDG_CACHE_HOME
export HOME="$TMP/home" XDG_RUNTIME_DIR="$TMP/run"
export GDK_BACKEND=broadway BROADWAY_DISPLAY=:37

gtk4-broadwayd -a 127.0.0.1 -p 8117 :37 >/dev/null 2>&1 &
BROADWAY=$!
sleep 1

for app in $APPS; do
    case $app in
        visor | anotar) args="$HOME/prueba.png" ;;
        *) args= ;;
    esac
    echo "== $app"
    # shellcheck disable=SC2086
    LUMEN_MEDIR=$MODO LUMEN_MEDIR_FOTO=$FOTO LUMEN_MEDIR_ANCHO=$ANCHO dbus-run-session -- timeout 30 "$BIN" "$app" $args 2>/dev/null |
        sed 's/^VENTANA\t\([0-9]*\)\t\([0-9]*\)\t\(.*\)/mínimo \1 px · natural \2 px · «\3»/' || true
done
