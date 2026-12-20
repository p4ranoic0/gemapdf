#!/bin/sh
# Synthetic sources only. OpenJPEG 2.5.4; Python standard library.
set -eu
cd "$(dirname "$0")"
OPJ_COMPRESS=${OPJ_COMPRESS:-/opt/homebrew/bin/opj_compress}
jpx_tmp=$(mktemp -d)
trap 'rm -rf "$jpx_tmp"' EXIT HUP INT TERM
python3 - "$jpx_tmp" <<'PY'
from pathlib import Path
import sys
out = Path(sys.argv[1])
for name, w, h, c in [('grad-257x131',257,131,3), ('text-640x480',640,480,3),
                      ('gray-200x100',200,100,1), ('tiny-1x1',1,1,3), ('wide-65x1',65,1,3),
                      ('tiles-source',400,320,3)]:
    data = bytearray()
    for y in range(h):
        for x in range(w):
            if name.startswith('text'):
                v = 0 if 20 <= x < 620 and 20 <= y < 460 and y % 30 < 14 and x % 11 < 4 else 255
                data.extend([v]*c)
            else:
                data.extend(((x*3 + y*5 + k*71) % 256 for k in range(c)))
    (out / (name+'.pnm')).write_bytes(f'P{6 if c==3 else 5}\n{w} {h}\n255\n'.encode()+data)
# Four raw planar channels: the first three use the RGB gradient, K is distinct.
# MCT transforms only the first three; the fourth must survive unchanged.
for name, w, h in [('cmyk',257,131), ('tile-cmyk',400,320)]:
    planes = [bytearray() for _ in range(4)]
    for y in range(h):
        for x in range(w):
            sample = [(x*3 + y*5 + k*71) % 256 for k in range(3)] + [(x + 2*y) % 128]
            for plane, value in zip(planes, sample):
                plane.append(value)
    (out / (name+'.raw')).write_bytes(b''.join(planes))
PY
for name in grad-257x131 text-640x480 gray-200x100 tiny-1x1 wide-65x1; do
    # OpenJPEG disallows -n 6 when min(width,height) < 32.
    n=6
    case "$name" in tiny-*|wide-*) n=1 ;; esac
    "$OPJ_COMPRESS" -i "$jpx_tmp/$name.pnm" -o "$name.jp2" -I -n "$n" -b 64,64 -p LRCP -r 20
done
"$OPJ_COMPRESS" -i "$jpx_tmp/grad-257x131.pnm" -o rev53.jp2 -n 6 -b 64,64 -p LRCP -r 20
"$OPJ_COMPRESS" -i "$jpx_tmp/grad-257x131.pnm" -o tiles.jp2 -I -n 6 -b 64,64 -p LRCP -r 20 -t 64,64
"$OPJ_COMPRESS" -i "$jpx_tmp/grad-257x131.pnm" -o layers.jp2 -I -n 6 -b 64,64 -p LRCP -r 40,20,10
# Small multi-layer fixtures (<30 KB each), including six layers as in PDFs.
"$OPJ_COMPRESS" -i "$jpx_tmp/grad-257x131.pnm" -o rlcp-rgb.jp2 -I -n 6 -b 64,64 -p RLCP -r 80,60,40,30,20,10 -mct 1
"$OPJ_COMPRESS" -i "$jpx_tmp/cmyk.raw" -F 257,131,4,8,u -o rlcp-cmyk.j2k -I -n 6 -b 64,64 -p RLCP -r 80,60,40,30,20,10 -mct 1
for progression in RPCL PCRL CPRL; do
    name=$(echo "$progression" | tr '[:upper:]' '[:lower:]')
    "$OPJ_COMPRESS" -i "$jpx_tmp/grad-257x131.pnm" -o "$name-layers.jp2" -I -n 6 -b 64,64 -p "$progression" -r 40,20,10 -mct 1
done
"$OPJ_COMPRESS" -i "$jpx_tmp/grad-257x131.pnm" -o rpcl.jp2 -I -n 6 -b 64,64 -p RPCL -r 20
"$OPJ_COMPRESS" -i "$jpx_tmp/grad-257x131.pnm" -o sop.jp2 -I -n 6 -b 64,64 -p LRCP -r 20 -SOP
# 400x320 is not divisible by the tile grid. Tile-parts are split by resolution,
# with RLCP quality layers and MCT on RGB / the first three CMYK components.
"$OPJ_COMPRESS" -i "$jpx_tmp/tiles-source.pnm" -o tiles-rgb.jp2 -I -n 6 -b 64,64 -p RLCP -r 20 -t 128,128 -mct 1
"$OPJ_COMPRESS" -i "$jpx_tmp/tiles-source.pnm" -o parts-rgb.jp2 -I -n 6 -b 64,64 -p RLCP -r 80,40,20 -t 128,128 -TP R -mct 1
"$OPJ_COMPRESS" -i "$jpx_tmp/tile-cmyk.raw" -F 400,320,4,8,u -o parts-cmyk.j2k -I -n 6 -b 64,64 -p RLCP -r 80,40,20 -t 128,128 -TP R -mct 1
"$OPJ_COMPRESS" -i "$jpx_tmp/tile-cmyk.raw" -F 400,320,4,8,u -o parts-cmyk-32.j2k -I -n 6 -b 32,32 -p RLCP -r 80,40,20 -t 128,128 -TP R -mct 1
# Odd tile boundaries, clipped first tile, non-zero image and grid origins.
"$OPJ_COMPRESS" -i "$jpx_tmp/tiles-source.pnm" -o odd-tiles-rgb.jp2 -I -n 6 -b 64,64 -p RLCP -r 80,40,20 -t 127,113 -d 3,5 -T 1,2 -TP R -mct 1
# Non-zero precinct-grid coordinates, still one precinct per tile/resolution.
"$OPJ_COMPRESS" -i "$jpx_tmp/tiles-source.pnm" -o shifted-tiles-rgb.jp2 -I -n 6 -b 32,32 -p RLCP -r 80,40,20 -t 127,113 -d 32769,5 -T 32767,2 -TP R -mct 1
# The reversible wavelet requires no quantization and inverse RCT.
"$OPJ_COMPRESS" -i "$jpx_tmp/tiles-source.pnm" -o parts-rgb-rev.jp2 -n 6 -b 64,64 -p RLCP -r 80,40,20 -t 127,113 -TP R -mct 1
"$OPJ_COMPRESS" -i "$jpx_tmp/tile-cmyk.raw" -F 400,320,4,8,u -o parts-cmyk-rev.j2k -n 6 -b 64,64 -p RLCP -r 80,40,20 -t 128,128 -TP R -mct 1
# One-pixel right/bottom tiles at odd coordinates exercise the 5/3 singleton.
"$OPJ_COMPRESS" -i "$jpx_tmp/tiles-source.pnm" -o singletons-rev.jp2 -n 6 -b 32,32 -p RLCP -r 80,40,20 -t 133,319 -TP R -mct 1
