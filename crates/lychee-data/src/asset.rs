//! BLP2 image export and bounded VP9-in-AVI frame extraction.

use crate::binary::{array, product, range, u32};
use crate::{Error, Result};
use bytes::Bytes;
use image::{ExtendedColorType, ImageEncoder};
use rayon::prelude::*;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use std::{
    io::Write,
    path::{Path, PathBuf},
};

/// Select all channels or extract a single channel as opaque grayscale.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum Channel {
    #[default]
    Rgba,
    Red,
    Green,
    Blue,
    Alpha,
}

/// Texture mip selection and maximum number of decoded pixels.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct TextureOptions {
    pub mipmap: u8,
    pub channel: Channel,
    pub max_pixels: usize,
}

impl Default for TextureOptions {
    fn default() -> Self {
        Self {
            mipmap: 0,
            channel: Channel::Rgba,
            max_pixels: 16 << 20,
        }
    }
}

/// Straight-alpha, row-major RGBA8 texture pixels.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct Texture {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// File format to write for a decoded texture.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    Png,
    Webp,
    Rgba,
}

/// Pixel encoding identified by the BLP2 encoding and alpha fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blp2Encoding {
    Palette,
    Bgra,
    Dxt1,
    Dxt3,
    Dxt5,
}

/// Dimensions and number of populated entries in the on-disk mip directory.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blp2Header {
    pub width: u32,
    pub height: u32,
    pub encoding: Blp2Encoding,
    /// Known from the directory, or from a base-only 20-byte prefix.
    /// A mipmapped prefix alone does not specify how many levels were stored.
    pub mip_count: Option<u8>,
}

/// Inspect the fixed header and directory without reading any pixel data.
pub fn inspect_blp2_header(raw: &[u8]) -> Result<Blp2Header> {
    if !raw.starts_with(b"BLP2") || raw.len() < 20 {
        return Err(Error::Invalid("BLP2 header"));
    }
    if u32(raw, 4)? != 1 {
        return Err(Error::Unsupported("BLP2 type"));
    }
    let encoding = match (raw[8], raw[9], raw[10]) {
        (1, 0 | 1 | 4 | 8, _) => Blp2Encoding::Palette,
        (2, 0 | 1, 0) => Blp2Encoding::Dxt1,
        (2, 0 | 4 | 8, 1) => Blp2Encoding::Dxt3,
        (2, 8, 7) => Blp2Encoding::Dxt5,
        (3, 0 | 8, _) => Blp2Encoding::Bgra,
        _ => return Err(Error::Unsupported("BLP2 storage")),
    };
    let width = u32(raw, 12)?;
    let height = u32(raw, 16)?;
    if width == 0 || height == 0 {
        return Err(Error::Invalid("BLP2 dimensions or mipmap"));
    }
    let mip_count = raw
        .get(84..148)
        .map(|sizes| {
            sizes
                .as_chunks::<4>()
                .0
                .iter()
                .take(mip_directory_slots(raw, width, height))
                .filter(|size| **size != [0; 4])
                .count() as u8
        })
        .or_else(|| (raw[11] == 0).then_some(1));
    Ok(Blp2Header {
        width,
        height,
        encoding,
        mip_count,
    })
}

// Some addon textures list the same base image for the entire logical mip
// chain. Upload the one stored level; partial overlaps still go through validation.
fn mip_directory_slots(raw: &[u8], width: u32, height: u32) -> usize {
    let levels = width.max(height).ilog2() as usize + 1;
    if !(2..=16).contains(&levels) || raw[11] == 0 {
        return 16;
    }
    let repeated = [20, 84].into_iter().all(|start| {
        let slots = raw[start..start + 64].as_chunks::<4>().0;
        slots[0] != [0; 4]
            && slots[1..levels].iter().all(|slot| slot == &slots[0])
            && slots[levels..].iter().all(|slot| *slot == [0; 4])
    });
    if repeated { 1 } else { 16 }
}

fn mip_spans(raw: &[u8], info: &Blp2Header) -> Result<[std::ops::Range<usize>; 16]> {
    let header = if info.encoding == Blp2Encoding::Palette {
        1172
    } else {
        148
    };
    if raw.len() < header {
        return Err(Error::Invalid("BLP2 header"));
    }
    let mut spans = [const { 0..0 }; 16];
    for i in 0..mip_directory_slots(raw, info.width, info.height) {
        let start = u32(raw, 20 + i * 4)? as usize;
        let size = u32(raw, 84 + i * 4)? as usize;
        if size == 0 && (start == 0 || start == raw.len()) {
            continue;
        }
        let span = range(start, size, raw.len())?;
        if start < header
            || size == 0
            || spans[..i]
                .iter()
                .any(|other| !other.is_empty() && span.start < other.end && other.start < span.end)
        {
            return Err(Error::Invalid("BLP2 mip extent"));
        }
        spans[i] = span;
    }
    Ok(spans)
}

/// Texture format of the byte slices returned for GPU upload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Blp2GpuFormat {
    Bc1Srgb,
    Bc2Srgb,
    Bc3Srgb,
    Rgba8,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blp2GpuMip {
    pub width: u32,
    pub height: u32,
    pub bytes: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blp2GpuPayload {
    pub format: Blp2GpuFormat,
    pub width: u32,
    pub height: u32,
    pub mips: Vec<Blp2GpuMip>,
}

/// Retain the contiguous, GPU-representable BC levels up to the first 1×1 mip.
/// Paletted and BGRA images use decoded RGBA pixels for the base level.
pub fn extract_blp2_gpu_payload(raw: &[u8]) -> Result<Blp2GpuPayload> {
    let header = inspect_blp2_header(raw)?;
    let (format, block_bytes) = match header.encoding {
        Blp2Encoding::Dxt1 => (Blp2GpuFormat::Bc1Srgb, 8),
        Blp2Encoding::Dxt3 => (Blp2GpuFormat::Bc2Srgb, 16),
        Blp2Encoding::Dxt5 => (Blp2GpuFormat::Bc3Srgb, 16),
        Blp2Encoding::Bgra | Blp2Encoding::Palette => {
            let Texture {
                width,
                height,
                rgba,
            } = decode_blp2(raw, &TextureOptions::default())?;
            return Ok(Blp2GpuPayload {
                format: Blp2GpuFormat::Rgba8,
                width,
                height,
                mips: vec![Blp2GpuMip {
                    width,
                    height,
                    bytes: rgba,
                }],
            });
        }
    };
    let spans = mip_spans(raw, &header)?;
    if spans[0].is_empty() {
        return Err(Error::Invalid("BLP2 base mip"));
    }
    let mut mips = Vec::with_capacity(usize::from(header.mip_count.unwrap_or(1)));
    let max_level = header.width.max(header.height).ilog2() as usize;
    let mut full_blocks = true;
    for (level, span) in spans
        .into_iter()
        .enumerate()
        .filter(|(_, span)| !span.is_empty())
    {
        let width = (header.width >> level).max(1);
        let height = (header.height >> level).max(1);
        let blocks = product(width.div_ceil(4) as usize, height.div_ceil(4) as usize)?;
        if span.len() != product(blocks, block_bytes)? {
            // Legacy rectangular BC textures can store sub-block tails by pixel area.
            // These bytes are valid in the file, but cannot form a GPU mip at this size.
            let tail_blocks = product(width as usize, height as usize)?.div_ceil(16);
            if level == 0
                || !width.is_power_of_two()
                || !height.is_power_of_two()
                || width.min(height) >= 4
                || span.len() != product(tail_blocks, block_bytes)?
            {
                return Err(Error::Invalid("BLP2 mip length"));
            }
            full_blocks = false;
        }
        // Some exporters append another block after 1×1. Validate the stored
        // extent above, but a GPU texture cannot contain this extra level.
        if !full_blocks || level > max_level {
            continue;
        }
        mips.push(Blp2GpuMip {
            width,
            height,
            bytes: raw[span].to_vec(),
        });
    }
    Ok(Blp2GpuPayload {
        format,
        width: header.width,
        height: header.height,
        mips,
    })
}

/// Decode a bounded mip from a BLP2 paletted, BGRA, or DXT texture.
pub fn decode_blp2(raw: &[u8], options: &TextureOptions) -> Result<Texture> {
    let header = inspect_blp2_header(raw)?;
    if options.mipmap >= 16 {
        return Err(Error::Invalid("BLP2 dimensions or mipmap"));
    }
    let storage = header.encoding;
    let alpha = raw[9];
    let spans = mip_spans(raw, &header)?;
    let width = (header.width >> options.mipmap).max(1);
    let height = (header.height >> options.mipmap).max(1);
    let pixels = product(width as usize, height as usize)?;
    if pixels > options.max_pixels.min(64 << 20) {
        return Err(Error::Limit("BLP2 pixels"));
    }
    let data = &raw[spans[usize::from(options.mipmap)].clone()];
    let blocks = product(width.div_ceil(4) as usize, height.div_ceil(4) as usize)?;
    let expected = match storage {
        Blp2Encoding::Palette => pixels + (pixels * usize::from(alpha)).div_ceil(8),
        Blp2Encoding::Bgra => pixels * 4,
        Blp2Encoding::Dxt1 => blocks * 8,
        Blp2Encoding::Dxt3 | Blp2Encoding::Dxt5 => blocks * 16,
    };
    if data.len() != expected {
        return Err(Error::Invalid("BLP2 mip length"));
    }
    let mut rgba = vec![0; pixels * 4];
    let select = |pixel: [u8; 4]| {
        let channel = match options.channel {
            Channel::Rgba => return pixel,
            Channel::Red => pixel[0],
            Channel::Green => pixel[1],
            Channel::Blue => pixel[2],
            Channel::Alpha => pixel[3],
        };
        [channel, channel, channel, 255]
    };
    match storage {
        Blp2Encoding::Palette => {
            let (indices, alpha_data) = data.split_at(pixels);
            for (i, (dst, &index)) in rgba
                .as_chunks_mut::<4>()
                .0
                .iter_mut()
                .zip(indices)
                .enumerate()
            {
                let palette = 148 + usize::from(index) * 4;
                let a = if alpha == 0 {
                    255
                } else {
                    let bit = i * usize::from(alpha);
                    let max = (1_u16 << alpha) - 1;
                    let value = u16::from(alpha_data[bit / 8] >> (bit % 8)) & max;
                    (value * 255 / max) as u8
                };
                *dst = select([raw[palette + 2], raw[palette + 1], raw[palette], a]);
            }
        }
        Blp2Encoding::Bgra => {
            let convert = |dst: &mut [u8], src: &[u8]| {
                for (dst, src) in dst
                    .as_chunks_mut::<4>()
                    .0
                    .iter_mut()
                    .zip(src.as_chunks::<4>().0)
                {
                    *dst = select([src[2], src[1], src[0], src[3]]);
                }
            };
            if pixels >= 256 << 10 {
                rgba.par_chunks_mut(64 << 10)
                    .zip(data.par_chunks(64 << 10))
                    .for_each(|(dst, src)| convert(dst, src));
            } else {
                convert(&mut rgba, data);
            }
        }
        _ => {
            let stride = if storage == Blp2Encoding::Dxt1 { 8 } else { 16 };
            let cols = width.div_ceil(4) as usize;
            let row_bytes = width as usize * 4;
            let band = |dst: &mut [u8], src: &[u8]| -> Result<()> {
                for (col, src) in src.chunks_exact(stride).enumerate() {
                    let block = dxt(src, storage, alpha)?;
                    for (row, pixels) in dst
                        .chunks_exact_mut(row_bytes)
                        .zip(block.as_chunks::<4>().0)
                    {
                        for (dst, &pixel) in row[col * 16..]
                            .as_chunks_mut::<4>()
                            .0
                            .iter_mut()
                            .zip(pixels)
                        {
                            *dst = select(pixel);
                        }
                    }
                }
                Ok(())
            };
            if pixels >= 256 << 10 {
                rgba.par_chunks_mut(row_bytes * 4)
                    .zip(data.par_chunks(cols * stride))
                    .try_for_each(|(dst, src)| band(dst, src))?;
            } else {
                for (dst, src) in rgba
                    .chunks_mut(row_bytes * 4)
                    .zip(data.chunks(cols * stride))
                {
                    band(dst, src)?;
                }
            }
        }
    }
    Ok(Texture {
        width,
        height,
        rgba,
    })
}

fn rgb565(color: u16) -> [u8; 4] {
    let r = (color >> 11) as u8;
    let g = ((color >> 5) & 63) as u8;
    let b = (color & 31) as u8;
    [
        (r << 3) | (r >> 2),
        (g << 2) | (g >> 4),
        (b << 3) | (b >> 2),
        255,
    ]
}

fn dxt(data: &[u8], storage: Blp2Encoding, alpha_depth: u8) -> Result<[[u8; 4]; 16]> {
    let color = &data[data.len() - 8..];
    let a = u16::from_le_bytes(array(color, 0)?);
    let b = u16::from_le_bytes(array(color, 2)?);
    let mut palette = [rgb565(a), rgb565(b), [0; 4], [0; 4]];
    let mix = |x: u8, y: u8, weight: u16, denominator: u16| {
        ((u16::from(x) * (denominator - weight) + u16::from(y) * weight) / denominator) as u8
    };
    let three_colors = storage == Blp2Encoding::Dxt1 && a <= b;
    let [first, second, third, fourth] = &mut palette;
    *third = std::array::from_fn(|i| mix(first[i], second[i], 1, if three_colors { 2 } else { 3 }));
    if !three_colors {
        *fourth = std::array::from_fn(|i| mix(first[i], second[i], 2, 3));
    } else if alpha_depth == 0 {
        fourth[3] = 255;
    }
    let indices = u32(color, 4)?;
    let mut result = std::array::from_fn(|i| palette[((indices >> (i * 2)) & 3) as usize]);
    if storage == Blp2Encoding::Dxt3 {
        for (i, pixel) in result.iter_mut().enumerate() {
            pixel[3] = ((data[i / 2] >> (4 * (i % 2))) & 15) * 17;
        }
    } else if storage == Blp2Encoding::Dxt5 {
        let mut alpha = [data[0], data[1], 0, 0, 0, 0, 0, 255];
        let n = if alpha[0] > alpha[1] { 7 } else { 5 };
        for i in 1..n {
            alpha[usize::from(i) + 1] = mix(alpha[0], alpha[1], i, n);
        }
        let indices = crate::binary::u64(data, 0)? >> 16;
        for (i, pixel) in result.iter_mut().enumerate() {
            pixel[3] = alpha[((indices >> (i * 3)) & 7) as usize];
        }
    }
    Ok(result)
}

/// Write a texture outside every supplied game root.
pub fn export_texture(
    texture: &Texture,
    format: ImageFormat,
    path: &Path,
    game_roots: &[PathBuf],
) -> Result<PathBuf> {
    let pixels = product(texture.width as usize, texture.height as usize)?;
    if pixels == 0 || product(pixels, 4)? != texture.rgba.len() || pixels > 64 << 20 {
        return Err(Error::Invalid("texture export dimensions"));
    }
    let path = lychee_core::safe_output_path(path, game_roots)?;
    lychee_core::replace_output(&path, |out| -> Result<()> {
        match format {
            ImageFormat::Png => image::codecs::png::PngEncoder::new(&mut *out).write_image(
                &texture.rgba,
                texture.width,
                texture.height,
                ExtendedColorType::Rgba8,
            )?,
            ImageFormat::Webp => image::codecs::webp::WebPEncoder::new_lossless(&mut *out)
                .write_image(
                    &texture.rgba,
                    texture.width,
                    texture.height,
                    ExtendedColorType::Rgba8,
                )?,
            ImageFormat::Rgba => out.write_all(&texture.rgba)?,
        }
        Ok(())
    })?;
    Ok(path)
}

/// Export unmodified bytes outside every supplied game root.
pub fn export_raw(bytes: &[u8], path: &Path, game_roots: &[PathBuf]) -> Result<PathBuf> {
    let path = lychee_core::safe_output_path(path, game_roots)?;
    lychee_core::replace_output(&path, |file| file.write_all(bytes))?;
    Ok(path)
}

/// Budgets for retained AVI payload bytes and video frames.
#[derive(Debug, Clone, Serialize, Deserialize, JsonSchema)]
#[serde(default)]
pub struct AviOptions {
    pub max_bytes: usize,
    pub max_frames: usize,
    pub allow_partial: bool,
}

impl Default for AviOptions {
    fn default() -> Self {
        Self {
            max_bytes: 512 << 20,
            max_frames: 100_000,
            allow_partial: false,
        }
    }
}

/// A compressed frame extent in the original AVI allocation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
pub struct AviFrame {
    pub chunk: String,
    pub offset: usize,
    pub size: usize,
    pub timestamp_us: u64,
}

/// VP9 video geometry, timing, and covered frames.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Avi {
    pub width: u32,
    pub height: u32,
    pub frame_duration_us: u32,
    pub frames: Vec<AviFrame>,
    pub retained_bytes: usize,
    pub truncated: Option<String>,
}

impl AviFrame {
    /// Return a zero-copy frame payload from its source container.
    pub fn payload(&self, source: &Bytes) -> Result<Bytes> {
        Ok(source.slice(range(self.offset, self.size, source.len())?))
    }
}

/// Parse AVI and AVIX chunks, retaining complete VP9 video-frame extents.
pub fn demux_avi(raw: Bytes, options: &AviOptions) -> Result<Avi> {
    let mut out = Avi {
        width: 0,
        height: 0,
        frame_duration_us: 33_333,
        frames: Vec::new(),
        retained_bytes: 0,
        truncated: None,
    };
    let mut state = AviState::default();
    let mut pos = 0;
    while pos < raw.len() {
        let head = &raw[range(pos, 12, raw.len())?];
        if !head.starts_with(b"RIFF") || &head[8..12] != if pos == 0 { b"AVI " } else { b"AVIX" } {
            return Err(Error::Invalid("AVI RIFF header"));
        }
        let extent = range(pos + 8, u32(head, 4)? as usize, raw.len())?;
        if extent.end < pos + 12 {
            return Err(Error::Invalid("AVI RIFF size"));
        }
        walk_avi(
            &raw,
            pos + 12..extent.end,
            &mut out,
            &mut state,
            options,
            false,
            0,
        )?;
        pos = extent.end.saturating_add(extent.len() & 1).min(raw.len());
    }
    if !state.movi {
        return Err(Error::Missing("AVI movi list".into()));
    }
    if state.video_track().is_none() {
        return Err(Error::Unsupported("AVI video codec"));
    }
    Ok(out)
}

#[derive(Default)]
struct AviState {
    movi: bool,
    tracks: u8,
    vp9: Option<u8>,
    standalone_vp9_format: bool,
    timebase: Option<AviTimebase>,
}

struct AviTimebase {
    start: u32,
    scale: u32,
    rate: u32,
}

impl AviTimebase {
    fn timestamp(&self, frame: usize) -> Result<u64> {
        let ticks = u128::from(self.start) + frame as u128;
        u64::try_from(ticks * u128::from(self.scale) * 1_000_000 / u128::from(self.rate))
            .map_err(|_| Error::Invalid("AVI frame timestamp"))
    }
}

impl AviState {
    fn video_track(&self) -> Option<u8> {
        self.vp9
            .or((self.tracks == 0 && self.standalone_vp9_format).then_some(0))
    }
}

fn read_avi_chunk(
    raw: &[u8],
    pos: &mut usize,
    end: usize,
) -> Result<([u8; 4], std::ops::Range<usize>)> {
    let header = &raw[range(*pos, 8, end)?];
    let id = array(header, 0)?;
    let span = range(*pos + 8, u32(header, 4)? as usize, end)?;
    *pos = span.end.saturating_add(span.len() & 1).min(end);
    Ok((id, span))
}

fn is_vp9(codec: &[u8; 4]) -> bool {
    codec.eq_ignore_ascii_case(b"VP90") || codec.eq_ignore_ascii_case(b"VP9 ")
}

fn set_video_size(out: &mut Avi, data: &[u8]) -> Result<()> {
    out.width = (u32(data, 4)? as i32).unsigned_abs();
    out.height = (u32(data, 8)? as i32).unsigned_abs();
    Ok(())
}

fn read_avi_track(
    raw: &[u8],
    span: std::ops::Range<usize>,
    out: &mut Avi,
    state: &mut AviState,
) -> Result<()> {
    let track = state.tracks;
    if track >= 100 {
        return Err(Error::Limit("AVI streams"));
    }
    state.tracks += 1;
    let mut pos = span.start;
    let (mut header, mut format) = (None, None);
    while pos < span.end {
        let (id, body) = read_avi_chunk(raw, &mut pos, span.end)?;
        match &id {
            b"strh" => header = Some(&raw[body]),
            b"strf" => format = Some(&raw[body]),
            _ => {}
        }
    }
    let Some(header) = header.filter(|header| header.starts_with(b"vids")) else {
        return Ok(());
    };
    let format = format.filter(|format| format.len() >= 40);
    let codec = if let Some(format) = format {
        array(format, 16)?
    } else {
        array(header, 4)?
    };
    if state.vp9.is_none() && is_vp9(&codec) {
        state.vp9 = Some(track);
        if let Some(format) = format {
            set_video_size(out, format)?;
        }
        let scale = u32(header, 20)?;
        let rate = u32(header, 24)?;
        if scale != 0 && rate != 0 {
            out.frame_duration_us = u32::try_from(u64::from(scale) * 1_000_000 / u64::from(rate))
                .map_err(|_| Error::Invalid("AVI frame duration"))?;
            state.timebase = Some(AviTimebase {
                start: u32(header, 28)?,
                scale,
                rate,
            });
        }
    }
    Ok(())
}

fn video_chunk(id: &[u8; 4], track: u8) -> bool {
    id[..2] == [b'0' + track / 10, b'0' + track % 10] && matches!(&id[2..], b"dc" | b"db")
}

fn walk_avi(
    raw: &[u8],
    extent: std::ops::Range<usize>,
    out: &mut Avi,
    state: &mut AviState,
    options: &AviOptions,
    video: bool,
    depth: u8,
) -> Result<()> {
    if depth > 16 {
        return Err(Error::Limit("AVI list depth"));
    }
    let mut pos = extent.start;
    while pos < extent.end {
        let (id, span) = read_avi_chunk(raw, &mut pos, extent.end)?;
        let id = &id;
        let data = &raw[span.clone()];
        if id == b"LIST" {
            let kind = array::<4>(data, 0)?;
            let movi = &kind == b"movi";
            state.movi |= movi;
            if !video && &kind == b"strl" {
                read_avi_track(raw, span.start + 4..span.end, out, state)?;
                continue;
            }
            walk_avi(
                raw,
                span.start + 4..span.end,
                out,
                state,
                options,
                video || movi,
                depth + 1,
            )?;
        } else if id == b"movi" {
            state.movi = true;
            walk_avi(raw, span.clone(), out, state, options, true, depth + 1)?;
        } else if id == b"avih" && !video {
            let duration = u32(data, 0)?;
            if duration > 0 && state.timebase.is_none() {
                out.frame_duration_us = duration;
            }
        } else if id == b"strf" && !video && data.len() >= 40 {
            let codec = array::<4>(data, 16)?;
            if !is_vp9(&codec) {
                return Err(Error::Unsupported("AVI video codec"));
            }
            set_video_size(out, data)?;
            state.standalone_vp9_format = true;
        } else if video
            && state
                .video_track()
                .is_some_and(|track| video_chunk(id, track))
            && out.truncated.is_none()
        {
            let bound = if out.frames.len() >= options.max_frames {
                Some("AVI frames")
            } else if data.len() > options.max_bytes - out.retained_bytes {
                Some("AVI bytes")
            } else {
                None
            };
            if let Some(bound) = bound {
                if !options.allow_partial {
                    return Err(Error::Limit(bound));
                }
                out.truncated = Some(bound.to_owned());
            } else {
                out.frames.push(AviFrame {
                    chunk: String::from_utf8_lossy(id).into_owned(),
                    offset: span.start,
                    size: data.len(),
                    timestamp_us: match &state.timebase {
                        Some(clock) => clock.timestamp(out.frames.len())?,
                        None => (out.frames.len() as u64)
                            .saturating_mul(u64::from(out.frame_duration_us)),
                    },
                });
                out.retained_bytes += data.len();
            }
        }
    }
    Ok(())
}
