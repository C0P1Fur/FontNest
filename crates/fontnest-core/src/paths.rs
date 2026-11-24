//! 平台约定：字体目录、数据目录、家目录。
//!
//! 所有路径知识集中在这一个文件里 —— 这是跨平台差异最硬的地方，
//! 散落到别处以后就没法一眼看清"我们到底碰了系统的哪些目录"。

use std::path::PathBuf;

use crate::model::Source;

#[derive(Debug, Clone)]
pub struct FontDir {
    pub path: PathBuf,
    pub source: Source,
}

pub fn home_dir() -> Option<PathBuf> {
    std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
}

/* ───────────── Windows ───────────── */

/// 沙箱模式下只扫沙箱自己的字体目录，形成一个彻底隔离的世界：
/// 验证安装/卸载时既不会读到真实系统字体，也不会写进去。
pub fn platform_dirs() -> Vec<FontDir> {
    if let Some(root) = std::env::var_os("FONTNEST_SANDBOX_DIR") {
        return vec![FontDir {
            path: PathBuf::from(root).join("Fonts"),
            source: Source::User,
        }];
    }
    platform_dirs_impl()
}

#[cfg(target_os = "windows")]
fn platform_dirs_impl() -> Vec<FontDir> {
    let mut dirs = Vec::new();

    let windir = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("C:\\Windows"));

    dirs.push(FontDir {
        path: windir.join("Fonts"),
        source: Source::System,
    });

    // Win10 1809 起的当前用户字体目录：无需提权即可写入
    if let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) {
        dirs.push(FontDir {
            path: local.join("Microsoft").join("Windows").join("Fonts"),
            source: Source::User,
        });
    }

    dirs
}

/* ───────────── macOS ───────────── */

#[cfg(target_os = "macos")]
fn platform_dirs_impl() -> Vec<FontDir> {
    let mut dirs = vec![
        FontDir {
            path: PathBuf::from("/System/Library/Fonts"),
            source: Source::System,
        },
        FontDir {
            path: PathBuf::from("/Library/Fonts"),
            source: Source::System,
        },
    ];

    // 「按需下载」的系统字体（宋体-简、兰亭黑、冬青黑体等）不在 /System/Library/Fonts，
    // 而是由 MobileAsset 放进 AssetsV2，目录名带版本号（Font7、Font8…），逐个枚举。
    dirs.extend(macos_asset_font_dirs(std::path::Path::new(
        "/System/Library/AssetsV2",
    )));

    if let Some(home) = home_dir() {
        dirs.push(FontDir {
            path: home.join("Library").join("Fonts"),
            source: Source::User,
        });
    }

    dirs
}

/// `root` 下所有 `com_apple_MobileAsset_Font*` 目录，按名字排序保证扫描顺序稳定。
#[cfg(target_os = "macos")]
fn macos_asset_font_dirs(root: &std::path::Path) -> Vec<FontDir> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| {
                    entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.starts_with("com_apple_MobileAsset_Font"))
                })
                .map(|entry| entry.path())
                .filter(|path| path.is_dir())
                .collect()
        })
        .unwrap_or_default();
    found.sort();
    found
        .into_iter()
        .map(|path| FontDir {
            path,
            source: Source::System,
        })
        .collect()
}

/* ───────────── Linux ───────────── */

#[cfg(all(unix, not(target_os = "macos")))]
fn platform_dirs_impl() -> Vec<FontDir> {
    let mut dirs = vec![
        FontDir {
            path: PathBuf::from("/usr/share/fonts"),
            source: Source::System,
        },
        FontDir {
            path: PathBuf::from("/usr/local/share/fonts"),
            source: Source::System,
        },
    ];

    if let Some(home) = home_dir() {
        // 用户字体目录既是扫描来源，也是"安装到当前用户"的落点 ——
        // 两处必须共用 user_font_dir()，否则会出现"装上但扫不到"或"扫成两份"
        dirs.push(FontDir {
            path: user_font_dir(),
            source: Source::User,
        });
        // 老发行版仍在用的兼容路径
        dirs.push(FontDir {
            path: home.join(".fonts"),
            source: Source::User,
        });
    }

    dirs
}

/// Linux 的「当前用户字体目录」。
///
/// fontconfig 认 `$XDG_DATA_HOME/fonts`（未设置时即 `~/.local/share/fonts`）。
/// 写这里不需要 root，也正好是桌面环境默认会读的位置。
#[cfg(all(unix, not(target_os = "macos")))]
pub fn user_font_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("fonts");
    }
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local")
        .join("share")
        .join("fonts")
}

/* ───────────── 应用数据目录 ───────────── */

#[cfg(target_os = "windows")]
pub fn data_dir() -> PathBuf {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(home_dir)
        .unwrap_or_else(|| PathBuf::from("."))
        .join("FontNest")
}

#[cfg(target_os = "macos")]
pub fn data_dir() -> PathBuf {
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join("Library")
        .join("Application Support")
        .join("FontNest")
}

#[cfg(all(unix, not(target_os = "macos")))]
pub fn data_dir() -> PathBuf {
    if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
        return PathBuf::from(xdg).join("fontnest");
    }
    home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".local")
        .join("share")
        .join("fontnest")
}
