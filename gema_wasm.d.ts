/* tslint:disable */
/* eslint-disable */

/**
 * Analiza un PDF sin comprimirlo. Devuelve el reporte como objeto JS con la
 * misma forma que `report` en `compress_with_report`; `output_size` y `ratio`
 * vienen undefined porque no hubo compresión, y los contadores de imágenes
 * vienen a 0 (el análisis no recorre imágenes en v1).
 */
export function analyze(input: Uint8Array): any;

/**
 * Selecciona, ordena y rota páginas de un documento sin rehacerlo.
 *
 * `plan`: array de `{ source, rotate? }`: `source` es el índice 0-based de la
 * página original y `rotate` (`"r0"` | `"r90"` | `"r180"` | `"r270"`, por
 * defecto `"r0"`) se suma a la rotación que ya tiene. La salida tiene esas
 * páginas en ese orden; las demás se quitan. Devuelve
 * `{ output: Uint8Array, report: {...} }`. El informe cuenta lo que se
 * perdió al quitar páginas: `outline_items_cleared`, `named_dests_removed`,
 * `links_cleared`, `form_fields_removed`, `other_refs_cleared`,
 * `page_labels` y `struct_tree` (`"absent"` | `"kept"` | `"dropped"`), además
 * de `pages_out`, `dropped` y `signatures`. Lanza con un plan vacío, fuera
 * de rango o con páginas repetidas, y con documentos cifrados.
 */
export function arrange_pages(input: Uint8Array, plan: any): any;

/**
 * Comprime un PDF. `profile`: "screen" | "ebook" | "printer".
 * Devuelve los bytes del PDF optimizado. (API v1: se mantiene sin cambios;
 * para reporte/opciones/progreso usa `compress_with_report`.)
 */
export function compress(input: Uint8Array, profile: string): Uint8Array;

/**
 * Comprime un PDF devolviendo `{ output: Uint8Array, report: {...} }`.
 *
 * - `profile`: "screen" | "ebook" | "printer".
 * - `options`: objeto `{ image_dpi?, jpeg_quality?, transcode_dpi?,
 *   transcode_quality?, max_memory_bytes?, max_parallel_images?,
 *   max_image_bytes?, dedupe_images?, subset_fonts?, grayscale?,
 *   signatures?: "strict"|"ignore"|"flatten" }`.
 *   Las `transcode_*` sólo afectan a escaneos que llegan sin pérdida y salen
 *   como JPEG (ver ROADMAP §2.b).
 *   o undefined/null para usar los defaults del perfil. Claves desconocidas se
 *   ignoran; valores inválidos son un error.
 * - `on_phase`: función opcional que recibe `{ phase, done?, total? }` con
 *   `phase` ∈ "analyzing" | "optimizing" | "rewriting" | "done" (`done`/`total`
 *   sólo en "optimizing"). Si el callback lanza, el error se ignora: un fallo
 *   de UI nunca aborta la compresión. Los eventos "optimizing" se limitan a
 *   ~100 llamadas JS (siempre el primero, el último, y cada ~1% del total)
 *   para no saturar el borde wasm en PDFs con miles de imágenes; el resto de
 *   fases (analyzing/rewriting/done) siempre se reenvían.
 */
export function compress_with_report(input: Uint8Array, profile: string, options: any, on_phase?: Function | null): any;

/**
 * Quita el cifrado de un PDF abriéndolo con su contraseña (la de apertura;
 * con AES-256, también la del propietario). Devuelve los bytes sin contraseña ni
 * restricciones; un PDF sin cifrar vuelve igual. Lanza `wrong password` si la
 * contraseña no abre y `unsupported password` si es correcta pero no se puede
 * usar (RC4 y AES-128: la del propietario, o con letras no ASCII).
 */
export function decrypt(input: Uint8Array, password: string): Uint8Array;

/**
 * Mueve, redimensiona o borra imágenes existentes sin recomprimirlas.
 *
 * `edits`: array de `{ page, index, expected: rect, target: rect | null }`.
 * `null` borra. Los índices se refieren al PDF de entrada y `expected` debe
 * coincidir en cada borde dentro de 0,5 pt. Devuelve `{ output: Uint8Array,
 * report: { schema_version, modified, edits, signature } }`. Cada edición
 * informa `status` y `bytes_removed`; este último es falso si los bytes
 * siguen usados o no pudo comprobarse su eliminación. Los estados son
 * `applied`, `skipped_stale_selection`, `skipped_not_found`,
 * `skipped_singular_matrix`, `skipped_invalid_rect`, `skipped_encrypted` y
 * `skipped_content`. Editar puede invalidar una firma digital.
 */
export function edit_images(input: Uint8Array, edits: any): any;

/**
 * Devuelve el PDF cifrado con AES-256: `password` es la que lo abre. Lanza
 * `the document is encrypted` si ya lo estaba e `invalid password: …` si la
 * contraseña está vacía, pasa de 127 bytes o tiene caracteres que cada lector
 * interpreta distinto. Las firmas digitales dejan de ser válidas.
 */
export function encrypt(input: Uint8Array, password: string): Uint8Array;

/**
 * Enumera imágenes del contenido directo: `{ page, index, name, rect, inline }`.
 *
 * `rect: { x, y, width, height }` usa coordenadas PDF de usuario, como
 * `TextRegion`: sin aplicar `/Rotate`, `/UserUnit` ni desplazar el MediaBox.
 * Cuenta invocaciones, incluidas inline; no entra en Form XObjects.
 * Lanza si no se puede leer completamente el contenido o está cifrado.
 */
export function list_images(input: Uint8Array): any;

/**
 * Censura sin rasterizar las páginas donde sólo hay texto soportado bajo
 * las regiones. Devuelve `{ output: Uint8Array, pages: [{ page, status,
 * reasons }] }`; status es `redacted` o `needs_raster`. Páginas rechazadas
 * quedan intactas. Las coordenadas tienen el mismo contrato que remove_text_glyphs.
 */
export function redact_text_regions(input: Uint8Array, regions: any): any;

/**
 * Borra de verdad el texto que cae dentro de unas regiones.
 *
 * - `regions`: array de `{ id: string, page: number (base 0), x, y, width,
 *   height }` en puntos, espacio de página PDF (origen abajo a la izquierda).
 *
 * Devuelve `{ output: Uint8Array, report: { schema_version, modified, regions,
 * residual_risks, inspection_incomplete, inspection_gaps, signature,
 * not_inspected } }`. `status` ∈ "removed" | "removed_unverified" |
 * "nothing_found" | "skipped_encrypted" | "skipped_invalid_region" |
 * "skipped_page_geometry" | "skipped_content" | "skipped_unsupported_text" |
 * "skipped_verification". `removed` significa que el content stream directo ya
 * no emite esos glifos, no que la región quedó limpia: mirar `residual_risks`,
 * `inspection_incomplete` y `not_inspected`.
 */
export function remove_text_glyphs(input: Uint8Array, regions: any): any;

/**
 * Reemplaza texto reutilizando códigos ya dibujados por la misma fuente.
 *
 * `replacements`: array de `{ region, new_text, expected_text? }`. Devuelve
 * `{ output: Uint8Array, report: {...} }`. `status` puede ser `replaced`,
 * `nothing_found`, `skipped_no_reusable_code`, `skipped_ambiguous_mapping`,
 * `skipped_unsupported_font`, `skipped_semantics`, `skipped_layout`,
 * `skipped_stale_selection`, `skipped_encrypted`, `skipped_invalid_region`,
 * `skipped_page_geometry`, `skipped_content`, `skipped_unsupported_text` o
 * `skipped_verification`. `replaced` no afirma que el texto viejo desapareció
 * de todas las superficies del PDF.
 */
export function replace_text_glyphs(input: Uint8Array, replacements: any): any;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly analyze: (a: number, b: number) => [number, number, number];
    readonly arrange_pages: (a: number, b: number, c: any) => [number, number, number];
    readonly compress: (a: number, b: number, c: number, d: number) => [number, number, number, number];
    readonly compress_with_report: (a: number, b: number, c: number, d: number, e: any, f: number) => [number, number, number];
    readonly decrypt: (a: number, b: number, c: number, d: number) => [number, number, number, number];
    readonly edit_images: (a: number, b: number, c: any) => [number, number, number];
    readonly encrypt: (a: number, b: number, c: number, d: number) => [number, number, number, number];
    readonly list_images: (a: number, b: number) => [number, number, number];
    readonly redact_text_regions: (a: number, b: number, c: any) => [number, number, number];
    readonly remove_text_glyphs: (a: number, b: number, c: any) => [number, number, number];
    readonly replace_text_glyphs: (a: number, b: number, c: any) => [number, number, number];
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_exn_store: (a: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __externref_table_dealloc: (a: number) => void;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
