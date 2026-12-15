# Lumen

Un escritorio completo para el compositor Wayland [niri](https://github.com/YaLTeR/niri),
escrito en Rust con GTK 4. Trae la barra, el lanzador, el dock, el centro de control,
los avisos, la pantalla de bloqueo, la de inicio de sesión y los ajustes, además de un
juego de aplicaciones: terminal, gestor de archivos, editores de texto y de código,
visor de imágenes y PDF, monitor del sistema y gestor de discos.

Todo es **un solo programa** (`lumen`): sin Qt, sin Electron, sin intérpretes.

> Read in English: [README.md](README.md)

![El escritorio de Lumen: la barra arriba, el centro de control abierto y el dock abajo](capturas/escritorio.png)

## En qué estado está

Lumen es un proyecto personal que se usa a diario en una laptop con Fedora 45.
También se ha probado en Arch Linux y en Void Linux, con systemd y sin él.
Puede tener asperezas: si algo falla, abre un *issue*.

## Qué trae

### Escritorio

- **Barra** en cada monitor (arriba, abajo o a un lado): escritorios, ventana activa,
  reloj con calendario, bandeja, red, volumen, batería con el tiempo que queda,
  medidor de recursos y un botón con la música que suena.
- **Lanzador** (`Super+Espacio`) con buscador, y un **dock** con las apps abiertas y
  fijadas que se esconde solo.
- **Centro de control** (`Super+S`) con volumen, brillo, música y avisos, y accesos
  rápidos que eliges y ordenas tú:
  - Wi-Fi y Bluetooth (buscar, emparejar, conectar);
  - no molestar y modo avión;
  - perfil de energía, límite de carga de la batería y mantener despierta;
  - luz nocturna, tono de la pantalla y modo oscuro;
  - captura, grabación de pantalla y micrófono.
- **Avisos** con historial, e indicador en pantalla del volumen y el brillo.
- **Historial del portapapeles** (`Super+V`) de texto, imágenes y archivos. No guarda
  lo que un gestor de contraseñas marca como secreto.
- **Selector de emojis** (`Super+.`), **capturas** (las hace niri, y luego Abrir o
  Anotar) y **grabación de pantalla**.
- **Selector de fondo**, **luz nocturna** y tono de la pantalla.
- **Sesión**: inactividad (apagar la pantalla, bloquear y suspender, con tiempos aparte
  con batería), pantalla de bloqueo con PAM y huella opcional, agente de polkit y
  pantalla de inicio de sesión para greetd.
- **Ajustes** (`Super+I`): red (también IP fija), pantalla y brillo, protector de la
  vista, apariencia (tema, acento, transparencia), barra y avisos, accesos rápidos,
  dock, ventanas, teclado/ratón/touchpad, sonido, y energía y bloqueo.

| | |
|---|---|
| ![El lanzador con el buscador y las apps](capturas/lanzador.png) | ![Ajustes, en Apariencia: los seis temas, el modo claro y el color de acento](capturas/ajustes.png) |
| Lanzador | Ajustes: seis temas, modo claro u oscuro y color de acento |

### Aplicaciones

Son modos del mismo programa `lumen` y comparten su estilo y su color de acento.
Terminal y Archivos salen en el lanzador siempre; las demás, en la instalación
completa (ver [Instalar](#instalar)).

| Orden | Qué hace |
|---|---|
| `lumen terminal` (`Super+Intro`) | Terminal con dibujo propio sobre `alacritty_terminal`. Tiene pestañas y paneles divididos, y cada orden es un bloque que puedes copiar, repetir o plegar. Además: editor de órdenes con autocompletado e historial, paleta de órdenes, órdenes guardadas con huecos y barra lateral. |
| `lumen archivos` (`Super+E`) | Gestor de archivos con vista de rejilla y de lista, miniaturas y pestañas. Copiar y mover enseñan el avance y resuelven conflictos; hay deshacer y una papelera de la que se puede restaurar. También comprimidos, marcadores, arrastrar y soltar, discos extraíbles y ubicaciones de red montadas con GVfs. |
| `lumen texto` | Editor de texto (GtkSourceView) con pestañas, colores según el tipo de archivo, buscar y reemplazar, y mapa lateral. |
| `lumen biacodigo` | **Código de Lumen**, el editor de proyectos. Tiene árbol de archivos, abrir rápido (`Ctrl+P`) y búsqueda en todo el proyecto. Git: preparar trozos sueltos, confirmar, ramas, autoría y diferencias. Servidores de lenguaje: rust-analyzer, pylsp y clangd. Las tareas (compilar, probar, ejecutar) se detectan por Cargo.toml, pyproject, Makefile o package.json. Además: terminal integrada, lista de problemas, recetas (scripts para automatizar) y plantillas de proyecto nuevo (Python, Rust, C, C++). |
| `lumen visor` | Visor de imágenes y PDF con zoom, giro y pantalla completa. En los PDF se puede seleccionar texto y buscar. |
| `lumen anotar ARCHIVO` | Anotar una imagen: lápiz, resaltador, flecha, recuadro, texto, pixelar y recortar. |
| `lumen pulso` (`Super+P`) | Monitor del sistema. Enseña el procesador (cada núcleo), la memoria, la gráfica, la batería, el disco y la red con historial, la lista de procesos y el tráfico de red por aplicación. |
| `lumen disco` | Discos y particiones por UDisks2, sin root. Montar, formatear, crear y borrar particiones, ver la salud SMART y un mapa de lo que ocupa espacio. |

| | |
|---|---|
| ![La terminal con tres paneles](capturas/terminal.png) | ![Texto con un archivo Markdown y el menú de lenguajes](capturas/texto.png) |
| Terminal: paneles divididos y cada orden en su bloque | Texto |
| ![Archivos y el visor, uno al lado del otro](capturas/archivos-y-visor.png) | ![Código de Lumen con un proyecto de Rust abierto](capturas/codigo.png) |
| Archivos y Visor | Código de Lumen |
| ![Pulso y Discos, uno al lado del otro](capturas/pulso-y-discos.png) | |
| Pulso y Discos | |

## Qué necesita

- **niri** (probado con la 26.04).
- **Para compilar**:
  - Rust 1.92 o más nuevo;
  - GTK 4.14 o más nuevo y gtk4-layer-shell 1.1 o más nuevo;
  - GtkSourceView 5, poppler-glib, PAM, polkit y SQLite.
- **Para funcionar**:
  - PipeWire con WirePlumber;
  - NetworkManager, UPower y UDisks2;
  - GVfs y unas cuantas herramientas pequeñas (wl-clipboard, swayidle, brightnessctl…).
- Una tarjeta gráfica con aceleración (niri no dibuja por software). En una máquina
  virtual, enciende la 3D: en QEMU/virt-manager, vídeo Virtio con aceleración 3D y
  pantalla SPICE con OpenGL.
- systemd es opcional: sin él, Lumen usa elogind.

En [DEPENDENCIAS.md](DEPENDENCIAS.md) tienes las órdenes exactas para copiar en
**Arch, Fedora, Void, Alpine y Debian/Ubuntu**.

## Instalar

```sh
git clone https://github.com/e00072844-ux/lumen-base.git
cd lumen-base
./instalar.sh
```

El instalador no necesita root. Hace cinco cosas:
- comprueba que tienes lo necesario para compilar y, si falta algo, te dice qué;
- compila Lumen;
- deja `lumen` y `lumen-sesion` en `~/.local/bin`;
- escribe la configuración de niri de Lumen en `~/.config/lumen/` (tu `~/.config/niri` no se toca);
- pone las aplicaciones en el lanzador.

**Básica o completa.** Lumen es el mismo programa en los dos casos; lo que cambia es
qué apps salen en el lanzador:

| | En el lanzador |
|---|---|
| `./instalar.sh` (completa) | Ajustes, Terminal, Archivos, Visor, Texto, Código, Pulso y Discos |
| `./instalar.sh --basico` | Ajustes, Terminal y Archivos |

La elección se recuerda al actualizar. Para cambiarla, vuelve a ejecutar el instalador
con `--completo` o con `--basico`.

**Probarlo en una ventana**, sin salir de tu sesión:

```sh
niri -c ~/.config/lumen/niri.kdl
```

**Entrar en Lumen:**

- desde una consola de texto: `lumen-sesion` (si tu distribución no pone `~/.local/bin`
  en el PATH, como Void, escribe `~/.local/bin/lumen-sesion`; el instalador te lo avisa);
- desde tu pantalla de inicio de sesión: `sudo install -m644 lumen.desktop /usr/share/wayland-sessions/`
  (el instalador crea `lumen.desktop` en esta carpeta), y luego elige «Lumen».

**Extras opcionales:**

```sh
sudo ./saludo/instalar.sh            # la pantalla de inicio de Lumen (greetd); --deshacer lo quita
fprintd-enroll                       # registrar un dedo (sin sudo)…
sudo ./saludo/huella.sh              # …y usarlo al entrar y al bloquear; --quitar lo quita
```

Para que las carpetas y los textos se abran con las apps de Lumen, copia las dos
líneas `xdg-mime` que el instalador enseña al terminar.

### Actualizar

```sh
git pull && ./instalar.sh
```

- Si la versión nueva necesita algún paquete más, el instalador lo dice antes de
  compilar (y [DEPENDENCIAS.md](DEPENDENCIAS.md) ya lo tiene en la lista).
- Tu `~/.config/lumen/niri.kdl` se conserva. Si la versión nueva es distinta, el
  instalador enseña qué cambió y la deja al lado como `niri.kdl.nuevo`.
- Después, cierra la sesión y vuelve a entrar: la barra y los paneles que estaban
  abiertos siguen siendo los de antes.

## Atajos principales

`Super+Mayús+/` los enseña todos. Casi todo se cambia en Ajustes, no en archivos.

| Atajo | Qué hace |
|---|---|
| `Super+Espacio` · `Super+D` | Lanzador |
| `Super+S` | Centro de control |
| `Super+C` | Calendario |
| `Super+I` | Ajustes |
| `Super+V` · `Super+.` | Portapapeles · emojis |
| `Super+Intro` · `Super+E` · `Super+P` | Terminal · Archivos · Monitor del sistema |
| `Super+Mayús+S` · `Impr` | Captura de una zona |
| `Mayús+Impr` · `Ctrl+Mayús+Impr` | Grabar la pantalla · una zona |
| `Super+Mayús+W` | Fondo de pantalla |
| `Super+Alt+L` | Bloquear |
| `Super+Mayús+E` | Menú de sesión (bloquear, suspender, salir, reiniciar, apagar) |
| `Super+Q` | Cerrar la ventana |

## Dónde está cada cosa

| Ruta | Qué |
|---|---|
| `~/.config/lumen/ajustes.conf` | Preferencias (las escribe Ajustes) |
| `~/.config/lumen/niri.kdl` | Configuración de niri para Lumen; incluye `ajustes.kdl`, que escribe Ajustes |
| `~/.config/lumen/instalacion` | `completo` o `basico` (lo recuerda el instalador) |
| `~/.local/state/lumen/` | Registros y estado de la sesión |
| `~/.local/state/neural-clip/` | Historial del portapapeles |

`lumen` sin nada arranca el escritorio. `lumen ayuda` lista todos los modos, y
`lumen msg <orden>` maneja el escritorio en marcha (es lo que usan los atajos).

### Desinstalar

```sh
rm -f ~/.local/bin/lumen ~/.local/bin/lumen-sesion
rm -f ~/.local/share/applications/dev.lumen.*.desktop
rm -f ~/.local/share/icons/hicolor/scalable/apps/dev.lumen.*.svg
rm -rf ~/.config/lumen ~/.local/state/lumen ~/.local/state/neural-clip
```

Si pusiste la pantalla de inicio de sesión, antes: `sudo ./saludo/instalar.sh --deshacer`.

## Colaborar

Los *issues* y los *pull requests* son bienvenidos. Algunas notas:

- El código, sus comentarios y la interfaz están en español. Aún no hay sistema de
  traducciones: si quieres ayudar con uno, abre antes un *issue* para hablarlo.
- Para compilar, `cargo build`. Para pasar las pruebas, `cargo test`.
- Cada app tiene que caber en media pantalla de una laptop de 1280 px (unos 620 px
  de ancho). `herramientas/medir-anchos.sh` lo comprueba sin abrir nada en tu pantalla.
- Este repositorio se genera a partir del original, que además tiene aplicaciones que
  solo tienen sentido en los equipos de quien lo creó. Los *pull requests* se aceptan
  igual: se aplican allí a mano y vuelven aquí con la siguiente actualización.

## Licencia

[MIT](LICENSE)
