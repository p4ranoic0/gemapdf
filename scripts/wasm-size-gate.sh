#!/usr/bin/env bash
# Gate de tamaño de los tres paquetes WASM. El primer argumento sólo cambia
# el techo del completo; los parciales usan los bytes medidos de la tabla.
#
# Medido el 2026-09-16, con `lto = "fat"` y `codegen-units = 1`:
#
#   antes de separar, sin LTO ... 1519364   (el techo viejo)
#   después de separar, sin LTO . 1537665   (+18301)
#   antes de separar, con LTO ... 1368389
#   después de separar, con LTO . 1384354   (+15965)
#   tras renombrar el crate ..... 1384370   (+16)     <- el techo de hoy
#
# Esos 16 bytes finales no son código: `gema-compress` tiene ocho caracteres
# más que `gema-core`, y el nombre del crate viaja dentro del .wasm en los
# símbolos y la metadata de wasm-bindgen.
#
# Dos conclusiones que conviene no perder. Primera: separar un crate en dos
# SÍ cuesta bytes —unos 16 KB de genéricas de lopdf instanciadas de los dos
# lados— y ni el LTO más agresivo las deduplica; la idea de que mover código
# entre crates es gratis quedó refutada por medición. Segunda: activar LTO
# saca 151 KB, así que el bundle queda más chico que antes de que existiera
# el borrado de texto.
#
# Medido el 2026-09-17, contrato de edición (plan 2026-09-16-contrato-y-semantica-edicion);
# ratificado por HG el 2026-09-17:
#
#   commit    tarea                                      wasm crudo   Δ     gzip-9   Δ gzip
#   d9d2c77   baseline                                   1384370      —     551171   —
#   a805f25   4 lector acotado + flate2                  1391670   +7300     554237  +3066
#   8ecc4c4   5 tipos de inspección (código muerto)      1391670      0     554237      0
#   bf561bf   7 inspección cableada                      1425868  +34198     567704 +13467
#   434a7ac   8 firmas + modified                       1427678   +1810     568083   +379
#   f7be4f9   9 informe serializable en WASM             1430906   +3228     569280  +1197
#   96453c9   10 CLI (no entra al wasm)                  1430906      0     569280      0
#   4b0e917   11 separador por índice                    1430909      3     569305    +25
#   uncommitted reemplazo por reuso de códigos (Fase 1)  1489459  +58550     595009 +25704
#   uncommitted caché y filtro del barrido                 1490035    +576     595092    +83
#   selección TJ multioperando + riesgo semántico          1492639   +2604     596304  +1212
#   v0.7.0    artefacto publicado (wasm-v0.7.0)          1488322      —     594706      —
#   1b416de   subset TrueType/CID opt-in (0.8.0)           1562533  +74211     621458  +26752
#             techo subido por decisión de HG (2026-10-04): −5,37 MB en el documento del
#             corpus que más perdía contra Ghostscript, a cambio de +26,8 KB gzip (+4,5 %).
#   01dc35f   DA por nombre + CIDToGIDMap ausente = Identity 1567790   +5257     623348   +1890
#             techo subido por decisión de HG (2026-10-06): el subsetting llega a los PDF con
#             formularios (−0,78 MB y −1,03 MB en los dos documentos que perdían contra Ghostscript).
#   (0.8.2)   dedupe de imágenes por valor canónico          1574732   +6942     625700  +2352
#             techo subido por decisión de HG (2026-10-06): doc-B1 20,65 → 14,39 MB
#             (ebook), con render idéntico en poppler y pdf.js.
#   2a42dcc   modo gris de imágenes (0.9.0)                  1608557  +33825     638465 +12765
#             techo subido por decisión de HG (2026-11-14): −5,23 % frente al modo color sin
#             tocar los dpi. +31 KB son los residuales (032d75a: qué imágenes no convertir y su
#             aviso), no la conversión (+1,3 KB); dejar el gris inalcanzable sólo ahorra 28 bytes.
#             Medido en el CI (Linux); en macOS el mismo commit da 1608988.
#   1aad827   arrange_pages: ordenar, rotar y quitar páginas  1664352  +55364     655730 +16776
#             techo subido por decisión de HG (2026-11-15): Reordenar conserva marcadores, destinos,
#             enlaces, capas, XMP y estructura que pdf-lib perdía, y no deja páginas quitadas ocultas.
#             ~25 KB son el módulo y ~14 KB la escritura con object streams. Medido en macOS;
#             el CI (Linux) dio 1663918 en c25a117.
#   3182731   borrado en páginas con /Rotate múltiplo de 90    1664006  +88        655877 +127
#             techo subido por decisión de HG (2026-11-27): el texto reescrito sale del archivo
#             también en páginas giradas (9 páginas del corpus que antes sólo se tapaban).
#             Medido en el CI (Linux), que es el techo; en macOS el mismo commit da 1664438.
#   83ee4f5   JPEG 2000 con gema-jpx (decodificador propio)    1699991  +35985     671699 +15822
#             techo subido por decisión de HG (2026-11-28): las imágenes /JPXDecode dejan de saltarse
#             (doc-JPX: 28 MB → 9,5 MB en ebook). La alternativa hayro costaba +245707.
#             Medido en macOS, que es el techo; el CI (Linux) suele dar ~430 bytes menos.
#   (Fase A)  lopdf sin features por defecto                 1676028  -23963     658117 -13582
#             Medido en macOS (2026-11-28), Rust 1.97.1. Base local antes del cambio:
#             1699886 crudo / 671656 gzip-9; reducción local: 23858 / 13539 bytes.
#
#   3a98ff8   release 0.12.1 (lopdf sin features)              1676042  +14        658185 +68
#             techo subido por decisión de HG (2026-11-28): +14 B del artefacto de la 0.12.1 medido en
#             macOS desde el checkout principal; el CI da ~480 bytes menos.
#
#   eafb6b8   re-Flate de todos los streams que achican        1676086  +44        657832 -353
#             techo subido por decisión de HG (2026-11-28): −2,91 MB en 24 documentos del corpus con
#             render idéntico. Medido en macOS desde el checkout principal.
#
#   0.12.2    normalización léxica de números (content streams) 1682154  +6068      659975 +2143
#             techo subido por decisión de HG (2026-11-28): −5,2 MB (−2,2 %) en 13 documentos del
#             corpus con render y texto idénticos. Medido en macOS desde el checkout principal.
#
#   0.13.0    reconstrucción de escaneos despedazados (rects y tiras)  1769294  +87140  694104 +34129
#             techo subido por decisión de HG (2026-12-03): doc-RASTER 90,8 → 13,2 MB (ebook) con
#             calidad PASA; el resto del corpus queda idéntico. Medido en macOS desde el checkout principal.
#
#   0.14.0    mover, redimensionar y borrar imágenes existentes  1829692  +60398  717446 +23357
#             techo subido por decisión de HG (2026-12-16): list_images/edit_images en gema-edit y
#             gema-wasm, paridad con editores de escritorio. Medido en macOS desde un worktree.
#
#   0.14.1    content streams ASCII85/ASCIIHex en gema-edit               1831331  +1639   718219 +773
#             techo subido por decisión de HG (2026-12-16): los PDFs de ReportLab ([/A85 /Fl]) no
#             se podían editar ni listar sus imágenes. Medido en macOS desde un worktree.
#
#   0.14.2    imágenes recortadas por clip se mueven con su recorte            1842129  +10798  721729 +3510
#             techo subido por decisión de HG (2026-12-16): fotos «cover» (Word, ReportLab, HTML→PDF)
#             quedaban cortadas al moverlas. Medido en macOS desde un worktree.
#
#   0.14.3    quitar /PieceInfo (datos privados de Illustrator) al comprimir    1843344   +1215  722127  +398
#             techo subido por decisión de HG (2026-12-20): un PDF de Illustrator de 666 MB no bajaba
#             con ninguna herramienta (650 MB de AIPDFPrivateData). Medido en macOS desde un worktree.
#
#   0.14.4    gema-jpx: CMYK, capas, 5 progresiones, tiles y tile-parts        1849859   +6515  725223 +3096
#             techo subido por decisión de HG (2026-12-20): JPX de Illustrator/Adobe (CMYK, 6 capas,
#             RLCP, varios tiles) quedaban intactos; PDF real 10,35 → 7,62 MB. Medido en macOS.
#
#   0.14.5    imágenes en clips rectangulares compartidos (Chrome/Skia)        1849921     +62  725390  +167
#             techo subido por decisión de HG (2026-12-20): sólo el bump de versión; el arreglo
#             cabía (1849723). Medido en macOS.
#
#   0.14.6    partición compress/edit (2026-12-20)                          1849723    -198  725394    +4
#             compress: 1506564 crudo / 596818 gzip-9; edit: 980407 / 393423.
#             Artefactos con --out-name propio. Techos bajados a lo medido tras el bump,
#             por decisión de HG (2026-12-20). Medido en macOS.
#
#   0.14.7    censura sin rasterizar en páginas de puro texto               1898759  +49036  743743 +18349
#             edit: 1030346 (+49939) / 413356 gzip-9; compress sin cambio (1506564).
#             techos subidos por decisión de HG (2026-12-20): el sitio deja de convertir en
#             JPEG las páginas censuradas que sólo tienen texto (6 de 8 PDFs del corpus). Medido en macOS.
#
#   0.14.8    censura sin texto recuperable y firmas que no se pierden al aplanar  1945859  +47100  759732 +15989
#             compress: 1515287 (+8723) / 600987 gzip-9; edit: 1068485 (+38139) / 425601.
#             techos subidos por decisión de HG (2026-12-22): son correcciones de fuga de datos y de
#             pérdida de firmas visibles. Medido en macOS desde un worktree.
#
#   0.14.9    compresión que no altera lo que se ve, informe honesto y presupuestos  1958608  +12749  765165 +5433
#             compress: 1525726 (+10439) / 605985 gzip-9; edit: 1070790 (+2305) / 426564.
#             techos subidos por decisión de HG (2026-12-23): 15 correcciones; sin cambio de tamaño
#             en los PDF del corpus público. Medido en macOS desde un worktree.
#
#   0.14.10   abrir PDF con contraseña (`decrypt`) y paletas de PDF con permisos  1987356  +28748  773967 +8802
#             compress: 1527942 (+2216) / 606567 gzip-9; edit: 1097337 (+26547) / 434719.
#             techos subidos por decisión de HG (2026-12-23): función nueva pedida para el editor.
#
#   0.14.11   poner contraseña (`encrypt`) y streams con /Length erróneo  2057130  +69774  796396 +22429
#             compress: 1539665 (+11723) / 610960 gzip-9; edit: 1155886 (+58549) / 453651.
#             techos subidos por decisión de HG (2026-12-26): herramienta «Proteger PDF» y
#             corrección de páginas en blanco. Medido en macOS desde un worktree.
#
#   0.14.12   sin cambios de código: sólo versión y licencias del paquete  2057143  +13  796348 -48
#             compress: 1539667 (+2); edit: 1155886 (igual). Los bytes son de la sección de datos.
#             techos subidos por decisión de HG (2026-12-26). Medido en macOS.
#
#   0.14.13   censura vectorial en más páginas y sin copias ocultas          2205397 +148254  854284 +57936
#             compress: 1539586 (-81) / 610864 gzip-9; edit: 1304619 (+148733) / 513253.
#             techos subidos por decisión de HG (2026-12-27): la 0.14.12 podía dejar el texto censurado
#             en etiquetas y recursos; la página y sus recursos se reconstruyen. Medido en macOS.
#
#   0.14.14   borrar, reemplazar y censurar texto dentro de Form XObject       2243921  +38524  870614 +16330
#             compress: 1539586 (igual) / 610863 gzip-9; edit: 1345289 (+40670) / 529685.
#             techos subidos por decisión de HG (2026-12-27): al editar, la cifra vieja quedaba
#             tapada pero no borrada cuando el texto iba en un Form. Medido en macOS.
#
# El grueso (+34198) entra cuando la inspección se conecta al borrado en la Task 7;
# en la Task 5 el compilador la descartaba por código muerto.
set -euo pipefail
CEILING="${1:-2243921}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT/crates/gema-wasm"
for variant in full compress edit; do
  case "$variant" in
    full)
      ceiling=$CEILING
      out_dir=pkg
      out_name=gema_wasm
      build_args=(--target web)
      ;;
    compress)
      ceiling=1539586
      out_dir=pkg-compress
      out_name=gema_wasm_compress
      build_args=(--target web -- --no-default-features --features compress)
      ;;
    edit)
      ceiling=1345289
      out_dir=pkg-edit
      out_name=gema_wasm_edit
      build_args=(--target web -- --no-default-features --features edit)
      ;;
  esac
  wasm-pack build --out-dir "$out_dir" --out-name "$out_name" "${build_args[@]}"
  WASM="$out_dir/${out_name}_bg.wasm"
  [ -f "$WASM" ] || { echo "::error::no se construyó $WASM"; exit 1; }
  RAW=$(wc -c < "$WASM" | tr -d ' ')
  GZ=$(gzip -9 -c "$WASM" | wc -c | tr -d ' ')
  if command -v brotli >/dev/null 2>&1; then
    BR=$(brotli -c "$WASM" | wc -c | tr -d ' ')
  else
    BR="n/d (brotli no instalado)"
  fi
  echo "$variant wasm crudo : $RAW bytes (techo $ceiling)"
  echo "$variant wasm gzip-9: $GZ bytes"
  echo "$variant wasm brotli: $BR bytes"
  if [ "$RAW" -gt "$ceiling" ]; then
    echo "::error::$variant .wasm creció $((RAW - ceiling)) bytes por encima del techo"
    exit 1
  fi
  echo "✓ $variant dentro del techo"
done
