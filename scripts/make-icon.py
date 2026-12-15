#!/usr/bin/env python3
"""Genera el icono de Butake Live: la marca de Butake en pixel-art, en naranja.

Es la contraparte naranja del icono de Butake (fondo verde oscuro #0f2922 y
símbolo verde #19d79f): mismos brillo y saturación con el tono girado al
naranja. El símbolo se pasa a una rejilla de 48 celdas y se dibuja con
píxeles cuadrados, con una sombra de una celda; las esquinas del fondo
también van escalonadas.

No necesita dependencias (sólo la biblioteca estándar). Escribe:
  resources/windows/butake-live.ico   Windows (16 a 256 px, PNG dentro del ICO)
  resources/AppIcon.icns              macOS (sólo si existe `iconutil`)
  docs/icon.png                       vista previa de 512 px

Uso: ./scripts/make-icon.py [vista-previa.png]
"""
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib
from pathlib import Path

BACKGROUND = (0x29, 0x1B, 0x0F)  # contraparte de #0f2922
SYMBOL = (0xD7, 0x72, 0x19)  # contraparte de #19d79f
SHADOW = (0x5C, 0x30, 0x10)  # sombra de una celda abajo a la derecha

# Marca de Butake (la misma de los demás productos), en su sistema de
# coordenadas; `MARK_TRANSFORM` la lleva al icono de 64×64.
PATHS = [
    "M290.06 802.37c-53.04.03-105.24.12-157.43.03-7.16 0-15.68 1.65-19.3-7.06-3.63-8.74 3.47-13.35 8.7-18.47 34.9-34.08 70.11-67.86 104.45-102.5 9.7-9.78 19.88-12.9 33.16-12.78 70.63.6 141.26.74 211.88.54 45.54-.12 85-30.4 93.73-70.92 10.76-49.95-19.33-96.1-70.34-108.09-7.82-1.84-15.7-2.1-23.64-2.08l-171.9.26c-3.12 0-6.24-.12-9.36-.02-5.42.16-10.37-.82-12.83-6.32-2.5-5.62 1.68-9.21 4.94-12.5a3636 3636 0 0 1 44.17-43.66c20.11-19.59 40.46-38.94 60.5-58.6 5.4-5.3 11.2-7.9 18.92-7.67 28.9.9 57.82-.7 86.73 1.56 103.3 8.04 193.67 83.66 210.82 181.36 14.37 81.78-11.46 151.14-73.23 206.48-38.33 34.33-84 53.08-134.98 58.87a276 276 0 0 1-30.55 1.62c-57.86.1-115.73-.01-174.44-.05m0 0",
    "M596.73 371.52c-29.36-15.47-59.44-26.7-92.11-29.92-4.67-.46-8.32-2.43-8.9-7.5-.68-5.73 3.48-8 7.96-9.46 17.67-5.76 33.01-15.1 44.75-29.65 42.8-53.07 13.28-130.96-55.08-145.61a82 82 0 0 0-17.7-1.9c-19 .08-38-.03-57 .08-7.3.05-11.43-3.3-11.45-10.58q-.21-60.4-.15-120.8c0-8.56 6.21-10.04 12.86-10.14 14.46-.2 28.92-.11 43.38-.12 43.6-.02 85.03 9.2 123.18 30.57 60.78 34.04 101.53 84.38 116.15 152.9 15.84 74.3-2.87 140.33-54.57 196.47-10.2 11.08-14.65 11.2-26.67 1.9-7.65-5.91-15.83-10.99-24.65-16.24m0 0",
    "m94.27 656.02-.06-286.62c0-15.2 1.74-16.92 17.13-16.91l109.71.01c12.83.01 14.58 1.63 14.6 14.77.1 46.5.07 92.99.07 139.48 0 39.97-.42 79.95.17 119.92.19 12.8-3.18 21.95-12.95 31.08-34.58 32.32-68 65.87-101.87 98.95-3.04 2.96-5.94 6.14-9.3 8.71-7.63 5.86-16.22 2.2-17.35-7.34-.43-3.64-.17-7.36-.17-11.05zm0 0",
    "M379.75 199.86c8.82-.21 11.5 3.85 11.44 11.66-.25 39.12-.19 78.24-.1 117.35.02 4.84-1.18 8.7-4.8 12.1-37.04 34.69-73.12 70.35-109.15 106.08a98 98 0 0 1-4.96 4.65c-4.4 3.79-9.37 5.48-14.9 2.86-5.27-2.5-5.24-7.48-5.24-12.44q0-95.25-.06-190.5 0-19.13-.32-38.25c-.16-9.6 2.12-12.32 11.7-12.36 24.37-.13 48.75.03 73.13-.15 14.16-.11 28.32-.66 43.26-1m0 0",
]
MARK_TRANSFORM = (12.020, 11.866, 0.049810)  # traslación x, y; escala

# Geometría en unidades de un icono de 1024 (rejilla de macOS: 824 con 100 de margen).
BODY = 100.0
BODY_SIZE = 824.0
RADIUS = 14.0 / 64.0  # el mismo radio relativo del icono de Butake
GRID = 48  # celdas a lo ancho del icono
ZOOM = 1.15  # la marca, algo más grande que en el icono de Butake: más celdas para sus cortes
THRESHOLD = 0.62  # cobertura mínima de una celda: deja ver los cortes en diagonal


def tokens(d):
    return re.findall(r"[A-Za-z]|-?(?:\d+\.?\d*|\.\d+)(?:e-?\d+)?", d)


def flatten(d, steps=12):
    """Polígonos de un `d` de SVG (M m L l C c Q q A a Z z; los arcos, como rectas)."""
    polys, poly = [], []
    toks = tokens(d)
    i, cmd = 0, None
    x = y = sx = sy = 0.0

    def num():
        nonlocal i
        v = float(toks[i])
        i += 1
        return v

    while i < len(toks):
        if toks[i].isalpha():
            cmd = toks[i]
            i += 1
            if cmd in "zZ":
                if poly:
                    polys.append(poly)
                poly = []
                x, y = sx, sy
                continue
        rel = cmd.islower()
        c = cmd.lower()
        ox, oy = (x, y) if rel else (0.0, 0.0)
        if c == "m":
            x, y = ox + num(), oy + num()
            if len(poly) > 2:
                polys.append(poly)
            poly = [(x, y)]
            sx, sy = x, y
            cmd = "l" if rel else "L"
        elif c == "l":
            x, y = ox + num(), oy + num()
            poly.append((x, y))
        elif c == "c":
            x1, y1, x2, y2 = ox + num(), oy + num(), ox + num(), oy + num()
            ex, ey = ox + num(), oy + num()
            for k in range(1, steps + 1):
                t = k / steps
                u = 1 - t
                poly.append((
                    u**3 * x + 3 * u * u * t * x1 + 3 * u * t * t * x2 + t**3 * ex,
                    u**3 * y + 3 * u * u * t * y1 + 3 * u * t * t * y2 + t**3 * ey,
                ))
            x, y = ex, ey
        elif c == "q":
            x1, y1, ex, ey = ox + num(), oy + num(), ox + num(), oy + num()
            for k in range(1, steps + 1):
                t = k / steps
                u = 1 - t
                poly.append((u * u * x + 2 * u * t * x1 + t * t * ex, u * u * y + 2 * u * t * y1 + t * t * ey))
            x, y = ex, ey
        elif c == "a":
            for _ in range(5):
                num()
            x, y = ox + num(), oy + num()
            poly.append((x, y))
        else:
            raise ValueError(f"comando no admitido: {cmd}")
    if len(poly) > 2:
        polys.append(poly)
    return polys


def inside(polys, px, py):
    hit = False
    for poly in polys:
        n = len(poly)
        for k in range(n):
            (x0, y0), (x1, y1) = poly[k], poly[(k + 1) % n]
            if (y0 > py) != (y1 > py) and px < x0 + (py - y0) * (x1 - x0) / (y1 - y0):
                hit = not hit
    return hit


def mark_cells():
    """Celdas de la rejilla que cubre el símbolo (más de la mitad de la celda)."""
    tx, ty, sc = MARK_TRANSFORM
    polys = []
    for d in PATHS:
        for poly in flatten(d):
            polys.append([
                (0.5 + ((tx + px * sc) / 64.0 - 0.5) * ZOOM, 0.5 + ((ty + py * sc) / 64.0 - 0.5) * ZOOM)
                for px, py in poly
            ])
    cell = 1.0 / GRID
    samples = 6
    cells = set()
    for r in range(GRID):
        for c in range(GRID):
            hits = sum(
                inside(polys, (c + (i + 0.5) / samples) * cell, (r + (j + 0.5) / samples) * cell)
                for i in range(samples)
                for j in range(samples)
            )
            if hits > THRESHOLD * samples * samples:
                cells.add((c, r))
    return cells


def body_cells():
    """Celdas del fondo: un cuadrado redondeado con las esquinas escalonadas."""
    cells = set()
    rad = RADIUS * GRID
    for r in range(GRID):
        for c in range(GRID):
            cx, cy = c + 0.5, r + 0.5
            qx = max(rad - cx, 0.0, cx - (GRID - rad))
            qy = max(rad - cy, 0.0, cy - (GRID - rad))
            if qx * qx + qy * qy <= rad * rad:
                cells.add((c, r))
    return cells


def art():
    """Color de cada celda de la rejilla (o None si es transparente)."""
    body, mark = body_cells(), mark_cells()
    grid = {}
    for cell in body:
        grid[cell] = BACKGROUND
    for c, r in mark:
        shadow = (c + 1, r + 1)
        if shadow in body and shadow not in mark:
            grid[shadow] = SHADOW
    for cell in mark:
        grid[cell] = SYMBOL
    return grid


def render(size, grid):
    """Píxeles RGBA (bytes) del icono a `size`×`size`."""
    k = 1024.0 / size
    cell = BODY_SIZE / GRID
    out = bytearray()
    for py in range(size):
        y0, y1 = py * k, (py + 1) * k
        for px in range(size):
            x0, x1 = px * k, (px + 1) * k
            acc = [0.0, 0.0, 0.0, 0.0]
            c0, c1 = int((x0 - BODY) // cell), int((x1 - BODY) // cell)
            r0, r1 = int((y0 - BODY) // cell), int((y1 - BODY) // cell)
            for r in range(r0, r1 + 1):
                for c in range(c0, c1 + 1):
                    color = grid.get((c, r))
                    if color is None:
                        continue
                    cx0, cy0 = BODY + c * cell, BODY + r * cell
                    w = max(0.0, min(x1, cx0 + cell) - max(x0, cx0))
                    h = max(0.0, min(y1, cy0 + cell) - max(y0, cy0))
                    a = w * h / (k * k)
                    for i in range(3):
                        acc[i] += color[i] * a
                    acc[3] += a
            alpha = min(1.0, acc[3])
            if alpha <= 0:
                out += b"\0\0\0\0"
            else:
                out += bytes(min(255, round(acc[i] / acc[3])) for i in range(3)) + bytes([round(255 * alpha)])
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
    grid = art()
    cache = {}

    def image(size):
        if size not in cache:
            cache[size] = png(size, render(size, grid))
        return cache[size]

    if len(sys.argv) > 1:
        Path(sys.argv[1]).write_bytes(image(512))
        print(f"Vista previa: {sys.argv[1]}")
        return

    out = root / "resources" / "windows" / "butake-live.ico"
    out.write_bytes(ico([(s, image(s)) for s in (16, 24, 32, 48, 64, 128, 256)]))
    print(f"Listo: {out}")
    (root / "docs" / "icon.png").write_bytes(image(512))
    print(f"Listo: {root / 'docs' / 'icon.png'}")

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
