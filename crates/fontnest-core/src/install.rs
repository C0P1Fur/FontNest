//! 安装 / 卸载（目前实现 Windows 的当前用户级路径）。
//!
//! 这是整个项目唯一会**改用户文件**的地方，所以设计上刻意做成两段：
//!
//!   1. 纯决策：`plan_install` 只算"从哪拷到哪、注册表值名是什么"，不碰 IO；
//!   2. 执行：`install` / `uninstall` 做真实的拷贝、写注册表、删文件。
//!
//! 两者之间隔着 `Registry` trait 和 `FontHome`，测试可以用临时目录 + 内存
//! 注册表把整条链路跑通，**不碰真实的系统字体目录和 HKCU**。
//!
//! 安全红线（缺一条都不许合）：
//!   · 只安装来源为 `Custom` 的字体 —— 永远不碰系统字体目录里已有的文件；
//!   · **登记名已被别人的字体占用时拒绝安装**：登记名由「族名 样式 (格式)」
//!     拼成，和系统已有字体天然撞名，覆盖它等于劫持用户原有字体；
//!   · 卸载前校验哈希，文件被替换过就拒绝删除，只报告；
//!   · **卸载只删自己的登记**：登记名被别的字体接管后，不能顺手删掉它；
//!   · 删除走 remove_file 直接删，**不做备份**：源文件一直在字体库里，
//!     卸载随时能重装；留一份没人会翻的副本只是白占磁盘；
//!   · 卸载顺序是 文件 → 注册表 → 清单，删不掉文件就整体放弃，不留半截状态；
//!   · 一切以清单为准：清单里没有的 id，绝不删除磁盘上的任何东西。

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::library::CoreError;
use crate::model::{Font, Format, Source};

pub fn now_millis() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or(0)
}

pub fn hash_bytes(bytes: &[u8]) -> String {
    blake3::hash(bytes).to_hex().to_string()
}

pub fn hash_file(path: &Path) -> Result<String, CoreError> {
    let bytes = std::fs::read(path)
        .map_err(|error| CoreError::Io(format!("读取 {} 失败：{error}", path.display())))?;
    Ok(hash_bytes(&bytes))
}

/* ───────────────────── 安装清单 ───────────────────── */

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstalledRecord {
    pub font_id: String,
    pub family: String,
    /// 安装到的完整路径（用户字体目录内）
    pub target: String,
    /// 源文件内容哈希，卸载前用它确认"装的还是当初那份"
    pub hash: String,
    /// 注册表值名，如 "Inter SemiBold (TrueType)"
    pub registry_value: String,
    pub installed_at: u64,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct ManifestFile {
    #[serde(default)]
    installed: Vec<InstalledRecord>,
}

pub struct Manifest {
    path: PathBuf,
    records: Vec<InstalledRecord>,
}

impl Manifest {
    pub fn load(path: PathBuf) -> Self {
        let raw = std::fs::read_to_string(&path).ok();
        let cleaned = raw.as_deref().unwrap_or("").trim_start_matches('\u{feff}');
        let records = if cleaned.is_empty() {
            Vec::new()
        } else {
            match serde_json::from_str::<ManifestFile>(cleaned) {
                Ok(file) => file.installed,
                Err(error) => {
                    eprintln!("[fontnest] 安装清单解析失败 {}: {error}", path.display());
                    Vec::new()
                }
            }
        };
        Self { path, records }
    }

    pub fn records(&self) -> &[InstalledRecord] {
        &self.records
    }

    pub fn owns(&self, font_id: &str) -> bool {
        self.records.iter().any(|item| item.font_id == font_id)
    }

    pub fn find(&self, font_id: &str) -> Option<&InstalledRecord> {
        self.records.iter().find(|item| item.font_id == font_id)
    }

    /// 安装副本的路径集合：扫描时要跳过这些文件，
    /// 否则同一个字体会在网格里出现两次（库里一份、用户字体目录一份）。
    pub fn target_paths(&self) -> HashSet<String> {
        self.records.iter().map(|item| item.target.clone()).collect()
    }

    pub fn insert(&mut self, record: InstalledRecord) {
        self.records.retain(|item| item.font_id != record.font_id);
        self.records.push(record);
    }

    pub fn remove(&mut self, font_id: &str) {
        self.records.retain(|item| item.font_id != font_id);
    }

    pub fn save(&self) -> Result<(), CoreError> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|error| CoreError::Io(format!("创建目录失败：{error}")))?;
        }
        let json = serde_json::to_string_pretty(&ManifestFile {
            installed: self.records.clone(),
        })
        .map_err(|error| CoreError::Io(format!("序列化失败：{error}")))?;
        let temporary = self.path.with_extension("json.tmp");
        std::fs::write(&temporary, json)
            .map_err(|error| CoreError::Io(format!("写入失败：{error}")))?;
        std::fs::rename(&temporary, &self.path)
            .map_err(|error| CoreError::Io(format!("替换失败：{error}")))
    }
}

/* ───────────────────── 安装位置 ───────────────────── */

/// 目标位置。可注入是刻意的：测试用沙箱，真实运行才用系统目录。
#[derive(Debug, Clone)]
pub struct FontHome {
    pub font_dir: PathBuf,
    pub registry_path: String,
    /// 沙箱模式不广播 WM_FONTCHANGE：测试不该惊动真实的系统字体表
    pub broadcast: bool,
}

impl FontHome {
    #[cfg(target_os = "windows")]
    pub fn real() -> Self {
        let local = std::env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."));
        Self {
            font_dir: local.join("Microsoft").join("Windows").join("Fonts"),
            registry_path: "Software\\Microsoft\\Windows NT\\CurrentVersion\\Fonts".to_string(),
            broadcast: true,
        }
    }

    /// macOS：`~/Library/Fonts` 是当前用户的字体目录，无需提权。
    /// fontd 会监视这个目录，文件落盘即被系统登记，不需要注册表那一步。
    #[cfg(target_os = "macos")]
    pub fn real() -> Self {
        let home = crate::paths::home_dir().unwrap_or_else(|| PathBuf::from("."));
        Self {
            font_dir: home.join("Library").join("Fonts"),
            registry_path: String::new(),
            broadcast: true,
        }
    }

    /// Linux：fontconfig 读的是用户数据目录下的 `fonts/`，写进去不需要 root，
    /// 文件落盘 + 刷一次 fc-cache 就等于"装好了"。
    ///
    /// 早先这里是 `Self::sandboxed(PathBuf::from("."))` —— 那会把字体复制到
    /// **进程当前工作目录**下的 `Fonts/`，既是错的位置，也会在用户的工作目录里
    /// 留下垃圾目录；而且注册表那一步在 Linux 上永远返回 unsupported，
    /// 导致这个平台的安装/卸载整体不可用。
    #[cfg(all(unix, not(target_os = "macos")))]
    pub fn real() -> Self {
        Self {
            font_dir: crate::paths::user_font_dir(),
            registry_path: String::new(),
            broadcast: true,
        }
    }

    /// 沙箱：所有东西都落在 root 下，注册表键也换成一个自建子键，且不广播
    pub fn sandboxed(root: PathBuf) -> Self {
        Self {
            font_dir: root.join("Fonts"),
            registry_path: "Software\\FontNestSandbox\\Fonts".to_string(),
            broadcast: false,
        }
    }

    /// 设置 `FONTNEST_SANDBOX_DIR` 时全程走沙箱，用于自动化验证。
    pub fn from_env() -> Self {
        match std::env::var_os("FONTNEST_SANDBOX_DIR") {
            Some(dir) => Self::sandboxed(PathBuf::from(dir)),
            None => Self::real(),
        }
    }

    fn notify(&self) {
        if self.broadcast {
            notify_font_change();
        }
    }
}

/* ───────────────────── 注册表抽象 ───────────────────── */

pub trait Registry {
    fn set(&self, value_name: &str, file_name: &str) -> Result<(), CoreError>;
    fn remove(&self, value_name: &str) -> Result<(), CoreError>;
    fn exists(&self, value_name: &str) -> bool;
    /// 这条登记当前指向哪个文件；`None` 表示没有这条登记。
    ///
    /// 登记名由「字体族 + 样式 + 格式」拼成，和系统里已有的字体天然撞名。
    /// 安装/卸载都靠它判断"这条登记是不是我们的" —— 没有这个判断，
    /// 装一个同名字体就会覆盖用户原有字体的登记，卸载时还会把它删掉。
    fn get(&self, value_name: &str) -> Option<String>;
}

pub struct WindowsRegistry<'a> {
    pub path: &'a str,
}

#[cfg(target_os = "windows")]
impl Registry for WindowsRegistry<'_> {
    fn set(&self, value_name: &str, file_name: &str) -> Result<(), CoreError> {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let (key, _) = hkcu
            .create_subkey(self.path)
            .map_err(|error| CoreError::Io(format!("打开注册表失败：{error}")))?;
        key.set_value(value_name, &file_name.to_string())
            .map_err(|error| CoreError::Io(format!("写入注册表失败：{error}")))
    }

    fn remove(&self, value_name: &str) -> Result<(), CoreError> {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        let key = match hkcu.open_subkey_with_flags(self.path, winreg::enums::KEY_ALL_ACCESS) {
            Ok(value) => value,
            // 键都不存在，说明本来就没登记，视为成功
            Err(_) => return Ok(()),
        };
        match key.delete_value(value_name) {
            Ok(()) => Ok(()),
            Err(ref error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(CoreError::Io(format!("删除注册表值失败：{error}"))),
        }
    }

    fn exists(&self, value_name: &str) -> bool {
        self.get(value_name).is_some()
    }

    fn get(&self, value_name: &str) -> Option<String> {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        let key = RegKey::predef(HKEY_CURRENT_USER).open_subkey(self.path).ok()?;
        match key.get_value::<String, _>(value_name) {
            Ok(value) => Some(value),
            // 值存在但读不成字符串（类型不是 REG_SZ）：当成"别人的、读不出来"。
            // 用不可能匹配文件名的占位符 —— 宁可拒绝安装，也不覆盖看不明白的东西。
            Err(_) => key
                .get_raw_value(value_name)
                .ok()
                .map(|_| "<unreadable>".to_string()),
        }
    }
}

/// 不需要额外登记的平台（macOS）：字体目录本身就是登记表。
///
/// `exists` 恒为 true，对账时就不会去"补登记"一个并不存在的东西；
/// 文件在不在、哈希对不对，仍由 `reconcile` 照常检查。
pub struct PassiveRegistry;

impl Registry for PassiveRegistry {
    fn set(&self, _value_name: &str, _file_name: &str) -> Result<(), CoreError> {
        Ok(())
    }
    fn remove(&self, _value_name: &str) -> Result<(), CoreError> {
        Ok(())
    }
    fn exists(&self, _value_name: &str) -> bool {
        true
    }
    /// 这两边没有"登记名"这个概念，文件落盘即装好，谈不上撞名。
    fn get(&self, _value_name: &str) -> Option<String> {
        None
    }
}

/// 当前平台该用的登记方式。`path` 只对 Windows 注册表有意义。
///
/// 只有 Windows 需要"登记"这一步。macOS 由 fontd 监视 `~/Library/Fonts`，
/// Linux 由 fontconfig 扫用户字体目录 —— 这两边文件落盘就是装好了，
/// 所以用被动注册表（set/remove 都返回 Ok，exists 恒为 true）。
pub fn platform_registry(path: &str) -> Box<dyn Registry + '_> {
    #[cfg(target_os = "windows")]
    {
        Box::new(WindowsRegistry { path })
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
        Box::new(PassiveRegistry)
    }
}

/// 测试与预览用的内存注册表
#[derive(Default)]
pub struct MemoryRegistry {
    pub cells: std::cell::RefCell<std::collections::HashMap<String, String>>,
}

impl Registry for MemoryRegistry {
    fn set(&self, value_name: &str, file_name: &str) -> Result<(), CoreError> {
        self.cells
            .borrow_mut()
            .insert(value_name.to_string(), file_name.to_string());
        Ok(())
    }
    fn remove(&self, value_name: &str) -> Result<(), CoreError> {
        self.cells.borrow_mut().remove(value_name);
        Ok(())
    }
    fn exists(&self, value_name: &str) -> bool {
        self.cells.borrow().contains_key(value_name)
    }
    fn get(&self, value_name: &str) -> Option<String> {
        self.cells.borrow().get(value_name).cloned()
    }
}

/* ───────────────────── 计划与执行 ───────────────────── */

#[derive(Debug, Clone)]
pub struct InstallPlan {
    pub target: PathBuf,
    pub file_name: String,
    pub registry_value: String,
    pub hash: String,
}

fn registry_kind(format: Format) -> &'static str {
    match format {
        Format::Otf => "OpenType",
        _ => "TrueType",
    }
}

fn sanitize(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .trim_matches('-')
        .to_string()
}

/// 纯决策：不创建任何文件。真出问题也只会返回 Err。
pub fn plan_install(font: &Font, home: &FontHome) -> Result<InstallPlan, CoreError> {
    if font.source != Source::Custom {
        return Err(CoreError::Invalid(
            "只能安装来自自定义目录的字体".to_string(),
        ));
    }

    let source = Path::new(&font.file_path);
    if !source.is_file() {
        return Err(CoreError::Invalid(format!(
            "源文件不存在：{}",
            font.file_path
        )));
    }

    let bytes = std::fs::read(source)
        .map_err(|error| CoreError::Io(format!("读取源文件失败：{error}")))?;
    let hash = hash_bytes(&bytes);

    let extension = source
        .extension()
        .and_then(|ext| ext.to_str())
        .unwrap_or("ttf")
        .to_ascii_lowercase();

    // 文件名带哈希前缀：即使两个字体同名也互不覆盖
    let stem = sanitize(&font.ps_name);
    let stem = if stem.is_empty() {
        sanitize(&font.family)
    } else {
        stem
    };
    let file_name = format!("{}-{}.{}", stem, &hash[..8], extension);

    let registry_value = format!(
        "{} {} ({})",
        font.family,
        font.subfamily,
        registry_kind(font.format)
    );

    Ok(InstallPlan {
        target: home.font_dir.join(&file_name),
        file_name,
        registry_value,
        hash,
    })
}

/// 执行安装。任一步失败都会回滚已做的修改。
pub fn install(
    font: &Font,
    home: &FontHome,
    registry: &dyn Registry,
    manifest: &mut Manifest,
) -> Result<(), CoreError> {
    if manifest.owns(&font.id) {
        return Err(CoreError::Invalid("这个字体已经安装过了".to_string()));
    }

    let plan = plan_install(font, home)?;

    /*
     * 所有权校验：登记名已被别人的字体占用时**拒绝安装**。
     *
     * 登记名是「族名 样式 (格式)」拼的，和系统里已有字体天然撞名 ——
     * 直接 set 会覆盖用户原有字体的登记，让它指向我们的文件；之后卸载
     * 再把这条登记删掉，用户原来的字体就彻底失去登记了。
     *
     * 这里的判断放在最前面：还没建目录、没拷文件，拒绝就是干净拒绝。
     */
    if let Some(existing) = registry.get(&plan.registry_value) {
        if !existing.eq_ignore_ascii_case(&plan.file_name) {
            return Err(CoreError::Invalid(format!(
                "系统里已经有同名的字体登记「{}」，指向 {}。\
                 为了不覆盖你原有的字体，这次安装被拒绝 —— 请先卸载那款字体，或改用别的名字。",
                plan.registry_value, existing
            )));
        }
    }

    std::fs::create_dir_all(&home.font_dir)
        .map_err(|error| CoreError::Io(format!("创建字体目录失败：{error}")))?;

    // 先写临时文件再改名，避免中途失败留下半个字体
    let temporary = plan.target.with_extension("tmp");
    std::fs::copy(&font.file_path, &temporary)
        .map_err(|error| CoreError::Io(format!("复制失败：{error}")))?;
    std::fs::rename(&temporary, &plan.target)
        .map_err(|error| CoreError::Io(format!("落盘失败：{error}")))?;

    if let Err(error) = registry.set(&plan.registry_value, &plan.file_name) {
        // 注册表写失败就把文件删掉，不留"有文件没登记"的孤儿
        let _ = std::fs::remove_file(&plan.target);
        return Err(error);
    }

    manifest.insert(InstalledRecord {
        font_id: font.id.clone(),
        family: font.family.clone(),
        target: plan.target.to_string_lossy().to_string(),
        hash: plan.hash.clone(),
        registry_value: plan.registry_value.clone(),
        installed_at: now_millis(),
    });
    manifest.save()?;

    home.notify();
    Ok(())
}

/// 执行卸载。三重校验：清单里有没有、文件在不在、哈希对不对。
///
/// 顺序是**文件 → 注册表 → 清单**，从最容易失败的一步开始。
/// 文件删不掉（被其它程序占用）时就此打住，三样东西全都没动 —— 用户
/// 关掉占用的程序重试即可。反过来先删注册表的话，删文件失败会留下
/// "注册表没了、文件还在"的半截状态，那种状态最难解释也最难修。
pub fn uninstall(
    font_id: &str,
    home: &FontHome,
    registry: &dyn Registry,
    manifest: &mut Manifest,
) -> Result<(), CoreError> {
    let record = manifest
        .find(font_id)
        .cloned()
        .ok_or_else(|| CoreError::Invalid("这个字体不是本工具安装的，不会删除".to_string()))?;

    let target = PathBuf::from(&record.target);

    if target.exists() {
        let current = hash_file(&target)?;
        if current != record.hash {
            return Err(CoreError::Invalid(
                "磁盘上的文件与安装记录不一致，已跳过删除".to_string(),
            ));
        }
        // 直接删，不留备份：源文件一直在字体库里，想用随时重装。
        // 留着"回收站"只是白占磁盘 —— 没人会去翻一堆时间戳命名的副本。
        std::fs::remove_file(&target).map_err(|error| {
            CoreError::Io(format!(
                "删除字体文件失败（可能正被其它程序占用，关掉后重试）：{error}"
            ))
        })?;
    }

    // 只删属于我们的登记：这条登记名可能已经被别的字体接管了。
    // 无脑 remove 会把用户原有的字体登记一起删掉。
    if let Some(existing) = registry.get(&record.registry_value) {
        let ours = record
            .target
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or_default();
        if existing.eq_ignore_ascii_case(ours) {
            registry.remove(&record.registry_value)?;
        }
    }

    manifest.remove(font_id);
    manifest.save()?;

    home.notify();
    Ok(())
}

/// 对账：清单说"装了这个"，磁盘和注册表未必还这么认为。
///
/// 三种漂移，处理策略不同：
/// · 文件没了        → 从清单移除（用户手工删了，我们不该继续宣称装着）
/// · 文件被改过      → **保留**清单并只计数，让 UI 去提示，绝不擅自删除
/// · 注册表条目丢了  → 补登记（文件还在、哈希也对，这是可安全修复的）
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReconcileReport {
    pub missing: usize,
    pub drifted: usize,
    pub repaired: usize,
}

pub fn reconcile(
    registry: &dyn Registry,
    manifest: &mut Manifest,
) -> Result<ReconcileReport, CoreError> {
    let mut report = ReconcileReport::default();
    let mut dirty = false;

    for record in manifest.records().to_vec() {
        let target = PathBuf::from(&record.target);

        if !target.exists() {
            manifest.remove(&record.font_id);
            report.missing += 1;
            dirty = true;
            continue;
        }

        if hash_file(&target)? != record.hash {
            report.drifted += 1;
            continue;
        }

        if !registry.exists(&record.registry_value) {
            let file_name = target
                .file_name()
                .and_then(|name| name.to_str())
                .unwrap_or("font")
                .to_string();
            if registry.set(&record.registry_value, &file_name).is_ok() {
                report.repaired += 1;
            }
        }
    }

    if dirty {
        manifest.save()?;
    }
    Ok(report)
}

/// 通知系统字体表变了。
///
/// 用 `SendMessageTimeoutW` 而不是 `SendMessageW`：广播是同步的，
/// 只要有一个应用卡死，不设超时的版本会把安装操作一起拖死。
/// 收不收、怎么处理仍由各应用自己决定。
#[cfg(target_os = "windows")]
pub fn notify_font_change() {
    #[link(name = "user32")]
    extern "system" {
        fn SendMessageTimeoutW(
            hwnd: isize,
            msg: u32,
            wparam: usize,
            lparam: isize,
            flags: u32,
            timeout: u32,
            result: *mut usize,
        ) -> isize;
    }

    const HWND_BROADCAST: isize = 0xffff;
    const WM_FONTCHANGE: u32 = 0x001D;
    const SMTO_ABORTIFHUNG: u32 = 0x0002;
    const TIMEOUT_MS: u32 = 1000;

    let mut result: usize = 0;
    unsafe {
        SendMessageTimeoutW(
            HWND_BROADCAST,
            WM_FONTCHANGE,
            0,
            0,
            SMTO_ABORTIFHUNG,
            TIMEOUT_MS,
            &mut result,
        );
    }
}

/// macOS：fontd 监视 `~/Library/Fonts`，文件落盘即被系统登记，不需要广播。
#[cfg(target_os = "macos")]
pub fn notify_font_change() {}

/// Linux：文件落盘只是第一步，fontconfig 的缓存不会自己更新 ——
/// 不跑一次 `fc-cache`，新装的字体在其它程序里通常要等下次登录才出现。
///
/// 失败不返回 Err：字体本身已经装好了，刷新缓存失败只影响"立刻可见"，
/// 调用方不该因为这一步把整次安装判成失败。
#[cfg(all(unix, not(target_os = "macos")))]
pub fn notify_font_change() {
    match std::process::Command::new("fc-cache").arg("-f").output() {
        Ok(output) if output.status.success() => {}
        Ok(output) => eprintln!(
            "[font] fc-cache 退出码 {:?}：{}",
            output.status.code(),
            String::from_utf8_lossy(&output.stderr).trim()
        ),
        Err(error) => eprintln!("[font] 无法执行 fc-cache：{error}（新字体可能要重新登录后才可见）"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Axis, Category};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "fontnest-install-{name}-{}-{}",
            std::process::id(),
            now_millis()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn sample_font(dir: &Path, id: &str) -> Font {
        let path = dir.join(format!("{id}.ttf"));
        std::fs::write(&path, b"FAKE FONT BYTES").unwrap();
        Font {
            id: id.to_string(),
            family: "Test Family".to_string(),
            subfamily: "Regular".to_string(),
            full_name: "Test Family".to_string(),
            ps_name: "TestFamily-Regular".to_string(),
            category: Category::Sans,
            format: Format::Ttf,
            weight: 400,
            italic: false,
            variable: false,
            axes: Vec::<Axis>::new(),
            instance_count: 1,
            glyph_count: 100,
            scripts: vec!["Latn".to_string()],
            version: "1.0".to_string(),
            designer: "test".to_string(),
            foundry: "test".to_string(),
            year: 2024,
            license: "test".to_string(),
            source: Source::Custom,
            enabled: false,
            favorite: false,
            file_path: path.to_string_lossy().to_string(),
            size_bytes: 16,
            collection_index: 0,
        }
    }

    #[test]
    fn install_then_uninstall_roundtrip() {
        let root = scratch("roundtrip");
        let home = FontHome::sandboxed(root.join("home"));
        let registry = MemoryRegistry::default();
        let mut manifest = Manifest::load(root.join("installed.json"));

        let font = sample_font(&root, "font-a");
        install(&font, &home, &registry, &mut manifest).expect("安装应成功");

        let record = manifest.find("font-a").cloned().expect("清单应有记录");
        let target = PathBuf::from(&record.target);
        assert!(target.is_file(), "字体文件应已落地");
        assert!(registry.exists(&record.registry_value), "注册表应有值");
        assert!(manifest.owns("font-a"));

        // 清单里记的哈希必须等于磁盘文件
        assert_eq!(hash_file(&target).unwrap(), record.hash);

        uninstall("font-a", &home, &registry, &mut manifest).expect("卸载应成功");
        assert!(!target.exists(), "原位置不应再有文件");
        assert!(!registry.exists(&record.registry_value), "注册表值应被删除");
        assert!(!manifest.owns("font-a"));

        // 文件是真删了，不是挪到别处：字体目录里不该剩下任何东西
        let leftover = std::fs::read_dir(&home.font_dir)
            .map(|entries| entries.count())
            .unwrap_or(0);
        assert_eq!(leftover, 0, "卸载后字体目录应当为空");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 登记名撞上别人的字体时必须拒绝安装。
    ///
    /// 登记名是「族名 样式 (格式)」拼的，和系统里已有字体天然撞名。
    /// 以前直接 set 会覆盖用户原有字体的登记，卸载时还会把它删掉 ——
    /// 用户原有的字体就彻底失去登记了。
    #[test]
    fn install_refuses_a_registry_name_owned_by_someone_else() {
        let root = scratch("collide");
        let home = FontHome::sandboxed(root.join("home"));
        let registry = MemoryRegistry::default();
        let mut manifest = Manifest::load(root.join("installed.json"));

        let font = sample_font(&root, "font-collide");
        let plan = plan_install(&font, &home).expect("应当能规划");

        // 用户自己的字体已经占了这个登记名
        registry
            .set(&plan.registry_value, "UserOwnedFont.ttf")
            .unwrap();

        let error = install(&font, &home, &registry, &mut manifest)
            .expect_err("登记名被占用时安装应当被拒绝");
        assert!(
            error.to_string().contains("登记"),
            "错误信息要说清楚原因：{error}"
        );

        // 用户原有的登记必须原样保留
        assert_eq!(
            registry.get(&plan.registry_value).as_deref(),
            Some("UserOwnedFont.ttf"),
            "绝不能覆盖别人的登记"
        );
        assert!(!manifest.owns("font-collide"), "清单不该有记录");
        assert!(!plan.target.exists(), "被拒绝的安装不该留下任何文件");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 卸载只删自己的登记：登记名被别的字体接管后，不能顺手删掉它。
    #[test]
    fn uninstall_keeps_a_registry_name_that_points_elsewhere() {
        let root = scratch("takenover");
        let home = FontHome::sandboxed(root.join("home"));
        let registry = MemoryRegistry::default();
        let mut manifest = Manifest::load(root.join("installed.json"));

        let font = sample_font(&root, "font-b");
        install(&font, &home, &registry, &mut manifest).expect("安装应成功");
        let record = manifest.find("font-b").cloned().expect("清单应有记录");
        let target = PathBuf::from(&record.target);

        // 模拟"这条登记后来被别人的字体接管了"
        registry
            .set(&record.registry_value, "SomeoneElse.ttf")
            .unwrap();

        uninstall("font-b", &home, &registry, &mut manifest).expect("卸载应成功");

        assert_eq!(
            registry.get(&record.registry_value).as_deref(),
            Some("SomeoneElse.ttf"),
            "别人的登记不能被我们删掉"
        );
        assert!(!target.exists(), "我们自己的文件仍然要删除");
        assert!(!manifest.owns("font-b"), "清单记录应当清掉");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 文件被占用时必须**整体放弃**：三样东西一个都不能动。
    /// 半截状态（注册表删了、文件还在）比卸载失败难收拾得多。
    #[cfg(target_os = "windows")]
    #[test]
    fn uninstall_reports_a_locked_file_and_changes_nothing() {
        use std::os::windows::fs::OpenOptionsExt;

        let root = scratch("locked");
        let home = FontHome::sandboxed(root.join("home"));
        let registry = PassiveRegistry;
        let mut manifest = Manifest::load(root.join("installed.json"));

        let font = sample_font(&root, "font-locked");
        install(&font, &home, &registry, &mut manifest).expect("安装应成功");
        let record = manifest.find("font-locked").cloned().expect("清单应有记录");
        let target = PathBuf::from(&record.target);

        // 只允许别人**读**、不允许删 —— 这就是字体被程序占用时的真实状态：
        // 哈希校验过得去，remove_file 会被拒绝。用它验证"删不动就整体放弃"。
        const FILE_SHARE_READ: u32 = 0x1;
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ)
            .open(&target)
            .expect("应能打开目标文件");

        let error = uninstall("font-locked", &home, &registry, &mut manifest)
            .expect_err("文件被占用时卸载应当失败");
        assert!(
            error.to_string().contains("占用"),
            "错误信息要让人看懂发生了什么：{error}"
        );

        assert!(target.is_file(), "文件不能动");
        assert!(registry.exists(&record.registry_value), "注册表值必须还在");
        assert!(manifest.owns("font-locked"), "清单记录必须还在");
        assert_eq!(manifest.find("font-locked").unwrap().hash, record.hash);

        drop(lock);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn passive_registry_roundtrip_and_reconcile() {
        let root = scratch("passive");
        let home = FontHome::sandboxed(root.join("home"));
        let registry = PassiveRegistry;
        let mut manifest = Manifest::load(root.join("installed.json"));

        let font = sample_font(&root, "font-p");
        install(&font, &home, &registry, &mut manifest).expect("安装应成功");
        let target = PathBuf::from(&manifest.find("font-p").unwrap().target);
        assert!(target.is_file());

        // 目录即登记表：对账不应试图"修复"任何东西
        let report = reconcile(&registry, &mut manifest).unwrap();
        assert_eq!((report.missing, report.drifted, report.repaired), (0, 0, 0));

        uninstall("font-p", &home, &registry, &mut manifest).expect("卸载应成功");
        assert!(!target.exists());
        assert!(!manifest.owns("font-p"));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_installs_into_user_library_fonts() {
        let home = FontHome::real();
        assert!(home.font_dir.ends_with("Library/Fonts"));
        assert!(home.font_dir.starts_with(crate::paths::home_dir().unwrap()));
    }

    /// 回归：Linux 的安装落点曾经是 `sandboxed(PathBuf::from("."))`，
    /// 也就是**当前工作目录**下的 `Fonts/` —— 既装不进系统，还会在工作目录留垃圾。
    #[cfg(all(unix, not(target_os = "macos")))]
    #[test]
    fn linux_installs_into_user_font_dir_not_cwd() {
        let home = FontHome::real();

        assert!(
            home.font_dir.is_absolute(),
            "字体目录必须是绝对路径，否则会落到进程的当前工作目录：{}",
            home.font_dir.display()
        );
        assert_eq!(home.font_dir, crate::paths::user_font_dir());
        assert!(home.font_dir.ends_with("fonts"));
    }

    /// 回归：非 Windows 平台的注册表必须是"被动"的。
    /// 早先 Linux 拿到的是那个一律返回 unsupported 的 Windows 注册表桩，
    /// 导致安装/卸载在这个平台整体不可用。
    #[cfg(not(target_os = "windows"))]
    #[test]
    fn non_windows_registry_is_passive() {
        let registry = platform_registry("");
        assert!(registry.set("Family Regular (TrueType)", "f.ttf").is_ok());
        assert!(registry.remove("Family Regular (TrueType)").is_ok());
        assert!(registry.exists("Family Regular (TrueType)"));
    }

    #[test]
    fn refuses_to_touch_non_custom_fonts() {
        let root = scratch("system");
        let home = FontHome::sandboxed(root.join("home"));
        let mut font = sample_font(&root, "sys-font");
        font.source = Source::System;

        let error = plan_install(&font, &home).expect_err("系统字体不应被安装");
        assert!(matches!(error, CoreError::Invalid(_)));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_uninstall_of_unknown_id() {
        let root = scratch("unknown");
        let home = FontHome::sandboxed(root.join("home"));
        let registry = MemoryRegistry::default();
        let mut manifest = Manifest::load(root.join("installed.json"));

        let error = uninstall("ghost", &home, &registry, &mut manifest)
            .expect_err("清单外的 id 必须拒绝");
        assert!(matches!(error, CoreError::Invalid(_)));

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn refuses_uninstall_when_file_was_replaced() {
        let root = scratch("tampered");
        let home = FontHome::sandboxed(root.join("home"));
        let registry = MemoryRegistry::default();
        let mut manifest = Manifest::load(root.join("installed.json"));

        let font = sample_font(&root, "font-b");
        install(&font, &home, &registry, &mut manifest).unwrap();

        let record = manifest.find("font-b").unwrap().clone();
        let target = PathBuf::from(&record.target);
        // 模拟用户手工覆盖了这个文件
        std::fs::write(&target, b"DIFFERENT BYTES").unwrap();

        let error = uninstall("font-b", &home, &registry, &mut manifest)
            .expect_err("哈希不符必须拒绝删除");
        assert!(matches!(error, CoreError::Invalid(_)));
        assert!(target.exists(), "拒绝时不得删除文件");
        assert!(manifest.owns("font-b"), "记录也不应被移除");

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn double_install_is_rejected() {
        let root = scratch("double");
        let home = FontHome::sandboxed(root.join("home"));
        let registry = MemoryRegistry::default();
        let mut manifest = Manifest::load(root.join("installed.json"));

        let font = sample_font(&root, "font-c");
        install(&font, &home, &registry, &mut manifest).unwrap();
        assert!(install(&font, &home, &registry, &mut manifest).is_err());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn manifest_roundtrip_and_target_paths() {        let root = scratch("manifest");
        let path = root.join("installed.json");
        let mut manifest = Manifest::load(path.clone());
        manifest.insert(InstalledRecord {
            font_id: "x".to_string(),
            family: "X".to_string(),
            target: "C:/fonts/x.ttf".to_string(),
            hash: "abc".to_string(),
            registry_value: "X (TrueType)".to_string(),
            installed_at: 1,
        });
        manifest.save().unwrap();

        let reloaded = Manifest::load(path);
        assert!(reloaded.owns("x"));
        assert!(reloaded.target_paths().contains("C:/fonts/x.ttf"));

        let _ = std::fs::remove_dir_all(&root);
    }

    /// 真注册表实现只在自建沙箱子键上验证，绝不碰真实的 Fonts 键。
    #[test]
    #[cfg(target_os = "windows")]
    fn windows_registry_writes_and_removes() {
        use winreg::enums::HKEY_CURRENT_USER;
        use winreg::RegKey;

        const SANDBOX: &str = "Software\\FontNestSandbox\\Fonts";
        const VALUE: &str = "FontNest Probe (TrueType)";

        let registry = WindowsRegistry { path: SANDBOX };
        let _ = registry.remove(VALUE);

        registry.set(VALUE, "probe.ttf").expect("写注册表应成功");
        assert!(registry.exists(VALUE), "值应存在");

        registry.remove(VALUE).expect("删注册表应成功");
        assert!(!registry.exists(VALUE), "值应被删除");

        // 清理整个测试子键，不在用户注册表里留垃圾
        let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(SANDBOX);
    }
}
