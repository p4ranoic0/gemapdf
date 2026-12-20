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
# RAW planar CMYK: degradado con grano y parches conocidos, sin alfa.
planes = [bytearray() for _ in range(4)]
for y in range(h):
    for x in range(w):
        seed = (x * 73856093 ^ y * 19349663) & 0xFFFF
        sample = [min(255, base * 3 // 4 + seed % 48) for base in
                  [x * 255 // w, y * 255 // h, (x + y) * 255 // (w + h), 80]]
        if 64 <= y < 192:
            if 64 <= x < 192:
                sample = [255, 0, 0, 0]  # cian puro
            elif 224 <= x < 352:
                sample = [50, 100, 150, 40]  # comprueba también K
        for plane, value in zip(planes, sample):
            plane.append(value)
(out / 'cmyk.raw').write_bytes(b''.join(planes))
PY
"$OPJ_COMPRESS" -i "$jpx_tmp/rgb.pnm" -o jpx-rgb-400x320.jp2 -I -n 6 -b 64,64 -p LRCP -r 20
"$OPJ_COMPRESS" -i "$jpx_tmp/gray.pnm" -o jpx-gray-400x320.jp2 -I -n 6 -b 64,64 -p LRCP -r 20
# Ondícula 5/3 reversible (también debe recomprimirse).
"$OPJ_COMPRESS" -i "$jpx_tmp/rgb.pnm" -o jpx-rev53-400x320.jp2 -n 6 -b 64,64 -p LRCP -r 20
# Codestream crudo: el /ColorSpace PDF indica CMYK; no hay caja JP2 colr.
# Seis capas, RLCP y MCT en los tres primeros canales; K no es alfa.
# Rejilla de 12 tiles con bordes truncados y tile-parts por resolución.
"$OPJ_COMPRESS" -i "$jpx_tmp/cmyk.raw" -F 400,320,4,8,u -o jpx-cmyk-400x320.j2k -I -n 6 -b 32,32 -p RLCP -r 80,60,50,40,30,20 -mct 1 -t 128,128 -TP R
