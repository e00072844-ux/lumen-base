#!/bin/sh
# Huella dactilar en LUMEN: inicio de sesión (greetd) y bloqueo de pantalla.
#   sudo ./saludo/huella.sh            la pone
#   sudo ./saludo/huella.sh --quitar   la quita: vuelve a ser solo contraseña
#
# Antes hay que registrar el dedo, SIN sudo (con sudo se le registra a root):
#   fprintd-enroll
#
# Qué hace:
#   · /etc/pam.d/greetd: añade una rama de huella. En Fedora ese archivo no
#     existe (el de greetd está en /usr/lib/pam.d/greetd): se crea una copia en
#     /etc/pam.d, que manda sobre la de /usr/lib, y --quitar la borra entera. En el saludo, Enter con el
#     campo vacío prueba la huella; con una contraseña escrita se salta la rama
#     y todo sigue como siempre (faillock incluido).
#   · /etc/pam.d/lumen-huella: servicio propio del bloqueo de pantalla, que
#     escucha el lector a la vez que atiende la contraseña.
#   · /usr/local/bin/lumen: la versión recién compilada (el saludo la necesita
#     para saber pedir la huella).
# Qué no toca: sudo, su, polkit y la consola (login) siguen solo con contraseña.
# Root nunca entra con huella, aunque se le registrara un dedo.
set -e
[ "$(id -u)" = 0 ] || { echo "Ejecútalo con sudo."; exit 1; }
AQUI="$(cd "$(dirname "$0")" && pwd)"
PROY="$(dirname "$AQUI")"
GREETD=/etc/pam.d/greetd
BLOQUEO=/etc/pam.d/lumen-huella
COPIA=/etc/greetd/pam-greetd.antes-huella
MARCA=lumen-huella
# Fedora: el PAM de greetd viene en /usr/lib/pam.d. Si la copia de /etc la creó
# este script, queda esta marca para que --quitar la borre en vez de editarla.
DEL_SISTEMA=/usr/lib/pam.d/greetd
CREADO=/etc/greetd/pam-greetd.creado-por-lumen

# El PAM de greetd sin la rama de huella (el de /etc, o el del sistema si no hay).
sin_bloque() {
    ORIGEN="$GREETD"
    [ -e "$ORIGEN" ] || ORIGEN="$DEL_SISTEMA"
    sed "/^# >>> $MARCA/,/^# <<< $MARCA/d" "$ORIGEN"
}

# Etiquetas de SELinux (Fedora); en Arch no hace nada.
etiquetas() {
    if command -v restorecon >/dev/null; then restorecon "$@" 2>/dev/null || true; fi
}

# Cambia el archivo de una vez (nunca queda a medias) y con los permisos de siempre.
poner_greetd() {
    chmod 644 "$1"
    mv -f "$1" "$GREETD"
    etiquetas "$GREETD"
}

if [ "$1" = "--quitar" ]; then
    if [ -e "$CREADO" ] && [ -e "$GREETD" ]; then
        rm -f "$GREETD" "$CREADO"
        echo "· $GREETD: borrada la copia; greetd vuelve a usar $DEL_SISTEMA."
    elif [ -e "$GREETD" ] && grep -q "^# >>> $MARCA" "$GREETD"; then
        NUEVO="$(mktemp /etc/pam.d/.greetd.XXXXXX)"
        sin_bloque > "$NUEVO"
        poner_greetd "$NUEVO"
        echo "· $GREETD: quitada la rama de huella."
    fi
    rm -f "$BLOQUEO"
    echo "Listo: inicio de sesión y bloqueo, solo con contraseña."
    echo "(El bloqueo deja de escuchar el lector la próxima vez que se bloquee.)"
    exit 0
fi

[ -e "$GREETD" ] || [ -e "$DEL_SISTEMA" ] || { echo "No existe $GREETD ni $DEL_SISTEMA."; exit 1; }
command -v fprintd-list >/dev/null || { echo "Falta fprintd (el servicio del lector de huella)."; exit 1; }
for m in pam_fprintd pam_exec pam_succeed_if; do
    [ -e "/usr/lib/security/$m.so" ] || [ -e "/usr/lib64/security/$m.so" ] || { echo "Falta el módulo de PAM $m.so."; exit 1; }
done

BLOQUE="$(mktemp)"
NUEVO="$(mktemp /etc/pam.d/.greetd.XXXXXX)"
trap 'rm -f "$BLOQUE" "$NUEVO"' EXIT

# La primera línea pide la contraseña y mira si llegó vacía: si no, salta las dos
# siguientes (default=2) y la comprueba la pila de siempre. (En Fedora pam_unix
# no lleva try_first_pass y la vuelve a pedir: el saludo contesta lo mismo.)
# Si esa línea fallara por lo que fuera, también se salta: nunca cierra el paso.
cat > "$BLOQUE" <<'FIN'
# >>> lumen-huella (lo pone saludo/huella.sh de LUMEN; se quita con «huella.sh --quitar»)
# Enter con la contraseña vacía = entrar con la huella. Con una contraseña
# escrita estas líneas se saltan. Root, siempre con contraseña.
auth       [success=ignore default=2]    pam_exec.so expose_authtok quiet quiet_log /bin/sh -c [IFS= read -r c; test -z "$c"]
auth       [success=ignore default=die]  pam_succeed_if.so quiet uid ne 0
auth       [success=done default=die]    pam_fprintd.so max-tries=3 timeout=10
# <<< lumen-huella
FIN

# Justo antes de la contraseña; si ya había rama, se cambia por esta.
# Arch: «auth include system-local-login». Fedora: «auth substack system-auth».
sin_bloque | awk -v bloque="$BLOQUE" '
    !hecho && /^auth[[:space:]]+(include|substack)[[:space:]]+(system-local-login|system-auth)([[:space:]]|$)/ {
        while ((getline linea < bloque) > 0) print linea
        hecho = 1
    }
    { print }
    END { if (!hecho) exit 3 }' > "$NUEVO" || {
    echo "No encontré «auth include system-local-login» ni «auth substack system-auth» en el PAM de greetd: no lo cambio."
    echo "Habría que poner a mano, antes de donde se pide la contraseña:"
    grep '^auth' "$BLOQUE"
    exit 1
}

if [ -e "$GREETD" ]; then
    if [ ! -e "$COPIA" ] && [ ! -e "$CREADO" ]; then
        sin_bloque > "$COPIA"
        echo "· Copia del PAM de greetd sin huella: $COPIA"
    fi
else
    # Fedora, primera vez: la copia de /etc es nuestra y --quitar la borra.
    echo "$DEL_SISTEMA copiado a $GREETD por saludo/huella.sh" > "$CREADO"
    echo "· $GREETD: creado a partir de $DEL_SISTEMA (ese queda intacto)."
fi
poner_greetd "$NUEVO"
echo "· $GREETD: rama de huella puesta."

cat > "$BLOQUEO" <<'FIN'
#%PAM-1.0
# Huella para el bloqueo de pantalla de LUMEN (lo pone saludo/huella.sh).
# La contraseña va aparte, por el servicio «lumen». Root, nunca con huella.
auth       requisite    pam_succeed_if.so quiet uid ne 0
auth       required     pam_fprintd.so max-tries=3 timeout=-1
FIN
chmod 644 "$BLOQUEO"
etiquetas "$BLOQUEO"
echo "· $BLOQUEO: servicio de huella del bloqueo."

if [ -x "$PROY/target/release/lumen" ]; then
    if ! cmp -s "$PROY/target/release/lumen" /usr/local/bin/lumen; then
        install -m755 "$PROY/target/release/lumen" /usr/local/bin/lumen
        etiquetas /usr/local/bin/lumen
        echo "· /usr/local/bin/lumen: actualizado (el saludo usa este)."
    fi
else
    echo "· OJO: falta compilar ($PROY/instalar.sh, sin sudo); el saludo no pedirá la huella hasta entonces."
fi

U="${SUDO_USER:-}"
if [ -n "$U" ] && fprintd-list "$U" 2>/dev/null | grep -q 'no fingers enrolled'; then
    echo "· OJO: $U no tiene ningún dedo registrado. Regístralo SIN sudo:  fprintd-enroll"
fi
if fprintd-list root 2>/dev/null | grep -q '^ - #'; then
    echo "· OJO: root tiene un dedo registrado. Aquí no vale para nada, pero conviene borrarlo:"
    echo "      sudo fprintd-delete root"
fi

echo
echo "Listo."
echo "  Bloqueo de pantalla: toca el lector o escribe la contraseña, lo que prefieras."
echo "  Inicio de sesión:    escribe la contraseña, o pulsa Enter con el campo vacío y toca el lector."
echo "  sudo, su, permisos de administrador y consola: solo contraseña."
echo "Si entras con la huella, el llavero de contraseñas no se abre solo (te la pedirá la primera aplicación que lo use)."
echo "Quitarlo: sudo $AQUI/huella.sh --quitar"
