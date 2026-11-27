#![no_main]

use gema_jpx::{decode, DecodeOptions, Limits};
use libfuzzer_sys::fuzz_target;

// El primer byte elige cuántos niveles descartar; el buffer entero se pasa como
// JP2 o codestream. Límite de píxeles bajo para que el fuzzer explore la
// estructura y no se quede en imágenes enormes.
fuzz_target!(|data: &[u8]| {
    let opts = DecodeOptions {
        discard_levels: data.first().copied().unwrap_or(0) % 6,
        limits: Limits { max_pixels: 1 << 20, ..Limits::default() },
    };
    let _ = decode(data, &opts);
});
