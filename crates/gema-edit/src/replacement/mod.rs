//! Reemplazo acotado de texto reutilizando códigos que ya dibuja el PDF.
//!
//! Esta fase no inspecciona programas de fuente. Sólo reutiliza códigos
//! observados en runs visibles de la misma definición efectiva de fuente.

use std::collections::{HashMap, HashSet};

use lopdf::content::{Content, Operation};
use lopdf::{dictionary, Document, Object, ObjectId, Stream, StringFormat};

use crate::error::{EditError, LimitKind};
use crate::inspect::{GapReason, InspectionGap, Inspector, ResidualRisk};
use crate::options::{BudgetMeter, EditOptions};
use crate::signature::SignatureIndicators;
use crate::stream_read::{read_page_content_bounded, StreamReadError};
use crate::text_geometry::{interpret_content, Glyph, PageText};
use crate::text_removal::TextRegion;

pub(crate) use fonts::parse_tounicode;

/// Versión del informe de reemplazo.
pub const REPLACEMENT_REPORT_SCHEMA_VERSION: u32 = 1;

/// Solicitud de reemplazo de una región de texto.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Deserialize))]
pub struct TextReplacement {
    /// Región que identifica el texto original.
    pub region: TextRegion,
    /// Texto nuevo. Cada carácter debe tener un código reutilizable.
    pub new_text: String,
    /// Texto esperado antes de editar, si el llamador quiere protegerse de una
    /// selección obsoleta.
    pub expected_text: Option<String>,
}

/// Resultado de un reemplazo, separado del resultado de borrado.
#[derive(Debug, Clone)]
pub struct ReplacementResult {
    /// PDF resultante.
    pub output: Vec<u8>,
    /// Un informe por reemplazo, en el mismo orden de entrada.
    pub replacements: Vec<ReplacementReport>,
    /// Riesgos residuales detectados.
    pub residual_risks: Vec<ResidualRisk>,
    /// Si quedó alguna superficie sin inspeccionar.
    pub inspection_incomplete: bool,
    /// Gaps de inspección.
    pub inspection_gaps: Vec<InspectionGap>,
    /// Si al menos un reemplazo modificó el PDF.
    pub modified: bool,
    /// Indicios de firma digital.
    pub signature: SignatureIndicators,
}

/// Vista serializable de un resultado, sin los bytes del PDF.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ReplacementDocumentReport<'a> {
    /// Versión del esquema propio del reemplazo.
    pub schema_version: u32,
    /// Si al menos un reemplazo modificó el PDF.
    pub modified: bool,
    /// Informes por reemplazo.
    pub replacements: &'a [ReplacementReport],
    /// Riesgos residuales.
    pub residual_risks: &'a [ResidualRisk],
    /// Si quedó alguna superficie sin inspeccionar.
    pub inspection_incomplete: bool,
    /// Gaps de inspección.
    pub inspection_gaps: &'a [InspectionGap],
    /// Indicios de firma digital.
    pub signature: SignatureIndicators,
}

impl ReplacementResult {
    /// Vista serializable del resultado, sin `output`.
    pub fn report(&self) -> ReplacementDocumentReport<'_> {
        ReplacementDocumentReport {
            schema_version: REPLACEMENT_REPORT_SCHEMA_VERSION,
            modified: self.modified,
            replacements: &self.replacements,
            residual_risks: &self.residual_risks,
            inspection_incomplete: self.inspection_incomplete,
            inspection_gaps: &self.inspection_gaps,
            signature: self.signature,
        }
    }
}

/// Resultado de una región de reemplazo.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum ReplacementStatus {
    /// El texto nuevo fue emitido y la verificación pasó.
    Replaced,
    /// No había glifos directos en la región.
    NothingFound,
    /// No se pudo demostrar un código reutilizable sin leer el programa de fuente.
    /// No afirma que el glifo falte en la fuente: sólo que no se pudo demostrar
    /// que exista sin leer el programa de fuente.
    SkippedNoReusableCode,
    /// El mapping código-unicode no fue inequívoco.
    SkippedAmbiguousMapping,
    /// El tipo de fuente no tiene métricas que el intérprete pueda usar.
    SkippedUnsupportedFont,
    /// La operación podría dejar texto visible o semántico anterior.
    SkippedSemantics,
    /// El texto nuevo más ancho invadiría el glifo siguiente o superaría el
    /// tope relativo de seguridad cuando no se puede medir ese espacio.
    SkippedLayout,
    /// La selección no coincide con el texto esperado.
    SkippedStaleSelection,
    /// El documento está cifrado.
    SkippedEncrypted,
    /// La región es inválida.
    SkippedInvalidRegion,
    /// La geometría de página no es soportada.
    SkippedPageGeometry,
    /// El content stream no se pudo leer o parsear.
    SkippedContent,
    /// La secuencia no cumple el alcance estructural de Fase 1.
    SkippedUnsupportedText,
    /// La verificación posterior falló y la página fue restaurada.
    SkippedVerification,
}

impl ReplacementStatus {
    /// Nombre estable serializable.
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Replaced => "replaced",
            Self::NothingFound => "nothing_found",
            Self::SkippedNoReusableCode => "skipped_no_reusable_code",
            Self::SkippedAmbiguousMapping => "skipped_ambiguous_mapping",
            Self::SkippedUnsupportedFont => "skipped_unsupported_font",
            Self::SkippedSemantics => "skipped_semantics",
            Self::SkippedLayout => "skipped_layout",
            Self::SkippedStaleSelection => "skipped_stale_selection",
            Self::SkippedEncrypted => "skipped_encrypted",
            Self::SkippedInvalidRegion => "skipped_invalid_region",
            Self::SkippedPageGeometry => "skipped_page_geometry",
            Self::SkippedContent => "skipped_content",
            Self::SkippedUnsupportedText => "skipped_unsupported_text",
            Self::SkippedVerification => "skipped_verification",
        }
    }
}

/// Informe de un reemplazo individual.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ReplacementReport {
    /// Identificador de la región.
    pub id: String,
    /// Página base 0.
    pub page: u32,
    /// Resultado de la operación.
    pub status: ReplacementStatus,
    /// Cantidad de glifos originales reemplazados.
    pub replaced_glyphs: usize,
    /// Texto reconstruido de la selección. `None` si la operación terminó antes de
    /// seleccionar glifos —región o página inválida, contenido ilegible, riesgo
    /// semántico de la página o nada que seleccionar—; todo rechazo posterior a la
    /// selección lo trae.
    pub original_text: Option<String>,
    /// Texto solicitado.
    pub new_text: String,
    /// Avance original en espacio de texto.
    pub original_advance: Option<f64>,
    /// Avance nuevo en espacio de texto.
    pub new_advance: Option<f64>,
    /// Ajuste numérico TJ aplicado.
    pub tj_delta: Option<f64>,
    /// Páginas inspeccionadas para buscar códigos.
    pub scanned_pages: usize,
    /// Si el scan terminó por el tope antes de cubrir el texto.
    pub scan_incomplete: bool,
}

impl ReplacementReport {
    fn new(input: &TextReplacement) -> Self {
        Self {
            id: input.region.id.clone(),
            page: input.region.page,
            status: ReplacementStatus::NothingFound,
            replaced_glyphs: 0,
            original_text: None,
            new_text: input.new_text.clone(),
            original_advance: None,
            new_advance: None,
            tj_delta: None,
            scanned_pages: 0,
            scan_incomplete: false,
        }
    }
}

/// Objeto donde vive la fuente y, si está incrustada en él, su nombre.
type FontKey = (ObjectId, Vec<u8>);

#[derive(Debug, Clone)]
struct FontDefinition {
    /// Identidad del diccionario de fuente dentro del documento. Distingue dos
    /// objetos con el mismo `/BaseFont` y los mismos valores aparentes, que no
    /// son reutilizables entre sí en Fase 1.
    key: FontKey,
    mapping: HashMap<Vec<u8>, String>,
}

#[derive(Debug, Clone)]
struct CodeCandidate {
    bytes: Vec<u8>,
    font_width: f64,
}

#[derive(Debug)]
struct PageInfo {
    content: Content,
    text: PageText,
    fonts: HashMap<Vec<u8>, FontDefinition>,
}

#[derive(Debug)]
struct Attempt {
    status: ReplacementStatus,
    report: AttemptReport,
    risks: Vec<ResidualRisk>,
    gaps: Vec<InspectionGap>,
}

#[derive(Debug, Default)]
struct AttemptReport {
    replaced_glyphs: usize,
    original_text: Option<String>,
    original_advance: Option<f64>,
    new_advance: Option<f64>,
    tj_delta: Option<f64>,
    scanned_pages: usize,
    scan_incomplete: bool,
}

#[derive(Debug, Default)]
struct ScanCache {
    fonts: HashMap<ObjectId, HashMap<Vec<u8>, FontDefinition>>,
    page_indices: HashMap<ObjectId, usize>,
    pages: Vec<Option<PageInfo>>,
}

impl ScanCache {
    /// Página cargada en `index`; `None` si la ranura se invalidó.
    fn page(&self, index: usize) -> Option<&PageInfo> {
        self.pages.get(index).and_then(Option::as_ref)
    }
}

/// Rechazo seguro si una ranura de página cacheada no existe (no ocurre: el
/// índice sale de `cached_page_info` y sólo se invalida tras reemplazar).
macro_rules! cached_page_or_reject {
    ($cache:expr, $index:expr) => {
        match $cache.page($index) {
            Some(page) => page,
            None => {
                return Ok(rejected(
                    ReplacementStatus::SkippedContent,
                    AttemptReport::default(),
                ))
            }
        }
    };
}

#[derive(Debug)]
enum PageLoadError {
    Budget(LimitKind),
    Content,
}

/// Reemplaza texto reutilizando códigos ya observados en runs visibles.
pub fn replace_text_glyphs(
    input: &[u8],
    replacements: &[TextReplacement],
    opts: &EditOptions,
) -> Result<ReplacementResult, EditError> {
    if input.len() > opts.max_input_bytes {
        return Err(EditError::LimitExceeded(LimitKind::InputBytes));
    }
    if replacements.len() > opts.max_regions {
        return Err(EditError::LimitExceeded(LimitKind::Regions));
    }

    let mut doc = crate::decrypt::load(input)?;
    let mut reports: Vec<_> = replacements.iter().map(ReplacementReport::new).collect();
    let mut risks = Vec::new();
    let mut gaps = Vec::new();
    let mut modified = false;
    let mut meter = BudgetMeter::new(&opts.budget);
    let mut scan_cache = ScanCache::default();

    if doc.is_encrypted() {
        for report in &mut reports {
            report.status = ReplacementStatus::SkippedEncrypted;
        }
        return Ok(finish(
            input.to_vec(),
            reports,
            risks,
            gaps,
            false,
            SignatureIndicators::default(),
        ));
    }

    let mut inlined = Vec::new();
    let mut forms_meter = BudgetMeter::new(&opts.budget);
    let requested: HashSet<u32> = replacements.iter().map(|r| r.region.page).collect();
    for (number, page_id) in doc.get_pages() {
        if requested.contains(&(number - 1)) {
            if let Some(forms) =
                crate::forms::inline_text_forms(&mut doc, page_id, opts, &mut forms_meter)
            {
                inlined.push((number - 1, page_id, forms));
            }
        }
    }
    let mut edited = HashSet::new();
    for (index, replacement) in replacements.iter().enumerate() {
        let result = attempt_replacement(&mut doc, replacement, opts, &mut meter, &mut scan_cache)?;
        reports[index].status = result.status;
        reports[index].replaced_glyphs = result.report.replaced_glyphs;
        reports[index].original_text = result.report.original_text;
        reports[index].original_advance = result.report.original_advance;
        reports[index].new_advance = result.report.new_advance;
        reports[index].tj_delta = result.report.tj_delta;
        reports[index].scanned_pages = result.report.scanned_pages;
        reports[index].scan_incomplete = result.report.scan_incomplete;
        risks.extend(result.risks);
        gaps.extend(result.gaps);
        if result.status == ReplacementStatus::Replaced {
            modified = true;
            edited.insert(replacement.region.page);
            if let Some(page_number) = replacement.region.page.checked_add(1) {
                if let Some(page_id) = doc.get_pages().get(&page_number).copied() {
                    if let Some(page_index) = scan_cache.page_indices.remove(&page_id) {
                        scan_cache.pages[page_index] = None;
                    }
                }
            }
        }
    }

    let mut forms = Vec::new();
    for (page, page_id, inlined) in inlined {
        if edited.contains(&page) {
            forms.extend(inlined.forms.into_iter().map(|form| (page, form)));
        } else {
            inlined.undo(&mut doc, page_id);
        }
    }
    if modified {
        doc.prune_objects();
        // El Form original sigue en el archivo si otra página lo usa.
        for (page, (id, name)) in forms {
            if doc.objects.contains_key(&id) {
                let name = String::from_utf8_lossy(&name).into_owned();
                risks.push(ResidualRisk::FormXObject { page, name });
            }
        }
    }

    let mut final_meter = BudgetMeter::new(&opts.budget);
    let mut inspector = Inspector::new(&doc, &mut final_meter);
    let signature = crate::signature::detect(&mut inspector);
    risks.extend(inspector.risks);
    gaps.extend(inspector.gaps);
    dedup_sort(&mut risks);
    dedup_sort(&mut gaps);

    let output = if modified {
        let mut output = Vec::new();
        doc.save_to(&mut output)
            .map_err(|e| EditError::Io(e.to_string()))?;
        output
    } else {
        input.to_vec()
    };
    Ok(finish(output, reports, risks, gaps, modified, signature))
}

fn finish(
    output: Vec<u8>,
    replacements: Vec<ReplacementReport>,
    mut risks: Vec<ResidualRisk>,
    mut gaps: Vec<InspectionGap>,
    modified: bool,
    signature: SignatureIndicators,
) -> ReplacementResult {
    dedup_sort(&mut risks);
    dedup_sort(&mut gaps);
    ReplacementResult {
        output,
        replacements,
        residual_risks: risks,
        inspection_incomplete: !gaps.is_empty(),
        inspection_gaps: gaps,
        modified,
        signature,
    }
}

mod attempt;
mod fonts;
mod page;
mod page_cache;
mod rewrite;
mod selection;
#[cfg(test)]
mod tests;
use self::attempt::*;
use self::fonts::*;
use self::page::*;
use self::page_cache::*;
use self::rewrite::*;
use self::selection::*;
