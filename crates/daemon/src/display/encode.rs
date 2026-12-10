//! Image encoding for display updates.
//!
//! Lossless updates use PNG, as an 8-bit palette image when the region has at
//! most 256 colours (typical for UI and text) and RGB otherwise. Clients
//! that announce the zstd image type (`molcajete_protocol::zimage`) get it
//! instead of PNG wherever it is the better choice ([`ZstdEncoder`]).
//! Frequently updated, colourful regions may use JPEG when the client
//! supports it.

use molcajete_protocol::zimage;

/// Upper bound on retained scratch capacity per buffer so an unusual
/// oversized non-split rectangle does not pin memory indefinitely.
const MAX_RETAINED_BYTES: usize = 8 * 1024 * 1024;

pub(super) fn shrink_if_oversized(buf: &mut Vec<u8>) {
    if buf.capacity() > MAX_RETAINED_BYTES {
        buf.clear();
        buf.shrink_to(MAX_RETAINED_BYTES);
    }
}

/// Scratch buffers reused across rectangles on a single encoding thread.
#[derive(Default)]
pub(crate) struct EncodeScratch {
    pub(super) palette: Vec<u8>,
    pub(super) indices: Vec<u8>,
    pub(super) packed: Vec<u8>,
    pub(super) rgb: Vec<u8>,
    pub(super) out: Vec<u8>,
}

impl EncodeScratch {
    pub(crate) fn shrink_if_oversized(&mut self) {
        shrink_if_oversized(&mut self.indices);
        shrink_if_oversized(&mut self.packed);
        shrink_if_oversized(&mut self.rgb);
        shrink_if_oversized(&mut self.out);
    }
}

/// DEFLATE setting of display updates. On text, level 4 is 4 to 5 times
/// faster than zlib's default (6) for 5% more bytes; level 1 saves another
/// third of the time for 17% more bytes, and fdeflate is 2.5 to 3 times larger
/// (see `display::bench::png_levels`).
const PNG_COMPRESSION: png::DeflateCompression = png::DeflateCompression::Level(4);

/// Pixel region extracted from the framebuffer (RGBA8, tightly packed).
pub struct Region<'a> {
    pub width: u32,
    pub height: u32,
    pub rgba: &'a [u8],
}

/// Returns the colour if every pixel of the region is identical.
pub fn solid_color(region: &Region) -> Option<[u8; 4]> {
    let mut pixels = region.rgba.chunks_exact(4);
    let first = pixels.next()?;
    pixels
        .all(|p| p == first)
        .then(|| [first[0], first[1], first[2], first[3]])
}

/// Builds a palette (RGB triplets) and the index image into `palette` and
/// `indices`, returning `false` when the region has more than 256 colours.
pub(super) fn palettize_into(
    region: &Region,
    palette: &mut Vec<u8>,
    indices: &mut Vec<u8>,
) -> bool {
    // Open-addressed table of the colours seen so far. Anti-aliased text
    // changes colour at nearly every pixel, so the lookup has to be cheap.
    const SLOTS: usize = 1024;
    const EMPTY: u32 = u32::MAX;
    let mut keys = [EMPTY; SLOTS];
    let mut values = [0u8; SLOTS];
    palette.clear();
    palette.reserve(256 * 3);
    let n = region.width as usize * region.height as usize;
    if indices.len() < n {
        indices.resize(n, 0);
    }
    let out = &mut indices[..n];
    let mut last = (EMPTY, 0u8);
    for (dst, p) in out.iter_mut().zip(region.rgba.as_chunks::<4>().0) {
        let key = u32::from_le_bytes([p[0], p[1], p[2], 0]);
        // Runs of identical pixels are common; skip the lookup for them.
        if key != last.0 {
            let mut slot = (key.wrapping_mul(0x9e37_79b1) >> 22) as usize;
            while keys[slot] != key && keys[slot] != EMPTY {
                slot = (slot + 1) % SLOTS;
            }
            if keys[slot] == EMPTY {
                let colors = palette.len() / 3;
                if colors == 256 {
                    return false;
                }
                keys[slot] = key;
                values[slot] = colors as u8;
                palette.extend_from_slice(&p[..3]);
            }
            last = (key, values[slot]);
        }
        *dst = last.1;
    }
    indices.truncate(n);
    true
}

/// Builds a palette (RGB triplets) and the index image, or `None` when the
/// region has more than 256 colours.
#[cfg(test)]
pub(super) fn palettize(region: &Region) -> Option<(Vec<u8>, Vec<u8>)> {
    let mut palette = Vec::new();
    let mut indices = Vec::new();
    palettize_into(region, &mut palette, &mut indices).then_some((palette, indices))
}

fn pack_indices_into<'a>(
    indices: &'a [u8],
    width: u32,
    height: u32,
    bits: u8,
    packed: &'a mut Vec<u8>,
) -> &'a [u8] {
    if bits == 8 {
        return indices;
    }
    let per_byte = (8 / bits) as usize;
    let row_bytes = (width as usize).div_ceil(per_byte);
    let total = row_bytes * height as usize;
    packed.clear();
    packed.resize(total, 0);
    for y in 0..height as usize {
        let row = &indices[y * width as usize..(y + 1) * width as usize];
        let dst = &mut packed[y * row_bytes..(y + 1) * row_bytes];
        for (x, &i) in row.iter().enumerate() {
            let shift = 8 - bits as usize * (x % per_byte + 1);
            dst[x / per_byte] |= i << shift;
        }
    }
    &packed[..total]
}

/// Lossless PNG encoding. Opaque regions with at most 256 colours become
/// palette images with the smallest bit depth; regions with transparency keep
/// their alpha channel.
pub fn encode_png(region: &Region) -> Result<Vec<u8>, png::EncodingError> {
    encode_png_with(region, PNG_COMPRESSION)
}

/// [`encode_png`] with a given DEFLATE setting.
pub fn encode_png_with(
    region: &Region,
    compression: png::DeflateCompression,
) -> Result<Vec<u8>, png::EncodingError> {
    let mut scratch = EncodeScratch::default();
    if !super::is_opaque(region.rgba) {
        return encode_png_rgba_with(region, compression, &mut scratch.out);
    }
    if palettize_into(region, &mut scratch.palette, &mut scratch.indices) {
        encode_png_indexed_with(
            region.width,
            region.height,
            &scratch.palette,
            &scratch.indices,
            compression,
            &mut scratch.packed,
            &mut scratch.out,
        )
    } else {
        encode_png_rgb_with(region, compression, &mut scratch.rgb, &mut scratch.out)
    }
}

pub(super) fn encode_png_rgba(
    region: &Region,
    out: &mut Vec<u8>,
) -> Result<Vec<u8>, png::EncodingError> {
    encode_png_rgba_with(region, PNG_COMPRESSION, out)
}

pub(super) fn encode_png_indexed(
    width: u32,
    height: u32,
    palette: &[u8],
    indices: &[u8],
    packed: &mut Vec<u8>,
    out: &mut Vec<u8>,
) -> Result<Vec<u8>, png::EncodingError> {
    encode_png_indexed_with(
        width,
        height,
        palette,
        indices,
        PNG_COMPRESSION,
        packed,
        out,
    )
}

pub(super) fn encode_png_rgb(
    region: &Region,
    rgb: &mut Vec<u8>,
    out: &mut Vec<u8>,
) -> Result<Vec<u8>, png::EncodingError> {
    encode_png_rgb_with(region, PNG_COMPRESSION, rgb, out)
}

fn png_encoder<'a>(
    out: &'a mut Vec<u8>,
    width: u32,
    height: u32,
    compression: png::DeflateCompression,
) -> png::Encoder<'a, &'a mut Vec<u8>> {
    let mut encoder = png::Encoder::new(out, width, height);
    encoder.set_deflate_compression(compression);
    encoder
}

fn encode_png_rgba_with(
    region: &Region,
    compression: png::DeflateCompression,
    out: &mut Vec<u8>,
) -> Result<Vec<u8>, png::EncodingError> {
    out.clear();
    let mut encoder = png_encoder(out, region.width, region.height, compression);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_filter(png::Filter::Adaptive);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(region.rgba)?;
    writer.finish()?;
    Ok(out.to_vec())
}

fn encode_png_indexed_with(
    width: u32,
    height: u32,
    palette: &[u8],
    indices: &[u8],
    compression: png::DeflateCompression,
    packed: &mut Vec<u8>,
    out: &mut Vec<u8>,
) -> Result<Vec<u8>, png::EncodingError> {
    let colors = palette.len() / 3;
    let bits: u8 = match colors {
        0..=2 => 1,
        3..=4 => 2,
        5..=16 => 4,
        _ => 8,
    };
    out.clear();
    let mut encoder = png_encoder(out, width, height, compression);
    encoder.set_color(png::ColorType::Indexed);
    encoder.set_depth(match bits {
        1 => png::BitDepth::One,
        2 => png::BitDepth::Two,
        4 => png::BitDepth::Four,
        _ => png::BitDepth::Eight,
    });
    encoder.set_palette(palette);
    // Filtering rarely helps palette data and costs time.
    encoder.set_filter(png::Filter::NoFilter);
    let mut writer = encoder.write_header()?;
    let data = pack_indices_into(indices, width, height, bits, packed);
    writer.write_image_data(data)?;
    writer.finish()?;
    Ok(out.to_vec())
}

fn encode_png_rgb_with(
    region: &Region,
    compression: png::DeflateCompression,
    rgb: &mut Vec<u8>,
    out: &mut Vec<u8>,
) -> Result<Vec<u8>, png::EncodingError> {
    out.clear();
    let mut encoder = png_encoder(out, region.width, region.height, compression);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_filter(png::Filter::Adaptive);
    let mut writer = encoder.write_header()?;
    let data = rgb_of_into(region, rgb);
    writer.write_image_data(data)?;
    writer.finish()?;
    Ok(out.to_vec())
}

fn rgb_of_into<'a>(region: &Region, rgb: &'a mut Vec<u8>) -> &'a [u8] {
    let n = region.width as usize * region.height as usize * 3;
    if rgb.len() < n {
        rgb.resize(n, 0);
    }
    let out = &mut rgb[..n];
    for (src, dst) in region
        .rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(out.as_chunks_mut::<3>().0)
    {
        *dst = [src[0], src[1], src[2]];
    }
    out
}

/// Zstandard level of zstd images. On recorded sessions level 3 takes 4 to
/// 11% fewer bytes than level 1 for 5% more time, and level 5 another 2 to
/// 3% for up to twice the time (docs/architecture.md, section 2.7).
const ZSTD_LEVEL: i32 = 3;

/// An RGB region is sent as a zstd image when at least this share of its
/// pixels repeats the pixel to the left, which tells screen content from
/// photographs: 94% and more in the windows and pages of recorded sessions,
/// 3 to 15% in photographs. Zstandard has no row filter, so a photograph
/// takes a quarter to three quarters more bytes than as PNG, while a window
/// takes about 40% fewer.
const FLAT_SHARE: (usize, usize) = (3, 4);

/// [`is_flat`] looks at one row in this many.
const FLAT_ROW_STEP: usize = 4;

/// Whether an RGB region looks like screen content rather than a
/// photograph.
pub(super) fn is_flat(region: &Region) -> bool {
    let row = region.width as usize * 4;
    let (mut same, mut pairs) = (0usize, 0usize);
    for line in region.rgba.chunks_exact(row).step_by(FLAT_ROW_STEP) {
        let pixels = line.as_chunks::<4>().0;
        same += pixels.windows(2).filter(|p| p[0] == p[1]).count();
        pairs += pixels.len() - 1;
    }
    same * FLAT_SHARE.1 >= pairs * FLAT_SHARE.0
}

/// Encoder of zstd images (`molcajete_protocol::zimage`). A session keeps
/// one, so that the compression context is reused for every image.
pub struct ZstdEncoder {
    context: zstd::bulk::Compressor<'static>,
    scratch: EncodeScratch,
}

impl ZstdEncoder {
    pub fn new() -> std::io::Result<Self> {
        Ok(Self {
            context: zstd::bulk::Compressor::new(ZSTD_LEVEL)?,
            scratch: EncodeScratch::default(),
        })
    }

    /// Encodes an opaque region, or returns `None` where PNG is the better
    /// choice: for a photograph ([`FLAT_SHARE`]) and for a size the format
    /// cannot carry. A region of up to 256 colours is always encoded.
    #[cfg(test)]
    pub fn encode(&mut self, region: &Region) -> Option<Vec<u8>> {
        if !zimage::fits(region.width, region.height) {
            return None;
        }
        let encoded =
            if palettize_into(region, &mut self.scratch.palette, &mut self.scratch.indices) {
                encode_indexed_with_compressor(
                    &mut self.context,
                    region.width,
                    region.height,
                    &self.scratch.palette,
                    &self.scratch.indices,
                    &mut self.scratch.packed,
                    &mut self.scratch.out,
                )
            } else if is_flat(region) {
                encode_rgb_with_compressor(
                    &mut self.context,
                    region,
                    &mut self.scratch.rgb,
                    &mut self.scratch.out,
                )
            } else {
                None
            };
        self.scratch.shrink_if_oversized();
        encoded
    }

    /// Encodes an opaque RGBA region as a `zimage` frame (indexed when at most
    /// 256 colours, raw RGB otherwise), regardless of photographic flatness.
    pub(crate) fn encode_opaque_rgba(&mut self, region: &Region) -> Option<Vec<u8>> {
        if !zimage::fits(region.width, region.height) {
            return None;
        }
        let encoded =
            if palettize_into(region, &mut self.scratch.palette, &mut self.scratch.indices) {
                encode_indexed_with_compressor(
                    &mut self.context,
                    region.width,
                    region.height,
                    &self.scratch.palette,
                    &self.scratch.indices,
                    &mut self.scratch.packed,
                    &mut self.scratch.out,
                )
            } else {
                encode_rgb_with_compressor(
                    &mut self.context,
                    region,
                    &mut self.scratch.rgb,
                    &mut self.scratch.out,
                )
            };
        self.scratch.shrink_if_oversized();
        encoded
    }

    pub(super) fn encode_indexed_with(
        &mut self,
        width: u32,
        height: u32,
        palette: &[u8],
        indices: &[u8],
        packed: &mut Vec<u8>,
        out: &mut Vec<u8>,
    ) -> Option<Vec<u8>> {
        encode_indexed_with_compressor(
            &mut self.context,
            width,
            height,
            palette,
            indices,
            packed,
            out,
        )
    }

    pub(super) fn encode_rgb_with(
        &mut self,
        region: &Region,
        rgb: &mut Vec<u8>,
        out: &mut Vec<u8>,
    ) -> Option<Vec<u8>> {
        encode_rgb_with_compressor(&mut self.context, region, rgb, out)
    }
}

fn encode_indexed_with_compressor(
    context: &mut zstd::bulk::Compressor<'static>,
    width: u32,
    height: u32,
    palette: &[u8],
    indices: &[u8],
    packed: &mut Vec<u8>,
    zstd_buf: &mut Vec<u8>,
) -> Option<Vec<u8>> {
    if !zimage::fits(width, height) {
        return None;
    }
    let bits = zimage::index_bits(palette.len() / 3);
    let raw = pack_indices_into(indices, width, height, bits, packed);
    compress_with_scratch(context, zstd_buf, width, height, Some(palette), raw)
}

fn encode_rgb_with_compressor(
    context: &mut zstd::bulk::Compressor<'static>,
    region: &Region,
    rgb: &mut Vec<u8>,
    zstd_buf: &mut Vec<u8>,
) -> Option<Vec<u8>> {
    if !zimage::fits(region.width, region.height) {
        return None;
    }
    let raw = rgb_of_into(region, rgb);
    compress_with_scratch(context, zstd_buf, region.width, region.height, None, raw)
}

fn compress_with_scratch(
    context: &mut zstd::bulk::Compressor<'static>,
    zstd_buf: &mut Vec<u8>,
    width: u32,
    height: u32,
    palette: Option<&[u8]>,
    raw: &[u8],
) -> Option<Vec<u8>> {
    let bound = zstd::zstd_safe::compress_bound(raw.len());
    if zstd_buf.len() < bound {
        zstd_buf.resize(bound, 0);
    }
    let written = context
        .compress_to_buffer(raw, &mut zstd_buf[..bound])
        .ok()?;
    let header_cap = 16 + palette.map_or(0, <[u8]>::len);
    let mut out = Vec::with_capacity(header_cap + written);
    zimage::write_header(&mut out, width, height, palette);
    out.extend_from_slice(&zstd_buf[..written]);
    Some(out)
}

/// Lossy JPEG encoding (opaque regions only).
#[cfg(test)]
pub fn encode_jpeg(region: &Region, quality: u8) -> Result<Vec<u8>, jpeg_encoder::EncodingError> {
    let mut out = Vec::new();
    encode_jpeg_into(region, quality, &mut out)
}

pub(super) fn encode_jpeg_into(
    region: &Region,
    quality: u8,
    out: &mut Vec<u8>,
) -> Result<Vec<u8>, jpeg_encoder::EncodingError> {
    out.clear();
    let encoder = jpeg_encoder::Encoder::new(&mut *out, quality);
    encoder.encode(
        region.rgba,
        region.width as u16,
        region.height as u16,
        jpeg_encoder::ColorType::Rgba,
    )?;
    Ok(out.to_vec())
}

/// Rough measure of how "photographic" a region is: the number of distinct
/// colours among sampled pixels.
pub fn color_complexity(region: &Region) -> usize {
    let mut seen = std::collections::HashSet::with_capacity(512);
    let pixels = region.rgba.len() / 4;
    let step = (pixels / 2048).max(1);
    for i in (0..pixels).step_by(step) {
        let p = &region.rgba[i * 4..i * 4 + 3];
        seen.insert([p[0], p[1], p[2]]);
        if seen.len() > 512 {
            break;
        }
    }
    seen.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(png_bytes: &[u8]) -> (u32, u32, Vec<u8>) {
        let mut decoder = png::Decoder::new(std::io::Cursor::new(png_bytes));
        decoder.set_transformations(png::Transformations::EXPAND);
        let mut reader = decoder.read_info().unwrap();
        let mut buf = vec![0; reader.output_buffer_size().unwrap()];
        let info = reader.next_frame(&mut buf).unwrap();
        buf.truncate(info.buffer_size());
        // Normalize to RGB.
        let rgb = match info.color_type {
            png::ColorType::Rgb => buf,
            png::ColorType::Rgba => buf
                .chunks_exact(4)
                .flat_map(|p| [p[0], p[1], p[2]])
                .collect(),
            other => panic!("unexpected {other:?}"),
        };
        (info.width, info.height, rgb)
    }

    fn rgb_of(rgba: &[u8]) -> Vec<u8> {
        rgba.chunks_exact(4)
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect()
    }

    #[test]
    fn solid_detection() {
        let px = [7u8, 8, 9, 255].repeat(6);
        assert_eq!(
            solid_color(&Region {
                width: 3,
                height: 2,
                rgba: &px
            }),
            Some([7, 8, 9, 255])
        );
        let mut px2 = px.clone();
        px2[4] = 0;
        assert_eq!(
            solid_color(&Region {
                width: 3,
                height: 2,
                rgba: &px2
            }),
            None
        );
    }

    #[test]
    fn palette_png_round_trips_at_every_depth() {
        for colors in [2usize, 3, 9, 200] {
            let (w, h) = (13u32, 5u32);
            let rgba: Vec<u8> = (0..w * h)
                .flat_map(|i| {
                    let c = (i as usize % colors) as u8;
                    [c, c.wrapping_mul(3), 255 - c, 255]
                })
                .collect();
            let bytes = encode_png(&Region {
                width: w,
                height: h,
                rgba: &rgba,
            })
            .unwrap();
            let (dw, dh, rgb) = decode(&bytes);
            assert_eq!((dw, dh), (w, h));
            assert_eq!(rgb, rgb_of(&rgba), "colors = {colors}");
        }
    }

    #[test]
    fn truecolor_png_round_trips() {
        let (w, h) = (40u32, 20u32);
        let rgba: Vec<u8> = (0..w * h)
            .flat_map(|i| {
                [
                    (i % 251) as u8,
                    (i * 7 % 253) as u8,
                    (i * 13 % 255) as u8,
                    255,
                ]
            })
            .collect();
        let bytes = encode_png(&Region {
            width: w,
            height: h,
            rgba: &rgba,
        })
        .unwrap();
        let (_, _, rgb) = decode(&bytes);
        assert_eq!(rgb, rgb_of(&rgba));
    }

    fn region(width: u32, height: u32, rgba: &[u8]) -> Region<'_> {
        Region {
            width,
            height,
            rgba,
        }
    }

    /// `colors` colours in runs of `run` pixels.
    fn runs(width: u32, height: u32, colors: u32, run: u32) -> Vec<u8> {
        let mut state = 0x9E37_79B9u32;
        let mut color = [0u8; 4];
        let mut rgba = Vec::with_capacity((width * height * 4) as usize);
        for i in 0..width * height {
            if i % run == 0 {
                state ^= state << 13;
                state ^= state >> 17;
                state ^= state << 5;
                let c = state % colors;
                color = [c as u8, (c >> 8) as u8, (c >> 16) as u8, 255];
            }
            rgba.extend_from_slice(&color);
        }
        rgba
    }

    #[test]
    fn zstd_images_round_trip() {
        let mut encoder = ZstdEncoder::new().unwrap();
        let mut decoder = zimage::Decoder::default();
        let mut decoded = Vec::new();
        let shapes = [
            (1, 1),
            (1, 300),
            (300, 1),
            (5, 3),
            (17, 9),
            (640, 480),
            // More than the 2 MiB window of the compression level, as
            // indices and as RGB.
            (2400, 1300),
        ];
        for (w, h) in shapes {
            // 1, 2, 4 and 8 bits per index, then RGB.
            for colors in [1, 2, 4, 16, 200, 1 << 24] {
                for run in [1, 9] {
                    let rgba = runs(w, h, colors, run);
                    let rgb = palettize(&region(w, h, &rgba)).is_none();
                    let encoded = encoder.encode(&region(w, h, &rgba));
                    // Only RGB in which every pixel differs is left to PNG.
                    assert_eq!(
                        encoded.is_none(),
                        rgb && run == 1 && w > 1,
                        "{w}x{h} {colors}"
                    );
                    let Some(encoded) = encoded else { continue };
                    assert_eq!(encoded[0] == 1, rgb, "{w}x{h} {colors}: kind");
                    assert_eq!(decoder.decode(&encoded, &mut decoded), Ok((w, h)));
                    assert!(decoded == rgba, "{w}x{h}, {colors} colours, runs of {run}");
                }
            }
        }
    }

    #[test]
    fn large_zstd_images_span_records() {
        // Text-like noise does not compress below a record (64 KiB).
        let rgba = runs(800, 600, 200, 1);
        let encoded = ZstdEncoder::new().unwrap().encode(&region(800, 600, &rgba));
        let encoded = encoded.expect("indexed");
        assert!(encoded.len() > 64 * 1024, "{} bytes", encoded.len());
        let mut decoded = Vec::new();
        let size = zimage::Decoder::default().decode(&encoded, &mut decoded);
        assert_eq!(size, Ok((800, 600)));
        assert!(decoded == rgba);
    }

    #[test]
    fn sizes_the_format_cannot_carry_are_left_to_png() {
        let mut encoder = ZstdEncoder::new().unwrap();
        // Wider than 16 bits.
        let rgba = [1u8, 2, 3, 255].repeat(70_000);
        assert!(encoder.encode(&region(70_000, 1, &rgba)).is_none());
        assert!(encoder.encode(&region(1, 70_000, &rgba)).is_none());
        assert!(encoder.encode(&region(35_000, 2, &rgba)).is_some());
    }

    #[test]
    fn screen_content_is_told_from_photographs() {
        // Runs of 8 pixels: 7 of 8 pixels repeat their neighbour.
        assert!(is_flat(&region(256, 64, &runs(256, 64, 1 << 24, 8))));
        // Runs of 2: half of them do, which is below three quarters.
        assert!(!is_flat(&region(256, 64, &runs(256, 64, 1 << 24, 2))));
        assert!(!is_flat(&region(256, 64, &runs(256, 64, 1 << 24, 1))));
    }

    #[test]
    fn jpeg_produces_data() {
        let rgba = [200u8, 100, 50, 255].repeat(64 * 64);
        let bytes = encode_jpeg(
            &Region {
                width: 64,
                height: 64,
                rgba: &rgba,
            },
            80,
        )
        .unwrap();
        assert_eq!(&bytes[..2], &[0xFF, 0xD8]);
    }

    #[test]
    fn palettize_and_rgb_of_reuse_buffers() {
        let mut palette = Vec::new();
        let mut indices = Vec::new();
        let first = runs(320, 240, 32, 4);
        assert!(palettize_into(
            &region(320, 240, &first),
            &mut palette,
            &mut indices
        ));
        let p_ptr = palette.as_ptr();
        let i_ptr = indices.as_ptr();
        let i_cap = indices.capacity();
        let second = runs(160, 120, 16, 2);
        assert!(palettize_into(
            &region(160, 120, &second),
            &mut palette,
            &mut indices
        ));
        assert_eq!(palette.as_ptr(), p_ptr);
        assert_eq!(indices.as_ptr(), i_ptr);
        assert_eq!(indices.capacity(), i_cap);
        assert_eq!(indices.len(), 160 * 120);

        let mut rgb = Vec::new();
        let r1 = runs(128, 64, 1 << 24, 1);
        let slice1_ptr = rgb_of_into(&region(128, 64, &r1), &mut rgb).as_ptr();
        let rgb_cap = rgb.capacity();
        let r2 = runs(64, 32, 1 << 24, 1);
        let slice2 = rgb_of_into(&region(64, 32, &r2), &mut rgb);
        assert_eq!(slice2.as_ptr(), slice1_ptr);
        assert_eq!(slice2, rgb_of(&r2));
        assert_eq!(rgb.capacity(), rgb_cap);

        let mut packed = Vec::new();
        let indices: Vec<u8> = (0..64 * 32).map(|i| (i % 200) as u8).collect();
        let out8 = pack_indices_into(&indices, 64, 32, 8, &mut packed);
        assert_eq!(out8.as_ptr(), indices.as_ptr());
        assert_eq!(packed.capacity(), 0);

        let indices4: Vec<u8> = (0..64 * 32).map(|i| (i % 16) as u8).collect();
        let out4_ptr = pack_indices_into(&indices4, 64, 32, 4, &mut packed).as_ptr();
        let cap = packed.capacity();
        let indices1 = vec![1u8; 32 * 16];
        let out1 = pack_indices_into(&indices1, 32, 16, 1, &mut packed);
        assert_eq!(out1.as_ptr(), out4_ptr);
        assert_eq!(out1.len(), (32 / 8) * 16);
        assert_eq!(packed.capacity(), cap);
    }

    #[test]
    fn zstd_opaque_reuses_scratch_and_returns_tight_vec() {
        let mut encoder = ZstdEncoder::new().unwrap();
        let rgba1 = runs(640, 480, 1 << 24, 8);
        let out1 = encoder
            .encode_opaque_rgba(&region(640, 480, &rgba1))
            .unwrap();
        assert!(
            out1.capacity() <= out1.len() + 64,
            "returned capacity {} should match compressed len {}",
            out1.capacity(),
            out1.len()
        );
        let scratch_ptr = encoder.scratch.out.as_ptr();
        let scratch_cap = encoder.scratch.out.capacity();
        let rgba2 = runs(320, 240, 1 << 24, 4);
        let out2 = encoder
            .encode_opaque_rgba(&region(320, 240, &rgba2))
            .unwrap();
        assert_eq!(encoder.scratch.out.as_ptr(), scratch_ptr);
        assert_eq!(encoder.scratch.out.capacity(), scratch_cap);
        let mut decoder = zimage::Decoder::default();
        let mut decoded = Vec::new();
        assert_eq!(decoder.decode(&out2, &mut decoded), Ok((320, 240)));
        assert!(decoded == rgba2);
    }
}
