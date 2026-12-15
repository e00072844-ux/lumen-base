# Qué instalar antes de Lumen

Busca tu distribución, copia sus bloques **en orden** y pégalos en una terminal.
Después vuelve al [README](README.md) y sigue con «Instalar».

Hay dos grupos de paquetes:

- **Para compilar**: Rust y las librerías de desarrollo. Solo hacen falta para
  ejecutar `./instalar.sh`.
- **Para usar**: niri, sonido, red, energía y las piezas pequeñas que usa la
  interfaz (portapapeles, capturas, grabación…).

> **Versión mínima de Rust: 1.92.** Las distribuciones de esta lista ya la traen.
> Si la tuya trae una más vieja (`rustc --version`), instala Rust con
> [rustup](https://rustup.rs) en lugar del paquete de la distribución.

| Distribución | ¿Funciona? |
|---|---|
| [Void Linux](#void-linux) (glibc o musl) | Sí |
| [Alpine Linux](#alpine-linux) 3.24 o más nueva | Sí (en 3.22 y anteriores no hay niri; la 3.23 trae un Rust demasiado viejo) |
| [Arch Linux](#arch-linux) y derivadas | Sí |
| [Fedora](#fedora) | Sí (probada en Fedora 45) |
| [Debian y Ubuntu](#debian-y-ubuntu) | Difícil: niri no está en sus repositorios |

---

## Void Linux

**1. Actualizar el sistema**

```sh
sudo xbps-install -Su
```

**2. Para compilar**

```sh
sudo xbps-install -S git rust cargo pkg-config gcc gtk4-devel gtk4-layer-shell-devel gtksourceview5-devel poppler-glib-devel polkit-devel pam-devel sqlite-devel
```

**3. Para usar**

```sh
sudo xbps-install -S niri dbus elogind polkit mesa-dri pipewire wireplumber pulseaudio-utils NetworkManager upower udisks2 gvfs brightnessctl swayidle swaylock wl-clipboard wf-recorder slurp wtype wlsunset playerctl bsdtar 7zip ffmpegthumbnailer xdg-desktop-portal-gtk xdg-desktop-portal-gnome adwaita-icon-theme dejavu-fonts-ttf
```

**4. Encender los servicios**

Void usa runit: un servicio se enciende enlazándolo en `/var/service`.
NetworkManager no puede convivir con `dhcpcd` ni `wpa_supplicant`, así que primero
se apagan esos dos (si no estaban encendidos, el `rm` avisa y no pasa nada).

```sh
sudo rm -f /var/service/dhcpcd /var/service/wpa_supplicant
sudo ln -s /etc/sv/dbus /var/service/
sudo ln -s /etc/sv/elogind /var/service/
sudo ln -s /etc/sv/NetworkManager /var/service/
```

**5. Sonido**

Sin systemd, PipeWire arranca solo a través de `lumen-sesion`. Para que con él
arranquen también WirePlumber y el servidor compatible con PulseAudio
(como indica la documentación de Void):

```sh
sudo mkdir -p /etc/pipewire/pipewire.conf.d
sudo ln -s /usr/share/examples/wireplumber/10-wireplumber.conf /etc/pipewire/pipewire.conf.d/
sudo ln -s /usr/share/examples/pipewire/20-pipewire-pulse.conf /etc/pipewire/pipewire.conf.d/
```

**6. Reiniciar**

```sh
sudo reboot
```

---

## Alpine Linux

Necesitas **Alpine 3.24 o más nueva** y el repositorio **community** activado.
Si no lo activaste al instalar, actívalo con `setup-apkrepos -c`.
En Alpine los comandos de administrador se lanzan con `doas`, o como `root`.

**1. Actualizar el sistema**

```sh
doas apk update && doas apk upgrade
```

**2. Para compilar**

```sh
doas apk add git rust cargo pkgconf build-base gtk4.0-dev gtk4-layer-shell-dev gtksourceview5-dev poppler-dev polkit-dev linux-pam-dev sqlite-dev
```

**3. Para usar**

```sh
doas apk add niri dbus elogind polkit-elogind linux-pam mesa-dri-gallium pipewire wireplumber pipewire-pulse pulseaudio-utils networkmanager networkmanager-wifi upower udisks2 gvfs brightnessctl swayidle swaylock wl-clipboard wf-recorder slurp wtype wlsunset playerctl libarchive-tools 7zip ffmpegthumbnailer xdg-desktop-portal-gtk xdg-desktop-portal-gnome adwaita-icon-theme font-dejavu
```

**4. Encender los servicios**

`setup-devd udev` cambia el gestor de dispositivos por udev, que es el que
necesitan niri y libinput para ver el teclado, el ratón y la pantalla.

```sh
doas setup-devd udev
doas rc-update add dbus
doas rc-update add elogind
doas rc-update add networkmanager
```

**5. Sonido**

No hace falta nada: Alpine trae `pipewire-launcher`, y `lumen-sesion` lo arranca
(PipeWire, WirePlumber y el servidor compatible con PulseAudio).

**6. Reiniciar**

```sh
doas reboot
```

---

## Arch Linux

**1. Todo junto** (actualiza el sistema e instala lo necesario para compilar y usar)

```sh
sudo pacman -Syu --needed base-devel git rust gtk4 gtk4-layer-shell gtksourceview5 poppler-glib polkit pam sqlite niri mesa pipewire wireplumber pipewire-pulse libpulse networkmanager upower udisks2 gvfs brightnessctl swayidle swaylock wl-clipboard wf-recorder slurp wtype wlsunset playerctl libarchive 7zip ffmpegthumbnailer xdg-desktop-portal-gtk xdg-desktop-portal-gnome adwaita-icon-theme ttf-dejavu
```

**2. Encender la red**

```sh
sudo systemctl enable --now NetworkManager
```

El sonido lo arranca systemd solo; no hay que hacer nada más.

---

## Fedora

**1. Todo junto**

```sh
sudo dnf install git gcc rust cargo gtk4-devel gtk4-layer-shell-devel gtksourceview5-devel poppler-glib-devel polkit-devel pam-devel sqlite-devel niri pipewire-pulseaudio pulseaudio-utils wireplumber NetworkManager upower udisks2 gvfs brightnessctl swayidle swaylock wl-clipboard wf-recorder slurp wtype wlsunset playerctl bsdtar 7zip ffmpegthumbnailer xdg-desktop-portal-gtk xdg-desktop-portal-gnome adwaita-icon-theme dejavu-sans-fonts
```

En Fedora la red y el sonido ya vienen encendidos.

---

## Debian y Ubuntu

**No es recomendable para empezar.** niri no está en los repositorios oficiales
de Debian ni de Ubuntu, así que habría que compilarlo aparte. Además:

- Debian 13 (trixie) trae `gtk4-layer-shell` 1.0.4, y el bloqueo de pantalla de Lumen
  necesita la 1.1 o más nueva. También trae Rust 1.85, que es demasiado viejo.
- Debian testing (forky) y Ubuntu 26.04 sí traen versiones suficientes.

Si aun así quieres intentarlo en Debian testing o Ubuntu 26.04, instala niri por tu
cuenta y luego:

```sh
sudo apt install git build-essential pkgconf rustc cargo libgtk-4-dev libgtk4-layer-shell-dev libgtksourceview-5-dev libpoppler-glib-dev libpolkit-agent-1-dev libpolkit-gobject-1-dev libpam0g-dev libsqlite3-dev dbus-user-session polkitd pipewire wireplumber pipewire-pulse pulseaudio-utils network-manager upower udisks2 gvfs brightnessctl swayidle swaylock wl-clipboard wf-recorder slurp wtype wlsunset playerctl libarchive-tools 7zip ffmpegthumbnailer xdg-desktop-portal-gtk xdg-desktop-portal-gnome adwaita-icon-theme fonts-dejavu-core
```

---

## Para qué sirve cada cosa

Por si quieres instalar menos: lo que está marcado como opcional puede faltar, y
solo deja de funcionar esa parte.

| Paquete (nombre general) | Para qué | ¿Opcional? |
|---|---|---|
| niri | El compositor: dibuja las ventanas | No |
| dbus, elogind (sin systemd) | Sesión, apagar, suspender, bloqueo | No |
| polkit | Pedir la contraseña de administrador desde la interfaz | No |
| mesa | Gráficos (también en máquinas virtuales) | No |
| pipewire, wireplumber, pipewire-pulse, pactl | Sonido y control de volumen | Sí: sin sonido |
| NetworkManager | Red y Wi-Fi en la barra y en Ajustes | Sí: sin control de red |
| upower | Batería | Sí: sin indicador de batería |
| udisks2 | Discos y particiones (Disco) y montar USB | Sí: sin Disco ni montar USB |
| gvfs | Discos, USB y teléfonos en la barra lateral de Archivos | Recomendado |
| poppler (al compilar) | Abrir PDF en Visor | No |
| greetd | Pantalla de inicio de sesión de Lumen (`saludo/instalar.sh`) | Sí |
| brightnessctl | Brillo de la pantalla | Sí |
| swayidle | Apagar la pantalla y bloquear por inactividad | Sí |
| swaylock | Su archivo PAM lo usa el bloqueo de pantalla de Lumen, y es el bloqueo de respaldo si el propio no puede ponerse | Recomendado |
| wl-clipboard | Historial del portapapeles | Sí |
| wf-recorder, slurp | Grabar la pantalla (entera o una zona) | Sí |
| wtype | Escribir el emoji elegido | Sí |
| wlsunset | Luz nocturna | Sí |
| playerctl | Teclas de música (reproducir, siguiente…) | Sí |
| bsdtar (libarchive), 7zip | Abrir y extraer archivos comprimidos en Archivos | Sí |
| ffmpegthumbnailer | Miniaturas de vídeos en Archivos | Sí |
| xdg-desktop-portal-gtk/-gnome | Ventanas de «Abrir archivo» y compartir pantalla | Recomendado |
| adwaita-icon-theme, fuentes DejaVu | Iconos y letra | No |
