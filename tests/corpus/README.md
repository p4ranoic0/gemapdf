# Corpus de PDFs de generadores reales

Este directorio contiene PDFs pequeños con contenido **100 % sintético** (texto en español con tildes, diéresis y `ñ`, tablas, fotografías JPEG, sellos PNG con transparencia/SMask, imágenes recortadas estilo `object-fit: cover` y una imagen JPEG 2000 CMYK con tiles y capas), producidos por generadores reales para ejercitar `gema-compress` y `gema-edit` de ida y vuelta.

Cualquier archivo `*.pdf` añadido a este directorio es recogido automáticamente por los tests de integración (`crates/gema-compress/tests/corpus.rs` y `crates/gema-edit/tests/corpus.rs`).

## Archivos incluidos

| Archivo | Generador y versión | Páginas | Tamaño | Qué ejercita |
| --- | --- | ---: | ---: | --- |
| `chrome-headless.pdf` | Google Chrome `159.0.8154.108` (`Skia/PDF m159`, `--headless --print-to-pdf`, fuente del sistema `.SFNS`) | 3 | 494 KiB | HTML/CSS real con fuentes `Type 3` (`.SFNS` de macOS), ICC, JPEG, PNG con SMask y `object-fit: cover` (clip rectangular) |
| `chrome-arial.pdf` | Google Chrome `159.0.8154.108` (`Skia/PDF m159`, mismo HTML con `Arial`, `Georgia` y `Courier New`) | 3 | 423 KiB | Fuentes `CID TrueType` (`Identity-H`) como emite Chrome en Windows y Linux, además de ICC, JPEG, SMask y `object-fit: cover` |
| `quartz-pdfkit.pdf` | macOS `27.3` (`Build 26C60`) Quartz `PDFContext` vía Swift `6.4.4` (`CoreGraphics` + `AppKit`) | 3 | 286 KiB | Motor PDF nativo de macOS, perfiles ICC, interpolación de imagen, SMask y `CGContext.clip(to:)` |
| `reportlab.pdf` | ReportLab `5.1.3` + Pillow `13.0.0` (`uv run --with reportlab --with pillow`) | 3 | 308 KiB | Content streams e imágenes con `/Filter [/ASCII85Decode /FlateDecode]` por defecto, `Table` y `clipPath` |
| `qpdf-objstm.pdf` | `qpdf 12.3.2` (`--object-streams=generate` sobre `chrome-headless.pdf`) | 3 | 426 KiB | PDF 1.5 con object streams (`/ObjStm`) y tabla xref comprimida (`/XRef`) |
| `qpdf-linearized.pdf` | `qpdf 12.3.2` (`--linearize` sobre `reportlab.pdf`) | 3 | 301 KiB | PDF linealizado (`Optimized: yes`) con tabla de hints |
| `qpdf-uncompressed.pdf` | `qpdf 12.3.2` (`--stream-data=uncompress` sobre `reportlab.pdf`) | 3 | 782 KiB | Content streams y streams Flate sin comprimir |
| `jpx-cmyk-tiled.pdf` | OpenJPEG `2.5.4` (`opj_compress`) + script Python (`Pillow 13.0.0`) | 2 | 282 KiB | Imagen `/JPXDecode` `DeviceCMYK` 512×384 en 12 tiles (`128×128`), 6 capas, RLCP, MCT=1, `-TP R`, más JPEG, SMask y clip exclusivo |

Tamaño total del corpus: **~3,2 MiB** (límite del repositorio: < 8 MiB; máximo por archivo: < 1,5 MiB).

## Huecos conocidos

1. **Fuentes `Type 3` → `skipped_unsupported_text`**: en macOS, Chrome emite la fuente del sistema (`.SFNS`) como `Type 3` (`chrome-headless.pdf` y su derivado `qpdf-objstm.pdf`), lo que hace que `remove_text_glyphs` devuelva `skipped_unsupported_text`. El mismo HTML con `Arial`, `Georgia` y `Courier New` (`chrome-arial.pdf`) se emite como `CID TrueType` (`Identity-H`), equivalente al comportamiento en Windows y Linux, y `remove_text_glyphs` sí borra los glifos (`removed`).

Las tres imágenes de `chrome-headless.pdf`, `chrome-arial.pdf` y `qpdf-objstm.pdf`
se listan y pueden moverse, redimensionarse y borrarse. El clip rectangular
compartido de la página 1 contiene enteras sus dos imágenes: se conserva y se
transforma sólo cada invocación, manteniendo el destino dentro del clip. La
imagen `object-fit: cover` de la página 2 conserva su clip exclusivo. Las
matrices con altura negativa y los BDC/EMC que cruzan límites `q`/`Q` se
conservan; no eran la causa de la omisión.

## Generadores omitidos

- **Microsoft Word, Excel y PowerPoint (`16.118` en macOS `27.3`)**: en macOS están confinados en App Sandbox. Aunque aceptan comandos AppleScript básicos, exportar a PDF (`save as ... file format format PDF`) hacia rutas externas dispara un diálogo modal interactivo de acceso a archivos (*Grant File Access*) que bloquea la automatización (`-1712` timeout), y macOS impide escribir desde la terminal en sus contenedores (`~/Library/Group Containers/UBF8T346G9.Office` y `~/Library/Containers/com.microsoft.*/Data/Documents` devuelven `Operation not permitted`). Si se añaden manualmente PDFs exportados desde Office más adelante, deben limpiarse antes de metadatos personales y colocarse en este directorio.

## Regeneración

```bash
./tests/corpus/generate.sh
```

El script crea todos los archivos temporales (imágenes sintéticas, HTML, script Swift y `cmyk.raw`) en un directorio temporal (`mktemp -d`) que se borra automáticamente al terminar, y usa `uv run --with ...` para no instalar dependencias ni crear entornos virtuales en el repositorio.

## Limpieza y verificación de metadatos personales

Ningún archivo del corpus debe contener nombres de usuario, rutas locales (`/Users/...`, `/home/...`) ni nombres de equipo:

1. En `chrome-headless.pdf` y `chrome-arial.pdf` se fija explícitamente `<title>` y `--no-pdf-header-footer` para evitar que Chrome incluya la URL `file:///...` en cabeceras o en `/Title`.
2. En `quartz-pdfkit.pdf`, `reportlab.pdf` y `jpx-cmyk-tiled.pdf` los campos `/Title`, `/Author` y `/Creator` se asignan explícitamente a valores genéricos (`Corpus GemaPDF`).
3. Si se incorpora un PDF de un generador externo (por ejemplo Office) que inyecte `/Author`, XMP o rutas locales, límpialo antes de guardarlo usando `qpdf` conservando la estructura de streams:
   ```bash
   # Inspeccionar metadatos en JSON y quitar /Info o /Metadata:
   qpdf --json entrada.pdf > meta.json
   # O reescribir sin streams alterados eliminando /Info /Metadata con --update-from-json,
   # y comprobar después con pdfinfo y grep sobre la salida descomprimida:
   qpdf --qdf --stream-data=uncompress salida.pdf /tmp/check.pdf
   pdfinfo salida.pdf
   ```
4. `generate.sh` incluye al final una comprobación automática (`[7/7]`) que falla si detecta el usuario, nombre completo, hostname o rutas `/Users/` o `/home/` tanto en el PDF final como en su volcado descomprimido (`qpdf --qdf --stream-data=uncompress`).
