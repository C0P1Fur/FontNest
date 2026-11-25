//! FontNest 核心：扫盘、解析、索引、偏好、安装。
//!
//! 这个 crate 不依赖 Tauri，也不依赖任何 GUI —— 所以它能用 `cargo test` 单独跑，
//! 也能被 CLI 直接使用。Tauri 壳只做参数搬运与错误转换。

pub mod assess;
pub mod catalog;
pub mod collection;
pub mod fetch;
pub mod import;
pub mod install;
pub mod library;
pub mod model;
pub mod paths;
pub mod recognize;
pub mod scan;
pub mod sfnt;
pub mod ui;

pub use assess::{assess, Assessment, Reason};
pub use catalog::{Catalog, CatalogFont, CatalogIssue, CatalogSource, CatalogVariant, FontMeta};

pub use collection::{Collection, CollectionStore};
pub use install::{
    platform_registry, FontHome, Manifest, PassiveRegistry, ReconcileReport, Registry,
    WindowsRegistry,
};
pub use library::{CoreError, Library};
pub use model::{Axis, Category, Font, Format, ScanSummary, Source, UnsupportedExt};
pub use paths::{data_dir, platform_dirs, FontDir};
pub use recognize::{
    image_preview_png, ink_preview, ink_preview_rgba, preview_png, recognize, recognize_region,
    recognize_rgba, recognize_rgba_region, render_png, rgba_preview_png, CandidateInk, ImageRegion,
    InkBounds, InkPreview, MaskMethod, MaskOptions, MaskPolarity, MatchCandidate, RecognizeReport,
};
pub use scan::{scan_dirs, ScanResult};
pub use ui::UiState;
