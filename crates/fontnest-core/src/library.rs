//! 库门面：扫描结果 + 用户偏好（收藏、自定义目录）。
//!
//! 两份额外状态都用 JSON 存在应用数据目录：
//!   favorites.json     收藏的 font id
//!   custom_dirs.json   用户手动添加的字体目录
//!
//! 用 JSON 而不是 SQLite：v0.1 的可变数据只有这两小份。等 FTS5 索引落地时
//! 这个文件整体换成 db.rs，对外接口不变。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::collection::{Collection, CollectionStore};
use crate::install::{
    install, platform_registry, reconcile, uninstall, FontHome, InstalledRecord, Manifest,
    ReconcileReport, Registry,
};
use crate::model::{Category, Font, Format, ScanSummary, Source};
use crate::paths::{data_dir, platform_dirs, FontDir};
use crate::scan::{annotate_instance_counts, font_from_file, scan_dirs};

#[derive(Debug, Clone)]
pub enum CoreError {
    NotFound(String),
    Invalid(String),
    Io(String),
}

impl std::fmt::Display for CoreError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            CoreError::NotFound(id) => write!(formatter, "找不到字体：{id}"),
            CoreError::Invalid(message) => write!(formatter, "{message}"),
            CoreError::Io(message) => write!(formatter, "读写失败：{message}"),
        }
    }
}

impl std::error::Error for CoreError {}

#[derive(Debug, Default, Serialize, Deserialize)]
struct FavoritesFile {
    favorites: Vec<String>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct CustomDirsFile {
    #[serde(default)]
    dirs: Vec<String>,
}

fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or(0)
}

fn load_json<T: Default + for<'de> Deserialize<'de>>(path: &Path) -> T {
    let raw = match std::fs::read_to_string(path) {
        Ok(raw) => raw,
        Err(_) => return T::default(),
    };
    // Windows 上的编辑器（记事本、Notepad++ 等）常写 UTF-8 BOM，
    // serde_json 不认 BOM 会直接解析失败。用户手改配置时最容易踩。
    let cleaned = raw.trim_start_matches('\u{feff}');
    match serde_json::from_str::<T>(cleaned) {
        Ok(value) => value,
        Err(error) => {
            // 宁可丢弃偏好也不要让应用起不来，但必须留下线索
            eprintln!("[fontnest] 配置文件解析失败 {}: {error}", path.display());
            T::default()
        }
    }
}

/// 先写临时文件再 rename，避免写到一半断电留下半个 JSON
fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<(), CoreError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .map_err(|error| CoreError::Io(format!("创建目录失败：{error}")))?;
    }
    let json = serde_json::to_string_pretty(value)
        .map_err(|error| CoreError::Io(format!("序列化失败：{error}")))?;
    let temporary = path.with_extension("json.tmp");
    std::fs::write(&temporary, json)
        .map_err(|error| CoreError::Io(format!("写入失败：{error}")))?;
    std::fs::rename(&temporary, path).map_err(|error| CoreError::Io(format!("替换失败：{error}")))
}

fn load_favorites(path: &Path) -> HashSet<String> {
    let file: FavoritesFile = load_json(path);
    file.favorites.into_iter().collect()
}

fn write_favorites(path: &Path, favorites: &HashSet<String>) -> Result<(), CoreError> {
    let mut sorted: Vec<&String> = favorites.iter().collect();
    sorted.sort();
    write_json(
        path,
        &FavoritesFile {
            favorites: sorted.into_iter().cloned().collect(),
        },
    )
}

fn load_custom_dirs(path: &Path) -> Vec<PathBuf> {
    let file: CustomDirsFile = load_json(path);
    file.dirs.into_iter().map(PathBuf::from).collect()
}

fn write_custom_dirs(path: &Path, dirs: &[PathBuf]) -> Result<(), CoreError> {
    write_json(
        path,
        &CustomDirsFile {
            dirs: dirs
                .iter()
                .map(|dir| dir.to_string_lossy().to_string())
                .collect(),
        },
    )
}

pub struct Library {
    fonts: Vec<Font>,
    favorites: HashSet<String>,
    custom_dirs: Vec<PathBuf>,
    manifest: Manifest,
    collections: CollectionStore,
    home: FontHome,
    store_path: PathBuf,
    dirs_path: PathBuf,
}

impl Library {
    pub fn new() -> Self {
        // 沙箱模式下连数据目录一起隔离，端到端验证不会污染真实配置
        let base = match std::env::var_os("FONTNEST_SANDBOX_DIR") {
            Some(dir) => PathBuf::from(dir).join("data"),
            None => data_dir(),
        };
        Self::with_paths(base.join("favorites.json"), base.join("custom_dirs.json"))
    }

    /// 指定两个状态文件的位置。测试用，也为将来的"便携模式"留口子。
    /// 安装清单默认落在同一目录下的 installed.json。
    pub fn with_paths(store_path: PathBuf, dirs_path: PathBuf) -> Self {
        Self::with_home(store_path, dirs_path, FontHome::from_env())
    }

    /// 同上，但安装落点也由调用方指定。
    ///
    /// 测试必须走这条：`FontHome::from_env()` 会落到真实的系统字体目录，
    /// 而且沙箱开关是进程级环境变量，并行测试之间会互相干扰。
    fn with_home(store_path: PathBuf, dirs_path: PathBuf, home: FontHome) -> Self {
        let favorites = load_favorites(&store_path);
        let custom_dirs = load_custom_dirs(&dirs_path);
        let manifest_path = store_path
            .parent()
            .map(|dir| dir.join("installed.json"))
            .unwrap_or_else(|| PathBuf::from("installed.json"));
        let collections_path = store_path
            .parent()
            .map(|dir| dir.join("collections.json"))
            .unwrap_or_else(|| PathBuf::from("collections.json"));

        Self {
            fonts: Vec::new(),
            favorites,
            custom_dirs,
            manifest: Manifest::load(manifest_path),
            collections: CollectionStore::load(collections_path),
            home,
            store_path,
            dirs_path,
        }
    }

    pub fn fonts(&self) -> &[Font] {
        &self.fonts
    }

    pub fn is_empty(&self) -> bool {
        self.fonts.is_empty()
    }

    pub fn store_path(&self) -> &Path {
        &self.store_path
    }

    pub fn custom_dirs(&self) -> &[PathBuf] {
        &self.custom_dirs
    }

    pub fn font(&self, id: &str) -> Option<&Font> {
        self.fonts.iter().find(|item| item.id == id)
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// 启用 / 停用一个来自自定义目录的字体。
    ///
    /// 系统字体不在这条路径上 —— `install` 会拒绝非 `Custom` 来源的字体，
    /// 所以调用方不需要（也没办法）传错。
    pub fn set_enabled(&mut self, id: &str, enabled: bool) -> Result<(), CoreError> {
        // 先克隆路径：registry 若借用 self.home，就没法再 &mut self 了
        let registry_path = self.home.registry_path.clone();
        let registry = platform_registry(&registry_path);
        self.set_enabled_with(id, enabled, registry.as_ref()).map(|_| ())
    }

    /// 返回是否真的发生了改变（已经是目标状态时返回 false）
    fn set_enabled_with(
        &mut self,
        id: &str,
        enabled: bool,
        registry: &dyn Registry,
    ) -> Result<bool, CoreError> {
        let Some(font) = self.font(id).cloned() else {
            /*
             * 列表里找不到，但清单里有：源目录被移除的已安装字体。
             *
             * 扫描扫不到它，可系统里那份副本和登记都还在 —— 这里如果直接
             * NotFound，用户就再也卸载不掉了。卸载本来也不需要 font 对象，
             * 清单记录里有 target / registry_value / hash 就够了。
             */
            if !enabled && self.manifest.owns(id) {
                uninstall(id, &self.home, registry, &mut self.manifest)?;
                return Ok(true);
            }
            return Err(CoreError::NotFound(id.to_string()));
        };

        if enabled == font.enabled {
            return Ok(false);
        }

        if enabled {
            install(&font, &self.home, registry, &mut self.manifest)?;
        } else {
            uninstall(id, &self.home, registry, &mut self.manifest)?;
        }

        if let Some(item) = self.fonts.iter_mut().find(|item| item.id == id) {
            item.enabled = enabled;
        }
        Ok(true)
    }

    /* ───────────── 分类 ───────────── */

    pub fn collections(&self) -> &[Collection] {
        self.collections.items()
    }

    pub fn create_collection(&mut self, name: &str) -> Result<Collection, CoreError> {
        self.collections.create(name)
    }

    pub fn rename_collection(&mut self, id: &str, name: &str) -> Result<(), CoreError> {
        self.collections.rename(id, name)
    }

    pub fn delete_collection(&mut self, id: &str) -> Result<(), CoreError> {
        self.collections.delete(id)
    }

    pub fn set_collection_fonts(
        &mut self,
        id: &str,
        font_ids: Vec<String>,
    ) -> Result<(), CoreError> {
        self.collections.set_fonts(id, font_ids)
    }

    /* ───────────── 对账 ───────────── */

    /// 启动时对账：让清单与磁盘/注册表的实际状态对齐。
    pub fn reconcile(&mut self) -> Result<ReconcileReport, CoreError> {
        let registry_path = self.home.registry_path.clone();
        let registry = platform_registry(&registry_path);

        let report = reconcile(registry.as_ref(), &mut self.manifest)?;

        if report.missing > 0 {
            // 被移出清单的条目，内存里的 enabled 也要跟着改
            for font in self.fonts.iter_mut() {
                if font.source == Source::Custom {
                    font.enabled = self.manifest.owns(&font.id);
                }
            }
        }

        Ok(report)
    }

    /// 全量扫描：系统目录 + 用户目录 + 内置字体库 + 自定义目录。
    /// 自定义目录（含内置字体库）里的字体 `enabled = false` —— 它们在库里，但没装进系统。
    pub fn scan(&mut self) -> ScanSummary {
        let mut dirs = platform_dirs();

        // 从可选字体库下载下来的字体，等价于一个内置的自定义目录。
        //
        // 接入这里而不是另写一套流程，是因为「安装到系统」的整套语义
        // （只认 Source::Custom、复制到用户字体目录、写清单、可卸载）
        // 已经存在且验证过了。下载的字体走同一条路，就不需要第二套。
        //
        // 目录不存在时 scan_dirs 会自己跳过，不需要额外判断。
        dirs.push(FontDir {
            path: crate::catalog::library_root(),
            source: Source::Custom,
        });

        for path in &self.custom_dirs {
            dirs.push(FontDir {
                path: path.clone(),
                source: Source::Custom,
            });
        }

        let scanned = scan_dirs(&dirs, &self.manifest.target_paths());
        let mut fonts = scanned.fonts;

        // 源目录被移除、安装副本还留在系统里的字体：扫描扫不到它们
        // （target_paths 把副本排除了），但清单里还记着。不补回来的话，
        // 用户既在列表里看不到它们，也永远卸载不掉 —— 系统里那份会一直留着。
        let scanned_ids: HashSet<String> = fonts.iter().map(|font| font.id.clone()).collect();
        for record in self.manifest.records() {
            if scanned_ids.contains(&record.font_id) {
                continue;
            }
            let target = Path::new(&record.target);
            if !target.exists() {
                continue;
            }
            // id 必须用清单里的那个：扫描是按路径派生 id 的，
            // 副本路径和当初安装的源路径不是同一个。
            fonts.push(match font_from_file(target, 0, Source::Custom) {
                Some(font) => Font {
                    id: record.font_id.clone(),
                    ..font
                },
                // 副本本身读不出来（损坏 / 未知格式）：仍然给一条降级记录，
                // 「看得见、能卸载」比「字段完整」重要得多。
                None => orphan_font(record, target),
            });
        }
        annotate_instance_counts(&mut fonts);

        for font in fonts.iter_mut() {
            font.favorite = self.favorites.contains(&font.id);
            // 系统/用户目录里的字体天然可用；自定义目录里的只有本工具装过才算启用
            font.enabled = match font.source {
                Source::Custom => self.manifest.owns(&font.id),
                _ => true,
            };
        }

        fonts.sort_by(|a, b| a.family.to_lowercase().cmp(&b.family.to_lowercase()));

        let count = fonts.len();
        self.fonts = fonts;

        ScanSummary {
            count,
            failed: scanned.failed,
            unsupported: scanned.unsupported,
            finished_at: now_millis(),
        }
    }

    pub fn set_favorite(&mut self, id: &str, favorite: bool) -> Result<(), CoreError> {
        let font = self
            .fonts
            .iter_mut()
            .find(|item| item.id == id)
            .ok_or_else(|| CoreError::NotFound(id.to_string()))?;
        font.favorite = favorite;

        if favorite {
            self.favorites.insert(id.to_string());
        } else {
            self.favorites.remove(id);
        }

        write_favorites(&self.store_path, &self.favorites)
    }

    /// 添加自定义目录。会做四件检查：存在、是目录、能规范化、不与已知目录重复。
    pub fn add_custom_dir(&mut self, raw: &str) -> Result<(), CoreError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(CoreError::Invalid("目录路径不能为空".to_string()));
        }

        let path = PathBuf::from(trimmed);
        if !path.exists() {
            return Err(CoreError::Invalid(format!("目录不存在：{trimmed}")));
        }
        if !path.is_dir() {
            return Err(CoreError::Invalid(format!("不是目录：{trimmed}")));
        }

        // 规范化：消除 .. 与大小写差异，避免同一个目录被加两次
        let canonical = std::fs::canonicalize(&path)
            .map_err(|error| CoreError::Invalid(format!("无法解析路径：{error}")))?;

        let mut conflicts = false;
        for known in platform_dirs() {
            if let Ok(other) = std::fs::canonicalize(&known.path) {
                if other == canonical {
                    conflicts = true;
                    break;
                }
            }
        }
        if conflicts {
            return Err(CoreError::Invalid(
                "这个目录已经在系统扫描范围内了".to_string(),
            ));
        }
        if self.custom_dirs.iter().any(|dir| dir == &canonical) {
            return Err(CoreError::Invalid("目录已添加".to_string()));
        }

        self.custom_dirs.push(canonical);
        write_custom_dirs(&self.dirs_path, &self.custom_dirs)
    }

    pub fn remove_custom_dir(&mut self, raw: &str) -> Result<(), CoreError> {
        let target = PathBuf::from(raw.trim());
        let canonical = std::fs::canonicalize(&target).unwrap_or(target);

        let before = self.custom_dirs.len();
        self.custom_dirs
            .retain(|dir| dir != &canonical && dir != &PathBuf::from(raw.trim()));
        if self.custom_dirs.len() == before {
            return Err(CoreError::NotFound(raw.trim().to_string()));
        }

        write_custom_dirs(&self.dirs_path, &self.custom_dirs)
    }
}

impl Default for Library {
    fn default() -> Self {
        Self::new()
    }
}

/// 源文件没了、安装副本也解析不出来时，用清单里的字段拼一条**降级**记录。
///
/// 目的只有一个：让这款字体还能出现在列表里、还能被卸载。家族名取自清单，
/// 其余字段都是占位默认值 —— 卡片上会显示得不完整，但「看得见」比「字段准」
/// 重要，否则这份系统副本和登记就永远删不掉了。
fn orphan_font(record: &InstalledRecord, target: &Path) -> Font {
    let extension = target
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("ttf");
    let format = Format::from_extension(extension).unwrap_or(Format::Ttf);
    let size_bytes = std::fs::metadata(target).map(|meta| meta.len()).unwrap_or(0);

    Font {
        id: record.font_id.clone(),
        family: record.family.clone(),
        subfamily: "Regular".to_string(),
        full_name: record.family.clone(),
        ps_name: record.family.replace(' ', ""),
        // 分类只影响卡片兜底字栈，中日韩与否够用了
        category: if record
            .family
            .chars()
            .any(|ch| ('\u{4E00}'..='\u{9FFF}').contains(&ch))
        {
            Category::Cjk
        } else {
            Category::Sans
        },
        format,
        weight: 400,
        italic: false,
        variable: false,
        axes: Vec::new(),
        instance_count: 1,
        glyph_count: 0,
        scripts: Vec::new(),
        version: String::new(),
        designer: String::new(),
        foundry: String::new(),
        year: 0,
        license: String::new(),
        source: Source::Custom,
        enabled: true,
        favorite: false,
        file_path: target.to_string_lossy().to_string(),
        size_bytes,
        collection_index: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> (PathBuf, PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "fontnest-test-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        (dir.join("favorites.json"), dir.join("custom_dirs.json"))
    }

    fn set(items: &[&str]) -> HashSet<String> {
        items.iter().map(|item| item.to_string()).collect()
    }

    #[test]
    fn favorites_roundtrip_survives_reload() {
        let (fav, dirs) = scratch("roundtrip");
        write_favorites(&fav, &set(&["b-font", "a-font"])).expect("写入应成功");

        let raw = std::fs::read_to_string(&fav).unwrap();
        assert!(raw.find("a-font").unwrap() < raw.find("b-font").unwrap());
        assert_eq!(load_favorites(&fav), set(&["a-font", "b-font"]));

        // 目录文件互不干扰
        assert!(Library::with_paths(fav, dirs).fonts().is_empty());
    }

    #[test]
    fn corrupt_favorites_file_is_ignored() {
        let (fav, _) = scratch("corrupt");
        std::fs::create_dir_all(fav.parent().unwrap()).unwrap();
        std::fs::write(&fav, "not json {{{").unwrap();
        assert!(load_favorites(&fav).is_empty());
    }

    #[test]
    fn utf8_bom_is_tolerated() {
        // 记事本 / Notepad++ 保存的 JSON 常带 BOM，不能让配置静默失效
        let (fav, _) = scratch("bom");
        std::fs::create_dir_all(fav.parent().unwrap()).unwrap();
        std::fs::write(&fav, "\u{feff}{\"favorites\":[\"abc\"]}").unwrap();
        assert_eq!(load_favorites(&fav), set(&["abc"]));
    }

    #[test]
    fn unknown_id_is_reported_not_panicked() {
        let (fav, dirs) = scratch("unknown");
        let mut library = Library::with_paths(fav, dirs);
        match library.set_favorite("does-not-exist", true) {
            Err(CoreError::NotFound(id)) => assert_eq!(id, "does-not-exist"),
            other => panic!("期望 NotFound，实际 {other:?}"),
        }
    }

    #[test]
    fn custom_dirs_persist_and_dedupe() {
        let (fav, dirs_path) = scratch("dirs");
        let target = std::env::temp_dir().join(format!("fontnest-dir-{}", std::process::id()));
        std::fs::create_dir_all(&target).unwrap();

        let mut library = Library::with_paths(fav.clone(), dirs_path.clone());
        library
            .add_custom_dir(target.to_str().unwrap())
            .expect("首次添加应成功");
        assert_eq!(library.custom_dirs().len(), 1);

        // 同一个目录加第二次要被拒
        assert!(library.add_custom_dir(target.to_str().unwrap()).is_err());

        // 重启后仍在
        let reloaded = Library::with_paths(fav, dirs_path);
        assert_eq!(reloaded.custom_dirs().len(), 1);

        let _ = std::fs::remove_dir_all(&target);
    }

    #[test]
    fn rejects_missing_or_file_paths() {
        let (fav, dirs) = scratch("reject");
        let mut library = Library::with_paths(fav, dirs);

        assert!(matches!(
            library.add_custom_dir(""),
            Err(CoreError::Invalid(_))
        ));
        assert!(matches!(
            library.add_custom_dir("C:\\definitely\\not\\here\\xyz"),
            Err(CoreError::Invalid(_))
        ));
    }

    /*
     * 「移除扫描目录之后，已安装的字体再也卸载不掉」的回归。
     *
     * 成因：扫描会用 manifest.target_paths() 把安装副本排除掉（否则同一款字体会
     * 出现两次），源目录又没了 → 列表里彻底没有它；而 set_enabled 要求先在列表里
     * 找到记录。结果系统副本和注册表登记永远留着。
     */
    fn orphan_setup(name: &str) -> (PathBuf, PathBuf, PathBuf, PathBuf) {
        let (fav, dirs) = scratch(name);
        let base = fav.parent().unwrap().to_path_buf();
        std::fs::create_dir_all(&base).unwrap();

        // 系统里那份安装副本（内容不可解析 → 走降级记录那条路）
        let target = base.join("Orphan-Regular-deadbeef.ttf");
        std::fs::write(&target, b"FAKE FONT BYTES").unwrap();

        // 清单记着它，但源文件早就不存在了
        let record = serde_json::json!({
            "fontId": "orphan-id",
            "family": "Orphan Family",
            "target": target.to_string_lossy(),
            "hash": crate::install::hash_bytes(b"FAKE FONT BYTES"),
            "registryValue": "Orphan Family Regular (TrueType)",
            "installedAt": 1,
        });
        let manifest = serde_json::json!({ "installed": [record] });
        std::fs::write(
            base.join("installed.json"),
            serde_json::to_string_pretty(&manifest).unwrap(),
        )
        .unwrap();

        (base, target, fav, dirs)
    }

    #[test]
    fn installed_font_survives_its_source_directory_disappearing() {
        let (base, target, fav, dirs) = orphan_setup("orphan-visible");
        let mut library = Library::with_home(
            fav,
            dirs,
            FontHome::sandboxed(base.join("home")),
        );

        library.scan();

        let font = library
            .fonts()
            .iter()
            .find(|font| font.id == "orphan-id")
            .expect("清单里的字体必须出现在列表里，否则用户根本没机会卸载它");
        assert!(font.enabled, "系统里有副本，应当算作已安装");
        assert_eq!(font.family, "Orphan Family", "族名取自清单");
        assert_eq!(font.file_path, target.to_string_lossy());

        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn uninstall_works_even_when_the_font_is_not_in_the_list() {
        use crate::install::MemoryRegistry;

        let (base, target, fav, dirs) = orphan_setup("orphan-uninstall");
        let mut library = Library::with_home(
            fav,
            dirs,
            FontHome::sandboxed(base.join("home")),
        );

        // 故意不 scan：模拟"列表里根本没有它"的最坏情况
        let registry = MemoryRegistry::default();
        registry
            .set("Orphan Family Regular (TrueType)", "Orphan-Regular-deadbeef.ttf")
            .unwrap();

        let changed = library
            .set_enabled_with("orphan-id", false, &registry)
            .expect("源文件没了也必须能卸载");
        assert!(changed, "应当真的执行了卸载");
        assert!(!target.exists(), "系统里的副本必须被删掉");
        assert!(
            !registry.exists("Orphan Family Regular (TrueType)"),
            "注册表登记必须被清掉"
        );

        let _ = std::fs::remove_dir_all(&base);
    }
}
