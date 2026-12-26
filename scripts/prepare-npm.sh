#!/usr/bin/env bash
# Prepara los tres artefactos para la rama npm, sin git ni publicación.
# Uso: bash scripts/prepare-npm.sh <crates/gema-wasm> <destino>
set -euo pipefail
[[ $# == 2 ]] || { echo 'Uso: prepare-npm.sh <crates/gema-wasm> <destino>' >&2; exit 1; }
wasm_root=$1
destination=$2
files=(gema_wasm_bg.wasm gema_wasm.js gema_wasm.d.ts gema_wasm_bg.wasm.d.ts package.json README.md)
# Validar antes de copiar: un build parcial no debe dejar un paquete publicable.
for variant in '' compress edit; do
  source_dir="$wasm_root/pkg${variant:+-$variant}"
  for file in "${files[@]}"; do
    file=${file/gema_wasm/gema_wasm${variant:+_$variant}}
    [[ -f $source_dir/$file ]] || { echo "Falta $source_dir/$file" >&2; exit 1; }
  done
done
mkdir -p "$destination/compress" "$destination/edit"
for file in "${files[@]}"; do cp "$wasm_root/pkg/$file" "$destination/$file"; done
cp "$wasm_root/pkg-compress/"* "$destination/compress/"
cp "$wasm_root/pkg-edit/"* "$destination/edit/"
cp "$wasm_root/LICENSE-APACHE" "$wasm_root/LICENSE-MIT" "$destination/"
python3 "$(dirname "$0")/third-party-notices.py" > "$destination/THIRD_PARTY_NOTICES.md"
python3 - "$destination/package.json" <<'PY'
import json, pathlib, sys
path = pathlib.Path(sys.argv[1])
package = json.loads(path.read_text())
package['files'] += ['THIRD_PARTY_NOTICES.md', 'compress/', 'edit/']
package['exports'] = {
    '.': {'types': './gema_wasm.d.ts', 'default': './gema_wasm.js'},
    './compress': {'types': './compress/gema_wasm_compress.d.ts', 'default': './compress/gema_wasm_compress.js'},
    './edit': {'types': './edit/gema_wasm_edit.d.ts', 'default': './edit/gema_wasm_edit.js'},
    './*': './*',
}
path.write_text(json.dumps(package, indent=2) + '\n')
PY
