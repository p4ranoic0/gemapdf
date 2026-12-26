#!/usr/bin/env bash
# Requiere los tres builds de scripts/wasm-size-gate.sh; no publica nada.
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
temp_dir=$(mktemp -d "${TMPDIR:-/tmp}/gemapdf-npm-test.XXXXXX")
trap 'rm -rf "$temp_dir"' EXIT
bash "$root/scripts/prepare-npm.sh" "$root/crates/gema-wasm" "$temp_dir/package"
cd "$temp_dir/package"
npm pack --dry-run --json > "$temp_dir/pack.json"
python3 - "$temp_dir/pack.json" <<'PY'
import json, sys
files = {f['path'] for f in json.load(open(sys.argv[1]))[0]['files']}
for directory, name in [('', 'gema_wasm'), ('compress/', 'gema_wasm_compress'), ('edit/', 'gema_wasm_edit')]:
    for suffix in ['.js', '.d.ts', '_bg.wasm']:
        assert directory + name + suffix in files, (directory, suffix, files)
for name in ['LICENSE-APACHE', 'LICENSE-MIT', 'THIRD_PARTY_NOTICES.md']:
    assert name in files, (name, files)
notices = open('THIRD_PARTY_NOTICES.md', encoding='utf-8').read()
for text in ['`lopdf` 0.43', '`jpeg-encoder`', 'Independent JPEG Group', 'WHATWG', 'UNICODE LICENSE']:
    assert text in notices, text
print('npm pack --dry-run: los tres grupos y las licencias incluidos.')
PY
npm pack --json > "$temp_dir/tarball.json"
tarball=$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))[0]["filename"])' "$temp_dir/tarball.json")
mkdir "$temp_dir/consumer"
cd "$temp_dir/consumer"
npm install --ignore-scripts --no-audit --no-fund --package-lock=false \
  --cache "$temp_dir/cache" "$temp_dir/package/$tarball"
node --input-type=module <<'JS'
import assert from 'node:assert/strict';
import { readFile } from 'node:fs/promises';
const compressExports = ['compress', 'analyze', 'compress_with_report'];
const editExports = ['remove_text_glyphs', 'replace_text_glyphs', 'list_images', 'edit_images', 'arrange_pages'];
for (const [subpath, name, expected, absent] of [
    ['', 'gema_wasm', [...compressExports, ...editExports], []],
    ['/compress', 'gema_wasm_compress', compressExports, editExports],
    ['/edit', 'gema_wasm_edit', editExports, compressExports],
]) {
    const specifier = `gema-wasm${subpath}`;
    const api = await import(specifier);
    for (const fn of expected) assert.equal(typeof api[fn], 'function', fn);
    for (const fn of absent) assert.equal(fn in api, false, fn);
    const asset = `gema-wasm${subpath}/${name}_bg.wasm`;
    const wasmURL = import.meta.resolve(asset);
    assert.equal(wasmURL, new URL(`${name}_bg.wasm`, import.meta.resolve(specifier)).href);
    await api.default({ module_or_path: await readFile(new URL(wasmURL)) });
    if (api.analyze) assert.throws(() => api.analyze(new Uint8Array()), Error);
    if (api.list_images) assert.throws(() => api.list_images(new Uint8Array()), Error);
    console.log(`${specifier}: exports e init OK; ${asset} resuelto.`);
}
JS
