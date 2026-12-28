#!/usr/bin/env python3
# /// script
# requires-python = ">=3.10"
# dependencies = ["numpy", "pillow", "scikit-image"]
# ///
"""Public, reproducible size and quality comparison of GemaPDF and Ghostscript.

Corpus: every PDF of at least 500,000 bytes in the first archive of Govdocs1
(files crawled from US government sites, freely redistributable). The rule was
fixed before looking at any result. Nothing is hand-picked and nothing is dropped.

    cargo build --release -p gema-cli
    uv run scripts/public-benchmark.py --work /tmp/gema-bench

Needs `gs` and Poppler (`pdfinfo`, `pdftoppm`, `pdftotext`) on PATH. Downloads
about 100 MB the first time. Writes docs/benchmark/results.csv.
"""
import argparse, csv, hashlib, io, re, subprocess, urllib.request, zipfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

import numpy as np
from PIL import Image
from skimage.metrics import structural_similarity

URL = "https://digitalcorpora.s3.amazonaws.com/corpora/files/govdocs1/zipfiles/000.zip"
MIN_BYTES = 500_000
ROOT = Path(__file__).resolve().parent.parent
GEMA = ROOT / "target/release/gema"
GS = ["gs", "-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=pdfwrite"]
EXTRA = ["--subset-fonts", "--dedupe-images"]
ENGINES = {
    "gema-ebook": lambda i, o: [GEMA, "compress", i, o, "--profile", "ebook"],
    "gema-ebook-all": lambda i, o: [GEMA, "compress", i, o, "--profile", "ebook", *EXTRA],
    "gs-ebook": lambda i, o: [*GS, "-dPDFSETTINGS=/ebook", f"-sOutputFile={o}", i],
    "gema-screen": lambda i, o: [GEMA, "compress", i, o, "--profile", "screen"],
    "gema-screen-all": lambda i, o: [GEMA, "compress", i, o, "--profile", "screen", *EXTRA],
    "gs-screen": lambda i, o: [*GS, "-dPDFSETTINGS=/screen", f"-sOutputFile={o}", i],
}


class RemoteFile(io.RawIOBase):
    """Read-only HTTP range access, so only the chosen PDFs are downloaded."""

    def __init__(self, url):
        self.url, self.pos = url, 0
        head = urllib.request.Request(url, method="HEAD")
        self.size = int(urllib.request.urlopen(head).headers["Content-Length"])

    def readable(self):
        return True

    def seekable(self):
        return True

    def tell(self):
        return self.pos

    def seek(self, offset, whence=0):
        self.pos = offset + (0, self.pos, self.size)[whence]
        return self.pos

    def readinto(self, buffer):
        if self.pos >= self.size:
            return 0
        end = min(self.size, self.pos + len(buffer)) - 1
        request = urllib.request.Request(self.url, headers={"Range": f"bytes={self.pos}-{end}"})
        data = urllib.request.urlopen(request).read()
        buffer[: len(data)] = data
        self.pos += len(data)
        return len(data)


def corpus(folder):
    done = folder / "complete"
    if not done.exists():
        folder.mkdir(parents=True, exist_ok=True)
        with zipfile.ZipFile(io.BufferedReader(RemoteFile(URL), 1 << 20)) as archive:
            for info in archive.infolist():
                if info.filename.endswith(".pdf") and info.file_size >= MIN_BYTES:
                    (folder / Path(info.filename).name).write_bytes(archive.read(info))
        done.touch()
    return sorted(folder.glob("*.pdf"))


def run(command, seconds=300):
    try:
        return subprocess.run([str(c) for c in command], capture_output=True, timeout=seconds)
    except subprocess.TimeoutExpired:
        return None


def page_count(pdf):
    done = run(["pdfinfo", pdf])
    found = done and re.search(rb"^Pages:\s+(\d+)", done.stdout, re.M)
    return int(found.group(1)) if found else 0


def render(pdf, page):
    done = run(["pdftoppm", "-r", "150", "-gray", "-f", page, "-l", page, pdf])
    return np.asarray(Image.open(io.BytesIO(done.stdout))) if done and done.stdout else None


def words(pdf):
    done = run(["pdftotext", pdf, "-"])
    return len(done.stdout.split()) if done else 0


def similarity(a, b):
    if a is None or b is None:
        return 0.0
    if a.shape != b.shape:  # Ghostscript rounds page boxes; more than 2 px is a real change
        if max(abs(a.shape[0] - b.shape[0]), abs(a.shape[1] - b.shape[1])) > 2:
            return 0.0
        h, w = min(a.shape[0], b.shape[0]), min(a.shape[1], b.shape[1])
        a, b = a[:h, :w], b[:h, :w]
    return float(structural_similarity(a, b))


def measure(pdf, out):
    pages = page_count(pdf)
    # up to five pages, evenly spaced, always the first and the last
    sample = sorted({round(1 + k * (pages - 1) / 4) for k in range(5)}) if pages else []
    original = {p: render(pdf, p) for p in sample}
    size, base_words = pdf.stat().st_size, words(pdf)
    digest = hashlib.sha256(pdf.read_bytes()).hexdigest()
    rows = []
    for name, command in ENGINES.items():
        target = out / name / pdf.name
        target.parent.mkdir(parents=True, exist_ok=True)
        done = run(command(pdf, target))
        ok = bool(done) and done.returncode == 0 and target.exists() and page_count(target) == pages
        scores = [similarity(original[p], render(target, p)) for p in sample] if ok else []
        rows.append({
            "file": pdf.name, "sha256": digest, "pages": pages, "engine": name, "ok": int(ok),
            "input_bytes": size, "output_bytes": target.stat().st_size if ok else "",
            "ssim_mean": f"{np.mean(scores):.4f}" if scores else "",
            "ssim_worst": f"{min(scores):.4f}" if scores else "",
            "input_words": base_words, "output_words": words(target) if ok else "",
        })
    return rows


def main():
    args = argparse.ArgumentParser()
    args.add_argument("--work", type=Path, required=True)
    args.add_argument("--jobs", type=int, default=4)
    args = args.parse_args()
    files = corpus(args.work / "corpus")
    with ThreadPoolExecutor(args.jobs) as pool:
        rows = [r for group in pool.map(lambda f: measure(f, args.work / "out"), files) for r in group]
    target = ROOT / "docs/benchmark/results.csv"
    target.parent.mkdir(parents=True, exist_ok=True)
    with target.open("w", newline="") as handle:
        writer = csv.DictWriter(handle, rows[0], lineterminator="\n")
        writer.writeheader()
        writer.writerows(rows)
    summary(rows)


def summary(rows):
    print("| Engine | Failed | Total MB | % of original | Median file % | Never bigger % | SSIM mean | Worst page |")
    print("|---|---|---|---|---|---|---|---|")
    for name in ENGINES:
        mine = [r for r in rows if r["engine"] == name]
        good = [r for r in mine if r["ok"]]
        inp, out = sum(r["input_bytes"] for r in good), sum(r["output_bytes"] for r in good)
        floor = sum(min(r["input_bytes"], r["output_bytes"]) for r in good)
        ratios = [100 * r["output_bytes"] / r["input_bytes"] for r in good]
        print(f"| {name} | {len(mine) - len(good)} | {out / 1e6:.1f} | {100 * out / inp:.1f} | {np.median(ratios):.1f} "
              f"| {100 * floor / inp:.1f} | {np.mean([float(r['ssim_mean']) for r in good]):.4f} "
              f"| {min(float(r['ssim_worst']) for r in good):.4f} |")


if __name__ == "__main__":
    main()
