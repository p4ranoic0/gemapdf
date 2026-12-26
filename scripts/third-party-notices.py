"""Escribe en stdout THIRD_PARTY_NOTICES.md del paquete WASM.

Parte del THIRD_PARTY_NOTICES.md del repo y añade la licencia de cada dependencia
que entra en el .wasm. Falla si alguna no trae su texto.
Uso: python3 scripts/third-party-notices.py > destino
"""
import json
import re
import subprocess
from collections import defaultdict
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
TARGET = "wasm32-unknown-unknown"
NAMES = ("LICEN", "COPYING", "COPYRIGHT", "NOTICE", "UNLICENSE")
# Con licencia a elegir se usa MIT (o BSD): sobran los textos de las otras opciones.
ALTERNATIVES = ("APACHE", "ZLIB", "0BSD", "UNLICENSE", "COPYING")


def run(*command):
    return subprocess.run(command, cwd=ROOT, check=True, capture_output=True, text=True).stdout


def license_texts(folder):
    files = sorted(f for f in folder.iterdir() if f.is_file() and f.name.upper().startswith(NAMES))
    chosen = [f for f in files if not any(word in f.name.upper() for word in ALTERNATIVES)]
    return [f.read_text(encoding="utf-8").strip() for f in chosen]


def ijg_text(folder):
    """jpeg-encoder declara «AND IJG», pero ese texto sólo está en la cabecera de fdct.rs."""
    header = re.match(r"/\*(.*?)\*/", (folder / "src/fdct.rs").read_text(encoding="utf-8"), re.S)
    text = "\n".join(re.sub(r"^ \* ?", "", line) for line in header[1].splitlines()).strip()
    assert "Permission is hereby granted" in text
    return "This software is based in part on the work of the Independent JPEG Group.\n\n" + text


def main():
    tree = run("cargo", "tree", "--locked", "-p", "gema-wasm", "--target", TARGET,
               "-e", "normal,no-proc-macro", "--prefix", "none", "--format", "{p}")
    used = {tuple(line.split()[:2]) for line in tree.splitlines() if line.strip()}
    metadata = json.loads(run("cargo", "metadata", "--locked", "--format-version", "1",
                              "--filter-platform", TARGET))
    by_text = defaultdict(list)
    for package in metadata["packages"]:
        if package["source"] is None or (package["name"], "v" + package["version"]) not in used:
            continue
        folder = Path(package["manifest_path"]).parent
        texts = license_texts(folder)
        if "IJG" in package["license"]:
            texts.append(ijg_text(folder))
        if not texts:
            raise SystemExit(f"Sin texto de licencia: {package['name']} {package['version']}")
        for text in texts:
            by_text[text].append(f"`{package['name']}` {package['version']} ({package['license']})")

    print((ROOT / "THIRD_PARTY_NOTICES.md").read_text(encoding="utf-8").strip())
    print("\n# Libraries compiled into the WebAssembly files\n")
    print("Where a library offers a choice of licenses, it is used under MIT (or BSD-3-Clause\n"
          "when MIT is not offered). The files also contain parts of the Rust standard library,\n"
          "copyright The Rust Project Contributors, MIT OR Apache-2.0: its MIT text has the\n"
          "same terms as the ones below and its Apache-2.0 text is that of `LICENSE-APACHE`.")
    for text, packages in sorted(by_text.items(), key=lambda item: sorted(item[1])):
        print("\n## " + ", ".join(sorted(packages)) + "\n\n```text\n" + text + "\n```")


main()
