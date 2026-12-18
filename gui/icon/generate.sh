#!/usr/bin/env bash
# Regenerates the icon files from loadcraft.svg. On macOS only; needs Python with Pillow.
set -euo pipefail
cd "$(dirname "$0")"
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
sips -s format png loadcraft.svg --out "$tmp/icon.png" > /dev/null
python3 - "$tmp" <<'PY'
import sys, os
from PIL import Image
tmp = sys.argv[1]
icon = Image.open(f"{tmp}/icon.png").convert("RGBA")
assert icon.size == (1024, 1024)
resize = lambda i, n: i.resize((n, n), Image.LANCZOS)
os.mkdir(f"{tmp}/loadcraft.iconset")
for n in (16, 32, 128, 256, 512):
    resize(icon, n).save(f"{tmp}/loadcraft.iconset/icon_{n}x{n}.png")
    resize(icon, 2 * n).save(f"{tmp}/loadcraft.iconset/icon_{n}x{n}@2x.png")
# Windows and Linux icons have no margin around the tile
tile = icon.crop((84, 84, 940, 940))
sizes = (16, 20, 24, 32, 40, 48, 64, 128, 256)
resize(tile, 256).save("loadcraft.ico", sizes=[(n, n) for n in sizes], append_images=[resize(tile, n) for n in sizes[:-1]])
resize(tile, 256).save("loadcraft.png", optimize=True)
PY
iconutil -c icns "$tmp/loadcraft.iconset" -o loadcraft.icns
