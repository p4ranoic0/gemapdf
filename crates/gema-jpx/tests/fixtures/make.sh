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
                      ('gray-200x100',200,100,1), ('tiny-1x1',1,1,3), ('wide-65x1',65,1,3)]:
    data = bytearray()
    for y in range(h):
        for x in range(w):
            if name.startswith('text'):
                v = 0 if 20 <= x < 620 and 20 <= y < 460 and y % 30 < 14 and x % 11 < 4 else 255
                data.extend([v]*c)
            else:
                data.extend(((x*3 + y*5 + k*71) % 256 for k in range(c)))
    (out / (name+'.pnm')).write_bytes(f'P{6 if c==3 else 5}\n{w} {h}\n255\n'.encode()+data)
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
"$OPJ_COMPRESS" -i "$jpx_tmp/grad-257x131.pnm" -o rpcl.jp2 -I -n 6 -b 64,64 -p RPCL -r 20
"$OPJ_COMPRESS" -i "$jpx_tmp/grad-257x131.pnm" -o sop.jp2 -I -n 6 -b 64,64 -p LRCP -r 20 -SOP
