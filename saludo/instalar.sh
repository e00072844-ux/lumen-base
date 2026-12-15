#!/bin/sh
# Pone el saludo de LUMEN como pantalla de inicio de sesión de greetd.
#   sudo ./saludo/instalar.sh             instala
#   sudo ./saludo/instalar.sh --deshacer  vuelve al greeter anterior
# Antes hay que haber ejecutado ./instalar.sh (compila el programa).
set -e
[ "$(id -u)" = 0 ] || { echo "Ejecútalo con sudo."; exit 1; }
AQUI="$(cd "$(dirname "$0")" && pwd)"
PROY="$(dirname "$AQUI")"
CONF=/etc/greetd/config.toml
ANTES=/etc/greetd/config.toml.antes-lumen

if [ "$1" = "--deshacer" ]; then
    [ -e "$ANTES" ] || { echo "No hay copia anterior ($ANTES)."; exit 1; }
    cp "$ANTES" "$CONF"
    echo "Restaurado $CONF. Vale desde el próximo arranque de greetd (reinicia)."
    exit 0
fi

for p in greetd niri tuigreet; do
    command -v "$p" >/dev/null || { echo "Falta $p."; exit 1; }
done
[ -x "$PROY/target/release/lumen" ] || { echo "Falta compilar: ejecuta antes $PROY/instalar.sh (sin sudo)."; exit 1; }
[ -e "$CONF" ] || { echo "No existe $CONF."; exit 1; }

# El usuario «greeter» no puede leer tu carpeta personal: el programa va a /usr/local.
install -m755 "$PROY/target/release/lumen" /usr/local/bin/lumen
install -m755 "$AQUI/lumen-login" /usr/local/bin/lumen-login
install -d -m755 /etc/greetd/lumen
install -m644 "$AQUI/niri.kdl" /etc/greetd/lumen/niri.kdl

# El mismo fondo que tengas elegido en LUMEN (si no hay, el degradado).
U="${SUDO_USER:-}"
if [ -n "$U" ]; then
    CASA="$(getent passwd "$U" | cut -d: -f6)"
    F="$(cat "$CASA/.config/lumen/fondo" 2>/dev/null || true)"
    rm -f /etc/greetd/lumen/fondo.*
    if [ -n "$F" ] && [ -f "$F" ]; then
        EXT="$(printf '%s' "${F##*.}" | tr 'A-Z' 'a-z')"
        install -m644 "$F" "/etc/greetd/lumen/fondo.$EXT"
    fi
fi

# Servicio PAM propio del bloqueo de pantalla (solo autenticar, como swaylock).
[ -e /etc/pam.d/lumen ] || printf '#%%PAM-1.0\nauth include login\n' > /etc/pam.d/lumen

# Usuario con el que greetd lanza el saludo: «greeter» en Arch, «greetd» en Fedora,
# «_greeter» en Void.
# Se lee de [default_session] user = … y, si no está, se prueba por nombre.
GREETER="$(sed -n '/^\[default_session\]/,/^\[/{s/^[[:space:]]*user[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p}' "$CONF" | head -n1)"
if [ -z "$GREETER" ] || ! getent passwd "$GREETER" >/dev/null; then
    GREETER=""
    for u in greeter greetd _greeter; do getent passwd "$u" >/dev/null && { GREETER="$u"; break; }; done
fi
[ -n "$GREETER" ] || { echo "No encuentro el usuario del greeter (greeter, greetd o _greeter)."; exit 1; }
install -d -o "$GREETER" -g "$GREETER" -m755 /var/cache/tuigreet

[ -e "$ANTES" ] || cp "$CONF" "$ANTES"
if grep -q '^command *=' "$CONF"; then
    sed -i 's|^command *=.*|command = "/usr/local/bin/lumen-login"|' "$CONF"
    if grep -q '^user *=' "$CONF"; then
        sed -i "s|^user *=.*|user = \"$GREETER\"|" "$CONF"
    else
        printf 'user = "%s"\n' "$GREETER" >> "$CONF"
    fi
else
    echo "No encontré la línea «command =» en $CONF; no lo cambio."; exit 1
fi

# SELinux (Fedora): etiquetas correctas para lo que se acaba de copiar.
if command -v restorecon >/dev/null 2>&1; then
    restorecon -R /usr/local/bin/lumen /usr/local/bin/lumen-login /etc/greetd /var/cache/tuigreet /etc/pam.d/lumen 2>/dev/null || true
fi

echo "Usuario del saludo: $GREETER"
echo "Listo. El saludo de LUMEN sale en el próximo arranque (o al cerrar sesión)."
echo "Si no arrancara, sale solo el modo texto (tuigreet); con Ctrl+Alt+Retroceso lo fuerzas."
echo "Registros: /var/lib/greetd/lumen-login.log y lumen-saludo.log"
echo "Volver al anterior: sudo $AQUI/instalar.sh --deshacer"
echo "Huella dactilar (opcional): sudo $AQUI/huella.sh"
