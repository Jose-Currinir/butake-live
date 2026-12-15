#!/usr/bin/env python3
"""Genera el icono de Butake Live: una «B» en pixel-art con un punto de directo,
sobre un cuadrado redondeado naranja.

No necesita dependencias (sólo la biblioteca estándar). Escribe:
  resources/windows/butake-live.ico   Windows (16 a 256 px, PNG dentro del ICO)
  resources/AppIcon.icns              macOS (sólo si existe `iconutil`)

Uso: ./scripts/make-icon.py [vista-previa.png]
"""
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

BACKGROUND_TOP = (255, 122, 26)  # naranja
BACKGROUND_BOTTOM = (226, 59, 37)  # rojo anaranjado
OUTLINE = (150, 36, 20)
INKS = {
    "W": (255, 255, 255),  # la B
    "Y": (255, 214, 10),  # punto de directo
}

# «B» de 7×9 celdas y el punto de directo arriba a la derecha.
ART = [
    ".......YY",
    "WWWWW..YY",
    "WW..WW...",
    "WW..WW...",
    "WWWWW....",
    "WW..WW...",
    "WW...WW..",
    "WW...WW..",
    "WWWWWW...",
]

# Geometría en unidades de un icono de 1024 (rejilla de iconos de macOS: 824 con 100 de margen).
BODY = (100.0, 100.0, 924.0, 924.0)
RADIUS = 185.0
BORDER = 6.0
PITCH = 62.0
CELL = 56.0


def overlap(a0, a1, b0, b1):
    return max(0.0, min(a1, b1) - max(a0, b0))


def rounded_coverage(x, y, s, box, radius):
    """Cobertura aproximada (0..1) del píxel [x, x+s)² por un cuadrado redondeado."""
    cx, cy = x + s / 2, y + s / 2
    x0, y0, x1, y1 = box
    qx = max(x0 + radius - cx, 0.0, cx - (x1 - radius))
    qy = max(y0 + radius - cy, 0.0, cy - (y1 - radius))
    inside = min(cx - x0, x1 - cx, cy - y0, y1 - cy)
    if qx > 0 and qy > 0:
        dist = (qx * qx + qy * qy) ** 0.5 - radius
    else:
        dist = -inside
    return min(1.0, max(0.0, 0.5 - dist / s))


def render(size):
    """Píxeles RGBA (bytes) del icono a `size`×`size`."""
    k = 1024.0 / size  # unidades de 1024 por píxel
    width = PITCH * (len(ART[0]) - 1) + CELL
    height = PITCH * (len(ART) - 1) + CELL
    ox, oy = (1024.0 - width) / 2, (1024.0 - height) / 2
    cells = [
        (ox + c * PITCH, oy + r * PITCH, INKS[ch])
        for r, row in enumerate(ART)
        for c, ch in enumerate(row)
        if ch in INKS
    ]
    inner = (BODY[0] + BORDER, BODY[1] + BORDER, BODY[2] - BORDER, BODY[3] - BORDER)
    out = bytearray()
    for py in range(size):
        y = py * k
        t = min(1.0, max(0.0, (y - BODY[1]) / (BODY[3] - BODY[1])))
        bg = tuple(BACKGROUND_TOP[i] + (BACKGROUND_BOTTOM[i] - BACKGROUND_TOP[i]) * t for i in range(3))
        row_cells = [c for c in cells if c[1] < y + k and c[1] + CELL > y]
        for px in range(size):
            x = px * k
            body = rounded_coverage(x, y, k, BODY, RADIUS)
            if body <= 0:
                out += b"\0\0\0\0"
                continue
            fill = rounded_coverage(x, y, k, inner, RADIUS - BORDER)
            color = [OUTLINE[i] + (bg[i] - OUTLINE[i]) * fill for i in range(3)]
            for cx, cy, ink in row_cells:
                a = overlap(x, x + k, cx, cx + CELL) * overlap(y, y + k, cy, cy + CELL) / (k * k)
                if a > 0:
                    color = [color[i] + (ink[i] - color[i]) * a for i in range(3)]
            out += bytes(round(c) for c in color) + bytes([round(255 * body)])
    return bytes(out)


def png(size, rgba):
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    rows = b"".join(b"\0" + rgba[y * size * 4 : (y + 1) * size * 4] for y in range(size))
    header = struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0)
    return b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header) + chunk(b"IDAT", zlib.compress(rows, 9)) + chunk(b"IEND", b"")


def ico(images):
    """ICO con las imágenes en PNG (admitido desde Windows Vista)."""
    head = struct.pack("<HHH", 0, 1, len(images))
    offset = 6 + 16 * len(images)
    entries, blobs = b"", b""
    for size, data in images:
        dim = 0 if size >= 256 else size
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset + len(blobs))
        blobs += data
    return head + entries + blobs


def main():
    root = Path(__file__).resolve().parent.parent
    cache = {}

    def image(size):
        if size not in cache:
            cache[size] = png(size, render(size))
        return cache[size]

    if len(sys.argv) > 1:
        Path(sys.argv[1]).write_bytes(image(512))
        print(f"Vista previa: {sys.argv[1]}")
        return

    out = root / "resources" / "windows" / "butake-live.ico"
    out.write_bytes(ico([(s, image(s)) for s in (16, 24, 32, 48, 64, 128, 256)]))
    print(f"Listo: {out}")

    if shutil.which("iconutil"):
        with tempfile.TemporaryDirectory() as tmp:
            iconset = Path(tmp) / "AppIcon.iconset"
            iconset.mkdir()
            for size in (16, 32, 128, 256, 512):
                for scale in (1, 2):
                    name = f"icon_{size}x{size}{'@2x' if scale == 2 else ''}.png"
                    (iconset / name).write_bytes(image(size * scale))
            icns = root / "resources" / "AppIcon.icns"
            subprocess.run(["iconutil", "-c", "icns", str(iconset), "-o", str(icns)], check=True)
            print(f"Listo: {icns}")


if __name__ == "__main__":
    main()
