#!/usr/bin/env python3
"""Genera los iconos de las aplicaciones de LUMEN (iconos/dev.lumen.*.svg).

Todos comparten la misma base: cuadrado redondeado de 128 px con un degradado
propio, un brillo arriba y un símbolo blanco de trazo redondo. Cambiar algo
aquí y volver a ejecutar: python3 iconos/generar.py
"""
from pathlib import Path

DIR = Path(__file__).resolve().parent

# Trazo común del símbolo.
T = 'fill="none" stroke="#fff" stroke-width="7" stroke-linecap="round" stroke-linejoin="round"'
T5 = T.replace('stroke-width="7"', 'stroke-width="5"')
B = 'fill="#fff"'

def engranaje(dientes=8, fuera=34, dentro=26, hueco=11, cx=64, cy=64) -> str:
    """Contorno de un engranaje (con agujero) como trayecto SVG."""
    import math
    puntos = []
    paso = 2 * math.pi / dientes
    for i in range(dientes):
        a = i * paso
        # Diente: base ancha, punta algo más estrecha.
        for ang, r in ((a - paso * .30, dentro), (a - paso * .18, fuera), (a + paso * .18, fuera), (a + paso * .30, dentro)):
            puntos.append(f"{cx + r * math.cos(ang):.2f} {cy + r * math.sin(ang):.2f}")
    d = "M" + "L".join(puntos) + "Z"
    return d + f"M{cx + hueco} {cy}a{hueco} {hueco} 0 1 0 {-2 * hueco} 0a{hueco} {hueco} 0 1 0 {2 * hueco} 0Z"


ICONOS = {
    # id: (color arriba, color abajo, símbolo)
    "Ajustes": ("#6f7a8c", "#3d4452", f'''
      <path d="{engranaje()}" fill="#fff" fill-rule="evenodd"/>'''),
    "Terminal": ("#3a3a42", "#1b1b1f", f'''
      <path d="M38 48l16 16-16 16" fill="none" stroke="#8ff0a4" stroke-width="8" stroke-linecap="round" stroke-linejoin="round"/>
      <path d="M62 82h28" {T}/>'''),
    "Archivos": ("#62a0ea", "#1c71d8", f'''
      <path d="M32 46a6 6 0 0 1 6-6h16l7 8h29a6 6 0 0 1 6 6v28a6 6 0 0 1-6 6H38a6 6 0 0 1-6-6z" {T}/>
      <path d="M32 58h64" {T5}/>'''),
    "Visor": ("#c061cb", "#613583", f'''
      <rect x="30" y="36" width="68" height="56" rx="9" {T}/>
      <path d="M34 84l20-20 14 14 9-9 17 17" {T5}/>
      <circle cx="80" cy="54" r="6" {B}/>'''),
    "Pulso": ("#57e389", "#26a269", f'''
      <path d="M28 66h16l8-20 12 40 10-28 6 8h20" {T}/>'''),
    "Disco": ("#9a9996", "#5e5c64", f'''
      <rect x="32" y="40" width="64" height="48" rx="10" {T}/>
      <path d="M32 70h64" {T5}/>
      <circle cx="82" cy="79" r="4" fill="#8ff0a4"/>'''),
    "Texto": ("#5e5c64", "#3d3846", f'''
      <path d="M38 40h52M38 56h52M38 72h32M38 88h20" {T}/>
      <path d="M78 90l4-12 16-16 8 8-16 16z" fill="#78aeed"/>'''),
    "BIAcodigo": ("#33b8a5", "#1a5fb4", f'''
      <path d="M50 44L30 64l20 20M78 44l20 20-20 20" {T}/>
      <path d="M70 38L58 90" {T5}/>
      <circle cx="96" cy="36" r="7" {B}/>'''),
    "Anotar": ("#f5c211", "#e66100", f'''
      <rect x="28" y="36" width="60" height="50" rx="8" {T5}/>
      <path d="M62 96l5-15 26-26 10 10-26 26z" fill="#fff" stroke="#e66100" stroke-width="3" stroke-linejoin="round"/>'''),
}


def svg(arriba: str, abajo: str, simbolo: str) -> str:
    return f'''<svg xmlns="http://www.w3.org/2000/svg" width="128" height="128" viewBox="0 0 128 128">
  <defs>
    <linearGradient id="f" x1="0" y1="0" x2="0.35" y2="1">
      <stop offset="0" stop-color="{arriba}"/>
      <stop offset="1" stop-color="{abajo}"/>
    </linearGradient>
    <linearGradient id="b" x1="0" y1="0" x2="0" y2="1">
      <stop offset="0" stop-color="#fff" stop-opacity=".22"/>
      <stop offset=".5" stop-color="#fff" stop-opacity="0"/>
    </linearGradient>
  </defs>
  <rect x="8" y="10" width="112" height="112" rx="28" fill="#000" opacity=".25"/>
  <rect x="8" y="6" width="112" height="112" rx="28" fill="url(#f)"/>
  <rect x="8" y="6" width="112" height="112" rx="28" fill="url(#b)"/>
  <rect x="8.75" y="6.75" width="110.5" height="110.5" rx="27.25" fill="none" stroke="#fff" stroke-opacity=".12" stroke-width="1.5"/>
  <g transform="translate(0 -2)">{simbolo}
  </g>
</svg>
'''


if __name__ == "__main__":
    for nombre, (a, b, s) in ICONOS.items():
        (DIR / f"dev.lumen.{nombre}.svg").write_text(svg(a, b, s))
    print(f"{len(ICONOS)} iconos en {DIR}")
