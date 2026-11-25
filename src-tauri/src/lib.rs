mod commands;

use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use fontnest_core::Library;
use tauri::http::{Request, Response};
use tauri::{Emitter, Manager};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, Shortcut, ShortcutState};

/// 全局热键。选 Control+Alt+Q：Control 与 Alt 相邻，单手按得到。
///
/// 早先是 Control+Alt+F —— 那个组合会被 QQ 截图抢走，注册直接失败，
/// 用户截完图按快捷键没有任何反应。
///
/// 这个字符串**必须能被 tauri-plugin-global-shortcut 解析**，
/// 所以只能用 ASCII 写法；⌃⌥Q 那种符号是 `HOTKEY_LABEL` 的事。
pub const HOTKEY_ACCELERATOR: &str = "Ctrl+Alt+Q";

/// 界面上显示的写法。macOS 惯例用符号，**只用于显示，绝不拿去解析**。
///
/// 也不换成 ⌘⌥Q：全局热键会从所有应用手里抢走这个组合，而 ⌘⌥Q 在很多
/// App 里是「退出」。这里只改显示写法，实际键位仍是 Ctrl+Alt。
#[cfg(not(target_os = "macos"))]
pub const HOTKEY_LABEL: &str = HOTKEY_ACCELERATOR;
#[cfg(target_os = "macos")]
pub const HOTKEY_LABEL: &str = "⌃⌥Q";

/// 预览图的最大宽度。够看清是不是抓对了，又不会把事件 payload 撑肥。
const PREVIEW_WIDTH: u32 = 480;

/// 一张留在内存里的剪贴板截图。
///
/// 不写临时文件：屏幕内容可能包含任何东西，不该在磁盘上留下痕迹，
/// 而且那会破坏"只动字体和 AppData"这条既有边界。
pub struct ClipFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// 全局状态。用 `Mutex` 而不是 `RwLock`：扫描本身要 &mut，
/// 而调用频率很低（一次启动 + 手动刷新），锁竞争不是瓶颈。
pub struct AppState {
    pub library: Mutex<Library>,
    /// 等前端输入文字期间，截图先停在这里
    pub clip_frame: Mutex<Option<ClipFrame>>,
    /// 热键是否注册成功。失败必须能告诉用户 —— 静默失联比不支持更糟
    pub hotkey_ready: AtomicBool,
}

pub fn run() {
    let builder = tauri::Builder::default();

    /*
     * 单实例锁（仅正式构建）。
     *
     * 全局热键是**进程独占的系统资源**：用户再双击一次图标，第二个实例
     * register 同一个 Ctrl+Alt+Q 必然失败，日志里就是那句
     * "HotKey already registered"。第二份实例本身也没有意义 ——
     * 它只是又一个空窗口，却会跟第一个抢同一个热键。
     *
     * 所以第二次启动时直接激活已有窗口再退出。
     *
     * dev 下刻意不启用：`tauri dev` 重建 Rust 时会重启应用，如果上一份
     * 进程还没退干净，单实例锁会让新代码永远起不来，只能看到旧窗口。
     */
    #[cfg(not(debug_assertions))]
    {
        builder = builder.plugin(tauri_plugin_single_instance::init(|app, _argv, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.unminimize();
                let _ = window.show();
                let _ = window.set_focus();
            }
        }));
    }

    builder
        .plugin(tauri_plugin_dialog::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                // 只认按下那一刻：长按会连着来 Pressed/Released，
                // 每一下都去读剪贴板会让热键"粘手"
                .with_handler(|app, _shortcut, event| {
                    if matches!(event.state(), ShortcutState::Pressed) {
                        on_hotkey(app);
                    }
                })
                .build(),
        )
        .manage(AppState {
            library: Mutex::new(Library::new()),
            clip_frame: Mutex::new(None),
            hotkey_ready: AtomicBool::new(false),
        })
        .setup(|app| {
            // 注册放这里而不是插件 Builder 的 with_shortcut：只有这样才能
            // 拿到失败原因。热键被别的软件占用是常见情况，必须能落到 UI 上。
            //
            // 键位从 HOTKEY_ACCELERATOR 解析，别在这里另写一份 ——
            // 早先字符串写着 Ctrl+Alt+F、这里写死 Code::KeyF，两处一旦不同步，
            // 界面显示的和实际生效的就会对不上。
            let parsed = HOTKEY_ACCELERATOR.parse::<Shortcut>();
            let ready = match parsed {
                Ok(hotkey) => match app.handle().global_shortcut().register(hotkey) {
                    Ok(()) => true,
                    Err(error) => {
                        // 最常见的原因是两个 FontNest 同时在跑（见上面的单实例锁），
                        // 其次是别的软件已经占了这个组合。日志要把这两条说出来，
                        // 否则用户只看到一句英文报错。
                        eprintln!(
                            "[hotkey] 注册 {HOTKEY_LABEL} 失败：{error}。\
                             常见原因是已有另一个 FontNest 实例在运行，\
                             或该组合被其它软件占用。"
                        );
                        false
                    }
                },
                Err(error) => {
                    // 常量写错了是编码期问题，不该静默变成"热键没反应"
                    eprintln!("[hotkey] 快捷键写法无效 {HOTKEY_ACCELERATOR}：{error}");
                    false
                }
            };
            app.state::<AppState>()
                .hotkey_ready
                .store(ready, Ordering::Relaxed);
            Ok(())
        })
        // 字体文件通过自定义协议提供给 WebView，走 @font-face 渲染。
        // 只接受"字体 id"，由库反查真实路径 —— 不存在任意文件读取面。
        .register_uri_scheme_protocol("font", |ctx, request| {
            serve_font(ctx.app_handle(), &request)
        })
        .invoke_handler(tauri::generate_handler![
            commands::list_fonts,
            commands::scan_fonts,
            commands::set_favorite,
            commands::set_enabled,
            commands::reveal_font,
            commands::get_custom_dirs,
            commands::add_custom_dir,
            commands::remove_custom_dir,
            commands::reconcile_fonts,
            commands::list_collections,
            commands::create_collection,
            commands::rename_collection,
            commands::delete_collection,
            commands::set_collection_fonts,
            commands::recognize_image_preview,
            commands::recognize_fonts,
            commands::read_ocr_image,
            commands::read_ocr_image_from_clipboard,
            commands::preview_ink,
            commands::recognize_fonts_from_clipboard,
            commands::preview_ink_from_clipboard,
            commands::clipboard_image_preview,
            commands::get_ui_state,
            commands::save_ui_state,
            commands::catalog_list,
            commands::catalog_fetch,
            commands::catalog_remove,
            commands::import_font_files,
            commands::app_status,
        ])
        // macOS 惯例：点红灯 / ⌘W 只是收起窗口，App 留在 Dock 里，⌘Q 才退出。
        // 对 FontNest 尤其重要：全局热键要靠进程活着，窗口一关就退出的话，
        // 用户截完图按 ⌃⌥Q 不会有任何反应。
        .on_window_event(|window, event| {
            #[cfg(target_os = "macos")]
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                api.prevent_close();
                let _ = window.hide();
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (window, event);
        })
        .build(tauri::generate_context!())
        .expect("FontNest 启动失败")
        .run(|app, event| {
            // 点 Dock 图标时把收起的窗口叫回来
            #[cfg(target_os = "macos")]
            if let tauri::RunEvent::Reopen {
                has_visible_windows: false,
                ..
            } = event
            {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            #[cfg(not(target_os = "macos"))]
            let _ = (app, event);
        });
}

/// 热键按下时做的事：抓剪贴板 → 存起来 → 通知前端 → 把窗口叫到前面。
///
/// 顺序有讲究：**先抓再通知**。反过来的话，前端可能先开始渲染"读取中"，
/// 而用户此刻又复制了别的东西，抓到的就不是他以为的那一张。
fn on_hotkey(app: &tauri::AppHandle) {
    let frame = commands::capture_clipboard();

    let notice = match &frame {
        Some(clip) => CaptureNotice {
            has_image: true,
            width: clip.width,
            height: clip.height,
            preview: preview_data_url(clip.width, clip.height, &clip.rgba),
        },
        None => CaptureNotice {
            has_image: false,
            width: 0,
            height: 0,
            preview: String::new(),
        },
    };

    if let Ok(mut slot) = app.state::<AppState>().clip_frame.lock() {
        *slot = frame;
    }

    // 预览失败不该拦着流程：前端拿不到 preview 就只显示尺寸
    let _ = app.emit("recognize-capture", notice);

    // 窗口可能被最小化或被别的窗口埋着。不叫到前面，用户会以为热键没反应。
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.unminimize();
        let _ = window.show();
        let _ = window.set_focus();
    }
}

fn preview_data_url(width: u32, height: u32, rgba: &[u8]) -> String {
    use base64::Engine as _;

    match fontnest_core::preview_png(width, height, rgba, PREVIEW_WIDTH) {
        Ok(png) => format!(
            "data:image/png;base64,{}",
            base64::engine::general_purpose::STANDARD.encode(png)
        ),
        Err(error) => {
            eprintln!("[hotkey] 预览图生成失败：{error}");
            String::new()
        }
    }
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct CaptureNotice {
    has_image: bool,
    width: u32,
    height: u32,
    preview: String,
}

fn mime_for(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .as_deref()
    {
        Some("otf") => "font/otf",
        Some("ttc") | Some("otc") => "font/collection",
        _ => "font/ttf",
    }
}

fn not_found() -> Response<Vec<u8>> {
    Response::builder()
        .status(404)
        .header("Access-Control-Allow-Origin", "*")
        .body(Vec::new())
        .expect("构造 404 响应不应失败")
}

fn serve_font(app: &tauri::AppHandle, request: &Request<Vec<u8>>) -> Response<Vec<u8>> {
    // 路径形如 /<font-id>，可能带查询串；id 是十六进制，无需 URL 解码
    let raw = request.uri().path().trim_start_matches('/');
    let id = raw.split(['?', '#']).next().unwrap_or("").trim();
    if id.is_empty() || id.len() > 64 {
        return not_found();
    }

    let (file_path, mime) = {
        let state = app.state::<AppState>();
        let library = match state.library.lock() {
            Ok(value) => value,
            Err(_) => return not_found(),
        };
        match library.font(id) {
            Some(font) => {
                let path = Path::new(&font.file_path);
                (path.to_path_buf(), mime_for(path))
            }
            None => return not_found(),
        }
    };

    let bytes = match std::fs::read(&file_path) {
        Ok(value) => value,
        Err(error) => {
            eprintln!("[font://] 读取失败 {}: {error}", file_path.display());
            return not_found();
        }
    };

    // 跨源字体必须给 CORS，否则 WebView 会静默丢弃这个 @font-face
    Response::builder()
        .status(200)
        .header("Content-Type", mime)
        .header("Access-Control-Allow-Origin", "*")
        .header("Cache-Control", "no-store")
        .body(bytes)
        .unwrap_or_else(|_| not_found())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 这个常量写错的表现是"热键静默失效"—— 没有报错弹窗，只有一行日志。
    /// 编译期抓不到，只能靠这条测试兜住。
    #[test]
    fn hotkey_accelerator_parses_to_control_alt_q() {
        use tauri_plugin_global_shortcut::{Code, Modifiers};

        let parsed = HOTKEY_ACCELERATOR
            .parse::<Shortcut>()
            .unwrap_or_else(|error| panic!("{HOTKEY_ACCELERATOR} 解析失败：{error}"));

        // 光"能解析"不够：Ctrl+Alt+W 也能解析，但那是错的键
        assert_eq!(parsed.key, Code::KeyQ);
        assert!(parsed.mods.contains(Modifiers::CONTROL));
        assert!(parsed.mods.contains(Modifiers::ALT));
    }

    /// 界面上显示的那份不能是空的，否则提示里会出现「按  直接打开」。
    #[test]
    fn hotkey_label_is_not_empty() {
        assert!(!HOTKEY_LABEL.trim().is_empty());
    }
}
