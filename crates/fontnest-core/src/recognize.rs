//! 本地字体识别：全库粗筛、有限对齐和形状精排。

mod shape;

use image::{GrayImage, ImageDecoder, ImageReader};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::assess::{Assessment, Reason};
use crate::library::CoreError;
use crate::model::Font;

const RENDER_PX: f32 = 96.0;
const MAX_IMAGE_BYTES: u64 = 20 * 1024 * 1024;
const MAX_IMAGE_PIXELS: u64 = 20_000_000;
const MAX_IMAGE_SIDE: u32 = 10_000;
const MAX_INK_PIXELS: u32 = 500_000;
const MAX_RENDER_PX: f32 = 1024.0;
const MAX_RENDER_PIXELS: i64 = 2_000_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MatchCandidate {
    pub font_id: String,
    /// 精排形状分数（0–1）。
    pub score: f32,
    pub iou: f32,
    pub aspect_delta: f32,
    #[serde(default)]
    pub contour: f32,
    #[serde(default)]
    pub structure: f32,
    #[serde(default)]
    pub projection: f32,
    #[serde(default)]
    pub tracking: f32,
    #[serde(default)]
    pub render_px: f32,
    #[serde(default)]
    pub instance_index: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RecognizeReport {
    pub candidates: Vec<MatchCandidate>,
    /// 参与比对的字体数
    pub considered: usize,
    #[serde(default)]
    pub eligible: usize,
    #[serde(default)]
    pub refined: usize,
    #[serde(default)]
    pub ink_width: u32,
    #[serde(default)]
    pub ink_height: u32,
    /// 墨迹外接框在**框选区域**里的左上角。界面靠它把精排画布摆回原图位置。
    #[serde(default)]
    pub ink_x: u32,
    #[serde(default)]
    pub ink_y: u32,
    /// 因不含所需字形而跳过的字体数
    pub skipped: usize,
    /// **读不懂**该字体的 cmap（不支持的子表格式、表目录损坏）。
    /// 与 `skipped` 分开计数：解析失败不该伪装成"这个字体没有这个字"。
    pub unsupported: usize,
    /// 解析或渲染失败的字体数（损坏文件等）
    pub failed: usize,
    pub elapsed_ms: u128,
    /// 每个候选的拟合墨迹。结果列表的「投影比较」入口靠它。
    #[serde(skip_serializing_if = "Option::is_none")]
    pub projection: Option<CandidateInk>,
}

/// 精排画布上每个候选的拟合墨迹。
///
/// 画布 = 查询墨迹的外接框 + 四边留白，所以同一块画布既能画查询墨迹，
/// 也能画某个候选按各自字号/字距/对齐方式重画出的结果 —— 两者天然重合，
/// 正是"透明投影比较"要的东西。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CandidateInk {
    pub width: u32,
    pub height: u32,
    /// 与 `candidates` 一一对应（hex，1 位/像素，低位在前）
    pub masks: Vec<String>,
}

/// 墨迹（掩膜）的生成方式。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MaskMethod {
    /// 灰度 + 全局 Otsu 二值化。
    #[default]
    Grayscale,
    /// RGB 相似颜色：与背景色差异足够大的像素算墨。彩色背景、彩色字用这个更准。
    Color,
}

/// 灰度二值化里，前景字是深还是浅。`Auto` 沿用边框像素的自动判断。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum MaskPolarity {
    #[default]
    Auto,
    /// 字比背景暗
    Dark,
    /// 字比背景亮
    Light,
}

/// 生成墨迹的参数，由界面上的两个选项决定。
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MaskOptions {
    pub method: MaskMethod,
    pub polarity: MaskPolarity,
    /// 颜色法里拿来比较的**背景色**。`None` = 按四边中位数自动估。
    ///
    /// 自动估只适合"背景铺满四周"的常规截图；一旦字顶到边上、或者图里
    /// 大半是别的颜色，就只能让用户手动指一个。
    #[serde(default)]
    pub color: Option<[u8; 3]>,
}

/// 墨迹外接框。坐标相对当前掩膜区域（也就是框选区域）的左上角。
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InkBounds {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl InkBounds {
    fn crop(self, mask: &GrayImage) -> Result<GrayImage, CoreError> {
        if self.width == 0
            || self.height == 0
            || self.x.saturating_add(self.width) > mask.width()
            || self.y.saturating_add(self.height) > mask.height()
        {
            return Err(CoreError::Invalid("墨迹边框超出图片范围".to_string()));
        }
        Ok(image::imageops::crop_imm(mask, self.x, self.y, self.width, self.height).to_image())
    }
}

/// 墨迹预览：确认步骤要显示的东西。
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InkPreview {
    /// 掩膜 PNG（base64）。墨迹是红色、其余透明 —— 既能单独看，也能直接压在原图上比较。
    pub png: String,
    /// 同一块区域的原始图像（base64 PNG），用于"透明投影到原图"比较。
    pub base: String,
    /// 掩膜区域尺寸（原图像素）。PNG 可能被缩小过，界面按这个尺寸拉伸即可。
    pub width: u32,
    pub height: u32,
    /// 检测到的墨迹外接框，作为可调整边框的初始位置
    pub bounds: InkBounds,
    /// 实际采用的极性；`None` 表示这次不是按深浅区分的。
    pub polarity: Option<MaskPolarity>,
    /// 颜色法在**自动**模式下估到的背景色；手动指定文字颜色时为 None。
    pub background: Option<[u8; 3]>,
}

/// 一块已经算好的掩膜：满尺寸、0/255，外加墨迹外接框。
struct InkMask {
    mask: GrayImage,
    bounds: InkBounds,
    polarity: Option<MaskPolarity>,
    background: Option<[u8; 3]>,
}

/// 在本地字库中以已知文本匹配图片文件。
pub fn recognize(
    image_path: &Path,
    text: &str,
    fonts: &[Font],
    limit: usize,
) -> Result<RecognizeReport, CoreError> {
    recognize_region(
        image_path,
        text,
        fonts,
        limit,
        None,
        MaskOptions::default(),
        None,
    )
}

/// Coordinates in the original image after its EXIF orientation is applied.
#[derive(Debug, Clone, Copy, Deserialize)]
pub struct ImageRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl ImageRegion {
    fn crop(self, image: image::DynamicImage) -> Result<image::DynamicImage, CoreError> {
        if self.width == 0
            || self.height == 0
            || self.x.saturating_add(self.width) > image.width()
            || self.y.saturating_add(self.height) > image.height()
        {
            return Err(CoreError::Invalid("框选区域超出图片范围".to_string()));
        }
        Ok(image.crop_imm(self.x, self.y, self.width, self.height))
    }
}

pub fn recognize_region(
    image_path: &Path,
    text: &str,
    fonts: &[Font],
    limit: usize,
    region: Option<ImageRegion>,
    // 墨迹生成方式（灰度二值化 / RGB 相似颜色）与深浅
    options: MaskOptions,
    // 用户确认过的墨迹边框（相对框选区域）。给了就只比这一块，所见即所比。
    ink_box: Option<InkBounds>,
) -> Result<RecognizeReport, CoreError> {
    let started = Instant::now();
    let image = decode_image(image_path)?;
    let image = match region {
        Some(region) => region.crop(image)?,
        None => image,
    };
    let (query, origin) = process_image(image, ink_box, options)?;
    recognize_ink(query, origin, text, fonts, limit, started)
}

/// 生成墨迹并返回预览，供界面在匹配之前让用户确认。
///
/// 与 [`recognize_region`] 共用同一条掩膜管线，所以"看到的墨迹"就是"参与匹配的墨迹"。
pub fn ink_preview(
    image_path: &Path,
    region: Option<ImageRegion>,
    options: MaskOptions,
) -> Result<InkPreview, CoreError> {
    ink_preview_image(decode_image(image_path)?, region, options)
}

/// 同上，但来源是**内存里的裸像素**（热键抓到的剪贴板截图）。
pub fn ink_preview_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    region: Option<ImageRegion>,
    options: MaskOptions,
) -> Result<InkPreview, CoreError> {
    ink_preview_image(rgba_image(width, height, rgba)?, region, options)
}

fn ink_preview_image(
    image: image::DynamicImage,
    region: Option<ImageRegion>,
    options: MaskOptions,
) -> Result<InkPreview, CoreError> {
    let image = match region {
        Some(region) => region.crop(image)?,
        None => image,
    };
    // 尺寸要取**区域**尺寸：边框坐标是相对它的，拿整图尺寸会让方框错位
    let (width, height) = (image.width(), image.height());
    let base = encode_preview(scale_for_preview(&image))?;
    let built = build_mask(&image, options)?;
    let png = mask_png(&built.mask)?;
    Ok(InkPreview {
        png: base64(&png),
        base: base64(&base),
        width,
        height,
        bounds: built.bounds,
        polarity: built.polarity,
        background: built.background,
    })
}

fn rgba_image(width: u32, height: u32, rgba: &[u8]) -> Result<image::DynamicImage, CoreError> {
    validate_dimensions(width, height)?;
    let buffer = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| CoreError::Invalid("像素数据与尺寸不匹配".to_string()))?;
    Ok(image::DynamicImage::ImageRgba8(buffer))
}

/// 预览图的尺寸上限。掩膜是 1 位信息，缩到 1400 宽足够看清，IPC 也不至于背几百 KB。
const PREVIEW_MAX: u32 = 1400;

fn preview_size(width: u32, height: u32) -> (u32, u32) {
    if width <= PREVIEW_MAX {
        return (width, height);
    }
    let scaled = ((u64::from(height) * u64::from(PREVIEW_MAX)) / u64::from(width)).max(1) as u32;
    (PREVIEW_MAX, scaled)
}

/// 原图与掩膜必须用同一套缩放规则，否则叠在一起会错位。
fn scale_for_preview(image: &image::DynamicImage) -> image::DynamicImage {
    let (width, height) = preview_size(image.width(), image.height());
    if (width, height) == (image.width(), image.height()) {
        return image.clone();
    }
    image.resize_exact(width, height, image::imageops::FilterType::Nearest)
}

pub fn image_preview_png(path: &Path) -> Result<Vec<u8>, CoreError> {
    encode_preview(decode_image(path)?)
}

/// 剪贴板截图的完整预览（不缩放）。区域框选要按原图像素算坐标，缩小过的图会让选区错位。
pub fn rgba_preview_png(width: u32, height: u32, rgba: &[u8]) -> Result<Vec<u8>, CoreError> {
    encode_preview(rgba_image(width, height, rgba)?)
}

/// 与 [`recognize_region`] 相同，但图片来源是**内存里的裸像素**。
///
/// 热键抓剪贴板拿到的是 RGBA 字节（`arboard::ImageData`），走这条入口
/// 可以不落任何临时文件 —— 截图里可能是用户屏幕上的任何内容，不该留盘。
pub fn recognize_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
    text: &str,
    fonts: &[Font],
    limit: usize,
) -> Result<RecognizeReport, CoreError> {
    recognize_rgba_region(
        width,
        height,
        rgba,
        text,
        fonts,
        limit,
        None,
        MaskOptions::default(),
        None,
    )
}

/// 剪贴板来源的完整入口：和文件来源一样支持框选、墨迹生成方式和确认过的边框。
#[allow(clippy::too_many_arguments)]
pub fn recognize_rgba_region(
    width: u32,
    height: u32,
    rgba: &[u8],
    text: &str,
    fonts: &[Font],
    limit: usize,
    region: Option<ImageRegion>,
    options: MaskOptions,
    ink_box: Option<InkBounds>,
) -> Result<RecognizeReport, CoreError> {
    let started = Instant::now();
    let image = match region {
        Some(region) => region.crop(rgba_image(width, height, rgba)?)?,
        None => rgba_image(width, height, rgba)?,
    };
    let (query, origin) = process_image(image, ink_box, options)?;
    recognize_ink(query, origin, text, fonts, limit, started)
}

fn recognize_ink(
    query: GrayImage,
    // 墨迹外接框在框选区域里的左上角，界面对齐投影时要用
    origin: (u32, u32),
    text: &str,
    fonts: &[Font],
    limit: usize,
    started: Instant,
) -> Result<RecognizeReport, CoreError> {
    validate_text(text)?;
    let reference = shape::Reference::new(query);
    let skipped = AtomicUsize::new(0);
    let unsupported = AtomicUsize::new(0);
    let failed = AtomicUsize::new(0);
    let mut screened: Vec<_> = fonts
        .par_iter()
        .filter_map(|font| {
            let bytes = read_font(Path::new(&font.file_path)).or_else(|| {
                failed.fetch_add(1, Ordering::Relaxed);
                None
            })?;
            let face = match crate::assess::assess(&bytes, font.collection_index, text) {
                Assessment::Ready(face) => face,
                Assessment::Rejected(reason) => {
                    match reason {
                        Reason::NoFace => &unsupported,
                        Reason::MissingGlyphs { .. } => &skipped,
                    }
                    .fetch_add(1, Ordering::Relaxed);
                    return None;
                }
            };
            let count = face.instances().len();
            let instances = if count <= 6 {
                (0..count).collect::<Vec<_>>()
            } else {
                (0..6).map(|i| (i * (count - 1) + 2) / 5).collect()
            };
            let best = std::iter::once(None)
                .chain(instances.into_iter().map(Some))
                .filter_map(|instance| {
                    let mask = render_ink(face, text, RENDER_PX, 0.0, instance)?;
                    Some((reference.coarse_cost(&mask), instance, mask.height()))
                })
                .min_by(|a, b| a.0.total_cmp(&b.0));
            if best.is_none() {
                failed.fetch_add(1, Ordering::Relaxed);
            }
            best.map(|(cost, instance, ink_height)| (cost, font, instance, ink_height))
        })
        .collect();

    screened.sort_by(|a, b| a.0.total_cmp(&b.0).then_with(|| a.1.id.cmp(&b.1.id)));
    let eligible = screened.len();
    // Keep enough candidates for the requested output, even if one family has many faces.
    let target_families = limit.min(120);
    let mut families = HashSet::new();
    let shortlist = screened
        .iter()
        .take(120)
        .enumerate()
        .find_map(|(i, (_, font, _, _))| {
            families.insert(font.family.to_lowercase());
            (i + 1 >= 60 && families.len() >= target_families).then_some(i + 1)
        })
        .unwrap_or(eligible.min(120));
    screened.truncate(shortlist);

    let tracking: &[f32] = if shape::separated(&reference.mask, text) {
        &[-1.5, 1.5, -3.0, 3.0]
    } else {
        &[-3.0, 3.0]
    };

    let mut candidates: Vec<_> = screened
        .par_iter()
        .filter_map(|(_, font, instance, ink_height)| {
            let best = read_font(Path::new(&font.file_path)).and_then(|bytes| {
                let Assessment::Ready(face) =
                    crate::assess::assess(&bytes, font.collection_index, text)
                else {
                    return None;
                };
                let estimate = RENDER_PX * reference.mask.height() as f32 / *ink_height as f32;
                let mut best: Option<(shape::Alignment, GrayImage, f32, f32)> = None;
                let mut previous_sizes = Vec::new();
                for factor in [1.0, 0.975, 1.025, 0.94, 1.06] {
                    let size = (estimate * factor).round().clamp(4.0, MAX_RENDER_PX);
                    if previous_sizes.contains(&size) {
                        continue;
                    }
                    previous_sizes.push(size);
                    let Some(mask) = render_ink(face, text, size, 0.0, *instance) else {
                        continue;
                    };
                    let alignment = reference.align(&mask);
                    if best
                        .as_ref()
                        .is_none_or(|(old, _, _, _)| alignment.overlap > old.overlap)
                    {
                        best = Some((alignment, mask, size, 0.0));
                    }
                }
                let mut best = best?;
                let size = best.2;
                for &step in tracking {
                    let spacing = step * size / RENDER_PX;
                    let Some(mask) = render_ink(face, text, size, spacing, *instance) else {
                        continue;
                    };
                    let alignment = reference.align(&mask);
                    if alignment.overlap > best.0.overlap {
                        best = (alignment, mask, size, spacing);
                    }
                }
                Some((reference.refine(&best.1, best.0), best.2, best.3))
            });
            let Some((fit, size, spacing)) = best else {
                failed.fetch_add(1, Ordering::Relaxed);
                return None;
            };
            Some((
                MatchCandidate {
                    font_id: font.id.clone(),
                    score: fit.score,
                    iou: fit.overlap,
                    aspect_delta: fit.aspect_delta,
                    contour: fit.contour,
                    structure: fit.structure,
                    projection: fit.projection,
                    tracking: spacing,
                    render_px: size,
                    instance_index: *instance,
                },
                // 先留着图，等去重截断之后再编码 —— 短名单有几十个，
                // 给最终没进结果的候选做 hex 是白费
                Some(fit.fitted),
            ))
        })
        .collect();
    candidates.sort_by(|a, b| {
        b.0.score
            .total_cmp(&a.0.score)
            .then_with(|| a.0.font_id.cmp(&b.0.font_id))
    });
    let family_of = fonts
        .iter()
        .map(|f| (f.id.as_str(), f.family.as_str()))
        .collect();
    dedup_scored_by_family(&mut candidates, &family_of);
    candidates.truncate(limit);

    let (width, height) = (reference.target.width(), reference.target.height());
    let masks: Vec<String> = candidates
        .iter()
        .map(|(_, ink)| ink.as_ref().map(mask_hex).unwrap_or_default())
        .collect();
    let projection = (!masks.is_empty()).then(|| CandidateInk {
        width,
        height,
        masks,
    });

    Ok(RecognizeReport {
        candidates: candidates
            .into_iter()
            .map(|(candidate, _)| candidate)
            .collect(),
        considered: fonts.len(),
        eligible,
        refined: shortlist,
        ink_width: reference.mask.width(),
        ink_height: reference.mask.height(),
        ink_x: origin.0,
        ink_y: origin.1,
        skipped: skipped.load(Ordering::Relaxed),
        unsupported: unsupported.load(Ordering::Relaxed),
        failed: failed.load(Ordering::Relaxed),
        elapsed_ms: started.elapsed().as_millis(),
        projection,
    })
}

fn validate_text(text: &str) -> Result<(), CoreError> {
    if text.chars().count() > 160
        || text
            .chars()
            .any(|c| c.is_control() || matches!(c, '\u{2028}' | '\u{2029}'))
        || !text.chars().any(|c| !c.is_whitespace())
    {
        return Err(CoreError::Invalid(
            "请输入一行原文（1–160 个字符，无换行或控制字符）".to_string(),
        ));
    }
    Ok(())
}

/// 同一字体族只保留分数最高的那个候选。
///
/// 输入必须已按分数降序排好 —— 函数保留每族的第一次出现，也就是最高的那个。
/// 同一个族的 Regular / Bold / Italic 渲染出来是同一套字形设计，分数几乎一样，
/// 让它们各占一个名额对用户没有任何信息量。
fn dedup_scored_by_family(
    scored: &mut Vec<(MatchCandidate, Option<GrayImage>)>,
    family_of: &HashMap<&str, &str>,
) {
    let mut seen: HashSet<String> = HashSet::new();
    scored.retain(|(candidate, _)| {
        // 找不到族名时退回用 id 当键，保证不同 id 不会被误合并成一个
        let key = match family_of.get(candidate.font_id.as_str()) {
            Some(family) => family.to_lowercase(),
            None => candidate.font_id.clone(),
        };
        seen.insert(key)
    });
}

/// 一位对应一个原生像素，末字节的未用高位补零。
fn mask_hex(mask: &GrayImage) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(mask.len().div_ceil(8) * 2);
    for chunk in mask.as_raw().chunks(8) {
        let mut byte = 0u8;
        for (bit, value) in chunk.iter().enumerate() {
            if *value > 127 {
                byte |= 1 << bit;
            }
        }
        out.push(DIGITS[(byte >> 4) as usize] as char);
        out.push(DIGITS[(byte & 0x0f) as usize] as char);
    }
    out
}

/// 把一个字体渲染成 PNG —— 用来造测试图，验证整条识别链路。
pub fn render_png(
    font_path: &Path,
    collection_index: u32,
    text: &str,
    out_path: &Path,
) -> Result<(), CoreError> {
    let bytes = read_font(font_path)
        .ok_or_else(|| CoreError::Io(format!("读不到字体文件：{}", font_path.display())))?;

    let face = match crate::assess::assess(&bytes, collection_index, text) {
        Assessment::Ready(face) => face,
        Assessment::Rejected(reason) => {
            return Err(CoreError::Invalid(format!(
                "字体不可用于渲染：{}",
                reason.label()
            )))
        }
    };
    validate_text(text)?;
    let mask = render_ink(face, text, RENDER_PX, 0.0, None)
        .ok_or_else(|| CoreError::Invalid("无法生成字体墨迹".to_string()))?;
    let mut image = GrayImage::new(mask.width() + 32, mask.height() + 32);
    image::imageops::replace(&mut image, &mask, 16, 16);
    image
        .save(out_path)
        .map_err(|error| CoreError::Io(format!("写出图片失败：{error}")))
}

/* ───────────── 图片侧 ───────────── */

fn validate_dimensions(width: u32, height: u32) -> Result<(), CoreError> {
    if width < 2
        || height < 2
        || width.max(height) > MAX_IMAGE_SIDE
        || u64::from(width) * u64::from(height) > MAX_IMAGE_PIXELS
    {
        return Err(CoreError::Invalid(
            "图片须为 2–10000 像素每边，且不超过 2000 万像素".to_string(),
        ));
    }
    Ok(())
}

fn decode_image(path: &Path) -> Result<image::DynamicImage, CoreError> {
    let error = |detail: &dyn std::fmt::Display| {
        CoreError::Io(format!("打不开图片 {}：{detail}", path.display()))
    };
    let file = std::fs::File::open(path).map_err(|e| error(&e))?;
    let meta = file.metadata().map_err(|e| error(&e))?;
    if !meta.is_file() || meta.len() > MAX_IMAGE_BYTES {
        return Err(CoreError::Invalid(
            "请选择不超过 20 MiB 的图片文件".to_string(),
        ));
    }
    let mut reader = ImageReader::new(std::io::BufReader::new(file))
        .with_guessed_format()
        .map_err(|e| error(&e))?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    reader.limits(limits);
    let mut decoder = reader.into_decoder().map_err(|e| error(&e))?;
    let (width, height) = decoder.dimensions();
    validate_dimensions(width, height)?;
    let orientation = decoder.orientation().map_err(|e| error(&e))?;
    let mut image = image::DynamicImage::from_decoder(decoder).map_err(|e| error(&e))?;
    image.apply_orientation(orientation);
    Ok(image)
}

/// Prepare the local OCR worker's input without changing the image used for font matching.
///
/// `region` 是用户框选的那一块（原图像素坐标）。**必须先裁再缩** ——
/// 这里会把图缩到最长边 2048，先缩再裁的话框选坐标就和缩后的像素网格对不上了。
pub fn ocr_image_png(path: &Path, region: Option<ImageRegion>) -> Result<Vec<u8>, CoreError> {
    let image = decode_image(path)?;
    let image = match region {
        Some(region) => region.crop(image)?,
        None => image,
    };
    ocr_png_from_image(image)
}

/// 剪贴板来源的 OCR 输入。和文件来源共用同一套准备逻辑。
pub fn ocr_rgba_png(
    width: u32,
    height: u32,
    rgba: &[u8],
    region: Option<ImageRegion>,
) -> Result<Vec<u8>, CoreError> {
    let image = rgba_image(width, height, rgba)?;
    let image = match region {
        Some(region) => region.crop(image)?,
        None => image,
    };
    ocr_png_from_image(image)
}

fn ocr_png_from_image(image: image::DynamicImage) -> Result<Vec<u8>, CoreError> {
    use image::Pixel;

    const OCR_SIDE: u32 = 2048;
    let image = if image.width().max(image.height()) > OCR_SIDE {
        image.thumbnail(OCR_SIDE, OCR_SIDE)
    } else {
        image
    };
    let rgba = image.to_rgba8();
    let (sum, opaque) = rgba
        .pixels()
        .filter(|p| p[3] >= 242)
        .fold((0u64, 0), |(sum, count), p| {
            (sum + u64::from(p.to_luma()[0]), count + 1)
        });
    let background = if opaque > 0 && sum / opaque > 127 {
        0
    } else {
        255
    };
    let rgb = image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
        let pixel = rgba.get_pixel(x, y);
        let opacity = u16::from(pixel[3]);
        image::Rgb([0, 1, 2].map(|channel| {
            ((u16::from(pixel[channel]) * opacity + background * (255 - opacity)) / 255) as u8
        }))
    });
    let mut bytes = std::io::Cursor::new(Vec::new());
    rgb.write_to(&mut bytes, image::ImageFormat::Png)
        .map_err(|error| CoreError::Io(format!("准备 OCR 图片失败：{error}")))?;
    Ok(bytes.into_inner())
}

/// 测试用：裸像素 → 收紧后的墨迹。生产路径已经走 [`recognize_rgba_region`]。
#[cfg(test)]
fn load_image_ink_rgba(
    width: u32,
    height: u32,
    rgba: &[u8],
) -> Result<(GrayImage, (u32, u32)), CoreError> {
    process_image(
        rgba_image(width, height, rgba)?,
        None,
        MaskOptions::default(),
    )
}

/// 返回收紧后的墨迹，以及它在（框选区域内的）坐标 —— 界面用它把精排画布摆回原图。
fn process_image(
    image: image::DynamicImage,
    ink_box: Option<InkBounds>,
    options: MaskOptions,
) -> Result<(GrayImage, (u32, u32)), CoreError> {
    let built = build_mask(&image, options)?;

    // 用户确认的边框只用来**排除**框外内容；框内仍然要收紧到墨迹本身，
    // 否则边框里多留的空白会被当成参考画布的一部分，对齐和评分都会偏。
    let (region, offset) = match ink_box {
        Some(bounds) => (bounds.crop(&built.mask)?, (bounds.x, bounds.y)),
        None => (built.mask, (0, 0)),
    };
    let bounds =
        ink_bounds(&region).ok_or_else(|| CoreError::Invalid("图里没有找到文字".to_string()))?;
    let ink = bounds.crop(&region)?;
    if ink.width() * ink.height() > MAX_INK_PIXELS {
        return Err(CoreError::Invalid(
            "文字区域太大，请裁成较短的一行后重试".to_string(),
        ));
    }
    Ok((
        ink,
        (
            offset.0.saturating_add(bounds.x),
            offset.1.saturating_add(bounds.y),
        ),
    ))
}

/// 算出满尺寸掩膜和墨迹外接框。故意不裁剪 —— 预览要显示整块区域，
/// 让用户看到"哪些被算成了墨"，才谈得上确认。
fn build_mask(image: &image::DynamicImage, options: MaskOptions) -> Result<InkMask, CoreError> {
    let luma = image.to_luma8();
    let (width, height) = luma.dimensions();
    let alpha = image.to_luma_alpha8();
    let transparent = alpha.pixels().filter(|p| p[1] < 242).count();

    // 透明背景本身就给出了前景，不用再猜深浅
    let (mask, resolved, background) = if transparent * 50 > luma.len()
        && alpha.pixels().any(|p| p[1] <= 102)
        && alpha.pixels().any(|p| p[1] >= 242)
    {
        let mut buffer = luma.clone();
        for (dst, pixel) in buffer.pixels_mut().zip(alpha.pixels()) {
            dst[0] = if pixel[1] > 102 { 255 } else { 0 };
        }
        (buffer, None, None)
    } else if options.method == MaskMethod::Color {
        match options.color {
            // 用户给的是**文字颜色**：接近这个颜色的才算墨
            Some(ink) => (ink_color_mask(image, ink), None, None),
            // 没给就按四边中位数估背景色，离背景远的算墨；把估到的色回报给界面
            None => {
                let background = border_color(&image.to_rgb8());
                (color_mask(image, background), None, Some(background))
            }
        }
    } else {
        let (bits, resolved) = binarize_with(
            luma.as_raw(),
            width as usize,
            height as usize,
            options.polarity,
        )
        .ok_or_else(|| CoreError::Invalid("图里没有找到文字".to_string()))?;
        let mut buffer = luma.clone();
        for (dst, set) in buffer.pixels_mut().zip(bits) {
            dst[0] = set * 255;
        }
        (buffer, Some(resolved), None)
    };

    let bounds =
        ink_bounds(&mask).ok_or_else(|| CoreError::Invalid("图里没有找到文字".to_string()))?;
    Ok(InkMask {
        mask,
        bounds,
        polarity: resolved,
        background,
    })
}

/// RGB 相似颜色法：与背景色的距离超过阈值的像素算墨。
///
/// 灰度的 Otsu 把颜色压成一维亮度，彩色字压在彩色底上会整片糊在一起；
/// 这里保留三个分量，再按"离目标色多远"分离前景。
fn color_mask(image: &image::DynamicImage, background: [u8; 3]) -> GrayImage {
    let rgb = image.to_rgb8();
    let (width, height) = rgb.dimensions();
    let normalized = distance_map(&rgb, background);
    let threshold = otsu(&normalized);

    // 目标是**背景色**：离它越远越像墨
    let mut gray = GrayImage::new(width, height);
    for (x, y, pixel) in gray.enumerate_pixels_mut() {
        let index = (y * width + x) as usize;
        pixel[0] = if normalized[index] > threshold { 255 } else { 0 };
    }
    gray
}

/// 用户直接指定**文字颜色**时的掩膜：离这个颜色越近越像墨。
///
/// 和 [`color_mask`] 用的是同一张距离图，只是取近的那一侧 ——
/// 语义上一个指"背景别的东西都是字"，一个指"这个颜色的才是字"。
fn ink_color_mask(image: &image::DynamicImage, ink: [u8; 3]) -> GrayImage {
    let rgb = image.to_rgb8();
    let (width, height) = rgb.dimensions();
    let normalized = distance_map(&rgb, ink);
    let threshold = otsu(&normalized);

    let mut gray = GrayImage::new(width, height);
    for (x, y, pixel) in gray.enumerate_pixels_mut() {
        let index = (y * width + x) as usize;
        pixel[0] = if normalized[index] <= threshold { 255 } else { 0 };
    }
    gray
}

/// 每个像素到目标色的 RGB 距离，归一化到 0..255（方便直接复用 Otsu）。
fn distance_map(rgb: &image::RgbImage, target: [u8; 3]) -> Vec<u8> {
    let mut distances = Vec::with_capacity(rgb.pixels().len());
    let mut max = 0f32;
    for pixel in rgb.pixels() {
        let dr = f32::from(pixel[0]) - f32::from(target[0]);
        let dg = f32::from(pixel[1]) - f32::from(target[1]);
        let db = f32::from(pixel[2]) - f32::from(target[2]);
        let distance = (dr * dr + dg * dg + db * db).sqrt();
        max = max.max(distance);
        distances.push(distance);
    }

    let scale = if max > 0.0 { 255.0 / max } else { 0.0 };
    distances
        .into_iter()
        .map(|distance| (distance * scale).round().clamp(0.0, 255.0) as u8)
        .collect()
}

/// 用四条边的**中位数**估计背景色。
///
/// 用中位数而不是均值：照片背景里只要有一角是别的颜色，均值就会被拽偏。
fn border_color(rgb: &image::RgbImage) -> [u8; 3] {
    let (width, height) = rgb.dimensions();
    if width == 0 || height == 0 {
        return [255; 3];
    }

    let mut samples: Vec<[u8; 3]> = Vec::new();
    for x in 0..width {
        samples.push(rgb.get_pixel(x, 0).0);
        samples.push(rgb.get_pixel(x, height - 1).0);
    }
    for y in 0..height {
        samples.push(rgb.get_pixel(0, y).0);
        samples.push(rgb.get_pixel(width - 1, y).0);
    }

    let median = |index: usize| -> u8 {
        let mut values: Vec<u8> = samples.iter().map(|pixel| pixel[index]).collect();
        values.sort_unstable();
        values[values.len() / 2]
    };
    [median(0), median(1), median(2)]
}

fn ink_bounds(mask: &GrayImage) -> Option<InkBounds> {
    let (mut min_x, mut min_y) = (u32::MAX, u32::MAX);
    let (mut max_x, mut max_y) = (0u32, 0u32);
    let mut any = false;
    for (x, y, pixel) in mask.enumerate_pixels() {
        if pixel[0] > 127 {
            any = true;
            min_x = min_x.min(x);
            min_y = min_y.min(y);
            max_x = max_x.max(x);
            max_y = max_y.max(y);
        }
    }
    if !any {
        return None;
    }
    Some(InkBounds {
        x: min_x,
        y: min_y,
        width: max_x - min_x + 1,
        height: max_y - min_y + 1,
    })
}

/// 把掩膜画成"红墨 + 透明底"的 PNG。
///
/// 透明底是关键：同一张图既能单独看墨迹，也能以半透明压在原图上比较对齐情况。
fn mask_png(mask: &GrayImage) -> Result<Vec<u8>, CoreError> {
    let (width, height) = preview_size(mask.width(), mask.height());
    let scaled = if (width, height) == (mask.width(), mask.height()) {
        mask.clone()
    } else {
        image::imageops::resize(mask, width, height, image::imageops::FilterType::Nearest)
    };

    let mut rgba = image::RgbaImage::new(scaled.width(), scaled.height());
    for (x, y, pixel) in scaled.enumerate_pixels() {
        rgba.put_pixel(
            x,
            y,
            if pixel[0] > 127 {
                image::Rgba([230, 57, 70, 255])
            } else {
                image::Rgba([0, 0, 0, 0])
            },
        );
    }
    let mut out = Vec::new();
    rgba
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|error| CoreError::Io(format!("墨迹预览编码失败：{error}")))?;
    Ok(out)
}

/// 标准 base64。只为把预览 PNG 塞进 JSON 结果 —— 不值得为此加一个依赖。
fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let packed = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        out.push(TABLE[(packed >> 18) as usize & 0x3f] as char);
        out.push(TABLE[(packed >> 12) as usize & 0x3f] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(packed >> 6) as usize & 0x3f] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[packed as usize & 0x3f] as char
        } else {
            '='
        });
    }
    out
}

/// 把剪贴板里的裸像素缩成一张小预览图（PNG 字节）。
///
/// 让它存在的原因是"确认"：用户按完热键要一眼看到抓到的是哪一块，
/// 出问题时这也是第一眼要看的东西。缩到 `max_width` 以内 ——
/// 原图可能两三千像素宽，不缩会让 IPC 白背几百 KB。
pub fn preview_png(
    width: u32,
    height: u32,
    rgba: &[u8],
    max_width: u32,
) -> Result<Vec<u8>, CoreError> {
    let buffer = image::RgbaImage::from_raw(width, height, rgba.to_vec())
        .ok_or_else(|| CoreError::Invalid("像素数据与尺寸不匹配".to_string()))?;
    let full = image::DynamicImage::ImageRgba8(buffer);

    // thumbnail 只缩不放，且保持宽高比
    let preview = if max_width > 0 && width > max_width {
        full.thumbnail(max_width, u32::MAX)
    } else {
        full
    };

    encode_preview(preview)
}

fn encode_preview(image: image::DynamicImage) -> Result<Vec<u8>, CoreError> {
    let mut out = Vec::new();
    image
        .write_to(&mut std::io::Cursor::new(&mut out), image::ImageFormat::Png)
        .map_err(|error| CoreError::Io(format!("预览编码失败：{error}")))?;

    Ok(out)
}

/// Otsu 阈值 + 极性判断。
///
/// 极性靠边框像素判断：截图通常文字在中间、背景铺满四周，
/// 所以"边框是亮的" → 文字是暗的。比统计墨量多数派更稳。
/// 灰度二值化。返回掩膜和**实际采用的极性** —— `Auto` 时是判定结果，
/// 界面要把它显示给用户（"自动判定：深色字"）。
fn binarize_with(
    raw: &[u8],
    width: usize,
    height: usize,
    polarity: MaskPolarity,
) -> Option<(Vec<u8>, MaskPolarity)> {
    if width == 0 || height == 0 || raw.len() < width * height {
        return None;
    }

    let threshold = otsu(raw);

    let resolved = match polarity {
        MaskPolarity::Auto => {
            // 极性靠边框像素判断：截图通常文字在中间、背景铺满四周，
            // 所以"边框是亮的" → 文字是暗的。
            let mut border_sum = 0u64;
            let mut border_count = 0u64;
            for x in 0..width {
                border_sum += raw[x] as u64;
                border_sum += raw[(height - 1) * width + x] as u64;
                border_count += 2;
            }
            for y in 0..height {
                border_sum += raw[y * width] as u64;
                border_sum += raw[y * width + width - 1] as u64;
                border_count += 2;
            }
            if border_sum / border_count.max(1) > 127 {
                MaskPolarity::Dark
            } else {
                MaskPolarity::Light
            }
        }
        fixed => fixed,
    };

    let mut mask = vec![0u8; width * height];
    for index in 0..width * height {
        let value = raw[index];
        let ink = match resolved {
            // 浅色字：比阈值亮的才是墨
            MaskPolarity::Light => value > threshold,
            // 深色字（Auto 到这里已经解析完）
            _ => value < threshold,
        };
        if ink {
            mask[index] = 1;
        }
    }

    Some((mask, resolved))
}

fn otsu(raw: &[u8]) -> u8 {
    let mut histogram = [0u32; 256];
    for &value in raw {
        histogram[value as usize] += 1;
    }

    let total: u32 = raw.len() as u32;
    let sum: u64 = histogram
        .iter()
        .enumerate()
        .map(|(value, count)| value as u64 * *count as u64)
        .sum();

    let mut sum_background = 0u64;
    let mut weight_background = 0u32;
    let mut best_threshold = 128u8;
    let mut best_variance = 0f64;

    for threshold in 0..256usize {
        weight_background += histogram[threshold];
        if weight_background == 0 {
            continue;
        }
        let weight_foreground = total - weight_background;
        if weight_foreground == 0 {
            break;
        }

        sum_background += threshold as u64 * histogram[threshold] as u64;

        let mean_background = sum_background as f64 / weight_background as f64;
        let mean_foreground = (sum - sum_background) as f64 / weight_foreground as f64;
        let delta = mean_background - mean_foreground;

        let variance = weight_background as f64 * weight_foreground as f64 * delta * delta;
        if variance > best_variance {
            best_variance = variance;
            // 取两类均值的中间值作为阈值，而不是直接用直方图下标。
            // 下标会紧贴暗峰（如两峰 20/230 时返回 20），把字形像素判成背景；
            // 中间值（125）对反锯齿边缘也稳得多。
            let mid = (mean_background + mean_foreground) / 2.0;
            best_threshold = mid.clamp(0.0, 255.0) as u8;
        }
    }

    best_threshold
}

/* ───────────── 字体侧 ───────────── */
fn read_font(path: &Path) -> Option<Vec<u8>> {
    let meta = std::fs::metadata(path).ok()?;
    // 单文件上限，防止误指向巨型资源文件
    if meta.len() == 0 || meta.len() > 64 * 1024 * 1024 {
        return None;
    }
    std::fs::read(path).ok()
}

fn render_ink(
    face: swash::FontRef<'_>,
    text: &str,
    size: f32,
    tracking: f32,
    instance: Option<usize>,
) -> Option<GrayImage> {
    shape::tight(&rasterize(face, text, size, tracking, instance)?)
}

fn rasterize(
    face: swash::FontRef<'_>,
    text: &str,
    size: f32,
    tracking: f32,
    instance: Option<usize>,
) -> Option<GrayImage> {
    use swash::shape::{Direction, ShapeContext};
    use swash::text::{BidiClass, Codepoint, Script};

    let coords: Vec<_> = instance
        .and_then(|i| face.instances().nth(i))
        .map(|value| value.normalized_coords().collect())
        .unwrap_or_default();
    let script = text
        .chars()
        .map(|c| c.script())
        .find(|s| !matches!(s, Script::Common | Script::Inherited | Script::Unknown))
        .unwrap_or(Script::Latin);
    let direction = text
        .chars()
        .find_map(|c| match c.bidi_class() {
            BidiClass::R | BidiClass::AL => Some(Direction::RightToLeft),
            BidiClass::L => Some(Direction::LeftToRight),
            _ => None,
        })
        .unwrap_or(Direction::LeftToRight);

    let mut shape = ShapeContext::new();
    let mut builder = shape
        .builder(face)
        .script(script)
        .direction(direction)
        .size(size)
        .normalized_coords(coords.iter().copied());
    if tracking != 0.0 {
        builder = builder.features([("liga", 0), ("clig", 0)]);
    }
    let mut shaper = builder.build();
    shaper.add_str(text);
    let mut context = swash::scale::ScaleContext::new();
    let mut scaler = context
        .builder(face)
        .size(size)
        .normalized_coords(coords.iter().copied())
        .build();
    let render = swash::scale::Render::new(&[swash::scale::Source::Outline]);

    let mut pen = 0.0f32;
    let mut pieces = Vec::new();
    let mut invalid = false;
    let mut bitmap_pixels = 0i64;
    shaper.shape_with(|cluster| {
        if invalid {
            return;
        }
        let first_piece = pieces.len();
        for glyph in cluster.glyphs {
            if glyph.id == 0 {
                invalid = true;
                return;
            }
            if let Some(bitmap) = render.render(&mut scaler, glyph.id) {
                if bitmap.content != swash::scale::image::Content::Mask {
                    invalid = true;
                    return;
                }
                let position = bitmap.placement;
                bitmap_pixels += i64::from(position.width) * i64::from(position.height);
                if bitmap_pixels > MAX_RENDER_PIXELS {
                    invalid = true;
                    return;
                }
                let x = (pen + glyph.x).round() as i32 + position.left;
                let y = (-glyph.y).round() as i32 - position.top;
                if position.width > 0 && position.height > 0 {
                    pieces.push((x, y, bitmap));
                }
            }
            pen += glyph.advance;
        }
        if pieces.len() == first_piece
            && text
                .get(cluster.source.to_range())
                .is_some_and(|source| source.chars().any(|c| !c.is_whitespace()))
        {
            invalid = true;
        }
        if !cluster.is_empty() {
            pen += tracking;
        }
    });
    if invalid || pieces.is_empty() {
        return None;
    }
    let left = pieces.iter().map(|p| p.0).min()?;
    let top = pieces.iter().map(|p| p.1).min()?;
    let right = pieces
        .iter()
        .map(|(x, _, b)| x + b.placement.width as i32)
        .max()?;
    let bottom = pieces
        .iter()
        .map(|(_, y, b)| y + b.placement.height as i32)
        .max()?;
    let (width, height) = (right - left, bottom - top);
    if width > MAX_IMAGE_SIDE as i32
        || height > MAX_IMAGE_SIDE as i32
        || i64::from(width) * i64::from(height) > MAX_RENDER_PIXELS
    {
        return None;
    }
    let mut mask = GrayImage::new(width as u32, height as u32);
    for (x, y, bitmap) in pieces {
        let width = bitmap.placement.width as usize;
        for (row, pixels) in bitmap.data.chunks_exact(width).enumerate() {
            for (col, &value) in pixels.iter().enumerate() {
                let pixel = mask.get_pixel_mut(
                    (x - left) as u32 + col as u32,
                    (y - top) as u32 + row as u32,
                );
                pixel[0] = pixel[0].max(value);
            }
        }
    }
    Some(mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn any_two_fonts() -> Option<(std::path::PathBuf, std::path::PathBuf)> {
        let mut files = Vec::new();
        for dir in crate::platform_dirs() {
            let Ok(entries) = std::fs::read_dir(&dir.path) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                let is_ttf = path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .map(|ext| ext.eq_ignore_ascii_case("ttf"))
                    .unwrap_or(false);
                if is_ttf && std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 50_000 {
                    files.push(path);
                }
            }
            if files.len() >= 2 {
                break;
            }
        }
        if files.len() < 2 {
            return None;
        }
        Some((files[0].clone(), files[1].clone()))
    }

    #[test]
    fn font_matches_itself_best() {
        let Some((first, second)) = any_two_fonts() else {
            return;
        };
        let text = "Rag 8g";
        let a = std::fs::read(first).unwrap();
        let b = std::fs::read(second).unwrap();
        let Some(ink_a) = swash::FontRef::from_index(&a, 0)
            .and_then(|face| render_ink(face, text, RENDER_PX, 0.0, None))
        else {
            return;
        };
        let Some(ink_b) = swash::FontRef::from_index(&b, 0)
            .and_then(|face| render_ink(face, text, RENDER_PX, 0.0, None))
        else {
            return;
        };
        let reference = shape::Reference::new(ink_a.clone());
        let own = reference.refine(&ink_a, reference.align(&ink_a));
        let other = reference.refine(&ink_b, reference.align(&ink_b));
        assert_eq!(own.overlap, 1.0);
        assert!(own.score > other.score);
    }

    #[test]
    fn transparent_light_letters_and_bounds() {
        let mut rgba = image::RgbaImage::new(30, 18);
        for y in 5..15 {
            for x in 7..12 {
                rgba.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        let (ink, _) = load_image_ink_rgba(30, 18, rgba.as_raw()).unwrap();
        assert_eq!(ink.dimensions(), (5, 10));
        assert!(load_image_ink_rgba(10001, 2, &[]).is_err());
        assert!(validate_text("a\nb").is_err());
    }

    #[test]
    fn ocr_input_flattens_light_letters_on_transparent_background() {
        let path =
            std::env::temp_dir().join(format!("fontnest-ocr-input-{}.png", std::process::id()));
        let mut image = image::RgbaImage::new(20, 10);
        image.put_pixel(4, 3, image::Rgba([255, 255, 255, 255]));
        image.save(&path).unwrap();
        let result = ocr_image_png(&path, None);
        std::fs::remove_file(path).unwrap();
        let image = image::load_from_memory(&result.unwrap())
            .unwrap()
            .to_luma8();
        assert_eq!(image.dimensions(), (20, 10));
        assert_eq!(image[(4, 3)][0], 255);
        assert_eq!(image[(0, 0)][0], 0);
    }

    /// 框选区域要先裁再缩：缩放到 2048 只对裁剪后的那一块生效，
    /// 否则框选坐标与缩后的像素网格对不上，OCR 会读到旁边的内容。
    #[test]
    fn ocr_input_crops_to_region_before_downscaling() {
        let path =
            std::env::temp_dir().join(format!("fontnest-ocr-region-{}.png", std::process::id()));
        let mut image = image::RgbaImage::from_pixel(3000, 1200, image::Rgba([0, 0, 0, 255]));
        for x in 1500..1560 {
            for y in 500..560 {
                image.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        image.save(&path).unwrap();

        // 只选字的右下角一小块：裁出来 60×60，远小于 2048，不该再被缩
        let region = ImageRegion {
            x: 1490,
            y: 490,
            width: 80,
            height: 80,
        };
        let cropped = ocr_image_png(&path, Some(region));

        // 超出图片范围的框必须报错，而不是读到相邻内容
        let outside = ocr_image_png(
            &path,
            Some(ImageRegion {
                x: 2970,
                y: 0,
                width: 100,
                height: 100,
            }),
        );

        std::fs::remove_file(path).unwrap();

        let cropped = image::load_from_memory(&cropped.unwrap()).unwrap();
        assert_eq!((cropped.width(), cropped.height()), (80, 80), "应当只保留框内区域");
        // 白块在框内的 (10..70, 10..70)
        let luma = cropped.to_luma8();
        assert_eq!(luma[(40, 40)][0], 255, "框内的字必须保留");
        assert_eq!(luma[(2, 2)][0], 0, "框外的内容不该出现");

        assert!(outside.is_err(), "越界的框选必须报错");
    }

    /// 墨迹预览要给的是"掩膜 + 检测到的外接框"，界面据此摆初始方框。
    #[test]
    fn ink_preview_reports_the_detected_bounds() {
        let path =
            std::env::temp_dir().join(format!("fontnest-ink-preview-{}.png", std::process::id()));
        let mut image = image::RgbaImage::from_pixel(80, 40, image::Rgba([255, 255, 255, 255]));
        for x in 20..60 {
            for y in 12..28 {
                image.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
        image.save(&path).unwrap();

        let preview = ink_preview(&path, None, MaskOptions::default());
        std::fs::remove_file(path).unwrap();

        let preview = preview.unwrap();
        // 掩膜区域是整张图，外接框恰好框住那块墨
        assert_eq!((preview.width, preview.height), (80, 40));
        assert_eq!(
            preview.bounds,
            InkBounds {
                x: 20,
                y: 12,
                width: 40,
                height: 16
            }
        );
        // 白底黑字 → 自动判定为深色字
        assert_eq!(preview.polarity, Some(MaskPolarity::Dark));
        assert!(preview.png.starts_with("iVBORw0KGgo"), "必须是 base64 的 PNG");
        assert!(preview.base.starts_with("iVBORw0KGgo"), "原图也要一并给出");
    }

    /// 用户确认的边框要真的裁掉框外内容：框越小，比对的墨迹越少。
    #[test]
    fn confirmed_box_crops_the_mask() {
        let mut image = image::RgbaImage::from_pixel(60, 20, image::Rgba([255, 255, 255, 255]));
        // 左右各一竖条，中间空
        for x in [5, 50] {
            for y in 6..14 {
                image.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
        let source = image::DynamicImage::ImageRgba8(image);

        let (both, _) = process_image(source.clone(), None, MaskOptions::default()).unwrap();
        let (only_left, _) = process_image(
            source,
            Some(InkBounds {
                x: 0,
                y: 0,
                width: 30,
                height: 20,
            }),
            MaskOptions::default(),
        )
        .unwrap();

        assert_eq!(both.width(), 46, "不给边框时用检测到的外接框");
        assert_eq!(only_left.width(), 1, "给了边框就只留框内的那条");
    }

    /// 深浅既可以自动判断，也可以由用户强制指定。
    /// 自动判断靠边框像素，遇到"文字顶到边上"或"一段深字一段浅字"就会翻车。
    #[test]
    fn polarity_override_switches_which_pixels_count_as_ink() {
        let mut image = image::RgbaImage::from_pixel(40, 20, image::Rgba([0, 0, 0, 255]));
        for x in 10..30 {
            for y in 6..14 {
                image.put_pixel(x, y, image::Rgba([255, 255, 255, 255]));
            }
        }
        let source = image::DynamicImage::ImageRgba8(image);

        let auto = build_mask(&source, MaskOptions::default()).unwrap();
        assert_eq!(auto.polarity, Some(MaskPolarity::Light), "暗底亮字应判成浅色字");
        assert_eq!(
            auto.bounds,
            InkBounds {
                x: 10,
                y: 6,
                width: 20,
                height: 8
            }
        );

        // 强行指定"深色字"：整块暗背景都成了墨
        let forced = build_mask(
            &source,
            MaskOptions {
                method: MaskMethod::Grayscale,
                polarity: MaskPolarity::Dark,
                color: None,
            },
        )
        .unwrap();
        assert_eq!(forced.polarity, Some(MaskPolarity::Dark));
        assert_eq!(forced.bounds.width, 40, "深色字模式下暗背景就是墨");
    }

    /// 背景和字几乎同亮度、但颜色差别极大：灰度法分不开，颜色法能。
    #[test]
    fn color_method_separates_text_that_grayscale_cannot() {
        let mut image = image::RgbImage::from_pixel(60, 30, image::Rgb([255, 0, 0]));
        for x in 20..40 {
            for y in 10..20 {
                image.put_pixel(x, y, image::Rgb([0, 130, 0]));
            }
        }
        let source = image::DynamicImage::ImageRgb8(image);

        let color = build_mask(
            &source,
            MaskOptions {
                method: MaskMethod::Color,
                polarity: MaskPolarity::Auto,
                color: None,
            },
        )
        .unwrap();

        assert_eq!(
            color.bounds,
            InkBounds {
                x: 20,
                y: 10,
                width: 20,
                height: 10
            }
        );
        // 颜色法没有"深浅"之说
        assert_eq!(color.polarity, None);
        // 恰好是那 20×10 个像素
        assert_eq!(
            color.mask.as_raw().iter().filter(|&&value| value == 255).count(),
            200
        );
    }

    /// 界面的投影比较依赖这条契约：报告里的墨迹原点 = 预览给出的外接框。
    /// 两者一旦不一致，候选墨迹就会整体偏移。
    #[test]
    fn report_ink_origin_matches_preview_bounds() {
        let path =
            std::env::temp_dir().join(format!("fontnest-ink-origin-{}.png", std::process::id()));
        let mut image = image::RgbaImage::from_pixel(100, 40, image::Rgba([255, 255, 255, 255]));
        for x in 20..60 {
            for y in 12..28 {
                image.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
        image.save(&path).unwrap();

        let preview = ink_preview(&path, None, MaskOptions::default()).unwrap();
        let report = recognize_region(
            &path,
            "A",
            &[],
            3,
            None,
            MaskOptions::default(),
            None,
        )
        .unwrap();
        std::fs::remove_file(path).unwrap();

        assert_eq!((report.ink_x, report.ink_y), (preview.bounds.x, preview.bounds.y));
        assert_eq!(
            (report.ink_width, report.ink_height),
            (preview.bounds.width, preview.bounds.height)
        );
        // 没有候选字体，就没有可投影的掩膜
        assert!(report.projection.is_none());
    }

    /// 剪贴板来源必须和文件来源得到**完全一样**的墨迹 —— 否则同一张图
    /// 走"选文件"和"按热键"会看到两个不同的结果。
    #[test]
    fn clipboard_preview_matches_the_file_preview() {
        let path =
            std::env::temp_dir().join(format!("fontnest-clip-parity-{}.png", std::process::id()));
        let mut image = image::RgbaImage::from_pixel(60, 30, image::Rgba([255, 255, 255, 255]));
        for x in 10..30 {
            for y in 8..20 {
                image.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }
        image.save(&path).unwrap();

        let from_file = ink_preview(&path, None, MaskOptions::default()).unwrap();
        let from_rgba =
            ink_preview_rgba(60, 30, image.as_raw(), None, MaskOptions::default()).unwrap();
        std::fs::remove_file(path).unwrap();

        assert_eq!(from_file.bounds, from_rgba.bounds);
        assert_eq!((from_file.width, from_file.height), (from_rgba.width, from_rgba.height));
        assert_eq!(from_file.polarity, from_rgba.polarity);
        assert_eq!(from_file.png, from_rgba.png);
        assert_eq!(from_file.base, from_rgba.base);
    }

    /// 剪贴板来源也能框选：墨迹原点要相对框选区域算，不是相对整张截图。
    #[test]
    fn clipboard_region_offsets_the_ink_origin() {
        let mut image = image::RgbaImage::from_pixel(100, 40, image::Rgba([255, 255, 255, 255]));
        for x in 20..60 {
            for y in 12..28 {
                image.put_pixel(x, y, image::Rgba([0, 0, 0, 255]));
            }
        }

        let report = recognize_rgba_region(
            100,
            40,
            image.as_raw(),
            "A",
            &[],
            3,
            Some(ImageRegion {
                x: 15,
                y: 10,
                width: 50,
                height: 25,
            }),
            MaskOptions::default(),
            None,
        )
        .unwrap();

        // 墨迹在框选内的位置：x 20-15=5、y 12-10=2
        assert_eq!((report.ink_x, report.ink_y), (5, 2));
        assert_eq!((report.ink_width, report.ink_height), (40, 16));
    }

    /// 颜色法手动指定的是**文字颜色**：白底上同时有红字和蓝字时，
    /// 自动模式会把两块都当墨，指定红就只能选出红的那块。
    #[test]
    fn explicit_ink_color_selects_only_that_color() {
        let mut image = image::RgbImage::from_pixel(60, 30, image::Rgb([255, 255, 255]));
        for x in 10..20 {
            for y in 10..20 {
                image.put_pixel(x, y, image::Rgb([255, 0, 0])); // 红字
            }
        }
        for x in 30..40 {
            for y in 10..20 {
                image.put_pixel(x, y, image::Rgb([0, 0, 255])); // 蓝字
            }
        }
        let source = image::DynamicImage::ImageRgb8(image);

        // 自动：背景是白，两块都不是白 → 一起选中
        let auto = build_mask(
            &source,
            MaskOptions {
                method: MaskMethod::Color,
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(auto.background, Some([255, 255, 255]));
        assert_eq!(auto.bounds.x, 10);
        assert_eq!(auto.bounds.width, 30, "自动模式把红蓝两块都算作墨");

        // 指定红的文字色 → 只剩红块
        let red = build_mask(
            &source,
            MaskOptions {
                method: MaskMethod::Color,
                color: Some([255, 0, 0]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(red.background, None, "手动指定时不再回报背景色");
        assert_eq!(
            red.bounds,
            InkBounds {
                x: 10,
                y: 10,
                width: 10,
                height: 10
            }
        );

        // 指定蓝的 → 只剩蓝块
        let blue = build_mask(
            &source,
            MaskOptions {
                method: MaskMethod::Color,
                color: Some([0, 0, 255]),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(blue.bounds.x, 30);
        assert_eq!(blue.bounds.width, 10);
    }

    #[test]
    fn base64_matches_known_vectors() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foob"), "Zm9vYg==");
        assert_eq!(base64(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn image_region_excludes_ink_outside_selection() {        let mut source = GrayImage::from_pixel(60, 20, image::Luma([255]));
        for x in [8, 50] {
            for y in 7..15 {
                source.put_pixel(x, y, image::Luma([0]));
            }
        }
        let image = image::DynamicImage::ImageLuma8(source);
        let region = ImageRegion {
            x: 4,
            y: 3,
            width: 16,
            height: 14,
        };
        let (ink, _) = process_image(region.crop(image.clone()).unwrap(), None, MaskOptions::default()).unwrap();
        assert_eq!(ink.dimensions(), (1, 8));
        assert!(ImageRegion { width: 0, ..region }
            .crop(image.clone())
            .is_err());
        assert!(ImageRegion { x: 55, ..region }.crop(image).is_err());
    }

    #[test]
    fn wide_screenshot_retains_one_pixel_detail() {
        let mut image = GrayImage::from_pixel(3000, 24, image::Luma([255]));
        for x in [13, 2975] {
            for y in 7..17 {
                image.put_pixel(x, y, image::Luma([0]));
            }
        }
        let (ink, _) = process_image(image::DynamicImage::ImageLuma8(image), None, MaskOptions::default()).unwrap();
        assert_eq!(ink.dimensions(), (2963, 10));
        assert_eq!(
            ink.as_raw().iter().filter(|&&value| value == 255).count(),
            20
        );

        let reference = shape::Reference::new(ink.clone());
        let fit = reference.refine(&ink, reference.align(&ink));
        assert_eq!(fit.overlap, 1.0);
        assert_eq!(fit.fitted, reference.target);
        assert!(reference.target.width() > 2963);
    }

    #[test]
    fn mask_hex_preserves_native_row_order_and_partial_byte() {
        let mask = GrayImage::from_raw(3, 3, vec![255, 0, 0, 0, 255, 0, 0, 0, 255]).unwrap();
        assert_eq!(mask_hex(&mask), "1101");
    }

    #[test]
    fn bounded_refinement_penalizes_extreme_width() {
        let mut mask = GrayImage::new(80, 40);
        for y in 0..40 {
            for x in 0..80 {
                if x < 10 || x >= 70 || (15..24).contains(&y) {
                    mask.get_pixel_mut(x, y)[0] = 255;
                }
            }
        }
        let narrow = shape::resize(&mask, 20, 40);
        let reference = shape::Reference::new(mask.clone());
        assert!(reference.coarse_cost(&mask) < reference.coarse_cost(&narrow));
        assert!(
            reference.refine(&mask, reference.align(&mask)).score
                > reference.refine(&narrow, reference.align(&narrow)).score + 0.2
        );
    }

    #[test]
    fn otsu_splits_two_clusters() {
        let mut pixels = vec![20u8; 100];
        pixels.extend(vec![230u8; 100]);
        let threshold = otsu(&pixels);
        assert!(
            threshold > 20 && threshold < 230,
            "阈值 {threshold} 应落在两峰之间"
        );
    }

    /// 剪贴板给的是裸 RGBA，这里验证「编码成预览 PNG」这一段没有断。
    /// 预览挂了不会让识别失败，但用户就失去"抓对了没有"的确认手段。
    #[test]
    fn preview_png_encodes_rgba() {
        // 3×2 纯红块 = 6 个像素 × 4 通道
        let rgba = vec![255u8, 0, 0, 255].repeat(6);
        let png = preview_png(3, 2, &rgba, 480).expect("编码应成功");
        assert!(png.starts_with(&[0x89, b'P', b'N', b'G']), "必须是 PNG 头");

        let decoded = image::load_from_memory(&png).expect("应能解码");
        assert_eq!((decoded.width(), decoded.height()), (3, 2));
    }

    /// 尺寸和字节数对不上时必须报错，而不是 panic 或产出花屏。
    #[test]
    fn preview_rejects_mismatched_pixels() {
        let rgba = vec![0u8; 16];
        assert!(preview_png(100, 100, &rgba, 480).is_err());
    }

    fn cand(font_id: &str, score: f32) -> MatchCandidate {
        MatchCandidate {
            font_id: font_id.to_string(),
            score,
            iou: score,
            aspect_delta: 0.0,
            contour: 0.0,
            structure: 0.0,
            projection: 0.0,
            tracking: 0.0,
            render_px: RENDER_PX,
            instance_index: None,
        }
    }

    fn families<'a>(pairs: &[(&'a str, &'a str)]) -> HashMap<&'a str, &'a str> {
        pairs.iter().copied().collect()
    }

    /// 生产用的去重签名带候选墨迹；测试只关心候选本身，包一层。
    fn dedup(candidates: Vec<MatchCandidate>, map: &HashMap<&str, &str>) -> Vec<MatchCandidate> {
        let mut scored: Vec<(MatchCandidate, Option<GrayImage>)> =
            candidates.into_iter().map(|item| (item, None)).collect();
        dedup_scored_by_family(&mut scored, map);
        scored.into_iter().map(|(item, _)| item).collect()
    }

    /// 一个 12 字重的字体族只能占一个名额。
    #[test]
    fn dedup_keeps_best_face_per_family() {
        let map = families(&[
            ("segoe-r", "Segoe UI"),
            ("segoe-b", "Segoe UI"),
            ("segoe-i", "Segoe UI"),
            ("inter", "Inter"),
        ]);
        let candidates = dedup(
            vec![
                cand("segoe-r", 0.95),
                cand("segoe-b", 0.94),
                cand("inter", 0.80),
                cand("segoe-i", 0.79),
            ],
            &map,
        );

        let ids: Vec<&str> = candidates.iter().map(|c| c.font_id.as_str()).collect();
        assert_eq!(ids, vec!["segoe-r", "inter"], "同族只留分数最高的第一个");
    }

    /// 族名大小写不同视为同一族（同一款字体的不同记录可能大小写不一）。
    #[test]
    fn dedup_is_case_insensitive_on_family() {
        let map = families(&[("a", "Source Han Sans"), ("b", "source han sans")]);
        let candidates = dedup(vec![cand("a", 0.9), cand("b", 0.8)], &map);

        assert_eq!(candidates.len(), 1);
        assert_eq!(candidates[0].font_id, "a");
    }

    /// 查不到族名时按 id 区分，不能把所有未知字体并成一个。
    #[test]
    fn dedup_falls_back_to_id_when_family_unknown() {
        let map = families(&[]);
        let candidates = dedup(vec![cand("ghost-1", 0.9), cand("ghost-2", 0.8)], &map);

        assert_eq!(candidates.len(), 2, "不同 id 不该被合并");
    }

    /// 去重不能打乱顺序 —— 顺序就是名次。
    #[test]
    fn dedup_preserves_ranking_order() {
        let map = families(&[("a", "A"), ("a2", "A"), ("b", "B")]);
        let candidates = dedup(vec![cand("b", 0.9), cand("a", 0.8), cand("a2", 0.7)], &map);

        let ids: Vec<&str> = candidates.iter().map(|c| c.font_id.as_str()).collect();
        assert_eq!(ids, vec!["b", "a"]);
    }
}
