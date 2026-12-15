# Lumen

A complete desktop for the [niri](https://github.com/YaLTeR/niri) Wayland compositor,
written in Rust with GTK 4. It includes the panel, launcher, dock, control center,
notifications, lock screen, login screen and settings, plus a set of apps: terminal,
file manager, text and code editors, image/PDF viewer, system monitor and disk manager.

Everything is **one program** (`lumen`): no Qt, no Electron, no scripting runtime.

> **The interface is in Spanish.** Translations are welcome (see [Contributing](#contributing)).
> · Leer en español: [README.es.md](README.es.md)

![The Lumen desktop: the bar on top, the control center open and the dock at the bottom](capturas/escritorio.png)

## Status

Lumen is a personal project, used every day on a laptop running Fedora 45.
It has also been tested on Arch Linux and Void Linux (with and without systemd).
Expect some rough edges: if something breaks, please open an issue.

## What's included

### Desktop

- **Panel** on every monitor (top, bottom or side): workspaces, focused window,
  clock with calendar, system tray, network, volume, battery with time remaining,
  resource meter and a "now playing" button.
- **Launcher** (`Super+Space`) with search, and a **dock** with open and pinned apps
  that hides itself.
- **Control center** (`Super+S`) with volume, brightness, media and notifications, and
  quick toggles you can choose and reorder:
  - Wi-Fi and Bluetooth (scan, pair, connect);
  - do not disturb and airplane mode;
  - power profile, battery charge limit and keep awake;
  - night light, screen tone and dark mode;
  - screenshot, screen recording and microphone.
- **Notifications** with history, and an on-screen display for volume and brightness.
- **Clipboard history** (`Super+V`) for text, images and files. It skips anything a
  password manager marks as secret.
- **Emoji picker** (`Super+.`), **screenshots** (taken by niri, then Open or Annotate)
  and **screen recording**.
- **Wallpaper picker**, **night light** and screen tone.
- **Session**: idle handling (screen off, lock and suspend, with separate times on
  battery), a lock screen with PAM and optional fingerprint, a polkit agent and a
  greetd login screen.
- **Settings** (`Super+I`): network (including a static IP), displays and brightness,
  eye care, appearance (theme, accent, transparency), panel and notifications, quick
  settings, dock, windows, keyboard/mouse/touchpad, sound, and power and lock.

| | |
|---|---|
| ![The launcher with its search box and the apps](capturas/lanzador.png) | ![Settings, Appearance page: the six themes, light mode and the accent color](capturas/ajustes.png) |
| Launcher | Settings: six themes, light or dark mode and an accent color |

### Apps

They are all modes of the same `lumen` binary and share its look and accent color.
Terminal and Files are always in the launcher; the rest, in the full install
(see [Install](#install)).

| Command | What it does |
|---|---|
| `lumen terminal` (`Super+Enter`) | Terminal with its own renderer on top of `alacritty_terminal`. It has tabs and split panes, and each command is a block you can copy, re-run or fold. Also: a command editor with completion and history, a command palette, saved commands with placeholders, and a sidebar. |
| `lumen archivos` (`Super+E`) | File manager with grid and list views, thumbnails and tabs. Copy and move show progress and handle conflicts; there is undo and a trash you can restore from. It also handles archives, bookmarks, drag and drop, removable drives and network locations mounted through GVfs. |
| `lumen texto` | Text editor (GtkSourceView) with tabs, syntax highlighting, search and replace, and a minimap. |
| `lumen biacodigo` | **Código de Lumen** (*Lumen Code*), the project editor. It has a file tree, quick open (`Ctrl+P`) and project-wide search. Git: stage single hunks, commit, branches, blame and diffs. Language servers: rust-analyzer, pylsp and clangd. Tasks (build, test, run) are detected from Cargo.toml, pyproject, Makefile or package.json. Also: a built-in terminal, a problems list, small automation scripts and new-project templates (Python, Rust, C, C++). |
| `lumen visor` | Image and PDF viewer with zoom, rotation and fullscreen. In PDFs you can select text and search. |
| `lumen anotar FILE` | Annotate an image: pen, highlighter, arrow, box, text, pixelate and crop. |
| `lumen pulso` (`Super+P`) | System monitor. It shows CPU (per core), memory, GPU, battery, disk and network with history, a process list and network traffic per app. |
| `lumen disco` | Disks and partitions through UDisks2, without root. Mount, format, create and delete partitions, check SMART health, and see a map of what takes up space. |

| | |
|---|---|
| ![The terminal with three panes](capturas/terminal.png) | ![The text editor with a Markdown file and the language menu](capturas/texto.png) |
| Terminal: split panes, each command in its own block | Text editor |
| ![Files and the viewer side by side](capturas/archivos-y-visor.png) | ![Código de Lumen with a Rust project open](capturas/codigo.png) |
| Files and Viewer | Código de Lumen (Lumen Code) |
| ![Pulse and Disks side by side](capturas/pulso-y-discos.png) | |
| Pulse and Disks | |

## Requirements

- **niri** (tested with 26.04).
- **To build**:
  - Rust 1.92 or newer;
  - GTK 4.14 or newer and gtk4-layer-shell 1.1 or newer;
  - GtkSourceView 5, poppler-glib, PAM, polkit and SQLite.
- **To run**:
  - PipeWire with WirePlumber;
  - NetworkManager, UPower and UDisks2;
  - GVfs, plus a few small tools (wl-clipboard, swayidle, brightnessctl…).
- A graphics card with hardware acceleration (niri does not render in software). In a
  virtual machine, turn on 3D: in QEMU/virt-manager, Virtio video with 3D acceleration
  and a SPICE display with OpenGL.
- systemd is optional: without it, Lumen uses elogind.

[DEPENDENCIAS.md](DEPENDENCIAS.md) has the exact commands to copy for **Arch, Fedora,
Void, Alpine and Debian/Ubuntu**. The text is in Spanish, but the commands are all you need.

## Install

```sh
git clone https://github.com/e00072844-ux/lumen-base.git
cd lumen-base
./instalar.sh
```

The installer doesn't need root. It does five things:
- checks that you have what's needed to build and, if something is missing, tells you what;
- builds Lumen;
- puts `lumen` and `lumen-sesion` in `~/.local/bin`;
- writes Lumen's niri configuration in `~/.config/lumen/` (your `~/.config/niri` is not touched);
- adds the apps to the launcher.

**Basic or full.** Lumen is the same program either way; what changes is which apps
show up in the launcher:

| | In the launcher |
|---|---|
| `./instalar.sh` (full) | Settings, Terminal, Files, Viewer, Text, Code, Pulse and Disks |
| `./instalar.sh --basico` | Settings, Terminal and Files |

Your choice is remembered when you update. To change it, run the installer again with
`--completo` (full) or `--basico` (basic).

**Try it in a window** without leaving your current session:

```sh
niri -c ~/.config/lumen/niri.kdl
```

**Log in to Lumen:**

- from a text console: run `lumen-sesion` (if your distribution does not put `~/.local/bin`
  in your PATH, as on Void, type `~/.local/bin/lumen-sesion`; the installer tells you);
- from your login screen: `sudo install -m644 lumen.desktop /usr/share/wayland-sessions/`
  (the installer creates `lumen.desktop` in this folder), then choose "Lumen".

**Optional extras:**

```sh
sudo ./saludo/instalar.sh            # Lumen's own login screen (greetd); --deshacer undoes it
fprintd-enroll                       # register a finger (without sudo)…
sudo ./saludo/huella.sh              # …and use it in the login and lock screens; --quitar removes it
```

To make Lumen's apps the defaults for folders and text files, run the two `xdg-mime`
lines that the installer prints at the end.

### Updating

```sh
git pull && ./instalar.sh
```

- If the new version needs another package, the installer says so before building
  (and [DEPENDENCIAS.md](DEPENDENCIAS.md) already lists it).
- Your `~/.config/lumen/niri.kdl` is kept. If the new version is different, the
  installer shows what changed and leaves it next to yours as `niri.kdl.nuevo`.
- Then log out and back in: the bar and panels that were running are still the old ones.

## Main shortcuts

`Super+Shift+/` shows them all. Most settings are changed in Settings, not in files.

| Shortcut | Action |
|---|---|
| `Super+Space` · `Super+D` | Launcher |
| `Super+S` | Control center |
| `Super+C` | Calendar |
| `Super+I` | Settings |
| `Super+V` · `Super+.` | Clipboard · emoji |
| `Super+Enter` · `Super+E` · `Super+P` | Terminal · Files · System monitor |
| `Super+Shift+S` · `Print` | Screenshot of an area |
| `Shift+Print` · `Ctrl+Shift+Print` | Record the screen · an area |
| `Super+Shift+W` | Wallpaper |
| `Super+Alt+L` | Lock |
| `Super+Shift+E` | Session menu (lock, suspend, log out, restart, power off) |
| `Super+Q` | Close window |

## Where things are

| Path | What |
|---|---|
| `~/.config/lumen/ajustes.conf` | Preferences (written by Settings) |
| `~/.config/lumen/niri.kdl` | niri configuration for Lumen; it includes `ajustes.kdl`, which Settings writes |
| `~/.config/lumen/instalacion` | `completo` or `basico` (remembered by the installer) |
| `~/.local/state/lumen/` | Logs and session state |
| `~/.local/state/neural-clip/` | Clipboard history |

`lumen` with no arguments starts the desktop. `lumen ayuda` lists every mode, and
`lumen msg <command>` controls the running desktop (it's what the shortcuts use).

### Uninstall

```sh
rm -f ~/.local/bin/lumen ~/.local/bin/lumen-sesion
rm -f ~/.local/share/applications/dev.lumen.*.desktop
rm -f ~/.local/share/icons/hicolor/scalable/apps/dev.lumen.*.svg
rm -rf ~/.config/lumen ~/.local/state/lumen ~/.local/state/neural-clip
```

If you installed the login screen, run `sudo ./saludo/instalar.sh --deshacer` first.

## Contributing

Issues and pull requests are welcome. Some notes:

- The code, its comments and the interface are in Spanish. There is no translation
  system yet: if you'd like to help with one, open an issue to talk about it first.
- Build with `cargo build`. Run the tests with `cargo test`.
- Every app has to fit in half the screen of a 1280 px laptop (about 620 px wide).
  `herramientas/medir-anchos.sh` checks it without opening anything on your screen.
- This repository is generated from the author's own tree, which also has apps that
  only make sense on the author's machines. Pull requests are welcome all the same;
  they are applied there by hand and come back here in the next update.

## License

[MIT](LICENSE)
