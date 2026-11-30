#!/bin/sh
# Compila LUMEN base y lo deja listo para iniciar sesión. No necesita root,
# salvo el último paso (opcional), que te lo muestra para que lo ejecutes tú.
set -e
cd "$(dirname "$0")"

BIN="$HOME/.local/bin"
CFG="${XDG_CONFIG_HOME:-$HOME/.config}/lumen"
APPS="${XDG_DATA_HOME:-$HOME/.local/share}/applications"

cargo build --release
install -Dm755 target/release/lumen "$BIN/lumen"

# Configuración de niri propia de LUMEN (no toca ~/.config/niri).
mkdir -p "$CFG"
# Lo que se cambia desde Ajustes (teclado, ventanas, pantallas…) va en ajustes.kdl,
# que niri.kdl incluye. Se genera antes para que niri nunca arranque sin él.
"$BIN/lumen" niri-conf
if [ -e "$CFG/niri.kdl" ]; then
    echo "· $CFG/niri.kdl ya existe: no lo cambio (el nuevo queda en niri.kdl.nuevo)"
    sed "s|\"lumen\"|\"$BIN/lumen\"|g" niri/lumen.kdl > "$CFG/niri.kdl.nuevo"
else
    sed "s|\"lumen\"|\"$BIN/lumen\"|g" niri/lumen.kdl > "$CFG/niri.kdl"
fi

# Lanzador de la sesión: niri con la configuración de LUMEN.
# Con systemd se usa niri-session; sin él (Void, Alpine…), niri --session
# dentro de su propio bus de D-Bus.
cat > "$BIN/lumen-sesion" <<FIN
#!/bin/sh
export NIRI_CONFIG="$CFG/niri.kdl"
LOG="\${XDG_STATE_HOME:-\$HOME/.local/state}/lumen/sesion.log"
mkdir -p "\$(dirname "\$LOG")"

# Comprobaciones antes de arrancar: si algo falta, decirlo en vez de no abrir nada.
falla() { echo "lumen-sesion: \$*" >&2; exit 1; }
command -v niri >/dev/null 2>&1 || falla "no encuentro niri. ¿Está instalado?"
[ -z "\$WAYLAND_DISPLAY" ] || falla "ya estás dentro de una sesión gráfica. Para probar en una ventana: niri -c \$NIRI_CONFIG"
[ -n "\$XDG_RUNTIME_DIR" ] || falla "falta XDG_RUNTIME_DIR: elogind no abrió tu sesión. Comprueba que elogind está encendido (ls /var/service) y vuelve a entrar en la consola con tu usuario (no con su ni por ssh)."

if command -v niri-session >/dev/null 2>&1 && systemctl --user show-environment >/dev/null 2>&1; then
    niri-session >"\$LOG" 2>&1
    ESTADO=\$?
    systemctl --user unset-environment NIRI_CONFIG
else
    # Sin systemd nadie arranca el sonido: se hace aquí, dentro del mismo bus de
    # D-Bus que niri. Alpine trae pipewire-launcher (pipewire + wireplumber +
    # pipewire-pulse); en Void, pipewire arranca los otros dos (ver DEPENDENCIAS.md).
    ARRANQUE='if ! pgrep -u "\$(id -u)" -x pipewire >/dev/null 2>&1; then
        if [ -x /usr/libexec/pipewire-launcher ]; then /usr/libexec/pipewire-launcher &
        elif command -v pipewire >/dev/null 2>&1; then pipewire & fi
    fi
    exec niri --session'
    if [ -z "\$DBUS_SESSION_BUS_ADDRESS" ] && command -v dbus-run-session >/dev/null 2>&1; then
        dbus-run-session sh -c "\$ARRANQUE" >"\$LOG" 2>&1
    else
        sh -c "\$ARRANQUE" >"\$LOG" 2>&1
    fi
    ESTADO=\$?
fi

# Si niri se cerró con error, enseñar el porqué aquí mismo.
if [ "\$ESTADO" -ne 0 ]; then
    echo "lumen-sesion: niri se cerró con error (\$ESTADO). Últimas líneas de \$LOG:" >&2
    tail -n 25 "\$LOG" >&2
fi
exit "\$ESTADO"
FIN
chmod 755 "$BIN/lumen-sesion"

# Iconos propios: no dependen del tema de iconos del sistema.
ICONOS="${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor/scalable/apps"
mkdir -p "$ICONOS"
cp iconos/dev.lumen.*.svg "$ICONOS/"
gtk4-update-icon-cache -qtf "${XDG_DATA_HOME:-$HOME/.local/share}/icons/hicolor" 2>/dev/null || true

# Entradas en el lanzador.
mkdir -p "$APPS"
cat > "$APPS/dev.lumen.Ajustes.desktop" <<FIN
[Desktop Entry]
Type=Application
Name=Ajustes de Lumen
Comment=Red, pantalla, apariencia, barra, dock, ventanas, teclado, sonido y energía
Exec=$BIN/lumen ajustes
Icon=dev.lumen.Ajustes
Categories=Settings;
FIN
cat > "$APPS/dev.lumen.Terminal.desktop" <<FIN
[Desktop Entry]
Type=Application
Name=Terminal de Lumen
Comment=Terminal con pestañas
Exec=$BIN/lumen terminal
Icon=dev.lumen.Terminal
Categories=System;TerminalEmulator;
FIN
cat > "$APPS/dev.lumen.Archivos.desktop" <<FIN
[Desktop Entry]
Type=Application
Name=Archivos de Lumen
Comment=Gestor de archivos
Exec=$BIN/lumen archivos %U
Icon=dev.lumen.Archivos
Categories=System;FileManager;
MimeType=inode/directory;
FIN
update-desktop-database "$APPS" 2>/dev/null || true

# Sesión para la pantalla de inicio (greetd, gdm, sddm…). No se guarda en git:
# lleva la ruta de tu carpeta personal.
cat > lumen.desktop <<FIN
[Desktop Entry]
Name=Lumen
Comment=niri con la interfaz LUMEN
Exec=$BIN/lumen-sesion
Type=Application
DesktopNames=niri
FIN

echo
echo "Listo: $BIN/lumen"
echo "Probar en una ventana, sin salir de tu sesión:"
echo "    niri -c $CFG/niri.kdl"
echo "Entrar desde la consola (sin pantalla de inicio):"
echo "    $BIN/lumen-sesion"
echo "Para que las carpetas se abran con Archivos de Lumen:"
echo "    xdg-mime default dev.lumen.Archivos.desktop inode/directory"
echo "Para que aparezca en la pantalla de inicio de sesión:"
echo "    sudo install -m644 $(pwd)/lumen.desktop /usr/share/wayland-sessions/lumen.desktop"
