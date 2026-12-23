/// Qué se hizo con una imagen del documento.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ImageAction {
    /// Se reescribió sin ganancia y se conservó la codificación original.
    Kept,
    /// Se recomprimió a la misma resolución.
    Recompressed,
    /// Se bajó la resolución (y se recomprimió).
    Downsampled,
    /// No se pudo procesar; ver [`ImageStat::skip_reason`].
    Skipped,
    /// Imagen preservada byte-idéntica por ser firma/sello (no se recomprime).
    Preserved,
}

/// Resultado por imagen. El `Vec` completo vive en [`Report::images`].
#[derive(Debug, Clone)]
pub struct ImageStat {
    /// Número de objeto del XObject de imagen en el PDF de entrada.
    pub object_id: u32,
    /// Bytes del stream codificado en la entrada.
    pub original_bytes: u64,
    /// Bytes del stream codificado en la salida.
    pub output_bytes: u64,
    /// Qué se hizo con esta imagen.
    pub action: ImageAction,
    /// Motivo estructurado cuando `action == Skipped`.
    pub skip_reason: Option<ImageSkipReason>,
}

/// Motivo estable por el que una imagen se conservó sin optimizar.
///
/// Los identificadores de [`ImageSkipReason::as_str`] son la superficie
/// estable (telemetría, CLI, JSON del binding); las variantes pueden crecer
/// conforme el pipeline distingue casos nuevos.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum ImageSkipReason {
    /// `/Width` o `/Height` ausentes, cero, negativos o fuera de rango.
    InvalidDimensions,
    /// La imagen excede `max_image_bytes` decodificada.
    MemoryLimit,
    /// `/JPXDecode` (JPEG 2000): sin decoder en Rust puro.
    Jpx,
    /// `/CCITTFaxDecode`: fuera del decoder actual.
    Ccit,
    /// `/JBIG2Decode`: fuera del decoder actual.
    Jbig2,
    /// `/LZWDecode`: fuera del decoder actual.
    Lzw,
    /// Colorspace `/Indexed` con índices empaquetados a 1/2/4 bits por componente.
    IndexedSubByte,
    /// `/BitsPerComponent` distinto de los soportados.
    UnsupportedBitDepth,
    /// Colorspace, `/Decode` o máscara por clave de color que la recompresión
    /// no puede conservar sin cambiar los colores.
    UnsupportedColorSpace,
    /// El stream falló al decodificarse pese a tener un filtro soportado.
    DecodeFailed,
    /// La máscara suave declara `/Matte` (color premultiplicado).
    SoftMaskMatte,
    /// La `/SMask` existe pero no se pudo inspeccionar.
    SoftMaskUninspectable,
    /// Forma de `/SMask` fuera del alcance del lever de máscaras.
    SoftMaskUnsupported,
    /// La imagen trae canal alfa embebido y además una `/SMask`.
    EmbeddedAlphaWithSoftMask,
    /// La `/SMask` no es de un solo canal en escala de grises.
    NonGraySoftMask,
    /// El encoder falló al producir la salida.
    EncodeFailed,
    /// La reescritura del objeto en el documento falló.
    RewriteFailed,
}

impl ImageSkipReason {
    /// Identificador estable en `snake_case`, apto para telemetría y JSON.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::InvalidDimensions => "invalid_dimensions",
            Self::MemoryLimit => "memory_limit",
            Self::Jpx => "jpx",
            Self::Ccit => "ccitt",
            Self::Jbig2 => "jbig2",
            Self::Lzw => "lzw",
            Self::IndexedSubByte => "indexed_sub_byte",
            Self::UnsupportedBitDepth => "unsupported_bit_depth",
            Self::UnsupportedColorSpace => "unsupported_color_space",
            Self::DecodeFailed => "decode_failed",
            Self::SoftMaskMatte => "soft_mask_matte",
            Self::SoftMaskUninspectable => "soft_mask_uninspectable",
            Self::SoftMaskUnsupported => "soft_mask_unsupported",
            Self::EmbeddedAlphaWithSoftMask => "embedded_alpha_with_soft_mask",
            Self::NonGraySoftMask => "non_gray_soft_mask",
            Self::EncodeFailed => "encode_failed",
            Self::RewriteFailed => "rewrite_failed",
        }
    }
}

/// Agregado documental de oportunidades no procesadas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageSkipSummary {
    /// Motivo compartido por las imágenes de este grupo.
    pub reason: ImageSkipReason,
    /// Cuántas imágenes se omitieron por ese motivo.
    pub images: usize,
    /// Suma de bytes codificados de entrada de esas imágenes.
    pub original_bytes: u64,
}

/// Aviso no fatal producido durante el análisis o la compresión.
///
/// Las variantes pueden crecer; para mostrarlas al usuario, usar `Display` en
/// vez de hacer `match` sobre ellas.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum Warning {
    /// El documento tiene una firma criptográfica.
    SignedDocument,
    /// La imagen con ese número de objeto no se pudo optimizar.
    ImageSkipped(u32),
    /// Streams preservados porque excedieron un límite no fatal.
    StreamsSkipped {
        /// Cantidad de streams preservados.
        count: usize,
        /// Límite que motivó los saltos.
        reason: crate::LimitKind,
    },
    /// Resumen numérico del subsetting opt-in, sin nombres de fuente ni texto.
    FontSubsetting {
        /// Programas TrueType reducidos y presentes en la salida final.
        subsetted: usize,
        /// Bytes originales de esos programas, descomprimidos.
        before_bytes: u64,
        /// Bytes resultantes de esos programas, descomprimidos.
        after_bytes: u64,
        /// Programas preservados, agrupados por motivo estable.
        abstained_by_reason: Vec<(&'static str, usize)>,
    },
    /// Resultado efectivo del modo gris de imágenes.
    Grayscale {
        /// La salida es el documento procesado (false con F10 o Strict).
        applied: bool,
        /// Imágenes de color convertidas.
        converted_images: usize,
        /// Conversiones cuyo stream pesa al menos lo que el candidato color.
        oversize_images: usize,
        /// Bytes adicionales de esas conversiones.
        oversize_bytes: u64,
        /// Imágenes de color que quedaron sin convertir.
        residual_images: usize,
        /// Páginas 1-based con residuales, ordenadas y únicas.
        residual_pages: Vec<u32>,
        /// Motivos estables, ordenados y sin duplicados.
        residual_reasons: Vec<(&'static str, usize)>,
    },
    /// La entrada venía cifrada (contraseña de usuario vacía) y la salida no lo
    /// está: se pierden sus restricciones de impresión, copia, etc.
    EncryptionRemoved,
    /// Comprimir no reducía el tamaño: la salida es el documento original,
    /// byte a byte.
    OriginalKept,
    /// Aviso sin estructura propia; el texto ya es legible.
    Other(String),
}

impl std::fmt::Display for Warning {
    /// Render legible para humanos; lo consumen los bindings (wasm) y la CLI
    /// para exponer las warnings como texto plano.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Warning::SignedDocument => write!(f, "documento firmado criptográficamente"),
            Warning::EncryptionRemoved => write!(
                f,
                "el documento estaba cifrado y la salida no lo está: se perdieron sus restricciones de permisos"
            ),
            Warning::OriginalKept => {
                write!(f, "sin mejora: se conservó el documento original")
            }
            Warning::ImageSkipped(id) => write!(f, "imagen omitida (object {id})"),
            Warning::StreamsSkipped { count, reason } => {
                write!(f, "{count} stream(s) omitido(s) por límite de {reason}")
            }
            Warning::FontSubsetting {
                subsetted,
                before_bytes,
                after_bytes,
                abstained_by_reason,
            } => {
                write!(f, "fuentes subseteadas: {subsetted}; bytes {before_bytes}→{after_bytes}; abstenciones")?;
                for (reason, count) in abstained_by_reason {
                    write!(f, " [{reason}]={count}")?;
                }
                Ok(())
            }
            Warning::Grayscale {
                applied,
                converted_images,
                oversize_images,
                oversize_bytes,
                residual_images,
                residual_pages,
                residual_reasons,
            } => {
                write!(f, "gris de imágenes: aplicado={applied}; convertidas={converted_images}; sobrepeso={oversize_images} (+{oversize_bytes} bytes); residuales={residual_images}; páginas={residual_pages:?}; motivos={residual_reasons:?}")
            }
            Warning::Other(msg) => f.write_str(msg),
        }
    }
}

/// Resultado observable de un análisis o una compresión.
#[derive(Debug, Clone, Default)]
pub struct Report {
    /// Páginas del documento.
    pub pages: usize,
    /// Bytes del PDF de entrada.
    pub original_size: u64,
    /// Bytes del PDF de salida. `None` en `analyze` (no hay salida).
    pub output_size: Option<u64>,
    /// `output_size / original_size`: cuánto del original quedó (menor = más
    /// comprimido). `None` si no hay salida.
    pub ratio: Option<f32>,
    /// Una entrada por imagen procesada.
    pub images: Vec<ImageStat>,
    /// Imágenes omitidas y bytes de entrada agrupados por motivo estable.
    pub image_skip_summary: Vec<ImageSkipSummary>,
    /// Número de imágenes preservadas byte-idénticas por ser firma/sello.
    pub preserved_images: usize,
    /// Número de firmas/sellos aplanados al contenido de página (política Flatten).
    pub flattened_signatures: usize,
    /// Imágenes redundantes adicionales eliminadas por `dedupe_images`.
    pub deduplicated_images: usize,
    /// Bytes codificados adicionales de streams redundantes eliminados.
    pub deduplicated_image_bytes: u64,
    /// El documento trae una firma criptográfica.
    pub is_signed: bool,
    /// Estimación conservadora: al menos una página contiene un raster grande
    /// que cubre casi toda la página y muy poco texto pintado.
    pub has_scanned_pages: bool,
    /// Avisos no fatales acumulados.
    pub warnings: Vec<Warning>,
}

impl Report {
    /// Calcula `ratio` a partir de `original_size` y `output_size`.
    pub fn with_ratio(mut self) -> Self {
        if let Some(out) = self.output_size {
            if self.original_size > 0 {
                self.ratio = Some(out as f32 / self.original_size as f32);
            }
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn ratio_is_output_over_original() {
        let r = Report {
            original_size: 100,
            output_size: Some(40),
            ..Default::default()
        }
        .with_ratio();
        assert_eq!(r.ratio, Some(0.4));
    }
    #[test]
    fn ratio_none_when_no_output() {
        let r = Report {
            original_size: 100,
            ..Default::default()
        }
        .with_ratio();
        assert_eq!(r.ratio, None);
    }
    #[test]
    fn warnings_render_human_readable() {
        assert!(Warning::SignedDocument.to_string().contains("firmado"));
        assert!(Warning::ImageSkipped(7).to_string().contains('7'));
        assert!(Warning::StreamsSkipped {
            count: 2,
            reason: crate::LimitKind::StreamBytes,
        }
        .to_string()
        .contains("2 stream(s)"));
        assert_eq!(
            Warning::Other("texto libre".into()).to_string(),
            "texto libre"
        );
    }
}
