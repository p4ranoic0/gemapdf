# gema-jpx (fase 1, en construcción)

Rust puro, `no_std` + `alloc`, sin dependencias normales y sin código unsafe.
Las tareas 1–2 exponen la API final, pero `decode` devuelve explícitamente
`Unsupported(SampleReconstruction)` para streams admitidos hasta implementar
las tareas 3–4. No entrega muestras ficticias.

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
