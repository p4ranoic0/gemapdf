# Public benchmark: GemaPDF and Ghostscript

Measured on 2026-12-27 with GemaPDF 0.14.12 and Ghostscript 10.08.1. Anyone can
repeat it: the files are public and [one script](../scripts/public-benchmark.py)
downloads them, runs both programs and writes [every result](benchmark/results.csv).

**In short:** on these files GemaPDF makes a slightly smaller total at the balanced
setting and stays closer to the original, but Ghostscript shrinks the typical file
more, and wins the total at the smallest setting.

## Results

47 files, 104.7 MB in total. 1 MB is 1,000,000 bytes.

| | GemaPDF `ebook` | Ghostscript `/ebook` | GemaPDF `screen` | Ghostscript `/screen` |
|---|---|---|---|---|
| Total size, % of the original | **69.2** | 72.3 | 59.2 | **57.6** |
| Total if you keep the original when the result is bigger | 69.2 | **66.9** | 59.2 | **54.4** |
| Median file, % of the original | 79.5 | **71.2** | 66.2 | **52.6** |
| Files where it is the smaller one | 23 | **24** | **24** | 23 |
| Files that came out bigger than the original | **0** | 10 | **0** | 5 |
| Average similarity to the original (SSIM, 1 is identical) | **0.996** | 0.977 | **0.989** | 0.971 |
| Files whose word count changed by more than 1% | **0** | 5 | **0** | 5 |

## Where GemaPDF loses

These are the files to look at if you want to improve it:

- **Black and white images stored without a fax codec.** GemaPDF leaves 1-bit images
  as they are; Ghostscript turns them into CCITT, about half the size with no loss.
- **Images it could not decode** (8.4 MB in this set), and JPEGs wrapped in LZW.
- **CCITT and JBIG2 images** are kept as they are.
- **Embedded color profiles** are always kept. In one file the profile is most of
  what is left.

## Method

- **Files:** every PDF of at least 500,000 bytes in the first archive of
  [Govdocs1](https://digitalcorpora.org/corpora/file-corpora/), a set of files
  crawled from US government sites. The rule was fixed before seeing any result and
  no file was dropped.
- **Settings:** each program with its own preset and nothing else. Both `ebook`
  presets aim at 150 dpi and both `screen` presets at 72 dpi. The CSV also has
  GemaPDF with `--subset-fonts --dedupe-images`, which barely changes this set.
- **Similarity:** up to five evenly spaced pages per file, rendered in gray at
  150 dpi with Poppler and compared with the original page.

## Limits

- 47 old, mostly digital documents. Few are scans, so this says little about a
  folder of scanned paperwork. Files under 500 KB are not covered.
- SSIM also drops when a page shifts by a fraction of a pixel or a font is redrawn,
  which affects Ghostscript more because it rebuilds the whole page. Color is not
  measured.
- Speed and memory are not compared.

## Run it

```sh
cargo build --release -p gema-cli
uv run scripts/public-benchmark.py --work /tmp/gema-bench
```

It needs `gs` and Poppler, downloads about 100 MB once and takes several minutes.
