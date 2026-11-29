//! 目录遍历与 Font 组装。
//!
//! 这一层只做"读"，不做任何系统写操作 —— 写字体目录属于 M2，
//! 必须配归属清单与哈希校验，不放在这里。

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::model::{Category, Font, Format, Source, UnsupportedExt};
use crate::paths::FontDir;
use crate::sfnt::{self, FontInfo};

/// 目录递归深度上限，防止误扫到异常深的目录树
const MAX_DEPTH: usize = 6;
/// 单个 .ttc 里最多取多少个 face
const MAX_FACES: u32 = 32;

fn is_font_file(path: &Path) -> bool {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some(ext) => Format::from_extension(ext).is_some(),
        None => false,
    }
}

/// 看起来是字体、但当前不支持的扩展名。
///
/// 存在的理由：这类文件以前被**静默丢弃** —— 用户把含 woff 的文件夹加进来，
/// 列表里什么都不出现、也不计入 failed，完全没有线索。现在会被计数并报告。
const UNSUPPORTED_FONT_EXTENSIONS: &[&str] = &["woff", "woff2", "eot", "pfb", "pfm", "dfont"];

fn unsupported_extension(path: &Path) -> Option<String> {
    let ext = path.extension().and_then(|ext| ext.to_str())?.to_lowercase();
    if UNSUPPORTED_FONT_EXTENSIONS.contains(&ext.as_str()) {
        Some(ext)
    } else {
        None
    }
}

/// 比较文件路径用的键。
///
/// Windows 与 macOS 的默认文件系统不区分大小写，Linux 区分 —— 所以在
/// Linux 上不能把 `A.ttf` 和 `a.ttf` 合并成一个，那两个真的是不同文件。
#[cfg(any(target_os = "windows", target_os = "macos"))]
fn path_key(path: &Path) -> String {
    path.to_string_lossy().to_lowercase()
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn path_key(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// 同一个文件只保留第一次出现。
///
/// 用户完全可以既加 `C:\Fonts` 又加 `C:\Fonts\Han`：目录 canonicalize 后
/// 是两个不同目录，走两次就会把子目录里的文件收两遍。字体 id 由路径派生，
/// 两条记录会拿到**同一个 id** —— 列表里看得见重复项，识别时同一份文件也会
/// 被处理两次。
fn dedupe_files(files: Vec<(PathBuf, Source)>) -> Vec<(PathBuf, Source)> {
    let mut seen = HashSet::new();
    files
        .into_iter()
        .filter(|(path, _)| seen.insert(path_key(path)))
        .collect()
}

fn walk(
    dir: &Path,
    depth: usize,
    out: &mut Vec<PathBuf>,
    unsupported: &mut HashMap<String, usize>,
) {
    if depth > MAX_DEPTH {
        return;
    }
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return,
    };

    for entry in entries.flatten() {
        let path = entry.path();
        let file_type = match entry.file_type() {
            Ok(value) => value,
            Err(_) => continue,
        };

        // 显式跳过符号链接，避免环形目录
        if file_type.is_symlink() {
            continue;
        }

        if file_type.is_dir() {
            walk(&path, depth + 1, out, unsupported);
        } else if file_type.is_file() {
            if is_font_file(&path) {
                out.push(path);
            } else if let Some(ext) = unsupported_extension(&path) {
                *unsupported.entry(ext).or_insert(0) += 1;
            }
        }
    }
}

/// FNV-1a：稳定、无依赖、够短。用于从路径派生不随重启变化的 id。
fn stable_id(path: &str, face: u32) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in path.as_bytes() {
        hash ^= *byte as u64;
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash ^= face as u64;
    hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    format!("{hash:016x}")
}

/// 分类靠名称启发式。真正的分类应该来自 Panose / STAT，
/// 但那一层等 cmap 与 STAT 解析补齐后再替换。
fn classify(family: &str, subfamily: &str) -> Category {
    if family.chars().any(|c| ('\u{4E00}'..='\u{9FFF}').contains(&c)) {
        return Category::Cjk;
    }

    let name = format!("{family} {subfamily}").to_lowercase();

    const CJK: &[&str] = &[
        "yahei", "simsun", "simhei", "kaiti", "fangsong", "dengxian", "nsimsun", "ms gothic",
        "ms mincho", "yu gothic", "meiryo", "malgun", "jhenghei", "mingliu", "batang", "gulim",
        "song", "heiti", "zhunyuan", "source han", "noto sans cjk", "noto serif cjk",
    ];
    const MONO: &[&str] = &["mono", "consolas", "courier", "console", "code", "typewriter", "ocr"];
    const SCRIPT: &[&str] = &["script", "hand", "brush", "comic", "cursive", "chancery", "ink free"];
    const DISPLAY: &[&str] = &[
        "impact", "broadway", "stencil", "papyrus", "jokerman", "algerian", "bauhaus",
        "showcard", "cooper", "haettenschweiler", "blackadder", "chiller", "ravie",
    ];
    const SERIF: &[&str] = &[
        "serif", "times", "georgia", "garamond", "bodoni", "palatino", "cambria", "book",
        "roman", "baskerville", "perpetua", "constantia", "rockwell", "sitka", "bell",
        "antiqua", "century schoolbook", "minion", "garalde",
    ];

    let has = |list: &[&str]| list.iter().any(|needle| name.contains(needle));

    if has(CJK) {
        Category::Cjk
    } else if has(MONO) {
        Category::Mono
    } else if has(SCRIPT) {
        Category::Script
    } else if has(DISPLAY) {
        Category::Display
    } else if has(SERIF) {
        Category::Serif
    } else {
        Category::Sans
    }
}

fn build_font(path: &Path, dir: &FontDir, face: u32, info: &FontInfo, size_bytes: u64) -> Font {
    let family = info
        .family
        .clone()
        .or_else(|| info.full_name.clone())
        .unwrap_or_else(|| "未知字体".to_string());
    let subfamily = info.subfamily.clone().unwrap_or_else(|| "Regular".to_string());
    let full_name = info.full_name.clone().unwrap_or_else(|| {
        if subfamily == "Regular" {
            family.clone()
        } else {
            format!("{family} {subfamily}")
        }
    });
    let ps_name = info
        .ps_name
        .clone()
        .unwrap_or_else(|| format!("{}-{}", family.replace(' ', ""), subfamily.replace(' ', "")));

    let path_string = path.to_string_lossy().to_string();
    let category = classify(&family, &subfamily);
    let format = path
        .extension()
        .and_then(|ext| ext.to_str())
        .and_then(Format::from_extension)
        .unwrap_or(Format::Ttf);

    let year = info
        .copyright
        .as_deref()
        .map(sfnt::extract_year)
        .filter(|value| *value > 0)
        .or_else(|| info.version.as_deref().map(sfnt::extract_year))
        .unwrap_or(0);

    let scripts = match category {
        Category::Cjk => vec!["Latn".to_string(), "Hani".to_string()],
        _ => vec!["Latn".to_string()],
    };

    Font {
        id: stable_id(&path_string, face),
        family,
        subfamily,
        full_name,
        ps_name,
        category,
        format,
        weight: info.weight,
        italic: info.italic,
        variable: !info.axes.is_empty(),
        axes: info
            .axes
            .iter()
            .map(|axis| crate::model::Axis {
                tag: axis.tag.clone(),
                min: axis.min,
                max: axis.max,
                default_value: axis.default,
            })
            .collect(),
        instance_count: 0,
        glyph_count: info.glyph_count as u32,
        scripts,
        version: info.version.clone().unwrap_or_default(),
        designer: info
            .designer
            .clone()
            .or_else(|| info.manufacturer.clone())
            .unwrap_or_else(|| "未知".to_string()),
        foundry: info.manufacturer.clone().unwrap_or_else(|| "未知".to_string()),
        year,
        license: info.license.clone().unwrap_or_else(|| "未标注".to_string()),
        source: dir.source,
        enabled: true,
        favorite: false,
        file_path: path_string,
        size_bytes,
        collection_index: face,
    }
}

/// 一次扫描的完整结果
pub struct ScanResult {
    pub fonts: Vec<Font>,
    /// 解析失败的文件数
    pub failed: usize,
    /// 看起来是字体但格式不受支持的文件，按扩展名汇总
    pub unsupported: Vec<UnsupportedExt>,
}

/// 扫描全部目录。
///
/// `skip` 是本工具自己安装出来的副本路径：这些文件不该再进网格，
/// 否则同一个字体会出现两次（库里一份、用户字体目录一份）。
pub fn scan_dirs(dirs: &[FontDir], skip: &HashSet<String>) -> ScanResult {
    let mut files: Vec<(PathBuf, Source)> = Vec::new();
    let mut unsupported: HashMap<String, usize> = HashMap::new();
    let mut seen_dirs: HashSet<PathBuf> = HashSet::new();

    for dir in dirs {
        if !dir.path.exists() {
            continue;
        }

        // 目录可能重叠：用户完全可能把 `Fonts\sub` 和 `Fonts` 都加进来，
        // Windows 路径还不区分大小写。不去重的后果是同一款字体在网格里出现两次
        // （id 由路径派生，所以是两条 id 相同但重复的条目）。
        let canonical = std::fs::canonicalize(&dir.path).unwrap_or_else(|_| dir.path.clone());
        if !seen_dirs.insert(canonical) {
            continue;
        }

        let mut found = Vec::new();
        walk(&dir.path, 0, &mut found, &mut unsupported);
        found.sort();
        for path in found {
            files.push((path, dir.source));
        }
    }

    // 父子目录同时加进来时，子目录里的文件会被走两遍。
    // 字体 id 由路径派生 —— 两条记录拿到完全相同的 id，列表里出现重复项，
    // 识别时也会把同一份文件处理两次。所以进解析之前先按路径去重。
    let files = dedupe_files(files);

    let mut fonts = Vec::new();
    let mut failed = 0usize;

    for (path, source) in &files {
        if !skip.is_empty() && skip.contains(&path.to_string_lossy().to_string()) {
            continue;
        }

        let metadata = match std::fs::metadata(path) {
            Ok(value) => value,
            Err(_) => {
                failed += 1;
                continue;
            }
        };

        if metadata.len() > sfnt::MAX_FONT_BYTES {
            failed += 1;
            continue;
        }

        let data = match std::fs::read(path) {
            Ok(value) => value,
            Err(_) => {
                failed += 1;
                continue;
            }
        };

        let dir = FontDir {
            path: path.parent().unwrap_or(path).to_path_buf(),
            source: *source,
        };

        let mut parsed_any = false;
        for face in 0..MAX_FACES {
            match sfnt::parse(&data, face) {
                Some(info) => {
                    parsed_any = true;
                    fonts.push(build_font(path, &dir, face, &info, metadata.len()));
                }
                None => break, // face 越界或该 face 损坏
            }
        }

        if !parsed_any {
            failed += 1;
        }
    }

    annotate_instance_counts(&mut fonts);

    let mut unsupported: Vec<UnsupportedExt> = unsupported
        .into_iter()
        .map(|(ext, count)| UnsupportedExt { ext, count })
        .collect();
    unsupported.sort_by(|a, b| b.count.cmp(&a.count).then(a.ext.cmp(&b.ext)));

    ScanResult {
        fonts,
        failed,
        unsupported,
    }
}

/// 同族样式数：字体管理器里"18 styles"的来源，必须在全量扫描后回填。
///
/// 扫完目录后调一次；把"清单里有、目录里没了"的安装副本补进列表之后
/// 还要再调一次，否则那几款的样式计数会停在占位值上。
pub fn annotate_instance_counts(fonts: &mut [Font]) {
    let mut counts: HashMap<String, u32> = HashMap::new();
    for font in fonts.iter() {
        *counts.entry(font.family.clone()).or_insert(0) += 1;
    }
    for font in fonts.iter_mut() {
        font.instance_count = counts.get(&font.family).copied().unwrap_or(1);
    }
}

/// 从**单个文件**构造一条字体记录。
///
/// 给"源文件已被删除、只剩系统里那份安装副本"的字体用：它们不在任何扫描
/// 目录里（扫描会用 `target_paths` 排除副本），但清单还记着。走同一套解析
/// 与字段推导，唯一的差别是 `source` 由调用方给定。
pub fn font_from_file(path: &Path, face: u32, source: Source) -> Option<Font> {
    let metadata = std::fs::metadata(path).ok()?;
    if metadata.len() > sfnt::MAX_FONT_BYTES {
        return None;
    }
    let data = std::fs::read(path).ok()?;
    let info = sfnt::parse(&data, face)?;
    let dir = FontDir {
        path: path.parent()?.to_path_buf(),
        source,
    };
    Some(build_font(path, &dir, face, &info, metadata.len()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(path: &str, source: Source) -> (PathBuf, Source) {
        (PathBuf::from(path), source)
    }

    /// 父子目录同时加进来时，子目录里的文件会被走到两次。
    /// 修复前两条记录会拿到同一个 id（id 由路径派生），列表里就能看到重复项。
    #[test]
    fn parent_and_child_directories_yield_one_entry_per_file() {
        let files = vec![
            entry("C:\\Fonts\\Arial.ttf", Source::Custom),
            entry("C:\\Fonts\\Han\\LXGW.ttf", Source::Custom),
            entry("C:\\Fonts\\Han\\LXGW.ttf", Source::Custom),
        ];

        let deduped = dedupe_files(files);
        assert_eq!(deduped.len(), 2, "同一个文件只能留一条");
        assert_eq!(deduped[0].0, PathBuf::from("C:\\Fonts\\Arial.ttf"));
        assert_eq!(deduped[1].0, PathBuf::from("C:\\Fonts\\Han\\LXGW.ttf"));
    }

    /// 不区分大小写的平台上，同一路径的大小写变体也算重复。
    #[cfg(any(target_os = "windows", target_os = "macos"))]
    #[test]
    fn duplicate_detection_ignores_case_on_case_insensitive_platforms() {
        let files = vec![
            entry("C:\\Fonts\\Arial.ttf", Source::Custom),
            entry("c:\\fonts\\arial.TTF", Source::Custom),
        ];
        assert_eq!(dedupe_files(files).len(), 1);
    }

    /// Linux 上大小写是不同文件，不能被合并掉。
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    #[test]
    fn duplicate_detection_keeps_case_variants_on_linux() {
        let files = vec![
            entry("/fonts/A.ttf", Source::Custom),
            entry("/fonts/a.ttf", Source::Custom),
        ];
        assert_eq!(dedupe_files(files).len(), 2);
    }
}