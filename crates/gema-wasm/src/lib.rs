#[cfg(not(any(feature = "compress", feature = "edit")))]
compile_error!("gema-wasm requiere al menos una feature: `compress` o `edit`");

#[cfg(feature = "compress")]
use gema_compress::{
    compress as core_compress, compress_with_progress, CompressOptions, Phase, Profile, Report,
    ReportJson, SignaturePolicy,
};
#[cfg(feature = "edit")]
use gema_edit::{PageSpec, TextRegion, TextReplacement};
#[cfg(any(feature = "compress", feature = "edit"))]
use serde_wasm_bindgen::Serializer;
#[cfg(any(feature = "compress", feature = "edit"))]
use wasm_bindgen::prelude::*;

/// Serializa a `JsValue` como objeto JS plano (`{ key: value }`), no como
/// `Map`. `serde_wasm_bindgen::to_value` por defecto produce `Map` para
/// structs, lo cual rompe el acceso `obj.campo` esperado por JS/TS
/// consumidores; `json_compatible()` fuerza la forma "objeto llano" que
/// coincide con `JSON.parse(JSON.stringify(x))`.
#[cfg(any(feature = "compress", feature = "edit"))]
fn to_js_object<T: serde::Serialize + ?Sized>(value: &T) -> Result<JsValue, JsError> {
    value
        .serialize(&Serializer::json_compatible())
        .map_err(|e| JsError::new(&e.to_string()))
}

/// Comprime un PDF. `profile`: "screen" | "ebook" | "printer".
/// Devuelve los bytes del PDF optimizado. (API v1: se mantiene sin cambios;
/// para reporte/opciones/progreso usa `compress_with_report`.)
#[cfg(feature = "compress")]
#[wasm_bindgen]
pub fn compress(input: &[u8], profile: &str) -> Result<Vec<u8>, JsError> {
    // Un solo sitio de construcción de `CompressOptions` (compartido con
    // `compress_with_report`) para que ambos caminos no puedan divergir.
    let opts = to_compress_options(profile, &JsOptions::default()).map_err(|e| JsError::new(&e))?;
    let res = core_compress(input, &opts).map_err(|e| JsError::new(&e.to_string()))?;
    Ok(res.output)
}

/// Analiza un PDF sin comprimirlo. Devuelve el reporte como objeto JS con la
/// misma forma que `report` en `compress_with_report`; `output_size` y `ratio`
/// vienen undefined porque no hubo compresión, y los contadores de imágenes
/// vienen a 0 (el análisis no recorre imágenes en v1).
#[cfg(feature = "compress")]
#[wasm_bindgen]
pub fn analyze(input: &[u8]) -> Result<JsValue, JsError> {
    let report = gema_compress::analyze(input).map_err(|e| JsError::new(&e.to_string()))?;
    to_js_object(&to_js_report(&report, None))
}

/// Comprime un PDF devolviendo `{ output: Uint8Array, report: {...} }`.
///
/// - `profile`: "screen" | "ebook" | "printer".
/// - `options`: objeto `{ image_dpi?, jpeg_quality?, transcode_dpi?,
///   transcode_quality?, max_memory_bytes?, max_parallel_images?,
///   max_image_bytes?, dedupe_images?, subset_fonts?, grayscale?,
///   signatures?: "strict"|"ignore"|"flatten" }`.
///   Las `transcode_*` sólo afectan a escaneos que llegan sin pérdida y salen
///   como JPEG (ver ROADMAP §2.b).
///   o undefined/null para usar los defaults del perfil. Claves desconocidas se
///   ignoran; valores inválidos son un error.
/// - `on_phase`: función opcional que recibe `{ phase, done?, total? }` con
///   `phase` ∈ "analyzing" | "optimizing" | "rewriting" | "done" (`done`/`total`
///   sólo en "optimizing"). Si el callback lanza, el error se ignora: un fallo
///   de UI nunca aborta la compresión. Los eventos "optimizing" se limitan a
///   ~100 llamadas JS (siempre el primero, el último, y cada ~1% del total)
///   para no saturar el borde wasm en PDFs con miles de imágenes; el resto de
///   fases (analyzing/rewriting/done) siempre se reenvían.
#[cfg(feature = "compress")]
#[wasm_bindgen]
pub fn compress_with_report(
    input: &[u8],
    profile: &str,
    options: JsValue,
    on_phase: Option<js_sys::Function>,
) -> Result<JsValue, JsError> {
    let js_opts: JsOptions = if options.is_undefined() || options.is_null() {
        JsOptions::default()
    } else {
        serde_wasm_bindgen::from_value(options)
            .map_err(|e| JsError::new(&format!("opciones inválidas: {e}")))?
    };
    let opts = to_compress_options(profile, &js_opts).map_err(|e| JsError::new(&e))?;

    let mut emit = |phase: Phase| {
        if let Some(cb) = on_phase.as_ref() {
            // El core emite `OptimizingImages` una vez POR IMAGEN (exacto a
            // propósito, ver progress.rs) — correcto para el CLI, pero un PDF
            // de ~1900 imágenes dispararía ~1900 llamadas JS a través del
            // límite wasm-bindgen, lo cual es caro (marshalling + reflow de
            // UI) sin aportar granularidad útil. Acá, en el borde wasm,
            // reducimos a ~100 cruces: siempre el primero (done == 0), el
            // último (done == total), y cada `step`-ésimo entremedio. El
            // core en sí queda intacto/exacto; esto es puramente una
            // decisión de la capa de bindings.
            let should_forward = match phase {
                Phase::OptimizingImages { done, total } => {
                    let step = (total / 100).max(1);
                    done == 0 || done == total || done % step == 0
                }
                // Analyzing/Rewriting/Done no llevan progreso granular:
                // siempre se reenvían.
                _ => true,
            };
            if should_forward {
                // Si el callback JS lanza, lo ignoramos deliberadamente.
                let _ = cb.call1(&JsValue::UNDEFINED, &phase_to_js(phase));
            }
        }
    };
    let res = compress_with_progress(input, &opts, &mut emit)
        .map_err(|e| JsError::new(&e.to_string()))?;

    let report = to_js_object(&to_js_report(&res.report, Some(opts.signatures)))?;
    let out = js_sys::Object::new();
    js_sys::Reflect::set(
        &out,
        &JsValue::from_str("output"),
        &js_sys::Uint8Array::from(&res.output[..]),
    )
    .map_err(|_| JsError::new("no se pudo construir el objeto resultado"))?;
    js_sys::Reflect::set(&out, &JsValue::from_str("report"), &report)
        .map_err(|_| JsError::new("no se pudo construir el objeto resultado"))?;
    Ok(out.into())
}

/// Borra de verdad el texto que cae dentro de unas regiones.
///
/// - `regions`: array de `{ id: string, page: number (base 0), x, y, width,
///   height }` en puntos, espacio de página PDF (origen abajo a la izquierda).
///
/// Devuelve `{ output: Uint8Array, report: { schema_version, modified, regions,
/// residual_risks, inspection_incomplete, inspection_gaps, signature,
/// not_inspected } }`. `status` ∈ "removed" | "removed_unverified" |
/// "nothing_found" | "skipped_encrypted" | "skipped_invalid_region" |
/// "skipped_page_geometry" | "skipped_content" | "skipped_unsupported_text" |
/// "skipped_verification". `removed` significa que el content stream directo ya
/// no emite esos glifos, no que la región quedó limpia: mirar `residual_risks`,
/// `inspection_incomplete` y `not_inspected`.
#[cfg(feature = "edit")]
#[wasm_bindgen]
pub fn remove_text_glyphs(input: &[u8], regions: JsValue) -> Result<JsValue, JsError> {
    let regions: Vec<TextRegion> = serde_wasm_bindgen::from_value(regions)
        .map_err(|e| JsError::new(&format!("regiones inválidas: {e}")))?;
    let result =
        gema_edit::remove_text_glyphs(input, &regions).map_err(|e| JsError::new(&e.to_string()))?;

    let report = to_js_object(&result.report())?;
    let out = js_sys::Object::new();
    js_sys::Reflect::set(
        &out,
        &JsValue::from_str("output"),
        &js_sys::Uint8Array::from(&result.output[..]),
    )
    .map_err(|_| JsError::new("no se pudo construir el objeto resultado"))?;
    js_sys::Reflect::set(&out, &JsValue::from_str("report"), &report)
        .map_err(|_| JsError::new("no se pudo construir el objeto resultado"))?;
    Ok(out.into())
}

/// Censura sin rasterizar las páginas donde sólo hay texto soportado bajo
/// las regiones. Devuelve `{ output: Uint8Array, pages: [{ page, status,
/// reasons }] }`; status es `redacted` o `needs_raster`. Páginas rechazadas
/// quedan intactas. Las coordenadas tienen el mismo contrato que remove_text_glyphs.
#[cfg(feature = "edit")]
#[wasm_bindgen]
pub fn redact_text_regions(input: &[u8], regions: JsValue) -> Result<JsValue, JsError> {
    let regions: Vec<TextRegion> = serde_wasm_bindgen::from_value(regions)
        .map_err(|e| JsError::new(&format!("regiones inválidas: {e}")))?;
    let result = gema_edit::redact_text_regions(input, &regions)
        .map_err(|e| JsError::new(&e.to_string()))?;
    let pages = to_js_object(&result.pages)?;
    let out = js_sys::Object::new();
    js_sys::Reflect::set(
        &out,
        &JsValue::from_str("output"),
        &js_sys::Uint8Array::from(&result.output[..]),
    )
    .map_err(|_| JsError::new("no se pudo construir el objeto resultado"))?;
    js_sys::Reflect::set(&out, &JsValue::from_str("pages"), &pages)
        .map_err(|_| JsError::new("no se pudo construir el objeto resultado"))?;
    Ok(out.into())
}

/// Reemplaza texto reutilizando códigos ya dibujados por la misma fuente.
///
/// `replacements`: array de `{ region, new_text, expected_text? }`. Devuelve
/// `{ output: Uint8Array, report: {...} }`. `status` puede ser `replaced`,
/// `nothing_found`, `skipped_no_reusable_code`, `skipped_ambiguous_mapping`,
/// `skipped_unsupported_font`, `skipped_semantics`, `skipped_layout`,
/// `skipped_stale_selection`, `skipped_encrypted`, `skipped_invalid_region`,
/// `skipped_page_geometry`, `skipped_content`, `skipped_unsupported_text` o
/// `skipped_verification`. `replaced` no afirma que el texto viejo desapareció
/// de todas las superficies del PDF.
#[cfg(feature = "edit")]
#[wasm_bindgen]
pub fn replace_text_glyphs(input: &[u8], replacements: JsValue) -> Result<JsValue, JsError> {
    let replacements: Vec<TextReplacement> = serde_wasm_bindgen::from_value(replacements)
        .map_err(|e| JsError::new(&format!("reemplazos inválidos: {e}")))?;
    let result =
        gema_edit::replace_text_glyphs(input, &replacements, &gema_edit::EditOptions::default())
            .map_err(|e| JsError::new(&e.to_string()))?;

    let report = to_js_object(&result.report())?;
    let out = js_sys::Object::new();
    js_sys::Reflect::set(
        &out,
        &JsValue::from_str("output"),
        &js_sys::Uint8Array::from(&result.output[..]),
    )
    .map_err(|_| JsError::new("no se pudo construir el objeto resultado"))?;
    js_sys::Reflect::set(&out, &JsValue::from_str("report"), &report)
        .map_err(|_| JsError::new("no se pudo construir el objeto resultado"))?;
    Ok(out.into())
}

/// Enumera imágenes del contenido directo: `{ page, index, name, rect, inline }`.
///
/// `rect: { x, y, width, height }` usa coordenadas PDF de usuario, como
/// `TextRegion`: sin aplicar `/Rotate`, `/UserUnit` ni desplazar el MediaBox.
/// Cuenta invocaciones, incluidas inline; no entra en Form XObjects.
/// Lanza si no se puede leer completamente el contenido o está cifrado.
#[cfg(feature = "edit")]
#[wasm_bindgen]
pub fn list_images(input: &[u8]) -> Result<JsValue, JsError> {
    let images = gema_edit::list_images(input, &gema_edit::EditOptions::default())
        .map_err(|e| JsError::new(&e.to_string()))?;
    to_js_object(&images)
}

/// Mueve, redimensiona o borra imágenes existentes sin recomprimirlas.
///
/// `edits`: array de `{ page, index, expected: rect, target: rect | null }`.
/// `null` borra. Los índices se refieren al PDF de entrada y `expected` debe
/// coincidir en cada borde dentro de 0,5 pt. Devuelve `{ output: Uint8Array,
/// report: { schema_version, modified, edits, signature } }`. Cada edición
/// informa `status` y `bytes_removed`; este último es falso si los bytes
/// siguen usados o no pudo comprobarse su eliminación. Los estados son
/// `applied`, `skipped_stale_selection`, `skipped_not_found`,
/// `skipped_singular_matrix`, `skipped_invalid_rect`, `skipped_encrypted` y
/// `skipped_content`. Editar puede invalidar una firma digital.
#[cfg(feature = "edit")]
#[wasm_bindgen]
pub fn edit_images(input: &[u8], edits: JsValue) -> Result<JsValue, JsError> {
    let edits: Vec<gema_edit::ImageEdit> = serde_wasm_bindgen::from_value(edits)
        .map_err(|e| JsError::new(&format!("ediciones de imágenes inválidas: {e}")))?;
    let result = gema_edit::edit_images(input, &edits, &gema_edit::EditOptions::default())
        .map_err(|e| JsError::new(&e.to_string()))?;
    let report = to_js_object(&result.report)?;
    let out = js_sys::Object::new();
    js_sys::Reflect::set(
        &out,
        &JsValue::from_str("output"),
        &js_sys::Uint8Array::from(&result.output[..]),
    )
    .map_err(|_| JsError::new("no se pudo construir el objeto resultado"))?;
    js_sys::Reflect::set(&out, &JsValue::from_str("report"), &report)
        .map_err(|_| JsError::new("no se pudo construir el objeto resultado"))?;
    Ok(out.into())
}

/// Selecciona, ordena y rota páginas de un documento sin rehacerlo.
///
/// `plan`: array de `{ source, rotate? }`: `source` es el índice 0-based de la
/// página original y `rotate` (`"r0"` | `"r90"` | `"r180"` | `"r270"`, por
/// defecto `"r0"`) se suma a la rotación que ya tiene. La salida tiene esas
/// páginas en ese orden; las demás se quitan. Devuelve
/// `{ output: Uint8Array, report: {...} }`. El informe cuenta lo que se
/// perdió al quitar páginas: `outline_items_cleared`, `named_dests_removed`,
/// `links_cleared`, `form_fields_removed`, `other_refs_cleared`,
/// `page_labels` y `struct_tree` (`"absent"` | `"kept"` | `"dropped"`), además
/// de `pages_out`, `dropped` y `signatures`. Lanza con un plan vacío, fuera
/// de rango o con páginas repetidas, y con documentos cifrados.
#[cfg(feature = "edit")]
#[wasm_bindgen]
pub fn arrange_pages(input: &[u8], plan: JsValue) -> Result<JsValue, JsError> {
    let plan: Vec<PageSpec> = serde_wasm_bindgen::from_value(plan)
        .map_err(|e| JsError::new(&format!("plan de páginas inválido: {e}")))?;
    let result = gema_edit::arrange_pages(input, &plan, &gema_edit::EditOptions::default())
        .map_err(|e| JsError::new(&e.to_string()))?;
    let report = to_js_object(&result.report)?;
    let out = js_sys::Object::new();
    js_sys::Reflect::set(
        &out,
        &JsValue::from_str("output"),
        &js_sys::Uint8Array::from(&result.output[..]),
    )
    .map_err(|_| JsError::new("no se pudo construir el objeto resultado"))?;
    js_sys::Reflect::set(&out, &JsValue::from_str("report"), &report)
        .map_err(|_| JsError::new("no se pudo construir el objeto resultado"))?;
    Ok(out.into())
}

/// Quita el cifrado de un PDF abriéndolo con su contraseña (la de apertura;
/// con AES-256, también la del propietario). Devuelve los bytes sin contraseña ni
/// restricciones; un PDF sin cifrar vuelve igual. Lanza `wrong password` si la
/// contraseña no abre y `unsupported password` si es correcta pero no se puede
/// usar (RC4 y AES-128: la del propietario, o con letras no ASCII).
#[cfg(feature = "edit")]
#[wasm_bindgen]
pub fn decrypt(input: &[u8], password: &str) -> Result<Vec<u8>, JsError> {
    gema_edit::decrypt(input, password, &gema_edit::EditOptions::default())
        .map_err(|e| JsError::new(&e.to_string()))
}

/// Devuelve el PDF cifrado con AES-256: `password` es la que lo abre. Lanza
/// `the document is encrypted` si ya lo estaba e `invalid password: …` si la
/// contraseña está vacía, pasa de 127 bytes o tiene caracteres que cada lector
/// interpreta distinto. Las firmas digitales dejan de ser válidas.
#[cfg(feature = "edit")]
#[wasm_bindgen]
pub fn encrypt(input: &[u8], password: &str) -> Result<Vec<u8>, JsError> {
    gema_edit::encrypt(input, password, &gema_edit::EditOptions::default())
        .map_err(|e| JsError::new(&e.to_string()))
}

#[cfg(feature = "compress")]
fn to_js_report(r: &Report, policy: Option<SignaturePolicy>) -> ReportJson {
    ReportJson::from_report(r, policy)
}

/// Opciones opcionales desde JS. Campos ausentes → defaults del perfil / de
/// `CompressOptions::default()`. Claves desconocidas se ignoran (serde).
#[cfg(feature = "compress")]
#[derive(Debug, Default, serde::Deserialize)]
struct JsOptions {
    grayscale: Option<bool>,
    image_dpi: Option<u32>,
    jpeg_quality: Option<u8>,
    /// Perillas sólo para escaneos que llegan sin pérdida (raster en Flate) y
    /// se transcodifican a JPEG. Calibradas para `ebook` (110/30); en `screen`
    /// y `printer` no aplican — ver ROADMAP §2.b.
    transcode_dpi: Option<u32>,
    transcode_quality: Option<u8>,
    max_memory_bytes: Option<u64>,
    max_parallel_images: Option<usize>,
    max_image_bytes: Option<u64>,
    dedupe_images: Option<bool>,
    subset_fonts: Option<bool>,
    /// "strict" | "ignore" | "flatten" (default: flatten)
    signatures: Option<String>,
}

/// Mapea perfil + `JsOptions` a las `CompressOptions` de core. Los overrides
/// numéricos ganan al perfil (misma semántica que `CompressOptions::resolved`).
#[cfg(feature = "compress")]
fn to_compress_options(profile: &str, o: &JsOptions) -> Result<CompressOptions, String> {
    // Nombres y mensajes de error los define core (`FromStr`); acá sólo se
    // decide qué significa la ausencia de la clave.
    let profile: Profile = profile.parse()?;
    let signatures = match o.signatures.as_deref() {
        Some(name) => name.parse()?,
        None => SignaturePolicy::Flatten,
    };
    let defaults = CompressOptions::default();
    Ok(CompressOptions {
        profile,
        grayscale: o.grayscale.unwrap_or(defaults.grayscale),
        image_dpi: o.image_dpi,
        jpeg_quality: o.jpeg_quality,
        transcode_dpi: o.transcode_dpi,
        transcode_quality: o.transcode_quality,
        // WASM es serial, pero preparar todos los outputs antes de confirmarlos
        // retenía el documento completo recomprimido. Un default de 256 MiB
        // forma lotes sin sacrificar paralelismo (no hay threads en el Beta).
        max_memory_bytes: Some(o.max_memory_bytes.unwrap_or(256 * 1024 * 1024)),
        max_parallel_images: o.max_parallel_images,
        max_image_bytes: o.max_image_bytes,
        dedupe_images: o.dedupe_images.unwrap_or(defaults.dedupe_images),
        subset_fonts: o.subset_fonts.unwrap_or(defaults.subset_fonts),
        signatures,
        ..defaults
    })
}

/// Nombre de fase que ve JS en `{ phase: ... }`.
#[cfg(feature = "compress")]
fn phase_name(p: Phase) -> &'static str {
    match p {
        Phase::Analyzing => "analyzing",
        Phase::OptimizingImages { .. } => "optimizing",
        Phase::Rewriting => "rewriting",
        Phase::Done => "done",
        // `Phase` es `#[non_exhaustive]`: una fase nueva llega como "unknown"
        // en vez de romper el build del binding. El worker ignora lo que no
        // reconoce, así que degrada a no mostrar progreso de esa etapa.
        _ => "unknown",
    }
}

/// `(done, total)` sólo para la fase de imágenes; el resto no lleva progreso.
#[cfg(feature = "compress")]
fn phase_progress(p: Phase) -> Option<(usize, usize)> {
    match p {
        Phase::OptimizingImages { done, total } => Some((done, total)),
        _ => None,
    }
}

/// Construye el objeto JS `{ phase, done?, total? }` para el callback.
#[cfg(feature = "compress")]
fn phase_to_js(p: Phase) -> JsValue {
    let obj = js_sys::Object::new();
    // Reflect::set sólo puede fallar sobre no-objetos; `obj` siempre es Object.
    let _ = js_sys::Reflect::set(
        &obj,
        &JsValue::from_str("phase"),
        &JsValue::from_str(phase_name(p)),
    );
    if let Some((done, total)) = phase_progress(p) {
        let _ = js_sys::Reflect::set(
            &obj,
            &JsValue::from_str("done"),
            &JsValue::from_f64(done as f64),
        );
        let _ = js_sys::Reflect::set(
            &obj,
            &JsValue::from_str("total"),
            &JsValue::from_f64(total as f64),
        );
    }
    obj.into()
}

#[cfg(all(test, feature = "compress"))]
mod tests {
    use super::*;
    use gema_compress::{
        ImageAction, ImageSkipReason, ImageSkipSummary, ImageStat, Phase, Report, SignaturePolicy,
        Warning,
    };

    /// El binding no reimplementa el mapeo (vive en core), pero sí tiene que
    /// seguir aceptando los mismos nombres y rechazando lo desconocido en vez
    /// de caer a un default silencioso.
    #[test]
    fn js_grayscale_mapea() {
        assert!(
            !to_compress_options("ebook", &JsOptions::default())
                .unwrap()
                .grayscale
        );
        let o = JsOptions {
            grayscale: Some(true),
            ..Default::default()
        };
        assert!(to_compress_options("ebook", &o).unwrap().grayscale);
    }

    #[test]
    fn maps_profile_strings() {
        for (name, expected) in [
            ("screen", Profile::Screen),
            ("ebook", Profile::Ebook),
            ("printer", Profile::Printer),
        ] {
            let opts = to_compress_options(name, &JsOptions::default()).unwrap();
            assert_eq!(opts.profile, expected);
        }
        assert!(to_compress_options("otro", &JsOptions::default()).is_err());
    }

    #[test]
    fn options_mapper_defaults_match_core_defaults() {
        let opts = to_compress_options("ebook", &JsOptions::default()).unwrap();
        assert_eq!(opts.profile, Profile::Ebook);
        assert_eq!(opts.image_dpi, None);
        assert_eq!(opts.jpeg_quality, None);
        assert_eq!(opts.max_memory_bytes, Some(256 * 1024 * 1024));
        assert_eq!(opts.signatures, SignaturePolicy::Flatten);
        // el resto de flags conserva los defaults de core
        assert!(opts.downsample && opts.recompress_streams && opts.remove_metadata);
    }

    /// Las perillas de transcodificado tienen que CRUZAR el binding. serde
    /// ignora las claves que no conoce, así que sin este mapeo el worker las
    /// pasaría y se perderían en silencio — el Beta comprimiría como antes y
    /// nada avisaría.
    #[test]
    fn options_mapper_carries_transcode_knobs() {
        let o = JsOptions {
            transcode_dpi: Some(110),
            transcode_quality: Some(30),
            ..Default::default()
        };
        let opts = to_compress_options("ebook", &o).unwrap();
        assert_eq!(opts.transcode_dpi, Some(110));
        assert_eq!(opts.transcode_quality, Some(30));
    }

    #[test]
    fn options_mapper_carries_memory_limits() {
        let o = JsOptions {
            max_memory_bytes: Some(256 * 1024 * 1024),
            max_parallel_images: Some(2),
            max_image_bytes: Some(128 * 1024 * 1024),
            ..Default::default()
        };
        let opts = to_compress_options("ebook", &o).unwrap();
        assert_eq!(opts.max_memory_bytes, Some(256 * 1024 * 1024));
        assert_eq!(opts.max_parallel_images, Some(2));
        assert_eq!(opts.max_image_bytes, Some(128 * 1024 * 1024));
    }

    #[test]
    fn options_mapper_carries_image_deduplication() {
        let o = JsOptions {
            dedupe_images: Some(true),
            ..Default::default()
        };
        assert!(to_compress_options("ebook", &o).unwrap().dedupe_images);
    }

    #[test]
    fn options_mapper_carries_font_subsetting() {
        assert!(
            !to_compress_options("ebook", &JsOptions::default())
                .unwrap()
                .subset_fonts
        );
        let o = JsOptions {
            subset_fonts: Some(true),
            ..Default::default()
        };
        assert!(to_compress_options("ebook", &o).unwrap().subset_fonts);
    }

    #[test]
    fn options_mapper_applies_overrides_and_signatures() {
        let o = JsOptions {
            image_dpi: Some(96),
            jpeg_quality: Some(55),
            signatures: Some("ignore".into()),
            ..Default::default()
        };
        let opts = to_compress_options("screen", &o).unwrap();
        assert_eq!(opts.profile, Profile::Screen);
        assert_eq!(opts.image_dpi, Some(96));
        assert_eq!(opts.jpeg_quality, Some(55));
        assert_eq!(opts.signatures, SignaturePolicy::Ignore);

        let o = JsOptions {
            signatures: Some("strict".into()),
            ..Default::default()
        };
        assert_eq!(
            to_compress_options("ebook", &o).unwrap().signatures,
            SignaturePolicy::Strict
        );
    }

    #[test]
    fn options_mapper_rejects_unknown_values() {
        // perfil desconocido → error (mismo comportamiento que `compress` v1)
        assert!(to_compress_options("otro", &JsOptions::default()).is_err());
        // política de firmas desconocida → error explícito
        let bad = JsOptions {
            signatures: Some("aggressive".into()),
            ..Default::default()
        };
        let err = to_compress_options("ebook", &bad).unwrap_err();
        assert!(err.contains("aggressive"), "err={err}");
        assert!(err.contains("strict|ignore|flatten"), "err={err}");
    }

    #[test]
    fn report_mapper_aggregates_actions_and_warnings() {
        let stat = |action| ImageStat {
            object_id: 1,
            original_bytes: 10,
            output_bytes: 5,
            action,
            skip_reason: None,
        };
        let r = Report {
            pages: 3,
            original_size: 1000,
            output_size: Some(400),
            ratio: Some(0.4),
            is_signed: true,
            images: vec![
                stat(ImageAction::Recompressed),
                stat(ImageAction::Recompressed),
                stat(ImageAction::Downsampled),
                stat(ImageAction::Kept),
                stat(ImageAction::Skipped),
            ],
            warnings: vec![
                Warning::SignedDocument,
                Warning::ImageSkipped(9),
                Warning::Other("x".into()),
            ],
            deduplicated_images: 2,
            deduplicated_image_bytes: 512,
            image_skip_summary: vec![ImageSkipSummary {
                reason: ImageSkipReason::Jpx,
                images: 1,
                original_bytes: 10,
            }],
            ..Default::default()
        };
        let js = to_js_report(&r, Some(SignaturePolicy::Flatten));
        assert_eq!(js.input.pages, 3);
        assert_eq!(js.input.bytes, 1000);
        let output = js.output.as_ref().unwrap();
        assert_eq!(output.bytes, 400);
        assert_eq!(output.ratio, Some(0.4));
        assert!(js.document.is_signed);
        assert!(!js.document.has_scanned_pages);
        assert_eq!(js.images.total, 5);
        assert_eq!(js.images.by_action.recompressed, 2);
        assert_eq!(js.images.by_action.downsampled, 1);
        assert_eq!(js.images.by_action.kept, 1);
        assert_eq!(js.images.by_action.skipped, 1);
        assert_eq!(js.document.flattened_signatures, 0);
        assert_eq!(js.images.deduplicated, 2);
        assert_eq!(js.images.deduplicated_bytes, 512);
        assert_eq!(js.images.skipped_by_reason.len(), 1);
        assert_eq!(js.images.skipped_by_reason[0].reason, "jpx");
        assert_eq!(js.document.signature_policy.as_deref(), Some("flatten"));
        assert!(js.document.visual_appearance_preserved);
        assert!(!js.document.cryptographic_validity_preserved);
        assert!(!js.document.operation_blocked);
        assert!(js.document.document_modified);
        assert_eq!(js.warnings.len(), 3);
        assert_eq!(js.warnings[0].kind, "signed_document");
        assert_eq!(js.warnings[0].object_id, None);
        assert!(js.warnings[0].message.contains("firmado"));
        assert_eq!(js.warnings[1].kind, "image_skipped");
        assert_eq!(js.warnings[1].object_id, Some(9));
        assert!(js.warnings[1].message.contains('9'));
        assert_eq!(js.warnings[2].kind, "other");
        assert_eq!(js.warnings[2].message, "x");
    }

    #[test]
    fn strict_report_makes_the_block_explicit() {
        let r = Report {
            is_signed: true,
            original_size: 100,
            output_size: Some(100),
            ..Default::default()
        };
        let js = to_js_report(&r, Some(SignaturePolicy::Strict));
        assert_eq!(js.document.signature_policy.as_deref(), Some("strict"));
        assert!(js.document.visual_appearance_preserved);
        assert!(js.document.cryptographic_validity_preserved);
        assert!(js.document.operation_blocked);
        assert!(!js.document.document_modified);
    }

    #[test]
    fn phase_maps_to_js_names_and_progress() {
        assert_eq!(phase_name(Phase::Analyzing), "analyzing");
        assert_eq!(
            phase_name(Phase::OptimizingImages { done: 1, total: 2 }),
            "optimizing"
        );
        assert_eq!(phase_name(Phase::Rewriting), "rewriting");
        assert_eq!(phase_name(Phase::Done), "done");
        assert_eq!(
            phase_progress(Phase::OptimizingImages { done: 1, total: 2 }),
            Some((1, 2))
        );
        assert_eq!(phase_progress(Phase::Analyzing), None);
        assert_eq!(phase_progress(Phase::Done), None);
    }
}

#[cfg(all(test, target_arch = "wasm32", feature = "edit"))]
mod image_binding_tests {
    use super::*;
    use lopdf::{dictionary, Document, Object, Stream};

    #[wasm_bindgen_test::wasm_bindgen_test]
    fn image_bindings_list_move_and_delete() {
        let mut doc = Document::with_version("1.5");
        let pages = doc.new_object_id();
        let stream = doc.add_object(Stream::new(
            dictionary! {},
            b"q 100 0 0 50 10 20 cm BI /W 1 /H 1 /BPC 8 /CS /G ID x EI Q".to_vec(),
        ));
        let page = doc.add_object(dictionary! {
            "Type"=>"Page", "Parent"=>pages, "Contents"=>stream,
            "MediaBox"=>vec![0.into(),0.into(),612.into(),792.into()]
        });
        doc.objects.insert(
            pages,
            Object::Dictionary(dictionary! {
                "Type"=>"Pages", "Kids"=>vec![Object::Reference(page)], "Count"=>1
            }),
        );
        let root = doc.add_object(dictionary! {"Type"=>"Catalog","Pages"=>pages});
        doc.trailer.set("Root", root);
        let mut input = Vec::new();
        doc.save_to(&mut input).unwrap();
        let listed = list_images(&input).unwrap();
        assert!(js_sys::Array::is_array(&listed));
        let images: Vec<gema_edit::PageImage> = serde_wasm_bindgen::from_value(listed).unwrap();
        assert_eq!(images.len(), 1);
        let target = gema_edit::Rect {
            x: 50.,
            y: 60.,
            width: 200.,
            height: 75.,
        };
        let edits = vec![gema_edit::ImageEdit {
            page: 0,
            index: 0,
            expected: images[0].rect,
            target: Some(target),
        }];
        let moved = edit_images(&input, to_js_object(&edits).unwrap()).unwrap();
        let bytes = js_sys::Reflect::get(&moved, &"output".into()).unwrap();
        assert!(bytes.is_instance_of::<js_sys::Uint8Array>());
        let bytes = js_sys::Uint8Array::new(&bytes).to_vec();
        let listed = list_images(&bytes).unwrap();
        let images: Vec<gema_edit::PageImage> = serde_wasm_bindgen::from_value(listed).unwrap();
        assert_eq!(images[0].rect, target);
        let edits = vec![gema_edit::ImageEdit {
            page: 0,
            index: 0,
            expected: target,
            target: None,
        }];
        let deleted = edit_images(&bytes, to_js_object(&edits).unwrap()).unwrap();
        let report = js_sys::Reflect::get(&deleted, &"report".into()).unwrap();
        assert_eq!(
            js_sys::Reflect::get(&report, &"schema_version".into())
                .unwrap()
                .as_f64(),
            Some(1.)
        );
        let edits = js_sys::Reflect::get(&report, &"edits".into()).unwrap();
        let first = js_sys::Array::from(&edits).get(0);
        assert_eq!(
            js_sys::Reflect::get(&first, &"bytes_removed".into())
                .unwrap()
                .as_bool(),
            Some(true)
        );
        let bytes = js_sys::Reflect::get(&deleted, &"output".into()).unwrap();
        assert_eq!(
            js_sys::Array::from(&list_images(&js_sys::Uint8Array::new(&bytes).to_vec()).unwrap())
                .length(),
            0
        );
    }
}
