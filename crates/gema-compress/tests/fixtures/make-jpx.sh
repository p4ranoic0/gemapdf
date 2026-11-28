#!/bin/sh
# Fixtures JPEG 2000 de tests/jpx.rs: fuentes sintéticas, OpenJPEG 2.5.4.
# Miden más de 300 px para que la heurística de sellos no las preserve.
set -eu
cd "$(dirname "$0")"
OPJ_COMPRESS=${OPJ_COMPRESS:-/opt/homebrew/bin/opj_compress}
jpx_tmp=$(mktemp -d)
trap 'rm -rf "$jpx_tmp"' EXIT HUP INT TERM
python3 - "$jpx_tmp" <<'PY'
from pathlib import Path
import sys
out = Path(sys.argv[1])
w, h = 400, 320
for name, c in [('rgb', 3), ('gray', 1)]:
    data = bytearray()
    for y in range(h):
        for x in range(w):
            # Degradado con grano (semilla fija): pesa como un escaneo, no como un vector.
            seed = (x * 73856093 ^ y * 19349663) & 0xFFFF
            base = [x * 255 // w, y * 255 // h, (x + y) * 255 // (w + h)]
            data.extend(min(255, base[k] * 3 // 4 + seed % 48) for k in range(c))
    (out / (name + '.pnm')).write_bytes(f'P{6 if c == 3 else 5}\n{w} {h}\n255\n'.encode() + data)
PY
"$OPJ_COMPRESS" -i "$jpx_tmp/rgb.pnm" -o jpx-rgb-400x320.jp2 -I -n 6 -b 64,64 -p LRCP -r 20
"$OPJ_COMPRESS" -i "$jpx_tmp/gray.pnm" -o jpx-gray-400x320.jp2 -I -n 6 -b 64,64 -p LRCP -r 20
# Fuera del perfil de gema-jpx (5/3 reversible).
"$OPJ_COMPRESS" -i "$jpx_tmp/rgb.pnm" -o jpx-rev53-400x320.jp2 -n 6 -b 64,64 -p LRCP -r 20
