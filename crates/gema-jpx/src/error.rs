#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Feature {
    DiscardLevels,
    FileType,
    Capabilities,
    DecompositionLevels,
    CodeBlockSize,
    TileHeader,
    Components,
    BitDepth,
    Subsampling,
    Tiles,
    Layers,
    Progression,
    CodeBlockStyle,
    Wavelet,
    Quantization,
    Roi,
    Precincts,
    SopEph,
    Mct,
    Origin,
    Marker(u16),
    Colour,
    ChannelMapping,
    TileParts,
    SampleReconstruction,
}
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum JpxError {
    Truncated,
    Malformed(&'static str),
    Unsupported(Feature),
    Limit(&'static str),
}
impl core::fmt::Display for JpxError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl core::error::Error for JpxError {}
