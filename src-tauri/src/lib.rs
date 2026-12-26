//! Daily Books v3 桌面端（Tauri 2）。
//!
//! - 前端所有后端操作走统一命令 `api(method, params)`；
//! - 关闭窗口只隐藏到托盘（托盘保活），托盘菜单可显示主窗口 / 立即备份 / 退出；
//! - 启动时检查当天自动备份（失败静默，不影响启动）。

use dailybooks_service::AppService;
use serde_json::{json, Value};
use std::sync::Arc;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{Manager, State, WindowEvent};

struct AppState {
    svc: Arc<AppService>,
}

/// 统一后端入口：永不 panic，错误以 `{ok:false,error}` 返回。
#[tauri::command]
fn api(state: State<'_, AppState>, method: String, params: Option<Value>) -> Value {
    let params = params.unwrap_or_else(|| json!({}));
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        state.svc.dispatch(&method, &params)
    })) {
        Ok(v) => v,
        Err(_) => json!({"ok": false, "error": "后端内部错误（已捕获）"}),
    }
}

fn show_main(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

pub fn run() {
    tauri::Builder::default()
        .setup(|app| {
            let svc = AppService::new(None).map_err(|e| -> Box<dyn std::error::Error> {
                Box::new(std::io::Error::new(std::io::ErrorKind::Other, e))
            })?;
            let svc = Arc::new(svc);
            app.manage(AppState { svc: svc.clone() });

            // ---- 托盘保活 ----
            let show_item = MenuItem::with_id(app, "show", "显示主窗口", true, None::<&str>)?;
            let backup_item = MenuItem::with_id(app, "backup", "立即备份", true, None::<&str>)?;
            let quit_item = MenuItem::with_id(app, "quit", "退出", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&show_item, &backup_item, &quit_item])?;

            let mut tray_builder = TrayIconBuilder::with_id("main")
                .menu(&menu)
                .tooltip("每日书单 Daily Books")
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "show" => show_main(app),
                    "backup" => {
                        let svc = app.state::<AppState>().svc.clone();
                        std::thread::spawn(move || {
                            let _ = svc.dispatch("backup.local.create", &json!({"manual": true}));
                        });
                    }
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, event| {
                    if let TrayIconEvent::Click {
                        button: MouseButton::Left,
                        button_state: MouseButtonState::Up,
                        ..
                    } = event
                    {
                        show_main(tray.app_handle());
                    }
                });
            if let Some(icon) = app.default_window_icon() {
                tray_builder = tray_builder.icon(icon.clone());
            }
            let _tray = tray_builder.build(app)?;

            // ---- 启动时自动备份（当天没备份过才做；后台线程，不阻塞窗口）----
            let start_svc = svc.clone();
            std::thread::spawn(move || {
                let settings = start_svc.dispatch("settings.get", &json!({}));
                let enabled = settings
                    .get("settings")
                    .and_then(|s| s.get("backup_enabled"))
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                if enabled {
                    let _ = start_svc.dispatch("backup.local.create", &json!({"manual": false}));
                }
            });

            Ok(())
        })
        .on_window_event(|window, event| {
            if let WindowEvent::CloseRequested { api, .. } = event {
                // 关闭窗口只隐藏到托盘，进程继续存活（托盘保活）。
                api.prevent_close();
                let _ = window.hide();
            }
        })
        .invoke_handler(tauri::generate_handler![api])
        .run(tauri::generate_context!())
        .expect("启动 Daily Books 桌面端失败");
}
