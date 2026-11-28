# GemaPDF — Roadmap de mejoras futuras

> Registro durable de los levers investigados que requieren inversión grande.
> Cada entrada lleva payoff MEDIDO (no estimado) donde existe, riesgo, y los
> bloques de construcción con sus licencias (constraint del proyecto: sin AGPL).
> Estado al 2026-08-29; el sitio y §4 actualizados al 2026-11-28 (0.12.0).

## Estado actual (para ubicarse)

**Se trabaja sobre `main`.** La rama `v2.1` se retiró el 2026-07-27: todo su
contenido está en `main` y mantenerla como "rama activa" ya sólo confundía.
Ramas vivas: `main` (código) y `npm` (distribución generada por `wasm-pack`,
sin fuente). `v2.0-levers`, `v2.0-portable` y `exp/save-modern` son anclas
históricas: no se les commitea.

Qué corre hoy en **henrrygarcia.com** — **gema-wasm 0.12.0** (tag `wasm-v0.12.0`,
rama `npm`), **único motor** desde el 2026-09-17: Ghostscript salió del sitio
(queda sólo en `scripts/gs-reference.mjs` del portfolio, para el benchmark). El
editor usa además `remove_text_glyphs` y el informe v1.

- **Levers v2.0**: A (cadena Flate→DCT), B (encoder 4:2:0), C (/SMask),
  `reflate_streams`.
- **Clasificador de papel escaneado** (§2.b, commit 9064b60): el raster
  guardado sin pérdida ya no se queda en Flate. Contra las 9 referencias reales
  de Ghostscript, da vuelta el marcador de **perdía 6 de 9** a **gana 6 de 9**.
- **Perillas de transcodificado** (§2.b, commit 5f649e3): `transcode_dpi 110` /
  `transcode_quality 30`, **sólo en `ebook`** — en `printer` el dpi es inerte y
  en `screen` el hallazgo se invierte. Verificado en el navegador:
  `doc-B2` 50.91 → 7.23 MB (−85.8%).

Qué NO corre en el Beta:

- **Modo perceptual** `--quality-target`: COMPLETO pero EXPERIMENTAL (opt-in,
  CLI-only, feature `perceptual`, wasm blindado). Bloqueado por costo CPU en el
  Beta wasm (ver §1). En NATIVO el bucle de imágenes ya va en paralelo
  (§1.4: 4.5–6.7× byte-idéntico). **Ojo con el framing de §2:** ese −12/−28%
  está medido contra *perceptual sin bake-off*, NO contra el modo desplegado;
  medido contra la q fija real empata o pierde en la mitad del corpus
  (doc-A +7.7%, doc-D +8.0%) pagando 5–26× de CPU. Antes de
  retomarlo conviene decidir si justifica su complejidad.

---

## 1. Optimización CPU del modo perceptual — DESBLOQUEA la promoción

**Estado:** medido y fallido el gate (2.8×–23.8× vs presupuesto 2.5×; ~240 ms
por imagen de búsqueda, dominado por ~7 pasos de encode+SSIM2).

**Mitigaciones — estado tras medición (2026-07-17):**
1. ~~**Semilla de la imagen anterior**~~ · 2. ~~**Bracket estrecho ±10 + fallback**~~
   — **FALSIFICADOS por medición.** Implementado como búsqueda exponencial
   (galloping) sembrada con la q ganadora previa (subsume 1 y 2), con TDD
   completo y equivalencia probada *bajo monotonía*. En el corpus real NO rinde,
   por dos causas independientes:
   - **La premisa "la q apenas se mueve" es falsa.** La q* salta **5–15** entre
     imágenes elegibles (p. ej. doc-F: 53→51→48→44→39→38→28→27→20), no ≤2. El
     galloping sobretira cuando la semilla está lejos y cuesta MÁS que un binario
     fresco. Probes/imagen medidos (sembrado vs binario): doc-A 5.74 vs 6.13
     (−6%), doc-E 7.04 vs ~6.5, **doc-F 8.53 vs 6.47 (+32%)**. Neto:
     nulo-a-negativo.
   - **⚠️ Las curvas SSIM2(q) reales son NO monótonas.** El binario de v2.1 ya es
     un heurístico bajo esa realidad. **Cualquier** búsqueda que cambie el CAMINO
     de sondeo (semilla, bracket, galloping) aterriza en una q* distinta a la del
     binario en imágenes con curva no monótona → **cambia la salida, y en
     promedio la EMPEORA** (doc-A: galloping da +3991 bytes vs v2.1). Por eso el
     bracket (§1.2) muere por la misma causa: no se arregla cambiando el algoritmo
     de búsqueda. Reducir el *número* de probes es, en este corpus, un callejón.
   El experimento se revirtió y no llegó a integrarse (el "binario de v2.1" de
   arriba es el código que hoy vive en `main`). Rehacer sólo si aparece un
   corpus con q* demostrablemente estable (±2) Y curvas monótonas — improbable.
3. **Proxy más chico para el scoring** (0.25 MPx vs 1 MPx). ✅ **HECHO**
   (2026-07-17). Medido a τ65/90dpi contra gema v2.0 (q fija 45) y producción
   Ghostscript:
   - **CPU (user)**: doc-A 87→47s, expediente 53→27s, doc-F 7.5→3.3s —
     ~**2× menos**, y es el único lever que también sirve al Beta wasm.
   - **Tamaño**: MENOR en todo el corpus (doc-A 13.45→10.55 MB −21.6%;
     expediente 7.08→5.73 −19%). vs producción Ghostscript (único par real,
     doc-A 18.3 MB): τ65@0.25MPx da **10.55 MB, −42%**.
   - **⚠️ Corre la escala de τ**: el proxy borroso puntúa más benévolo → al
     mismo τ pasa una q menor. τ65@0.25MPx ≈ vara más baja que τ65@1MPx.
     **τ RECALIBRADOS a la escala nueva (2026-07-17): screen 68 · ebook 84 ·
     printer 85** — mayor τ con tamaño ≤ q fija del perfil sobre 3 docs, con
     margen; gate visual pasado. Detalle en spec §3 y baseline de la skill.
   - **Gate visual**: PASADO — peor página de doc-A (p151, −27.6%: manuscrita,
     sello ministerio y firmas legibles) y sello tenue de expediente p98.
   - **Gate CPU 2.5× vs fija**: expediente 2.96×, prueba 2.93× (rozando);
     doc-A 14× (patológico: 218 imágenes elegibles). El proxy solo no
     desbloquea la promoción universal; sí deja el modo ~2× más barato y
     estrictamente mejor en tamaño.
4. **Paralelizar el bucle de imágenes** (rayon, solo nativo). ✅ **HECHO**
   (commit e920d47, 2026-07-17). `process_image` se partió en `prepare_image`
   (etapas 1-4, read-only) + `commit_prepared` (etapa 5, muta en serie); el
   cómputo pesado corre en paralelo sobre `&Document`. **Byte-idéntico** al
   serial (verificado en corpus). Medido en 12 cores: **doc-F 4.5×**
   (5.21→1.17s), **doc-A 6.7×** (61.82→9.26s) — más imágenes, más ganancia.
   rayon es dep directa `cfg(not wasm32)`: el Beta wasm (single-thread) se queda serial
   y no lo arrastra (wasm 1.30 MB, sin cambios). El Beta NO se beneficia — su
   CPU por-imagen sigue igual; para el Beta el lever pendiente es §1.3 (proxy).
   Corpus verificado byte-idéntico: 11 docs reales (15–88 MB). Revisión
   adversarial halló un único caso teórico (paleta Indexed que a la vez es
   `/Subtype /Image`, sólo input malformado) → cerrado con guard en
   `colorspace.rs` (commit 6db9062, inerte en docs reales). Garantía airtight.
5. **Cache de búsquedas por identidad de fuente** (commit eb941fd, 2026-07-18).
   ✅ **HECHO**. Copias byte-idénticas del mismo stream (ruta DCT) no repiten la
   búsqueda de q: clave = raw + `/Filter` + `/DecodeParms` + `/DP` + dims + τ,
   comparada completa → **output byte-idéntico** al sin-cache (verificado). Solo
   ruta DCT (ahí los píxeles salen solo de los bytes JPEG); Flate no se cachea.
   Tope de memoria 128 MB. Medido en `doc-B1` (88 MB merge, 25%
   imgs redundantes): 83 hits, **user 110.6→80.1s (−27%)**; doc-A (0 dups) sin
   regresión. Ataca el caso patológico de docs de merge, ortogonal a §1.3/§1.4.

**Cierre §1:** los levers baratos están agotados. El modo perceptual quedó ~2×
más barato (proxy), 4.5–6.7× en wall-clock (rayon nativo), con cache para docs
de merge, calibrado (τ 68/84/85) y estrictamente mejor en tamaño que la q fija.
El único bloqueador de la promoción universal es el costo serial en docs muy
image-heavy tipo doc-A (~14× vs fija en el Beta wasm single-thread) — eso solo
lo mueve un cambio de códec (§2 bake-off). MRC (§3) queda MATADO por medición
(no aplica a la resolución del corpus, ver §3).

### Presupuesto de memoria (2026-08-07)

El pipeline prepara imágenes en lotes ordenados usando una estimación
conservadora del working set. `max_memory_bytes`, `max_parallel_images` y
`max_image_bytes` están disponibles en core, CLI y WASM. El límite total sólo
cambia scheduling; se verificó output byte-idéntico 11/11 contra el pipeline
sin límite. El límite por imagen preserva el XObject y emite warning.

Calibración real sobre `doc-C`: 512 MiB redujo RSS máximo de
~1.98 GB a ~804 MB, con costo de wall-clock 1.37→4.20 s. Por ese tradeoff,
core/CLI quedan opt-in. WASM usa 256 MiB por default: allí el loop ya es serial,
así que los lotes reducen retención sin quitar paralelismo.

### Límites y cancelación en el navegador — medido, sin caso (2026-09-19)

`max_pages`, `max_objects`, `max_total_work_bytes`, `max_stream_bytes` y
`CancelSignal` existen en core pero **no se exportan en gema-wasm, a propósito**:

- **Cancelación:** el `.wasm` corre síncrono dentro del worker y no puede leer
  una bandera sin `SharedArrayBuffer` (exige aislamiento cross-origin). El
  portfolio cancela matando el worker, y eso ya funciona.
- **Límites:** corpus real, máximos medidos con `compress_with_control` y un
  solo límite en 0 (el `LimitExceeded` trae el observado exacto): **375
  páginas, 31 483 objetos, 21,1 GB de trabajo estimado** — y todo se comprime
  en el sitio. Cuatro PDFs adversariales sintéticos contra el build desplegado
  (Playwright local, RSS del renderer muestreado por segundo):

  | caso | navegador | pico renderer | nativo |
  |---|---|---|---|
  | 20 000 páginas | OK 1,5 s | 491 MB | 0,7 s · 222 MB |
  | 500 000 objetos | OK 144 s | 721 MB | 66 s · 533 MB |
  | content de 205 KB que se infla a 200 MB | OK 1,0 s | 3 063 MB | 0,2 s · 267 MB |
  | 300 imágenes 4000×4000 (~14 GB decodificados) | OK 115 s | 968 MB | 5,7 s · 2 212 MB |

  Ninguno cae. El pico de 3 GB del caso del content es muy probablemente pdf.js
  dibujando las vistas previas en el mismo proceso (gema nativo usa 267 MB ahí);
  **no se aisló**. Si alguna vez se ataca, el lugar es la vista previa del
  portfolio, no un límite en gema-wasm.

**Reabrir sólo con un PDF real que cuelgue o tire la pestaña.**

### Deduplicación conservadora de imágenes (2026-08-07)

`dedupe_images` ya es una opción real en core, CLI y WASM. Colapsa XObjects de
imagen con bytes codificados idénticos y diccionarios de render equivalentes,
permitiendo diferencias sólo en bookkeeping (`/Name`, `/Metadata`,
`/PieceInfo`, `/LastModified`, `/Length`). Excluye firmas/sellos preservados,
bases con `/SMask` y objetos usados como máscara. El reporte expone objetos y
bytes de stream eliminados; continúa desactivada por default hasta medir el
beneficio marginal sobre el corpus (sin contar duplicados exactos que el
cleanup genérico ya elimina por default).

**Medido el 2026-09-23: marginal 0.** Con las perillas del Beta (`ebook`
90/q45, transcodificado 110/q30, `--signatures flatten`), activar
`--dedupe-images` dio salidas **byte-idénticas en 12/12 PDF** (212.424.358 B
en total, con y sin el flag) y el reporte marca 0 objetos y 0 bytes
deduplicados: la limpieza por default (`dedupe_streams`) ya se lleva todo lo
que esta opción colapsaría. **Se queda apagada; no reabrir sin un corpus
distinto.** No se midió el potencial de imágenes con píxeles idénticos pero
bytes JPEG distintos. Detalle: `gemapdf-internal-docs/DEVOLUCION-CODEX-2026-09-23-marginal-dedupe-images.md`.

### Detección conservadora de páginas escaneadas (2026-08-07)

`Report::has_scanned_pages` dejó de ser un `false` fijo. La heurística exige un
raster de al menos 400×400 px que cubra ≥80% de la CropBox/MediaBox y no más de
32 bytes de texto pintado. El sesgo es hacia evitar falsos positivos: OCR
invisible e imágenes dentro de Form XObjects quedan fuera por ahora. Core, CLI
y WASM lo exponen explícitamente como estimación. En compresión comparte la
misma pasada de content streams usada para calcular DPI efectivo.

Medición sobre el corpus actual: 10/11 documentos dieron `true`; el único
`false` fue `archivo muy grande de comprimir`, el caso predominantemente
vectorial. Esto caracteriza la heurística, no sustituye una etiqueta humana
por página.

**Actualización 2026-08-10 — la recursión en Form XObjects, cerrada por
medición.** Se implementó de verdad (`/Matrix` compuesto con el CTM del `Do`,
`/Resources` heredados si el form no los declara, guard de ciclo, tope de
profundidad 8 y presupuesto de 200k operadores por página) y se midió sobre el
corpus completo: **0 bytes de diferencia, 11/11 salidas byte-idénticas** sobre
537 MB de entrada, 0 fallos de validación. El lever se descartó porque ese A/B
midió **0 bytes**, no por incumplir un umbral: Slice D confirmó después que
Forms sí gana la compuerta escrita (§6). El código productivo se revirtió (§7) y
quedó sólo la conclusión más un test de caracterización que fija el gap. La
salvedad original sigue vigente: imágenes dentro de Form XObjects y OCR
invisible quedan fuera de la evidencia de escaneo.
Corrida: `gemapdf-internal-docs/benchmarks/20260810T142628Z-2e11e619/`.

**Lección de medición (NO repetir):** jamás medir calidad con SSIM2 sobre
renders de página — el resampleo desplaza la rejilla sub-píxel y páginas
visualmente idénticas puntúan −4. La garantía válida es in-pipeline (rejilla
alineada). Ídem: nunca comparar encoders a la misma q nominal ni por PSNR
(trellis sacrifica PSNR a propósito); solo iso-perceptual. **Y (nuevo):** la
curva SSIM2(q) NO es monótona en escaneos reales — no asumir que "menor q que
pasa" está bien definido ni que dos búsquedas distintas coinciden.

## 2. Bake-off de encoder por imagen · ✅ HECHO (2026-07-20, commit 9ca7f12)

Cada imagen del modo perceptual busca la menor q@τ con jpeg-encoder Y
[`mozjpeg-rs`](https://github.com/imazen/mozjpeg-rs) (Rust puro, BSD-3,
`BaselineBalanced` → C0 baseline) y se queda con el output MÁS CHICO que cumple
τ. Seguro por construcción: el re-decode zune de `score()` solo deja elegir
mozjpeg si zune lo abre a ≥τ → jamás corrupto ni más grande (selección ≤
jpeg-encoder).

**Correcciones al spike original (medido sobre TODAS las imágenes, no top-6):**
- El "+15.4% peor en doc-A" era de las top-6 (no representativo). En el doc
  completo mozjpeg gana en **202/232** imágenes.
- "usar mozjpeg a ciegas" es PELIGROSO: en `doc-D` mozjpeg-siempre
  da +18.6% (agranda), pero la selección por-imagen lo protege → −0.4%. Por eso
  el bake-off (min por-imagen) es lo correcto, no cambiar el encoder.

**Medido end-to-end a ebook τ84 vs perceptual sin bake-off:** doc-C
9.78→7.06 MB (**−27.9%**), doc-A 19.58→15.53 (**−20.7%**), doc-F 3.61→3.17
(**−12.1%**). Gate poppler pasado (certificado color CMYK y páginas de fotos
renderizan fiel). CPU ~2× de la búsqueda (§1 la abarató para pagarlo).

mozjpeg-rs es dep OPCIONAL bajo el feature `perceptual` → fuera del árbol wasm
(el Beta no lo paga). El cache §1 sirve igual (resultado = función pura de los
inputs). Detalle de medición en `examples/enc_mozjpeg.rs` (reporta el net de
selección) y baseline de la skill gemapdf-optimize.

## 2.b. ✅ RESUELTO: imágenes raw/Flate iban a lossless (2026-07-24 → 07-26)

**Medido contra 9 referencias reales de Ghostscript** (generadas con
`portfolio/scripts/gs-reference.mjs`, mismos args que el worker desplegado).
Corrigió el supuesto viejo de que "gema le gana a producción en todo doc con par
de referencia" — eso se midió cuando SÓLO `doc-A` tenía referencia.
**Ghostscript ganaba en 6 de 9**, con correlación casi perfecta con el tipo de
contenido; tras el fix (commit 9064b60) **gema gana 6 de 9**:

| doc | peso en raw/Flate | antes | después | GS |
|---|--:|--:|--:|--:|
| doc-B2 | ~100% | 37.79 (**4.8×** peor) | **6.61** ✅ | 7.85 |
| doc-D | 88.4% | 11.06 | **7.94** ✅ | 9.10 |
| doc-B3 | 67.1% | 25.01 (**3.2×** peor) | **7.45** ✅ | 7.93 |
| doc-E | 21.6% | 10.50 | 10.50 🔴 | 9.03 |
| doc-A | 0.7% | **13.18** ✅ | 13.18 ✅ | 17.44 |
| doc-C | 0.3% | **6.53** ✅ | 6.53 ✅ | 7.55 |

**Causa raíz** (`diag_buckets` + `pdfimages -list` sobre `doc-B2`):
el raster raw/Flate lo mandaba `classify()` a `LineArt` → `Codec::FlateLossless`,
así que **se re-comprimía sin pérdida y nunca pasaba a JPEG**: 49.2 → 36.3 MB
(−26%) contra 7.0 MB de Ghostscript. Una página escaneada es tonalmente pobre
(62 colores cuantizados) y por eso caía del lado line-art, pero NO es línea
sintética.

**Gate visual: NO hay diferencia perceptible.** Crops 2× de la misma página
(memo con texto tecleado) desde ambas salidas son indistinguibles. La política
"line-art siempre lossless" estaba comprando 4.8× de peso a cambio de una
calidad que en este contenido **no se ve**.

### Qué se hizo

**Fix (commit 9064b60):** `classify()` suma una señal de GRANO — fracción de
vecinos horizontales con `2 <= |Δluma| < 32`, la huella del ruido de sensor que
un escaneo tiene en toda su superficie y el arte sintético no (éste alterna
regiones exactamente planas con bordes duros, y ninguna cuenta). Umbrales
medidos, no elegidos a ojo: **grano ≥ 0.20** (8 páginas escaneadas completas dan
0.336-0.422; el mayor sintético del corpus, firma institucional 1436×340, da
0.091) y **lado menor ≥ 400 px** (el grano NO separa emblemas vectoriales
chicos: el escudo del Perú a 110×112 da 0.356, dentro del rango de los
escaneos). Los 7 docs restantes del corpus quedan byte-idénticos: el path DCT no
se toca.

**Diverge del plan original (decidirlo por imagen con el modo perceptual):** esa
maquinaria es CLI-only (feature `perceptual` fuera del árbol wasm), así que no
puede llegar al Beta, que es donde estaba la pérdida. La señal de grano corre en
el path por defecto.

### Calibración: dos regímenes, no uno (commit 5f649e3)

La q global no era la perilla correcta. Lo que cambia entre un escaneo que
llega SIN pérdida y uno que ya venía en JPEG es **cómo conviene repartir los
bytes**:

- **Primera generación** (raster Flate → JPEG): la fuente está intacta, así que
  rinde más gastar en RESOLUCIÓN que en cuantización.
- **Segunda generación** (ya en DCT): carga artefactos de anillo que la
  cuantización extra compone, y subir el dpi sólo preserva esos artefactos.

Medido sobre `doc-B2` (97% del peso en Flate), contra 7.85 MB de
Ghostscript: 90/q45 = 6.61 MB (firma por debajo de producción) · 90/q65 =
7.72 MB (≈ producción) · **110/q30 = 7.23 MB (≈ producción y MÁS nítida que
90/q65 → domina)**. Ghostscript resultó estar en 110 dpi: su imagen de la
pág. 11 mide 787×1210 sobre 515.231 pt; el Beta le daba 90.

`transcode_dpi` / `transcode_quality` (opt-in, `None` = inerte) aplican sólo
cuando la fuente llegó sin pérdida Y sale como JPEG. Con 110/30: ad2 6.61→7.23,
ad3 7.45→**7.23** (más chico Y mejor), doc-D 7.94→8.05; doc-A,
doc-C, doc-E y doc-B1 **byte-idénticos**.

**Sólo aplica a `ebook`.** Los otros dos perfiles se midieron el 2026-07-26 y
quedan SIN perillas de transcodificado, por razones distintas:

- **`printer` (175/70): el dpi es INERTE en este corpus.** Los escaneos están a
  150 dpi efectivos, por debajo del objetivo 175 → no hay downsampling que
  canjear. Medido: 175, 200 y 250 dpi dan 14.66/14.67/14.67 MB y el ancho máx
  se queda en 1363 px (el original). No existe el trade que calibramos.
- **`screen` (50/25): el hallazgo se INVIERTE.** A iso-tamaño (50/q25 = 3.00 MB
  vs 60/q12 = 2.96 MB), la firma manuscrita sale MEJOR con la perilla actual:
  a q12 el bloqueo se come los trazos y la fecha se vuelve manchas. Hay un piso
  de q y screen ya está cerca. El bloque de firma digital es ilegible en TODAS
  las variantes (a 50-60 dpi el texto de 6 pt no sobrevive), así que ahí el
  criterio de legibilidad ni siquiera puede arbitrar.

**Lección:** la asignación óptima depende del punto de operación. No extrapolar
la proporción de ebook (dpi ×1.22, q ×0.67) a otros perfiles — medida en los
tres, sólo se sostiene en uno.

### Falsos leads, cerrados por medición (2026-07-26) — NO reabrir

1. ~~"El path line-art no downsamplea; investigar por qué `effective_dpi` sale
   desconocido"~~ — **la premisa era falsa.** El content stream pinta la imagen
   directo (`q 515.231 0 0 792 48.38452 0 cm /Im15 Do Q`) y con 1076×1654 px da
   **150.4 dpi**, perfectamente derivable. A 90 dpi, `diag_buckets` da **67 de
   97** XObjects downsampleados, que concentran **49.11 de los 49.12 MB** de
   imagen: el resample se aplica sobre todo el peso. El "sólo 67 de 194"
   comparaba los 97 stats de gema contra las 198 filas de `pdfimages` — unidades
   distintas. El `ppi=0` de `pdfimages` es artefacto de esa herramienta.
2. ~~"El ancho máx de la salida sigue en 1363 px"~~ — es **una `/SMask`, por
   diseño**. Objeto compartido `obj 164` (1363×60) reusado en páginas 17-24; su
   base sí se downsampleó, la máscara no, porque `process.rs` desactiva el
   resample en máscaras para no mover valores de transparencia. Pesa 0.01 MB.
3. ~~"~100 objetos no generan stat"~~ — es diferencia de unidades: `pdfimages`
   emite una fila por *colocación en página* (136 image + 62 smask = 198); gema
   un stat por *XObject* (82 bases + 15 máscaras = **97**). Cuadra exacto: no
   hay objetos perdidos ni inline images sin contabilizar.

Reproducir: `npm run gs:ref -- "$GEMAPDF_CORPUS" ebook` y después
`gemapdf/scripts/compare-engines.sh "$GEMAPDF_CORPUS" ebook 84` (desde el
commit 57e30ac el arnés recompila siempre: antes podía medir un binario viejo y
emitir una tabla creíble pero falsa).

## 3. MRC — Mixed Raster Content · ❌ MATADO por medición (2026-07-20)

**Veredicto: NO aplica a este corpus.** Spike medido (`examples/mrc_spike.rs`):
Sauvola + máscara G4 (`fax`) + frente constante + fondo JPEG, recompuesto en PDF
renderizable y juzgado a ojo sobre páginas reales. Resultado:
- **La premisa de MRC no se cumple aquí.** El 3–15× de la literatura / Internet
  Archive asume escaneos de **300+ dpi**. Las páginas del corpus son **~120 dpi**
  (1007px para un A4 → texto de ~10px de alto). Binarizar a bilevel a esa
  resolución **destruye el anti-aliasing** que hacía legible el texto pequeño del
  JPEG → salida ~4× más chica pero con el texto **FRAGMENTADO**
  ("Dosihcac ion" en vez de "Dosificación"). MRC no crea resolución que no está.
- Tamaño: ~4× ✓ (cl_p90 formulario, cl_p151 manuscrito). Legibilidad ≥ actual:
  ✗ (bilevel más rugoso que el JPEG anti-aliased; crop lado a lado lo prueba).
  Una limpieza de speckle quita el moteado del fondo pero NO la fragmentación
  del texto (intrínseca a la resolución).
- La estructura MRC **sí renderiza** en poppler (el encoder G4 de `fax`
  funciona, ImageMask válida) — el bloqueo es de CALIDAD, no de plomería.
- **Revivir SOLO si** el corpus migra a escaneos 300+ dpi (archivo formal):
  re-correr `examples/mrc_spike.rs`. No antes: es un subsistema de semanas
  (segmentación robusta, frente de color, clasificador por-página, manejo CMYK)
  para un beneficio que en *este* corpus CUESTA legibilidad.

**Contexto histórico (por qué se creía que era el techo):** el texto nunca
pasaría por DCT → nítido a resolución completa Y archivo 3-15× menor; atacaba la
pérdida #1 medida (resolución: −23.2 puntos SSIM2 de −43.8; ver
`examples/edu_loss.rs`). El spike mostró que a 120 dpi esa "resolución completa"
ya está agotada — el JPEG anti-aliased la aprovecha mejor que un bilevel.

**Matemática núcleo:** binarización adaptativa de Sauvola
`T(x,y) = μ(x,y)·(1 + k·(σ(x,y)/R − 1))` para la máscara; k-means para los
colores de frente/fondo; downsample fuerte de ambos (el fondo tolera mucho).

**Bloques en Rust (licencias verificadas 2026-07-11):**
- Máscara → [`fax`](https://lib.rs/crates/fax) (CCITT G4, encoder+decoder) —
  camino simple; o [`jbig2enc`](https://crates.io/crates/jbig2enc) (Apache-2,
  crate joven) — mejor ratio.
- Referencia de arquitectura: [`archive-pdf-tools`](https://github.com/internetarchive/archive-pdf-tools)
  del Internet Archive (la única implementación open-source probada, millones
  de páginas/día) — **AGPL: solo leer papers/arquitectura, clean-room, jamás
  portar código**.

**⚠️ Advertencia grabada a fuego:** JBIG2 en modo símbolos con pérdida causó el
escándalo Xerox (números intercambiados en escaneos). Para expedientes legales:
G4 o JBIG2 genérico, JAMÁS symbol-matching lossy.

**Riesgos:** segmentación que se come trazos finos (gate visual obligatorio con
el corpus), CPU por página, es un subsistema entero (semanas). Reutiliza el
arnés perceptual (§1) para controlar la calidad de sus capas JPEG.

## 3.b. Quitar croma y blanquear el papel · ❌ MATADOS por medición (2026-09-22)

Dos intentos de mirar el escaneo por lo que *significa* (tinta sobre papel) en vez de por lo que
capturó el sensor. Los dos fallaron por la misma razón de fondo: **lo que parecía peso muerto ya
lo había sacado el pipeline**. Spikes descartables, fuera del árbol; sólo quedaron números.

**Croma.** El 98,6 % del peso medido está en imágenes al menos 70 % grises: los documentos sí son
acromáticos. Pero con 4:2:0 la croma cuesta poco. Sobre 661 imágenes RGB/DCT ≥30 KB, a q45 y
resolución nativa, pasar **todo** a L8 ahorra **9,5 %** (101,36 → 91,71 MB), y ese techo ni
siquiera es aceptable porque mata sellos y firmas de color. Las cuatro bandas de grisura dan
8,6-10,7 %, así que mover el umbral no esconde un premio. Confirma el descarte de julio de
`diag_gray` (gris-como-RGB → L8) y cierra también la variante «base gris + parches de color donde
hay tinta», que queda por debajo de ese techo y además paga los parches y el riesgo de costuras.
Es un techo **de esa muestra y ese punto de operación**, no del PDF final.

**Fondo del papel.** Hipótesis: el ~90 % de los bits es luma y buena parte sería textura y ruido
del papel. Medido **a la resolución y la q que de verdad se codifican** (Beta `ebook`: 90/q45,
transcodificado 110/q30), sobre las 14 526 imágenes que gema recodifica en los 12 PDF, contra la
misma recodificación sin tocar:

| variante | ahorro |
|---|---|
| techo agresivo (todo píxel a ≤24 niveles del blanco local y sin croma → blanco, sin proteger bordes) | **1,85 %** |
| conservador, bloques 8×8 + halo a δ6 | 0,12 % (agranda 2 de los 12 PDF) |
| conservador, δ12 | 0,31 % |

La causa está medida: el **60 %** de los píxeles está en bloques claros uniformes, pero ahí vive
el **0,02 %** de la energía AC. El downsampling y la cuantización previa ya se comieron el ruido
del papel; no queda nada que blanquear. Además, blanquear puede **agrandar**: el agresivo agrandó
2 237 de las 14 526 imágenes al crear transiciones nuevas. Y aunque ganara, una regla de «zona
plana cerca del blanco» no puede certificar que no borra un sello tenue o una marca de agua.

**Revivir sólo si** el corpus cambia a escaneos de alta resolución sin compresión previa, donde
el ruido del papel sí llegaría al encoder. No antes.

Método, comandos y tablas por documento:
`gemapdf-internal-docs/DEVOLUCION-CODEX-2026-09-22-spike-fondo-papel-etapa1.md` y
`CONSULTA-CODEX-2026-09-22-perspectiva-compresion.md`. Una fila (documento 12) re-corrida de cero
dio las mismas cifras de bytes.

La medición barata que quedaba al lado de estas dos, el marginal de `dedupe_images`, se hizo el
2026-09-23 y dio **0 bytes** (ver «Deduplicación conservadora de imágenes» en §1).

## 4. JPX / JPEG2000 (mejor códec dentro del estándar PDF)

**Decodificar: hecho en 0.12.0 (2026-11-28).** El crate propio `gema-jpx` (Rust puro, sin dependencias, `no_std`)
decodifica el perfil de los escáneres y `gema-compress` recodifica esas imágenes a JPEG como cualquier escaneo. Lo que
sigue abierto abajo es **codificar** a JPX como formato de salida.

Wavelets, sin artefactos de bloque, ~20-30% mejor que JPEG a la misma calidad,
`/JPXDecode` es PDF 1.5 estándar. **Bloqueador:** ecosistema de encoders en
Rust puro es pobre (los maduros son bindings a OpenJPEG, C). Revisar el
ecosistema antes de invertir; va DETRÁS de MRC en prioridad.

## 5. Subsetting de fuentes · 🟢 OPT-IN, medido (2026-10-04)

`CompressOptions::subset_fonts` (CLI `--subset-fonts`), **default false**; campo nuevo = cambio incompatible, va en
0.8.0 (CHANGELOG «Unreleased»). Alcance: TrueType de `CIDFontType2` con `CIDToGIDMap` Identity/stream. **Conserva los
GID** (vacía contornos no usados, arrastra componentes de compuestos) y deja sólo las tablas que el PDF usa
(`head hhea maxp loca glyf hmtx cvt fpgm prep OS/2 cmap post` formato 3). Se abstiene ante `/AcroForm/DR`, `/DA` o
recursos no resueltos. Commits `fded53d`…`1b416de`.

Por qué la lista blanca: en `archivo muy grande de comprimir.pdf` el peso de los 100 programas era GPOS 35 %, GSUB 19 %,
hdmx 15 % y **glyf sólo 11,7 %**; vaciar contornos solo ahorraba 0,44 MB.

Medido (perfil `ebook`, 13 originales del corpus):
- `archivo muy grande de comprimir.pdf`: **42,37 → 37,01 MB (−5,37 MB)**; Ghostscript 34,12 MB (brecha 8,3 → 2,9 MB).
- Otros 4 documentos bajan 0,01–0,08 MB; `archivo diferencia 1` (AcroForm) se abstiene; 7 sin cambio.
- **Render idéntico**: 727 páginas con `pdftoppm -r 72 -gray`, diferencia máxima **0**; pdf.js en 26 páginas, diferencia 0.
- **Texto idéntico** (`pdftotext` y `getTextContent`).
- Con la opción apagada, salida **byte a byte igual** a `main` previo en los 13 documentos. `cargo test --workspace` 391/391.

Pendiente: decidir con HG si pasa a default (y en qué perfiles) y cablearla en el worker del portfolio; TrueType
simples y CFF siguen fuera (≈0,3 MB en el corpus).

## 6. Coberturas menores (horas, no semanas)

- `/SMask /None` (Name): **hecho**; se trata como ausencia de máscara.
- ExtGState luminosity softmasks (`/SMask <</G form>>`): **medido el
  2026-08-29**. Las 8 máscaras del corpus sí tienen una imagen `/DCTDecode` en
  su grupo `/G`; el SHA-256 del stream crudo prueba que **7 de 8 salen
  byte-idénticas** (recomprimirlas no ganaba bytes y el pipeline conserva el
  original) y **1 sí se recomprime con pérdida**: `2897 0 R`,
  `c250878152f5a42b…` → `bd690671fdece487…` (`archivo muy grande de
  comprimir.pdf`, pág 61: 18,736 → 17,940 B). En esa página, renderizada con
  `pdftoppm` a 100 dpi, la comparación subpíxel dio delta máximo 1/255, 0.06% de
  subpíxeles tocados y ninguno con delta > 2. Es la única máscara modificada del
  corpus, por lo que el ensayo cubre el único caso afectado, pero no permite
  generalizar a otros renderizadores o resoluciones: **en el único caso
  modificado, bajo este ensayo, no se observó pérdida visual suficiente para
  activar el criterio (c)** del §3.
- Dimensiones adversariales: **hecho** para width/height negativos, cero y
  altura sobre el máximo.
- Warning perceptual: **hecho**; usa `Q_MAX` en vez de hardcodear 90.
- `/Matte` vs máscara no-inspeccionable: **hecho**; motivos separados.
- `/Contents` como arreglo de streams: **cubierto** por regresión de CTM/DPI.

### Telemetría de oportunidades (2026-08-09)

`ImageStat::skip_reason` y `Report::image_skip_summary` exponen causas estables,
conteos y bytes. CLI, WASM y `usage_report` las publican sin analizar textos de
warnings. Medición sobre 11 PDFs, con output default byte-idéntico 11/11:

- `unsupported_bit_depth`: 10 imágenes / 89,360 bytes;
- `decode_failed`: 1 / 10,948 bytes;
- `soft_mask_matte`: 3 / 14,118 bytes;
- `unsupported_color_space`: 3 / 4,659 bytes;
- `ccitt`: 5 / 4,223 bytes;
- `indexed_sub_byte`: 1 / 1,664 bytes.

Conclusión: Indexed sub-byte y CCITT no justifican desarrollo para este corpus.
El mayor grupo pendiente completo suma menos de 0.1 MB y tampoco es una palanca
de compresión relevante.

### Telemetría estructural — Slice D (2026-08-29)

Módulo `telemetry` (cargo feature no-default), consumido por `usage_report`.
Mide lo que hoy queda fuera del pipeline de imágenes, para decidir Slice E con
datos. Corpus de 13 PDFs, 574,246,661 bytes de entrada:

| métrica | valor |
|---|---|
| imágenes alcanzables sólo dentro de Forms | 19,846,889 B = **3.46%** de la entrada · 139 imágenes · 8 documentos |
| imágenes inline (`BI`/`ID`/`EI`) | 354,552 B = **0.062%** · 267 imágenes |
| soft masks de luminosidad en ExtGState | 8 máscaras · 6 documentos |
| recursos no inspeccionables | 0 |

**Resultado: Slice E no se abre.** La justificación es sutil y conviene no
resumirla mal:

**Forms SÍ gana la compuerta escrita** del §6 del spec de límites (≥1% de los
bytes de imagen en ≥2 documentos). No se descarta por umbral, sino por
**evidencia más fuerte que el umbral**: el A/B productivo del 2026-08-10
implementó el lever completo y midió **0 bytes, 11/11 byte-idénticos**. Y el
**98.9% de la masa** de la métrica (19,626,959 de 19,846,889 B) está en
`doc-B 4.pdf`, que ese A/B cubrió con `0.000%, hash igual`.

Queda registrado como **excepción explícita**: un proxy que gana la compuerta
pero cuyo beneficio ya fue falsificado experimentalmente. El proceso no
contemplaba este caso.

Además, la métrica mide **alcanzabilidad, no compresión perdida**. El pipeline
enumera los XObjects de imagen directamente desde `doc.objects`, sin depender de
que sean alcanzables desde el content stream: esas imágenes **ya entran al
pipeline**. Para la compresión, la recursión aportaría el DPI efectivo que
gobierna el downsampling; además, podría alterar la metadata heurística
`has_scanned_pages`, porque esa evidencia comparte el mismo recorrido geométrico.
El A/B de 0 bytes sigue cerrando el lever de compresión, pero no demuestra que
el reporte sea idéntico. Son *19.8 MB sin geometría de colocación*, no *19.8 MB
ignorados*.

**Inline**: 0.062%, un orden de magnitud debajo del umbral. Cerrado.

Corrida: `gemapdf-internal-docs/benchmarks/20260829T235500Z-5833f4bd-slice-d-telemetria/`.

## 7. Publicación del repo (contexto para todo lo anterior)

Plan declarado: publicar la librería en un repo aparte. Checklist:
- Superficie pública endurecida (2026-08-10): `Display`/`FromStr` en `Profile` y
  `SignaturePolicy` (los bindings ya no duplican el mapeo de nombres),
  `#[non_exhaustive]` en los enums que el pipeline hace crecer
  (`ImageSkipReason`, `Warning`, `GemaError`, `Phase`, `ImageAction`) y
  `#![warn(missing_docs)]` con toda la API documentada. Esto se hace ANTES de
  publicar: después, cada uno de esos cambios sería incompatible.
- Licencias del árbol: todas permisivas (MIT/Apache/BSD) — verificado; el modo
  perceptual añade ssimulacra2 (BSD-2) solo bajo feature.
- El remote `origin` ya existe y las ramas ancla `v2.0-levers` y
  `v2.0-portable` ya están publicadas allí.
- CI ya listo (`.github/workflows/ci.yml`: fmt, tests y clippy en ambas
  variantes de features, build wasm + guard anti-ssimulacra2).
- Gate local activo: hook `hooks/pre-commit` (`core.hooksPath=hooks`).
