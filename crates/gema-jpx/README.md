# gema-jpx

Decodificador JPEG 2000 propio de GemaPDF, acotado al perfil que usan los
escaneos reales: Rust puro, `no_std` + `alloc`, sin dependencias y sin código
unsafe. Todo lo que queda fuera del perfil devuelve `Unsupported(Feature)`.

Decodifica: cajas JP2 y codestream crudo; tier-2 de una capa LRCP; tier-1 con el
decodificador MQ y las tres pasadas por plano de bits (estilo de bloque 0);
reconstrucción en el punto medio; IDWT 9/7 por lifting; ICT; resolución reducida
descartando niveles. Contra OpenJPEG 2.5.4 la diferencia es ≤ 1 por canal en
todos los fixtures y niveles de descarte (`tests/oracle.rs`, local) y en las 65
imágenes JPX del corpus privado (`tests/corpus.rs`, `#[ignore]`). En CI, sin
OpenJPEG, `tests/robustness.rs` fija la salida decodificada.

## Fixtures y desvíos del plan

`tests/fixtures/make.sh` crea fuentes PNM sintéticas en un directorio temporal,
las comprime con OpenJPEG 2.5.4 y borra las fuentes. Sólo se versionan los JP2.
La ruta del binario se puede cambiar con `OPJ_COMPRESS`.

OpenJPEG rechaza `-n 6` cuando la dimensión menor es 1 con
«Number of resolutions is too high in comparison to the size of tiles».
Por eso `tiny-1x1.jp2` y `wide-65x1.jp2` usan `-n 1` (cero niveles DWT).
Los otros fixtures del perfil conservan `-n 6` (cinco niveles).
La geometría con cinco niveles sobre esas dimensiones se prueba también
mediante un encabezado derivado del fixture: las bandas vacías no requieren
un codestream que OpenJPEG no puede producir.

Se acepta el perfil de una o tres componentes de 8 bits, un tile y una capa,
LRCP, bloques 64×64, 9/7, cuantización expandida y hasta cinco niveles DWT.
Se rechazan explícitamente los orígenes no nulos y las opciones fuera del perfil.
COC/QCC del encabezado principal se conservan por componente. Marcadores de
sobrescritura en el encabezado del tile se rechazan con `TileHeader`, en vez de
ignorarlos: no aparecen en estos fixtures ni en el perfil del corpus.

La validación del encabezado comprueba también Psot y EOC para detectar
truncamientos aunque se haya recibido completo el encabezado principal.

## Tier-2 y ajustes mínimos de interfaces

`code_blocks` devuelve `Result<Vec<Band>, JpxError>` para propagar fallos de
reserva, componentes inválidas y niveles de descarte inválidos. Produce todas
las bandas (incluso vacías) y marca `retained` según `discard_levels`: hay que
consumir también los paquetes descartados para comprobar el final del tile.
`read_packets` devuelve `Result<usize, JpxError>`; la posición consumida permite
comprobar directamente el requisito de fin exacto del cuerpo SOD. Los bytes
sobrantes y los cuerpos truncados devuelven error. Las longitudes de todos los
bloques del paquete se comprueban contra la entrada antes de copiar datos.

El perfil de un único precinto se comprueba además por dimensiones: con
precintos máximos y origen cero, ancho o alto mayor que 32768 requeriría varios
precintos y devuelve `Unsupported(Precincts)`.

Referencia normativa del test `tag_tree_example`: [ITU-T T.800 (08/2002),
B.10.2, Figura B.12, pp. 54–55 y su nota](https://www.itu.int/rec/dologin_pub.asp?id=T-REC-T.800-200208-S%21%21PDF-E&lang=e&type=items).
La matriz es de 6×3; la nota publica explícitamente `01111`, `001`, `101`
para los tres primeros valores (1, 3, 2), compartiendo el estado del árbol.
No se extrapola un flujo de bits para el resto de la matriz.

`examples/bench.rs` mide el tiempo sobre un directorio de `.jp2`.
