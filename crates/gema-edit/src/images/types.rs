use crate::SignatureIndicators;

/// Versión del informe de edición de imágenes.
pub const IMAGE_REPORT_SCHEMA_VERSION: u32 = 1;

/// Caja en puntos del espacio de usuario PDF, igual que `TextRegion`.
/// No aplica `/Rotate`, `/UserUnit` ni traslada el origen del MediaBox.
#[derive(Debug, Clone, Copy, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct Rect {
    /// Borde izquierdo.
    pub x: f64,
    /// Borde inferior.
    pub y: f64,
    /// Ancho.
    pub width: f64,
    /// Alto.
    pub height: f64,
}

impl Rect {
    pub(super) fn contains(self, other: Self) -> bool {
        other.x >= self.x
            && other.y >= self.y
            && other.x + other.width <= self.x + self.width
            && other.y + other.height <= self.y + self.height
    }

    pub(super) fn intersection(self, other: Self) -> Option<Self> {
        let x = self.x.max(other.x);
        let y = self.y.max(other.y);
        let rect = Self {
            x,
            y,
            width: (self.x + self.width).min(other.x + other.width) - x,
            height: (self.y + self.height).min(other.y + other.height) - y,
        };
        rect.valid().then_some(rect)
    }

    pub(super) fn valid(self) -> bool {
        [
            self.x,
            self.y,
            self.width,
            self.height,
            self.x + self.width,
            self.y + self.height,
        ]
        .iter()
        .all(|v| v.is_finite())
            && self.width > 0.0
            && self.height > 0.0
    }

    pub(super) fn stale(self, other: Self) -> bool {
        [
            self.x - other.x,
            self.y - other.y,
            (self.x + self.width) - (other.x + other.width),
            (self.y + self.height) - (other.y + other.height),
        ]
        .iter()
        .any(|v| !v.is_finite() || v.abs() > 0.5)
    }
}

/// Una invocación de imagen en el contenido directo de una página.
/// Las imágenes dentro de Form XObjects no se enumeran en esta versión.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct PageImage {
    /// Página base 0.
    pub page: u32,
    /// Ordinal base 0 de la invocación, concatenando el array de Contents.
    pub index: u32,
    /// Nombre de recurso sin `/`; `None` para imágenes inline.
    pub name: Option<String>,
    /// Caja de la imagen, intersectada con las cajas de sus clips activos.
    /// Se admiten clips exclusivos que pueden moverse con la imagen y clips
    /// rectangulares compartidos que la contienen entera. Las curvas de los
    /// clips exclusivos usan su bounding box.
    pub rect: Rect,
    /// Si procede de `BI … ID … EI`.
    pub inline: bool,
}

/// Edición de una invocación identificada en el PDF de entrada.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct ImageEdit {
    /// Página base 0.
    pub page: u32,
    /// Índice original; las ediciones anteriores no lo desplazan.
    pub index: u32,
    /// Caja esperada, con tolerancia de 0,5 puntos en cada borde.
    pub expected: Rect,
    /// Nueva caja; `None` elimina la invocación.
    pub target: Option<Rect>,
}

/// Estado de una edición de imagen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[cfg_attr(feature = "serde", serde(rename_all = "snake_case"))]
#[non_exhaustive]
pub enum ImageEditStatus {
    /// Invocación movida, escalada o eliminada.
    Applied,
    /// La caja ya no coincide con la selección original (o índice duplicado).
    SkippedStaleSelection,
    /// Página o invocación inexistente.
    SkippedNotFound,
    /// CTM no invertible o transformación numéricamente no representable.
    SkippedSingularMatrix,
    /// Caja no finita o de dimensiones no positivas.
    SkippedInvalidRect,
    /// Documento cifrado.
    SkippedEncrypted,
    /// Contenido ilegible o ambiguo.
    SkippedContent,
    /// Clip que recorta la imagen sin un grupo exclusivo transformable,
    /// intersección vacía o destino fuera de un clip rectangular compartido.
    SkippedClipped,
}

impl ImageEditStatus {
    /// Nombre estable usado también por serde.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Applied => "applied",
            Self::SkippedStaleSelection => "skipped_stale_selection",
            Self::SkippedNotFound => "skipped_not_found",
            Self::SkippedSingularMatrix => "skipped_singular_matrix",
            Self::SkippedInvalidRect => "skipped_invalid_rect",
            Self::SkippedEncrypted => "skipped_encrypted",
            Self::SkippedContent => "skipped_content",
            Self::SkippedClipped => "skipped_clipped",
        }
    }
}

/// Informe de una edición, en orden de entrada.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ImageEditReport {
    /// Página base 0.
    pub page: u32,
    /// Índice original de la invocación.
    pub index: u32,
    /// Resultado de la edición.
    pub status: ImageEditStatus,
    /// En un borrado, los bytes se retiraron del archivo. Es falso si queda
    /// algún uso, referencia o superficie cuya lectura no pudo verificarse.
    /// Para inline exige que tampoco sobreviva el antiguo content stream.
    pub bytes_removed: bool,
}

/// Informe serializable sin los bytes del documento.
#[derive(Debug, Clone, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize))]
pub struct ImageDocumentReport {
    /// Versión del esquema.
    pub schema_version: u32,
    /// Si se reescribió el PDF.
    pub modified: bool,
    /// Una entrada por solicitud.
    pub edits: Vec<ImageEditReport>,
    /// Indicios de firma digital; editar puede invalidarla.
    pub signature: SignatureIndicators,
}

/// Documento e informe de `edit_images`.
#[derive(Debug, Clone)]
pub struct ImageEditResult {
    /// PDF resultante; idéntico a la entrada cuando no se aplica nada.
    pub output: Vec<u8>,
    /// Informe de edición.
    pub report: ImageDocumentReport,
}
