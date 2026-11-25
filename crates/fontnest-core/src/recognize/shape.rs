//! Shape scoring for the two-stage font search.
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
    ink_pixels: u32,
}

impl Reference {
    pub fn new(mask: GrayImage) -> Self {
        let coarse = resize(&mask, 256, 64);
        let padding = (mask.height() / 10).clamp(4, 24);
        let mut target = GrayImage::new(mask.width() + 2 * padding, mask.height() + 2 * padding);
        imageops::replace(&mut target, &mask, i64::from(padding), i64::from(padding));
        let ink_pixels = count_ink(&mask);
        let edges = edges(&target);
        let distances = distances(&edges, target.width() as usize);
        Self {
            mask,
            coarse,
            target,
            edges,
            distances,
            ink_pixels,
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

    pub fn align(&self, candidate: &GrayImage) -> Alignment {
        let (width, height) = self.target.dimensions();
        let (candidate_w, candidate_h) = candidate.dimensions();
        let center = (
            (i64::from(width) - i64::from(candidate_w)).div_euclid(2),
            (i64::from(height) - i64::from(candidate_h)).div_euclid(2),
        );
        let shift = i64::from((self.mask.height() / 32).clamp(1, 4));
        let candidate_ink = count_ink(candidate);
        let mut best = Alignment {
            overlap: -1.0,
            x: center.0,
            y: center.1,
        };
        let neighbors = [
            (-1, 0),
            (1, 0),
            (0, -1),
            (0, 1),
            (-1, -1),
            (1, -1),
            (-1, 1),
            (1, 1),
        ];
        let outer = (shift > 1)
            .then_some(shift)
            .into_iter()
            .flat_map(|step| neighbors.map(|(x, y)| (x * step, y * step)));
        for (dx, dy) in std::iter::once((0, 0)).chain(neighbors).chain(outer) {
            let (x, y) = (center.0 + dx, center.1 + dy);
            let intersection = count_intersection(&self.target, candidate, x, y);
            // Ink outside the reference canvas still belongs to the union.
            let union = self.ink_pixels + candidate_ink - intersection;
            let overlap = intersection as f32 / union.max(1) as f32;
            if overlap > best.overlap {
                best = Alignment { overlap, x, y };
            }
        }
        best
    }

    pub fn refine(&self, candidate: &GrayImage, alignment: Alignment) -> Fit {
        let aspect_delta = (aspect(candidate) / aspect(&self.mask)).ln().abs();
        let mut fitted = GrayImage::new(self.target.width(), self.target.height());
        imageops::replace(&mut fitted, candidate, alignment.x, alignment.y);
        let overlap = alignment.overlap;
        let contour = self.contour_similarity(&fitted);
        let structure = local_structure(&self.target, &fitted);
        let projection = 1.0 - projection_distance(&self.target, &fitted, true);
        let score = 0.42 * overlap + 0.30 * contour + 0.16 * structure + 0.12 * projection;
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
        let tolerance = (5.0 * self.mask.height() as f32 / 96.0).max(1.0);
        (-distance / tolerance).exp()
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

#[derive(Clone, Copy)]
pub(super) struct Alignment {
    pub overlap: f32,
    x: i64,
    y: i64,
}

fn count_ink(mask: &GrayImage) -> u32 {
    mask.as_raw().iter().filter(|&&pixel| pixel > 127).count() as u32
}

fn count_intersection(target: &GrayImage, candidate: &GrayImage, x: i64, y: i64) -> u32 {
    let (tw, th) = (i64::from(target.width()), i64::from(target.height()));
    let (cw, ch) = (i64::from(candidate.width()), i64::from(candidate.height()));
    let (left, top) = (x.max(0), y.max(0));
    let (right, bottom) = ((x + cw).min(tw), (y + ch).min(th));
    if right <= left || bottom <= top {
        return 0;
    }
    let width = (right - left) as usize;
    (top..bottom)
        .map(|row| {
            let start = (row * tw + left) as usize;
            let source = ((row - y) * cw + left - x) as usize;
            target.as_raw()[start..start + width]
                .iter()
                .zip(&candidate.as_raw()[source..source + width])
                .filter(|(a, b)| **a > 127 && **b > 127)
                .count() as u32
        })
        .sum()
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

pub(super) fn separated(mask: &GrayImage, text: &str) -> bool {
    let mut count = 0;
    for c in text.chars().filter(|c| !c.is_whitespace()) {
        if c as u32 > 0x024f {
            return false;
        }
        count += 1;
    }
    let (mut runs, mut width) = (0, 0);
    for x in 0..=mask.width() {
        if x < mask.width() && (0..mask.height()).any(|y| mask[(x, y)][0] > 127) {
            width += 1;
        } else if width != 0 {
            if width < 2 {
                return false;
            }
            runs += 1;
            width = 0;
        }
    }
    count > 0 && count == runs
}
