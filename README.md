# Lumen base

Interfaz de escritorio para [niri](https://github.com/YaLTeR/niri), escrita en Rust con GTK4.
Es la versión **base** de Lumen: solo la interfaz y dos aplicaciones, para probarla en
distribuciones mínimas (Void, Alpine, Arch, Debian…) y medir cuánto consume.

## Qué trae

- **Interfaz**: barra (una por monitor), dock, fondo, lanzador de aplicaciones,
  centro de control (red, Bluetooth, sonido, brillo, luz nocturna), menú de sesión,
  avisos, OSD de volumen y brillo, portapapeles, emojis, capturas y grabación de
  pantalla, medidor de recursos, bloqueo de pantalla y agente de polkit.
- **Ajustes** (`lumen ajustes`): red, pantalla, apariencia, barra, dock, ventanas,
  teclado y ratón, sonido, energía.
- **Terminal** (`lumen terminal`): pestañas, paneles, editor de órdenes, barra lateral.
- **Archivos** (`lumen archivos`): gestor de archivos.

Lo que no está en esta versión (visor de imágenes, editor de texto…) se abre con
la aplicación predeterminada del sistema.

## Qué necesita

**¿No sabes qué instalar?** En [DEPENDENCIAS.md](DEPENDENCIAS.md) tienes los comandos
listos para copiar en Void, Alpine, Arch, Fedora y Debian/Ubuntu.


**Para compilar:** Rust 1.92 o más nuevo y las cabeceras de GTK 4 (≥ 4.14),
gtk4-layer-shell (≥ 1.1, que incluye *session-lock*), GtkSourceView 5 y PAM.

**Para funcionar:**

| Para qué | Programas |
|---|---|
| Sesión | `niri`, D-Bus (`dbus-run-session` si no hay systemd), logind o elogind |
| Sonido | PipeWire con `pipewire-pulse` y `wireplumber` (`pactl`, `wpctl`) |
| Brillo | `brightnessctl` |
| Red | NetworkManager (`nmcli`) |
| Batería | UPower |
| Apagado de pantalla | `swayidle` |
| Portapapeles | `wl-clipboard` |
| Grabar pantalla | `wf-recorder` |
| Diálogos de archivos | `xdg-desktop-portal-gtk` |
| Tema de las apps GTK3 | `adw-gtk3` (opcional) |

## Instalar

```sh
./instalar.sh
```

Compila, deja `lumen` y `lumen-sesion` en `~/.local/bin`, escribe la configuración
de niri en `~/.config/lumen/` (no toca `~/.config/niri`) y crea las entradas del lanzador.
No necesita root.

Para entrar:

- desde la consola: `~/.local/bin/lumen-sesion`
- desde una pantalla de inicio: copia el `lumen.desktop` que genera el instalador a
  `/usr/share/wayland-sessions/`.

`lumen-sesion` usa `niri-session` si hay systemd, y `dbus-run-session niri --session`
si no lo hay.

## Licencia

MIT
