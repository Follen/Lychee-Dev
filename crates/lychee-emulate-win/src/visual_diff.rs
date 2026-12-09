//! Compare pixels only after establishing that both captures describe the same scene.
use crate::scene::RenderFingerprint;
use image::{Rgba, RgbaImage};
use std::{fmt, path::Path};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RegionKind {
    Flat,
    GeometryEdge,
    TextEdge,
    OutsideScissor,
}
#[derive(Debug, Clone)]
pub struct Region {
    pub rect: [u32; 4],
    pub kind: RegionKind,
}
#[derive(Debug)]
pub struct RegionDiff {
    pub kind: RegionKind,
    pub compared: u64,
    pub different: u64,
}
impl RegionDiff {
    pub fn mismatch_rate(&self) -> f64 {
        if self.compared == 0 {
            0.
        } else {
            self.different as f64 / self.compared as f64
        }
    }
}
pub enum Comparison {
    Incomparable,
    Comparable {
        regions: Vec<RegionDiff>,
        heatmap: RgbaImage,
    },
}
#[derive(Debug)]
pub struct InvalidRegion;
impl fmt::Display for InvalidRegion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("invalid comparison rectangle")
    }
}
impl std::error::Error for InvalidRegion {}
fn delta(left: Rgba<u8>, right: Rgba<u8>) -> u8 {
    left.0
        .into_iter()
        .zip(right.0)
        .map(|(a, b)| a.abs_diff(b))
        .max()
        .unwrap_or(0)
}

fn masked(x: u32, y: u32, rects: &[[u32; 4]]) -> bool {
    rects
        .iter()
        .any(|&[l, t, r, b]| (l..r).contains(&x) && (t..b).contains(&y))
}

// Use the union of edges in both captures, so a missing or newly drawn glyph counts.
fn at_edge(a: &RgbaImage, b: &RgbaImage, x: u32, y: u32, mask: &[[u32; 4]]) -> bool {
    let neighbors = [
        (x.wrapping_sub(1), y),
        (x + 1, y),
        (x, y.wrapping_sub(1)),
        (x, y + 1),
    ];
    neighbors.into_iter().any(|(nx, ny)| {
        nx < a.width()
            && ny < a.height()
            && !masked(nx, ny, mask)
            && (delta(*a.get_pixel(x, y), *a.get_pixel(nx, ny)) > 2
                || delta(*b.get_pixel(x, y), *b.get_pixel(nx, ny)) > 2)
    })
}

pub fn compare(
    a: (&RenderFingerprint, &RgbaImage),
    b: (&RenderFingerprint, &RgbaImage),
    regions: &[Region],
    dynamic: &[[u32; 4]],
) -> Result<Comparison, InvalidRegion> {
    if a.0 != b.0
        || a.1.dimensions() != b.1.dimensions()
        || a.0.viewport != [a.1.width(), a.1.height()]
    {
        return Ok(Comparison::Incomparable);
    }
    let (w, h) = a.1.dimensions();
    if regions
        .iter()
        .map(|r| &r.rect)
        .chain(dynamic)
        .any(|&[l, t, r, b]| l > r || t > b || r > w || b > h)
    {
        return Err(InvalidRegion);
    }
    let mut heatmap = RgbaImage::from_pixel(w, h, Rgba([0, 0, 0, 255]));
    let mut stats = Vec::new();
    for region in regions {
        let [l, t, r, bottom] = region.rect;
        let mut stat = RegionDiff {
            kind: region.kind,
            compared: 0,
            different: 0,
        };
        for y in t..bottom {
            for x in l..r {
                if masked(x, y, dynamic)
                    || (matches!(region.kind, RegionKind::GeometryEdge | RegionKind::TextEdge)
                        && !at_edge(a.1, b.1, x, y, dynamic))
                {
                    continue;
                }
                let left = a.1.get_pixel(x, y);
                let right = b.1.get_pixel(x, y);
                let delta = delta(*left, *right);
                stat.compared += 1;
                let tolerance = match region.kind {
                    RegionKind::OutsideScissor => 0,
                    _ => 2,
                };
                if delta > tolerance {
                    stat.different += 1;
                    heatmap.put_pixel(x, y, Rgba([255, 255 - delta, 0, 255]));
                }
            }
        }
        stats.push(stat);
    }
    Ok(Comparison::Comparable {
        regions: stats,
        heatmap,
    })
}
impl Comparison {
    pub fn save_heatmap(&self, path: &Path) -> image::ImageResult<()> {
        match self {
            Self::Comparable { heatmap, .. } => {
                heatmap.save_with_format(path, image::ImageFormat::Png)
            }
            Self::Incomparable => Err(image::ImageError::IoError(std::io::Error::other(
                "incomparable fingerprints",
            ))),
        }
    }
}
