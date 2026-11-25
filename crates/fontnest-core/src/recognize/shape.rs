//! Shape scoring for the two-stage font search.
use std::collections::BTreeMap;

use image::{imageops, GrayImage};

pub(super) fn resize(mask: &GrayImage, width: u32, height: u32) -> GrayImage {
    imageops::resize(mask, width, height, imageops::FilterType::Triangle)
}

pub(super) fn aspect(mask: &GrayImage) -> f32 {
    mask.width() as f32 / mask.height() as f32
}

pub(super) fn tight(mask: &GrayImage) -> Option<GrayImage> {
    let (mut left, mut top, mut right, mut bottom) = (mask.width(), mask.height(), 0, 0);
    for (x, y, pixel) in mask.enumerate_pixels() {
        if pixel[0] > 127 {
            left = left.min(x);
            top = top.min(y);
            right = right.max(x + 1);
            bottom = bottom.max(y + 1);
        }
    }
    (right > left && bottom > top)
        .then(|| imageops::crop_imm(mask, left, top, right - left, bottom - top).to_image())
}

fn projection_distance(a: &GrayImage, b: &GrayImage, binary: bool) -> f32 {
    let (w, h) = (a.width() as usize, a.height() as usize);
    let mut columns = vec![0.0f32; w];
    let mut rows = 0.0;
    for (arow, brow) in a.as_raw().chunks_exact(w).zip(b.as_raw().chunks_exact(w)) {
        let mut row = 0.0;
        for (x, (&av, &bv)) in arow.iter().zip(brow).enumerate() {
            let diff = if binary {
                (av > 127) as i32 - (bv > 127) as i32
            } else {
                av as i32 - bv as i32
            } as f32;
            row += diff;
            columns[x] += diff;
        }
        rows += row.abs();
    }
    let total = rows + columns.iter().map(|n| n.abs()).sum::<f32>();
    total / (2.0 * (w * h) as f32 * if binary { 1.0 } else { 255.0 })
}

pub(super) struct Reference {
    pub mask: GrayImage,
    coarse: GrayImage,
    pub target: GrayImage,
    edges: Vec<bool>,
    distances: Vec<f32>,
}

impl Reference {
    pub fn new(mask: GrayImage) -> Self {
        let coarse = resize(&mask, 256, 64);
        let width = (aspect(&mask) * 96.0).clamp(24.0, 960.0) as u32;
        let mut target = GrayImage::new(width + 36, 120);
        imageops::replace(&mut target, &resize(&mask, width, 96), 18, 12);
        let edges = edges(&target);
        let distances = distances(&edges, target.width() as usize);
        Self {
            mask,
            coarse,
            target,
            edges,
            distances,
        }
    }

    pub fn coarse_cost(&self, candidate: &GrayImage) -> f32 {
        let resized = resize(candidate, 256, 64);
        let (mut intersection, mut union, mut density) = (0u32, 0u32, 0i32);
        for (&a, &b) in self.coarse.as_raw().iter().zip(resized.as_raw()) {
            intersection += a.min(b) as u32;
            union += a.max(b) as u32;
            density += a as i32 - b as i32;
        }
        let delta = (aspect(candidate) / aspect(&self.mask)).ln().abs();
        0.50 * (1.0 - intersection as f32 / union.max(1) as f32)
            + 0.35 * projection_distance(&self.coarse, &resized, false)
            + 0.10 * density.unsigned_abs() as f32 / (256.0 * 64.0 * 255.0)
            + 0.05 * delta.min(1.0)
    }

    pub fn refine(&self, candidate: &GrayImage, text: &str) -> Fit {
        let native = aspect(candidate) / aspect(&self.mask);
        let aspect_delta = native.ln().abs();
        let inner_width = self.target.width() - 36;
        let mut best = None;
        for (sx, sy) in [
            (1.0, 1.0),
            (0.945, 1.0),
            (1.055, 1.0),
            (1.0, 0.945),
            (1.0, 1.055),
        ] {
            let scale_x = native * (sx / native).clamp(0.75, 1.25);
            let core = resize(
                candidate,
                (inner_width as f32 * scale_x).round().clamp(1.0, 8192.0) as u32,
                (96.0f32 * sy).round() as u32,
            );
            for (dx, dy) in [(0, 0), (-2, 0), (2, 0), (0, -2), (0, 2)] {
                let mut fitted = GrayImage::new(self.target.width(), self.target.height());
                let x = ((fitted.width() as f32 - core.width() as f32) / 2.0 + dx as f32).round()
                    as i64;
                let y = ((fitted.height() as f32 - core.height() as f32) / 2.0 + dy as f32).round()
                    as i64;
                imageops::replace(&mut fitted, &core, x, y);
                let overlap = iou(&self.target, &fitted);
                if best.as_ref().is_none_or(|(score, _)| overlap > *score) {
                    best = Some((overlap, fitted));
                }
            }
        }
        let (overlap, fitted) = best.expect("fixed non-empty alignment search");
        let contour = self.contour_similarity(&fitted);
        let structure = local_structure(&self.target, &fitted);
        let projection = 1.0 - projection_distance(&self.target, &fitted, true);
        let mut score = 0.42 * overlap + 0.30 * contour + 0.16 * structure + 0.12 * projection;
        if let Some(characters) = character_score(&self.mask, candidate, text) {
            score = 0.92 * score + 0.08 * characters;
        }
        Fit {
            score: (score - (0.025 * aspect_delta).min(0.04)).clamp(0.0, 1.0),
            overlap,
            aspect_delta,
            contour,
            structure,
            projection,
            fitted,
        }
    }

    fn contour_similarity(&self, fitted: &GrayImage) -> f32 {
        let candidate_edges = edges(fitted);
        let candidate_distances = distances(&candidate_edges, fitted.width() as usize);
        let mean = |edge: &[bool], distance: &[f32]| {
            let (sum, count) = edge
                .iter()
                .zip(distance)
                .filter(|(e, _)| **e)
                .fold((0.0, 0), |(sum, count), (_, &d)| (sum + d, count + 1));
            if count == 0 {
                96.0
            } else {
                sum / count as f32
            }
        };
        let distance =
            mean(&self.edges, &candidate_distances) + mean(&candidate_edges, &self.distances);
        (-distance / 5.0).exp()
    }
}

pub(super) struct Fit {
    pub score: f32,
    pub overlap: f32,
    pub aspect_delta: f32,
    pub contour: f32,
    pub structure: f32,
    pub projection: f32,
    pub fitted: GrayImage,
}

fn iou(a: &GrayImage, b: &GrayImage) -> f32 {
    let (mut intersection, mut union) = (0u32, 0u32);
    for (&a, &b) in a.as_raw().iter().zip(b.as_raw()) {
        intersection += (a > 127 && b > 127) as u32;
        union += (a > 127 || b > 127) as u32;
    }
    intersection as f32 / union.max(1) as f32
}

fn edges(mask: &GrayImage) -> Vec<bool> {
    let (w, h) = mask.dimensions();
    mask.enumerate_pixels()
        .map(|(x, y, p)| {
            p[0] > 127
                && (x == 0
                    || y == 0
                    || x + 1 == w
                    || y + 1 == h
                    || mask[(x - 1, y)][0] <= 127
                    || mask[(x + 1, y)][0] <= 127
                    || mask[(x, y - 1)][0] <= 127
                    || mask[(x, y + 1)][0] <= 127)
        })
        .collect()
}

fn distances(edges: &[bool], width: usize) -> Vec<f32> {
    let mut distance: Vec<f32> = edges
        .iter()
        .map(|&edge| if edge { 0.0 } else { 96.0 })
        .collect();
    let diagonal = std::f32::consts::SQRT_2;
    let len = distance.len();
    for i in 0..len {
        let x = i % width;
        if x > 0 {
            distance[i] = distance[i].min(distance[i - 1] + 1.0);
        }
        if i >= width {
            distance[i] = distance[i].min(distance[i - width] + 1.0);
            if x > 0 {
                distance[i] = distance[i].min(distance[i - width - 1] + diagonal);
            }
            if x + 1 < width {
                distance[i] = distance[i].min(distance[i - width + 1] + diagonal);
            }
        }
    }
    for i in (0..len).rev() {
        let x = i % width;
        if x + 1 < width {
            distance[i] = distance[i].min(distance[i + 1] + 1.0);
        }
        if i + width < len {
            distance[i] = distance[i].min(distance[i + width] + 1.0);
            if x > 0 {
                distance[i] = distance[i].min(distance[i + width - 1] + diagonal);
            }
            if x + 1 < width {
                distance[i] = distance[i].min(distance[i + width + 1] + diagonal);
            }
        }
    }
    distance
}

fn local_structure(a: &GrayImage, b: &GrayImage) -> f32 {
    let (mut sum, mut count) = (0.0, 0);
    // Local SSIM on a sampled 3×3 window. The canvas already includes a blank margin.
    for y in (1..a.height() - 1).step_by(2) {
        for x in (1..a.width() - 1).step_by(2) {
            let (mut ma, mut mb, mut saa, mut sbb, mut sab) = (0.0, 0.0, 0.0, 0.0, 0.0);
            for yy in y - 1..=y + 1 {
                for xx in x - 1..=x + 1 {
                    let av = a[(xx, yy)][0] as f32 / 255.0;
                    let bv = b[(xx, yy)][0] as f32 / 255.0;
                    ma += av;
                    mb += bv;
                    saa += av * av;
                    sbb += bv * bv;
                    sab += av * bv;
                }
            }
            ma /= 9.0;
            mb /= 9.0;
            let (va, vb, cov) = (
                (saa / 9.0 - ma * ma).max(0.0),
                (sbb / 9.0 - mb * mb).max(0.0),
                sab / 9.0 - ma * mb,
            );
            sum += ((2.0 * ma * mb + 0.0001) * (2.0 * cov + 0.0009))
                / ((ma * ma + mb * mb + 0.0001) * (va + vb + 0.0009));
            count += 1;
        }
    }
    (sum / count as f32).clamp(0.0, 1.0)
}

fn spans(mask: &GrayImage, text: &str) -> Option<Vec<(char, u32, u32)>> {
    let chars: Vec<_> = text.chars().filter(|c| !c.is_whitespace()).collect();
    if chars.is_empty() || chars.iter().any(|&c| c as u32 > 0x024f) {
        return None;
    }
    let mut ranges = Vec::new();
    let mut start = None;
    for x in 0..=mask.width() {
        let ink = x < mask.width() && (0..mask.height()).any(|y| mask[(x, y)][0] > 127);
        if ink {
            start.get_or_insert(x);
        } else if let Some(left) = start.take() {
            if x - left < 2 {
                return None;
            }
            ranges.push((left, x));
        }
    }
    (ranges.len() == chars.len()).then(|| {
        chars
            .into_iter()
            .zip(ranges)
            .map(|(c, (left, right))| (c, left, right))
            .collect()
    })
}

pub(super) fn separated(mask: &GrayImage, text: &str) -> bool {
    spans(mask, text).is_some()
}

fn character_score(a: &GrayImage, b: &GrayImage, text: &str) -> Option<f32> {
    let mut groups = BTreeMap::<char, (f32, u32)>::new();
    for ((c, al, ar), (_, bl, br)) in spans(a, text)?.into_iter().zip(spans(b, text)?) {
        let left = tight(&imageops::crop_imm(a, al, 0, ar - al, a.height()).to_image())?;
        let right = tight(&imageops::crop_imm(b, bl, 0, br - bl, b.height()).to_image())?;
        let pair = groups.entry(c).or_default();
        pair.0 += iou(&resize(&left, 32, 48), &resize(&right, 32, 48));
        pair.1 += 1;
    }
    Some(groups.values().map(|&(sum, n)| sum / n as f32).sum::<f32>() / groups.len() as f32)
}
