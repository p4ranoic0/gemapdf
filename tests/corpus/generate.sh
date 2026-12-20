#!/usr/bin/env bash
# Regenera el corpus de PDFs reales en tests/corpus/.
#
# Dependencias en macOS:
#   - Google Chrome (/Applications/Google Chrome.app)
#   - swift (Apple Swift / CoreGraphics / AppKit / Quartz PDFContext)
#   - uv (descarga temporalmente pillow y reportlab sin instalar venv en el repo)
#   - qpdf
#   - opj_compress (OpenJPEG)
#
# Microsoft Word, Excel y PowerPoint no se automatizan aquí porque en macOS su
# sandbox bloquea la exportación no interactiva a PDF con un diálogo modal de
# permisos de acceso a archivos (ver README.md).

set -euo pipefail

CORPUS_DIR="$(cd "$(dirname "$0")" && pwd)"
CHROME_BIN="${CHROME_BIN:-/Applications/Google Chrome.app/Contents/MacOS/Google Chrome}"
OPJ_COMPRESS="${OPJ_COMPRESS:-$(command -v opj_compress || echo /opt/homebrew/bin/opj_compress)}"
QPDF_BIN="${QPDF_BIN:-$(command -v qpdf)}"
UV_BIN="${UV_BIN:-$(command -v uv)}"
SWIFT_BIN="${SWIFT_BIN:-$(command -v swift)}"

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT HUP INT TERM

echo "[1/7] Generando imágenes sintéticas deterministas..."
"$UV_BIN" run --with pillow python3 - "$WORK" <<'PY'
import math
import sys
from pathlib import Path
from PIL import Image, ImageDraw

out = Path(sys.argv[1])

# 1. Foto JPEG (640x480): degradado atmosférico + grano determinista + formas
w, h = 640, 480
foto = Image.new("RGB", (w, h))
px = foto.load()
for y in range(h):
    for x in range(w):
        seed = (x * 73856093 ^ y * 19349663) & 0xFFFF
        grain = (seed % 29) - 14
        r = max(0, min(255, int(35 + 175 * x / w + 35 * math.sin(y / 38.0)) + grain))
        g = max(0, min(255, int(55 + 145 * y / h + 25 * math.cos(x / 46.0)) + grain))
        b = max(0, min(255, int(190 - 110 * (x + y) / (w + h)) + grain))
        px[x, y] = (r, g, b)
draw = ImageDraw.Draw(foto)
draw.rounded_rectangle((48, 44, 290, 176), radius=18, fill=(242, 236, 224), outline=(30, 58, 95), width=4)
draw.ellipse((390, 110, 580, 300), fill=(214, 92, 58), outline=(255, 245, 235), width=5)
draw.polygon([(90, 420), (260, 220), (430, 420)], fill=(38, 118, 102), outline=(20, 60, 52))
foto.save(out / "foto.jpg", format="JPEG", quality=92, subsampling=0)

# 2. PNG con canal alfa suave (360x360): sello geométrico semitransparente
sw = 360
sello = Image.new("RGBA", (sw, sw), (0, 0, 0, 0))
spx = sello.load()
cx, cy = sw / 2.0, sw / 2.0
for y in range(sw):
    for x in range(sw):
        dx, dy = x - cx, y - cy
        dist = math.hypot(dx, dy)
        if 128 <= dist <= 162:
            alpha = int(230 * (1.0 - abs(dist - 145.0) / 18.0))
            spx[x, y] = (24, 84, 148, max(0, min(255, alpha)))
        elif dist < 120:
            wave = 0.5 + 0.5 * math.sin((x + y) / 14.0)
            alpha = int(125 + 65 * wave)
            spx[x, y] = (212, 118, 36, alpha)
sdraw = ImageDraw.Draw(sello)
sdraw.ellipse((20, 20, sw - 20, sw - 20), outline=(18, 56, 104, 245), width=6)
sdraw.ellipse((54, 54, sw - 54, sw - 54), outline=(18, 56, 104, 210), width=3)
sdraw.polygon([(180, 74), (212, 152), (294, 158), (230, 208), (250, 286),
               (180, 242), (110, 286), (130, 208), (66, 158), (148, 152)],
              fill=(255, 250, 240, 215), outline=(22, 62, 112, 245))
sello.save(out / "sello-alpha.png", format="PNG", optimize=True)

# 3. Banner panorámico JPEG (800x400) para probar recortes tipo object-fit: cover
bw, bh = 800, 400
banner = Image.new("RGB", (bw, bh))
bpx = banner.load()
for y in range(bh):
    for x in range(bw):
        seed = (x * 19349663 ^ y * 83492791) & 0xFFFF
        grain = (seed % 25) - 12
        r = max(0, min(255, int(220 - 150 * x / bw) + grain))
        g = max(0, min(255, int(65 + 150 * (1.0 - abs(y - bh / 2.0) / (bh / 2.0))) + grain))
        b = max(0, min(255, int(70 + 160 * x / bw) + grain))
        bpx[x, y] = (r, g, b)
bdraw = ImageDraw.Draw(banner)
for i in range(0, bw, 80):
    bdraw.line([(i, 0), (i, bh)], fill=(255, 255, 255), width=2)
bdraw.ellipse((280, 60, 520, 340), fill=(250, 216, 92), outline=(24, 38, 64), width=6)
bdraw.rectangle((60, 120, 220, 280), fill=(42, 140, 168), outline=(255, 255, 255), width=4)
bdraw.rectangle((580, 120, 740, 280), fill=(176, 56, 92), outline=(255, 255, 255), width=4)
banner.save(out / "banner-cover.jpg", format="JPEG", quality=92, subsampling=0)
PY

echo "[2/7] Generando chrome-headless.pdf y chrome-arial.pdf..."
cat > "$WORK/documento.html" <<EOF
<!DOCTYPE html>
<html lang="es">
<head>
  <meta charset="utf-8">
  <title>Informe Técnico de Calibración — Corpus GemaPDF</title>
  <style>
    @page { size: A4; margin: 18mm; }
    body {
      font-family: -apple-system, BlinkMacSystemFont, "Helvetica Neue", Arial, sans-serif;
      color: #1c2430;
      line-height: 1.45;
      font-size: 11pt;
    }
    h1 { font-size: 18pt; color: #163a5f; border-bottom: 2px solid #163a5f; padding-bottom: 4pt; }
    h2 { font-size: 13pt; color: #24527a; margin-top: 16pt; }
    table { width: 100%; border-collapse: collapse; margin: 12pt 0; font-size: 10pt; }
    th, td { border: 1px solid #9aa8b8; padding: 6pt 8pt; text-align: left; }
    th { background: #e8eef5; color: #163a5f; }
    tr:nth-child(even) td { background: #f8fafc; }
    .grid { display: flex; gap: 14pt; align-items: flex-start; margin-top: 10pt; }
    .card { flex: 1; border: 1px solid #cbd5e1; padding: 8pt; background: #fcfdff; }
    .foto { width: 100%; height: auto; display: block; }
    .alpha-bg {
      background: repeating-linear-gradient(45deg, #eef2f7, #eef2f7 8px, #dce4ee 8px, #dce4ee 16px);
      padding: 8pt;
      text-align: center;
    }
    .alpha-bg img { width: 140pt; height: 140pt; }
    .cover-box {
      width: 240pt;
      height: 150pt;
      overflow: hidden;
      border: 2px solid #163a5f;
      margin: 10pt 0;
    }
    .cover-box img {
      width: 100%;
      height: 100%;
      object-fit: cover;
      object-position: center;
      display: block;
    }
    .page-break { break-before: page; page-break-before: always; }
    .note { font-size: 9.5pt; color: #475569; }
  </style>
</head>
<body>
  <h1>Informe Técnico de Calibración — Año 2026</h1>
  <p>
    Este documento sintético valida el comportamiento del motor de compresión y edición
    sobre texto en español con tildes, diéresis y eñes: <strong>ñandú, pingüino, árbol,
    cañón, evaluación, diseño, síntesis, prólogo, cigüeña, otoño y señalización</strong>.
  </p>
  <h2>1. Registro de mediciones por estación</h2>
  <table>
    <thead>
      <tr>
        <th>Código</th>
        <th>Estación meteorológica</th>
        <th>Altitud (m)</th>
        <th>Precipitación (mm)</th>
        <th>Observación</th>
      </tr>
    </thead>
    <tbody>
      <tr><td>EST-01</td><td>Cañón del Altiplano</td><td>3 820</td><td>412,5</td><td>Señal estable en otoño</td></tr>
      <tr><td>EST-02</td><td>Bahía del Pingüino</td><td>18</td><td>1 085,0</td><td>Humedad salina elevada</td></tr>
      <tr><td>EST-03</td><td>Peñón de la Cigüeña</td><td>1 490</td><td>634,2</td><td>Calibración periódica</td></tr>
      <tr><td>EST-04</td><td>Llanura del Ñandú</td><td>540</td><td>289,8</td><td>Ráfagas con polvo fino</td></tr>
    </tbody>
  </table>
  <div class="grid">
    <div class="card">
      <strong>Figura 1: Fotografía JPEG sintética</strong>
      <img class="foto" src="foto.jpg" alt="Fotografía sintética">
    </div>
    <div class="card">
      <strong>Figura 2: Sello PNG con transparencia</strong>
      <div class="alpha-bg">
        <img src="sello-alpha.png" alt="Sello con canal alfa">
      </div>
    </div>
  </div>

  <div class="page-break"></div>
  <h1>2. Verificación de recorte «cover» y geometría</h1>
  <p>
    La imagen panorámica de 800×400 píxeles se inserta dentro de una caja más estrecha con
    <code>object-fit: cover</code>. En el PDF generado por Chromium/Skia esto introduce un
    clip rectangular que recorta los bordes laterales de la imagen original.
  </p>
  <div class="cover-box">
    <img src="banner-cover.jpg" alt="Banner recortado con object-fit cover">
  </div>
  <p class="note">
    Comprobación adicional de caracteres: ¿Cómo funcionará la edición regional sobre
    párrafos españoles con acentos á, é, í, ó, ú, ü y ñ? ¡Sin pérdida de posición!
  </p>

  <div class="page-break"></div>
  <h1>3. Conclusiones y anexos de control</h1>
  <p>
    La tercera página permite verificar el reordenamiento multipágina (inversión del orden
    de hojas) sin perder recursos compartidos ni fuentes embebidas.
  </p>
  <table>
    <thead>
      <tr><th>Perfil</th><th>Resolución objetivo</th><th>Calidad JPEG</th><th>Estado</th></tr>
    </thead>
    <tbody>
      <tr><td>Pantalla (screen)</td><td>72 ppp</td><td>40</td><td>Verificación automática</td></tr>
      <tr><td>Lectura (ebook)</td><td>150 ppp</td><td>65</td><td>Verificación automática</td></tr>
      <tr><td>Impresión (printer)</td><td>300 ppp</td><td>80</td><td>Verificación automática</td></tr>
    </tbody>
  </table>
</body>
</html>
EOF

"$CHROME_BIN" \
  --headless \
  --disable-gpu \
  --no-pdf-header-footer \
  --print-to-pdf="$CORPUS_DIR/chrome-headless.pdf" \
  "file://$WORK/documento.html" >/dev/null 2>&1

# Mismo HTML con Arial, Georgia y Courier New (evita .SFNS en macOS, que Chrome
# emite como fuente Type 3; así emite CID TrueType como en Windows y Linux).
sed \
  -e 's/font-family: -apple-system, BlinkMacSystemFont, "Helvetica Neue", Arial, sans-serif;/font-family: Arial, sans-serif;/' \
  -e 's/h1 { /h1 { font-family: Georgia, serif; /' \
  -e 's/h2 { /h2 { font-family: Georgia, serif; /' \
  -e 's/\.note { /.note { font-family: Georgia, serif; /' \
  -e 's|</style>|    code { font-family: "Courier New", monospace; }\n  </style>|' \
  "$WORK/documento.html" > "$WORK/documento-arial.html"

"$CHROME_BIN" \
  --headless \
  --disable-gpu \
  --no-pdf-header-footer \
  --print-to-pdf="$CORPUS_DIR/chrome-arial.pdf" \
  "file://$WORK/documento-arial.html" >/dev/null 2>&1

echo "[3/7] Generando quartz-pdfkit.pdf (Swift + CoreGraphics / Quartz PDFContext)..."
cat > "$WORK/make_quartz.swift" <<'SWIFT'
import Foundation
import CoreGraphics
import AppKit

let args = CommandLine.arguments
guard args.count == 3 else {
    fputs("Uso: make_quartz.swift <work_dir> <out_pdf>\n", stderr)
    exit(1)
}
let workDir = URL(fileURLWithPath: args[1])
let outURL = URL(fileURLWithPath: args[2])

func loadCGImage(_ name: String) -> CGImage {
    let url = workDir.appendingPathComponent(name)
    guard let src = CGImageSourceCreateWithURL(url as CFURL, nil),
          let img = CGImageSourceCreateImageAtIndex(src, 0, nil) else {
        fputs("No se pudo cargar imagen: \(name)\n", stderr)
        exit(1)
    }
    return img
}

let foto = loadCGImage("foto.jpg")
let sello = loadCGImage("sello-alpha.png")
let banner = loadCGImage("banner-cover.jpg")

var mediaBox = CGRect(x: 0, y: 0, width: 595, height: 842)
let auxInfo: [CFString: Any] = [
    kCGPDFContextTitle: "Informe Técnico de Calibración — Quartz",
    kCGPDFContextAuthor: "Corpus GemaPDF",
    kCGPDFContextCreator: "GemaPDF Quartz Swift Script",
    kCGPDFContextSubject: "Documento sintético de prueba en español"
]

guard let ctx = CGContext(outURL as CFURL, mediaBox: &mediaBox, auxInfo as CFDictionary) else {
    fputs("No se pudo crear CGContext PDF\n", stderr)
    exit(1)
}

func drawText(_ text: String, in rect: CGRect, font: NSFont, color: NSColor = .black) {
    let attrs: [NSAttributedString.Key: Any] = [
        .font: font,
        .foregroundColor: color
    ]
    let str = NSAttributedString(string: text, attributes: attrs)
    NSGraphicsContext.saveGraphicsState()
    NSGraphicsContext.current = NSGraphicsContext(cgContext: ctx, flipped: false)
    str.draw(in: rect)
    NSGraphicsContext.restoreGraphicsState()
}

func drawTable(originY: CGFloat, rows: [[String]], colWidths: [CGFloat]) {
    let startX: CGFloat = 50
    let rowH: CGFloat = 24
    let headerFont = NSFont.boldSystemFont(ofSize: 10)
    let bodyFont = NSFont.systemFont(ofSize: 10)

    for (rIdx, row) in rows.enumerated() {
        let y = originY - CGFloat(rIdx + 1) * rowH
        var x = startX
        for (cIdx, cell) in row.enumerated() {
            let w = colWidths[cIdx]
            let cellRect = CGRect(x: x, y: y, width: w, height: rowH)
            if rIdx == 0 {
                ctx.setFillColor(red: 0.90, green: 0.93, blue: 0.96, alpha: 1)
                ctx.fill(cellRect)
            } else if rIdx % 2 == 0 {
                ctx.setFillColor(red: 0.97, green: 0.98, blue: 0.99, alpha: 1)
                ctx.fill(cellRect)
            }
            ctx.setStrokeColor(red: 0.55, green: 0.62, blue: 0.70, alpha: 1)
            ctx.setLineWidth(0.75)
            ctx.stroke(cellRect)
            let textRect = CGRect(x: x + 6, y: y + 4, width: w - 12, height: rowH - 8)
            drawText(cell, in: textRect, font: rIdx == 0 ? headerFont : bodyFont,
                     color: rIdx == 0 ? NSColor(calibratedRed: 0.08, green: 0.22, blue: 0.37, alpha: 1) : .black)
            x += w
        }
    }
}

let titleFont = NSFont.boldSystemFont(ofSize: 18)
let subFont = NSFont.boldSystemFont(ofSize: 13)
let bodyFont = NSFont.systemFont(ofSize: 11)
let navy = NSColor(calibratedRed: 0.09, green: 0.23, blue: 0.37, alpha: 1)

// --- Página 1 ---
ctx.beginPDFPage(nil)
drawText("Informe Técnico de Calibración — Quartz (Año 2026)",
         in: CGRect(x: 50, y: 760, width: 495, height: 32), font: titleFont, color: navy)
drawText("Texto en español con tildes, diéresis y eñes: ñandú, pingüino, árbol, cañón, diseño, evaluación, síntesis, prólogo y señalización periódica.",
         in: CGRect(x: 50, y: 705, width: 495, height: 48), font: bodyFont)
drawTable(
    originY: 690,
    rows: [
        ["Código", "Estación", "Altitud (m)", "Observación"],
        ["EST-01", "Cañón del Altiplano", "3 820", "Señal estable en otoño"],
        ["EST-02", "Bahía del Pingüino", "18", "Humedad salina elevada"],
        ["EST-03", "Peñón de la Cigüeña", "1 490", "Calibración anual"],
        ["EST-04", "Llanura del Ñandú", "540", "Ráfagas con polvo fino"]
    ],
    colWidths: [75, 165, 85, 170]
)

drawText("Figura 1: Fotografía JPEG y sello PNG con transparencia",
         in: CGRect(x: 50, y: 515, width: 495, height: 22), font: subFont, color: navy)
ctx.draw(foto, in: CGRect(x: 50, y: 315, width: 250, height: 188))
// Fondo rayado bajo el PNG semitransparente
ctx.saveGState()
ctx.setFillColor(red: 0.92, green: 0.94, blue: 0.97, alpha: 1)
ctx.fill(CGRect(x: 335, y: 315, width: 188, height: 188))
ctx.draw(sello, in: CGRect(x: 345, y: 325, width: 168, height: 168))
ctx.restoreGState()
ctx.endPDFPage()

// --- Página 2 ---
ctx.beginPDFPage(nil)
drawText("2. Recorte equivalente a «object-fit: cover» en Quartz",
         in: CGRect(x: 50, y: 760, width: 495, height: 32), font: titleFont, color: navy)
drawText("La imagen panorámica de 800×400 px se dibuja escalada para cubrir una caja de 240×160 pt y se recorta con un clip rectangular explícito.",
         in: CGRect(x: 50, y: 705, width: 495, height: 48), font: bodyFont)
let clipBox = CGRect(x: 50, y: 500, width: 240, height: 160)
ctx.saveGState()
ctx.clip(to: clipBox)
// Aspect ratio 2:1 -> para cubrir alto 160 necesitamos ancho 320, centrado en x=50..290
ctx.draw(banner, in: CGRect(x: 10, y: 500, width: 320, height: 160))
ctx.restoreGState()
ctx.setStrokeColor(red: 0.09, green: 0.23, blue: 0.37, alpha: 1)
ctx.setLineWidth(1.5)
ctx.stroke(clipBox)
drawText("¿Cómo responde el editor al mover o eliminar una imagen recortada? ¡Se valida automáticamente!",
         in: CGRect(x: 50, y: 440, width: 495, height: 40), font: bodyFont)
ctx.endPDFPage()

// --- Página 3 ---
ctx.beginPDFPage(nil)
drawText("3. Resumen de perfiles y cierre multipágina",
         in: CGRect(x: 50, y: 760, width: 495, height: 32), font: titleFont, color: navy)
drawText("Página final de comprobación para inversión de páginas y conservación de recursos.",
         in: CGRect(x: 50, y: 715, width: 495, height: 36), font: bodyFont)
drawTable(
    originY: 690,
    rows: [
        ["Perfil", "PPP", "Calidad JPEG", "Resultado esperado"],
        ["screen", "72", "40", "Menor peso, mismo número de páginas"],
        ["ebook", "150", "65", "Balance lectura / tamaño"],
        ["printer", "300", "80", "Alta fidelidad de impresión"]
    ],
    colWidths: [80, 60, 100, 255]
)
ctx.endPDFPage()
ctx.closePDF()
SWIFT

"$SWIFT_BIN" "$WORK/make_quartz.swift" "$WORK" "$CORPUS_DIR/quartz-pdfkit.pdf"

echo "[4/7] Generando reportlab.pdf (uv run --with reportlab --with pillow)..."
"$UV_BIN" run --with reportlab --with pillow python3 - "$WORK" "$CORPUS_DIR/reportlab.pdf" <<'PY'
import sys
from pathlib import Path
from reportlab.lib import colors
from reportlab.lib.pagesizes import A4
from reportlab.pdfgen import canvas
from reportlab.platypus import Table, TableStyle

work = Path(sys.argv[1])
out_pdf = sys.argv[2]

# Por defecto ReportLab usa useA85=1 y pageCompression=1 -> /Filter [/ASCII85Decode /FlateDecode]
c = canvas.Canvas(out_pdf, pagesize=A4, pageCompression=1)
c.setTitle("Informe Técnico de Calibración — ReportLab")
c.setAuthor("Corpus GemaPDF")
c.setSubject("Documento sintético con streams ASCII85 + Flate")
c.setCreator("GemaPDF ReportLab Script")

W, H = A4

# --- Página 1 ---
c.setFillColorRGB(0.09, 0.23, 0.37)
c.setFont("Helvetica-Bold", 17)
c.drawString(50, H - 65, "Informe Técnico de Calibración — ReportLab (Año 2026)")

c.setFillColor(colors.black)
c.setFont("Helvetica", 11)
c.drawString(50, H - 98, "Texto en español con tildes, diéresis y eñes: ñandú, pingüino, árbol, cañón,")
c.drawString(50, H - 114, "diseño, evaluación, síntesis, prólogo, cigüeña, otoño y señalización.")

data = [
    ["Código", "Estación meteorológica", "Altitud (m)", "Observación"],
    ["EST-01", "Cañón del Altiplano", "3 820", "Señal estable en otoño"],
    ["EST-02", "Bahía del Pingüino", "18", "Humedad salina elevada"],
    ["EST-03", "Peñón de la Cigüeña", "1 490", "Calibración periódica"],
    ["EST-04", "Llanura del Ñandú", "540", "Ráfagas con polvo fino"],
]
tbl = Table(data, colWidths=[65, 165, 80, 180])
tbl.setStyle(TableStyle([
    ("BACKGROUND", (0, 0), (-1, 0), colors.Color(0.90, 0.93, 0.96)),
    ("TEXTCOLOR", (0, 0), (-1, 0), colors.Color(0.09, 0.23, 0.37)),
    ("FONTNAME", (0, 0), (-1, 0), "Helvetica-Bold"),
    ("FONTNAME", (0, 1), (-1, -1), "Helvetica"),
    ("FONTSIZE", (0, 0), (-1, -1), 10),
    ("GRID", (0, 0), (-1, -1), 0.75, colors.Color(0.60, 0.66, 0.72)),
    ("ROWBACKGROUNDS", (0, 1), (-1, -1), [colors.white, colors.Color(0.97, 0.98, 0.99)]),
    ("PADDING", (0, 0), (-1, -1), 5),
]))
tw, th = tbl.wrap(W - 100, 300)
tbl.drawOn(c, 50, H - 140 - th)

c.setFont("Helvetica-Bold", 12)
c.setFillColorRGB(0.09, 0.23, 0.37)
c.drawString(50, H - 305, "Figuras 1 y 2: Fotografía JPEG y sello PNG con transparencia")
c.drawImage(str(work / "foto.jpg"), 50, H - 510, width=250, height=188)

c.saveState()
c.setFillColorRGB(0.92, 0.94, 0.97)
c.rect(335, H - 510, 188, 188, stroke=0, fill=1)
c.restoreState()
c.drawImage(str(work / "sello-alpha.png"), 345, H - 500, width=168, height=168, mask="auto")
c.showPage()

# --- Página 2 ---
c.setFillColorRGB(0.09, 0.23, 0.37)
c.setFont("Helvetica-Bold", 16)
c.drawString(50, H - 65, "2. Imagen recortada con clip («object-fit: cover»)")

c.setFillColor(colors.black)
c.setFont("Helvetica", 11)
c.drawString(50, H - 98, "Banner 800×400 px escalado a 320×160 pt y recortado a una ventana de 240×160 pt.")

c.saveState()
p = c.beginPath()
p.rect(50, H - 290, 240, 160)
c.clipPath(p, stroke=0, fill=0)
c.drawImage(str(work / "banner-cover.jpg"), 10, H - 290, width=320, height=160)
c.restoreState()

c.setStrokeColorRGB(0.09, 0.23, 0.37)
c.setLineWidth(1.5)
c.rect(50, H - 290, 240, 160, stroke=1, fill=0)

c.setFont("Helvetica", 11)
c.drawString(50, H - 330, "¿Funcionan correctamente las operaciones de edición sobre streams ASCII85?")
c.showPage()

# --- Página 3 ---
c.setFillColorRGB(0.09, 0.23, 0.37)
c.setFont("Helvetica-Bold", 16)
c.drawString(50, H - 65, "3. Cierre multipágina y tabla de perfiles")

data2 = [
    ["Perfil", "PPP", "Calidad", "Uso"],
    ["screen", "72", "40", "Pantalla"],
    ["ebook", "150", "65", "Lectura digital"],
    ["printer", "300", "80", "Impresión"],
]
tbl2 = Table(data2, colWidths=[90, 70, 80, 250])
tbl2.setStyle(TableStyle([
    ("BACKGROUND", (0, 0), (-1, 0), colors.Color(0.90, 0.93, 0.96)),
    ("FONTNAME", (0, 0), (-1, 0), "Helvetica-Bold"),
    ("FONTNAME", (0, 1), (-1, -1), "Helvetica"),
    ("GRID", (0, 0), (-1, -1), 0.75, colors.grey),
    ("PADDING", (0, 0), (-1, -1), 5),
]))
tw2, th2 = tbl2.wrap(W - 100, 300)
tbl2.drawOn(c, 50, H - 100 - th2)
c.showPage()
c.save()
PY

echo "[5/7] Generando variantes qpdf (object-streams, linearized, uncompressed)..."
"$QPDF_BIN" --object-streams=generate "$CORPUS_DIR/chrome-headless.pdf" "$CORPUS_DIR/qpdf-objstm.pdf"
"$QPDF_BIN" --linearize "$CORPUS_DIR/reportlab.pdf" "$CORPUS_DIR/qpdf-linearized.pdf"
"$QPDF_BIN" --stream-data=uncompress "$CORPUS_DIR/reportlab.pdf" "$CORPUS_DIR/qpdf-uncompressed.pdf"

echo "[6/7] Generando jpx-cmyk-tiled.pdf (OpenJPEG CMYK con tiles y capas)..."
"$UV_BIN" run --with pillow python3 - "$WORK" <<'PY'
import math
import sys
from pathlib import Path

out = Path(sys.argv[1])
w, h = 512, 384
planes = [bytearray() for _ in range(4)]
for y in range(h):
    for x in range(w):
        seed = (x * 73856093 ^ y * 19349663) & 0xFFFF
        grain = seed % 36
        c = min(255, int(190 * x / w) + grain)
        m = min(255, int(190 * y / h) + grain)
        yy = min(255, int(170 * (1.0 - x / w)) + grain)
        k = min(255, int(40 + 40 * (0.5 + 0.5 * math.sin((x + y) / 28.0))))
        # Parches de color sólido CMYK tipo arte gráfico de Illustrator
        if 64 <= y < 176 and 64 <= x < 192:
            c, m, yy, k = 240, 20, 0, 0
        elif 64 <= y < 176 and 288 <= x < 432:
            c, m, yy, k = 30, 190, 210, 25
        elif 224 <= y < 320 and 160 <= x < 352:
            c, m, yy, k = 60, 80, 110, 75
        for plane, val in zip(planes, (c, m, yy, k)):
            plane.append(val)
(out / "cmyk.raw").write_bytes(b"".join(planes))
PY

"$OPJ_COMPRESS" \
  -i "$WORK/cmyk.raw" \
  -F 512,384,4,8,u \
  -o "$WORK/cmyk-tiled.j2k" \
  -I -n 6 -b 32,32 -p RLCP -r 80,60,50,40,30,20 -mct 1 -t 128,128 -TP R >/dev/null

"$UV_BIN" run --with pillow python3 - "$WORK" "$CORPUS_DIR/jpx-cmyk-tiled.pdf" <<'PY'
import sys
import zlib
from pathlib import Path
from PIL import Image

work = Path(sys.argv[1])
out_pdf = Path(sys.argv[2])

jpx_bytes = (work / "cmyk-tiled.j2k").read_bytes()
foto_bytes = (work / "foto.jpg").read_bytes()
banner_bytes = (work / "banner-cover.jpg").read_bytes()

sello = Image.open(work / "sello-alpha.png").convert("RGBA")
sw, sh = sello.size
rgb_raw = sello.convert("RGB").tobytes()
alpha_raw = sello.getchannel("A").tobytes()
rgb_flate = zlib.compress(rgb_raw, 9)
alpha_flate = zlib.compress(alpha_raw, 9)

def pdf_str(s: str) -> bytes:
    # WinAnsiEncoding para Type1 Helvetica
    raw = s.encode("cp1252")
    escaped = bytearray()
    for b in raw:
        if b in (ord("("), ord(")"), ord("\\")):
            escaped.append(ord("\\"))
        escaped.append(b)
    return b"(" + bytes(escaped) + b")"

objects: list[bytes] = []

def add_obj(body: bytes) -> int:
    objects.append(body)
    return len(objects)

def add_stream(dict_entries: str, data: bytes) -> int:
    body = f"<< {dict_entries} /Length {len(data)} >>\nstream\n".encode("ascii") + data + b"\nendstream"
    return add_obj(body)

# 1: Font Helvetica con WinAnsiEncoding
font_reg = add_obj(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica /Encoding /WinAnsiEncoding >>")
font_bold = add_obj(b"<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica-Bold /Encoding /WinAnsiEncoding >>")

# 3: Imagen JPX CMYK 512x384 (12 tiles 128x128, 6 capas, RLCP, MCT)
img_jpx = add_stream(
    "/Type /XObject /Subtype /Image /Width 512 /Height 384 /BitsPerComponent 8 /ColorSpace /DeviceCMYK /Filter /JPXDecode",
    jpx_bytes,
)

# 4: Imagen JPEG foto 640x480
img_foto = add_stream(
    "/Type /XObject /Subtype /Image /Width 640 /Height 480 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /DCTDecode",
    foto_bytes,
)

# 5-6: Imagen RGBA (Flate RGB + SMask Flate Gray)
img_smask = add_stream(
    f"/Type /XObject /Subtype /Image /Width {sw} /Height {sh} /BitsPerComponent 8 /ColorSpace /DeviceGray /Filter /FlateDecode",
    alpha_flate,
)
img_sello = add_stream(
    f"/Type /XObject /Subtype /Image /Width {sw} /Height {sh} /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /FlateDecode /SMask {img_smask} 0 R",
    rgb_flate,
)

# 7: Banner JPEG 800x400 para recorte cover
img_banner = add_stream(
    "/Type /XObject /Subtype /Image /Width 800 /Height 400 /BitsPerComponent 8 /ColorSpace /DeviceRGB /Filter /DCTDecode",
    banner_bytes,
)

# Página 1: texto en español, tabla y la imagen JPX CMYK a ~300 DPI efectivos (122.88x92.16 pt) y 180 DPI (204.8x153.6 pt)
p1_lines = [
    b"0.09 0.23 0.37 rg",
    b"BT /F2 17 Tf 50 775 Td " + pdf_str("Prueba JPEG 2000 CMYK con tiles y capas (Año 2026)") + b" Tj ET",
    b"0 0 0 rg",
    b"BT /F1 11 Tf 50 742 Td " + pdf_str("Texto en español: ñandú, pingüino, árbol, cañón, diseño, evaluación y síntesis.") + b" Tj ET",
    # Tabla 3x3
    b"0.90 0.93 0.96 rg 50 692 495 22 re f",
    b"0.55 0.62 0.70 RG 0.75 w 50 648 495 66 re S 50 670 m 545 670 l S 50 692 m 545 692 l S 215 648 m 215 714 l S 380 648 m 380 714 l S",
    b"0.09 0.23 0.37 rg",
    b"BT /F2 10 Tf 56 699 Td " + pdf_str("Parámetro JPX") + b" Tj ET",
    b"BT /F2 10 Tf 221 699 Td " + pdf_str("Valor codestream") + b" Tj ET",
    b"BT /F2 10 Tf 386 699 Td " + pdf_str("Observación") + b" Tj ET",
    b"0 0 0 rg",
    b"BT /F1 10 Tf 56 677 Td " + pdf_str("Espacio / Tiles") + b" Tj ET",
    b"BT /F1 10 Tf 221 677 Td " + pdf_str("DeviceCMYK / 128x128") + b" Tj ET",
    b"BT /F1 10 Tf 386 677 Td " + pdf_str("12 tiles con tile-parts RLCP") + b" Tj ET",
    b"BT /F1 10 Tf 56 655 Td " + pdf_str("Capas / MCT") + b" Tj ET",
    b"BT /F1 10 Tf 221 655 Td " + pdf_str("6 capas / MCT=1 (CMY)") + b" Tj ET",
    b"BT /F1 10 Tf 386 655 Td " + pdf_str("Ondícula 9/7 irreversible") + b" Tj ET",
    # Imagen JPX CMYK a ~240 DPI efectivos (153.6 x 115.2 pt)
    b"q 153.6 0 0 115.2 50 490 cm /ImJpx Do Q",
    # Foto JPEG al lado (210 x 157.5 pt)
    b"q 210 0 0 157.5 240 468 cm /ImFoto Do Q",
    b"BT /F1 10 Tf 50 450 Td " + pdf_str("Izquierda: JPX CMYK 512x384 (12 tiles, 6 capas). Derecha: JPEG RGB 640x480.") + b" Tj ET",
]
c1 = add_stream("/Filter /FlateDecode", zlib.compress(b"\n".join(p1_lines), 9))

# Página 2: sello RGBA con SMask + banner recortado con clip (object-fit: cover)
p2_lines = [
    b"0.09 0.23 0.37 rg",
    b"BT /F2 16 Tf 50 775 Td " + pdf_str("2. Transparencia SMask y recorte «cover»") + b" Tj ET",
    b"0 0 0 rg",
    b"BT /F1 11 Tf 50 742 Td " + pdf_str("Segunda página con sello alfa y banner panorámico recortado mediante clip explícito.") + b" Tj ET",
    # Fondo claro + sello RGBA
    b"q 0.92 0.94 0.97 rg 50 540 160 160 re f Q",
    b"q 140 0 0 140 60 550 cm /ImSello Do Q",
    # Banner 800x400 dibujado a 320x160 pero recortado a caja 220x160 (clip exclusivo)
    b"q 260 540 220 160 re W n 320 0 0 160 210 540 cm /ImBanner Do Q",
    b"q 0.09 0.23 0.37 RG 1.5 w 260 540 220 160 re S Q",
    b"BT /F1 10 Tf 50 510 Td " + pdf_str("¿Sobreviven los recursos tras comprimir e invertir páginas? ¡Comprobado!") + b" Tj ET",
]
c2 = add_stream("/Filter /FlateDecode", zlib.compress(b"\n".join(p2_lines), 9))

pages_id = len(objects) + 3
res1 = f"<< /Font << /F1 {font_reg} 0 R /F2 {font_bold} 0 R >> /XObject << /ImJpx {img_jpx} 0 R /ImFoto {img_foto} 0 R >> >>".encode("ascii")
res2 = f"<< /Font << /F1 {font_reg} 0 R /F2 {font_bold} 0 R >> /XObject << /ImSello {img_sello} 0 R /ImBanner {img_banner} 0 R >> >>".encode("ascii")

p1 = add_obj(f"<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 595 842] /Resources ".encode("ascii") + res1 + f" /Contents {c1} 0 R >>".encode("ascii"))
p2 = add_obj(f"<< /Type /Page /Parent {pages_id} 0 R /MediaBox [0 0 595 842] /Resources ".encode("ascii") + res2 + f" /Contents {c2} 0 R >>".encode("ascii"))
pages = add_obj(f"<< /Type /Pages /Kids [{p1} 0 R {p2} 0 R] /Count 2 >>".encode("ascii"))
assert pages == pages_id
catalog = add_obj(f"<< /Type /Catalog /Pages {pages} 0 R >>".encode("ascii"))
info = add_obj(b"<< /Title <FEFF" + "Prueba JPEG 2000 CMYK — Corpus GemaPDF".encode("utf-16-be").hex().upper().encode("ascii")
               + b"> /Author (Corpus GemaPDF) /Creator (GemaPDF OpenJPEG Script) >>")

out = bytearray(b"%PDF-1.5\n%\xe2\xe3\xcf\xd3\n")
offsets = [0]
for i, body in enumerate(objects, start=1):
    offsets.append(len(out))
    out.extend(f"{i} 0 obj\n".encode("ascii"))
    out.extend(body)
    out.extend(b"\nendobj\n")

xref_pos = len(out)
out.extend(f"xref\n0 {len(objects) + 1}\n".encode("ascii"))
out.extend(b"0000000000 65535 f \n")
for off in offsets[1:]:
    out.extend(f"{off:010d} 00000 n \n".encode("ascii"))

out.extend(
    f"trailer\n<< /Size {len(objects) + 1} /Root {catalog} 0 R /Info {info} 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n".encode("ascii")
)
out_pdf.write_bytes(bytes(out))
PY

echo "[7/7] Verificando metadatos personales y tamaños..."
HOST_SHORT="$(hostname -s 2>/dev/null || true)"
USER_NAME="$(id -un 2>/dev/null || true)"
FULL_NAME="$(id -F 2>/dev/null || true)"

for pdf in "$CORPUS_DIR"/*.pdf; do
  base="$(basename "$pdf")"
  size="$(stat -f%z "$pdf" 2>/dev/null || stat -c%s "$pdf")"
  if [ "$size" -ge 1572864 ]; then
    echo "ERROR: $base excede 1.5 MiB ($size bytes)" >&2
    exit 1
  fi
  # Verificar que ni los bytes crudos ni la versión descomprimida filtran datos locales
  qdf_check="$WORK/check-${base}"
  "$QPDF_BIN" --qdf --stream-data=uncompress "$pdf" "$qdf_check" >/dev/null 2>&1 || cp "$pdf" "$qdf_check"
  for needle in "/Users/" "/home/" "$USER_NAME" "$FULL_NAME" "$HOST_SHORT"; do
    if [ -n "$needle" ] && [ "${#needle}" -ge 4 ]; then
      if grep -iFq "$needle" "$pdf" || grep -iFq "$needle" "$qdf_check"; then
        echo "ERROR: posible metadato personal en $base (coincidencia: longitud ${#needle})" >&2
        exit 1
      fi
    fi
  done
done

echo "Corpus generado correctamente en $CORPUS_DIR:"
ls -lh "$CORPUS_DIR"/*.pdf
