//! Edición regional de texto en documentos PDF.
//!
//! El llamador señala una región de la página y la librería modifica sólo lo
//! que cae dentro. No comprime, no aplana firmas y no recorre el documento
//! entero: para eso está `gema-compress`.
//!
//! # Qué garantiza y qué no
//!
//! [`remove_text_glyphs`] reescribe el content stream directo de la página
//! para que los glifos dentro de la región dejen de emitirse. **No** es una
//! redacción: el texto puede sobrevivir en superficies que la función no
//! reescribe, y la función se limita a detectarlas e informarlas.
//!
//! Metadata y XMP quedan **fuera** de la inspección por decisión explícita:
//! son superficie de documento, no de región, y afirmar algo sobre ellas
//! exigiría parsear XMP sin tope. Si el llamador necesita limpiarlas, es una
//! operación aparte.
//!
//! [`redact_text_regions`] borra y cubre sólo páginas cuya inspección demuestra
//! que las regiones contienen únicamente texto soportado. Las demás requieren
//! rasterización. Metadata y XMP siguen fuera del alcance de esta operación.
#![warn(missing_docs)]

mod error;
pub use error::{EditError, LimitKind};

pub mod options;
pub use options::{EditOptions, ObjectBudget};

mod decrypt;
pub use decrypt::decrypt;

mod encrypt;
pub use encrypt::encrypt;

mod forms;
mod images;
pub use images::{
    edit_images, list_images, ImageDocumentReport, ImageEdit, ImageEditReport, ImageEditResult,
    ImageEditStatus, PageImage, Rect, IMAGE_REPORT_SCHEMA_VERSION,
};

mod inspect;
mod pages;
pub use pages::{
    arrange_pages, ArrangeReport, ArrangeResult, CatalogEntry, PagePlanError, PageSpec, Rotation,
    PAGES_REPORT_SCHEMA_VERSION,
};
pub(crate) mod matrix;
mod replacement;
mod report;
mod signature;
mod stream_read;
mod stream_repair;
#[cfg(test)]
pub(crate) mod test_support;

pub use inspect::{GapReason, InspectionGap, ResidualRisk};
pub use report::{RemovalReport, NOT_INSPECTED_SURFACES, REPORT_SCHEMA_VERSION};
pub use signature::SignatureIndicators;
pub(crate) mod text_geometry;

mod text_removal;
pub use replacement::{
    replace_text_glyphs, ReplacementDocumentReport, ReplacementReport, ReplacementResult,
    ReplacementStatus, TextReplacement, REPLACEMENT_REPORT_SCHEMA_VERSION,
};
pub use text_removal::{
    remove_text_glyphs, remove_text_glyphs_with, RegionReport, RemovalResult, RemovalStatus,
    TextRegion,
};

mod redaction;
pub use redaction::{
    redact_text_regions, redact_text_regions_with, PageRedaction, PageRedactionStatus, RedactResult,
};
