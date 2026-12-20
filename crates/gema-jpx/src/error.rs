/// A JPEG 2000 feature outside the supported profile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Feature {
    /// More discarded levels than the codestream has.
    DiscardLevels,
    /// A JP2 file-type box that is not `jp2 `.
    FileType,
    /// Capabilities (`Rsiz`) beyond Part 1.
    Capabilities,
    /// More than five decomposition levels, or reconstruction from an empty lowest resolution.
    DecompositionLevels,
    /// Code-block dimensions other than 32 or 64 on either axis.
    CodeBlockSize,
    /// Coding or quantization overrides in a tile-part header.
    TileHeader,
    /// A component count of zero or two.
    Components,
    /// Samples that are not unsigned 8-bit.
    BitDepth,
    /// Component subsampling.
    Subsampling,
    /// Unsupported tile configuration (legacy; tile bounds use `Limit`).
    Tiles,
    /// Unsupported quality-layer configuration (legacy; layer bounds use `Limit`).
    Layers,
    /// An unknown progression, POC, or unaligned spatial progression.
    Progression,
    /// A code-block style other than 0 (bypass, resets, termination, causal or segmentation symbols).
    CodeBlockStyle,
    /// A wavelet other than irreversible 9/7 or reversible 5/3.
    Wavelet,
    /// Quantization outside 9/7 scalar expounded or 5/3 without quantization.
    Quantization,
    /// Region of interest (`RGN`).
    Roi,
    /// Explicit or multiple precincts.
    Precincts,
    /// SOP or EPH markers.
    SopEph,
    /// A multiple-component transform not supported for this image.
    Mct,
    /// Unsupported grid origin (legacy).
    Origin,
    /// A marker segment outside the profile (its code).
    Marker(u16),
    /// A JP2 colour specification other than an enumerated colour space.
    Colour,
    /// JP2 palette, component-mapping or channel-definition boxes.
    ChannelMapping,
    /// Unsupported tile-part configuration (legacy; malformed sequences use `Malformed`).
    TileParts,
}
/// Why an image was not decoded. Never a panic: every input ends in `Ok` or one of these.
#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum JpxError {
    /// The data ends before the image does.
    Truncated,
    /// The data contradicts the standard; the text names what.
    Malformed(&'static str),
    /// Valid JPEG 2000 outside the supported profile.
    Unsupported(Feature),
    /// A [`Limits`](crate::Limits) bound or an allocation failed; the text names which.
    Limit(&'static str),
}
impl core::fmt::Display for JpxError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl core::error::Error for JpxError {}
