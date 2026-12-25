#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod analysis;
mod analysis_cache;
mod aucdtect;
mod audio;
mod cover;
mod decode;
mod details;
#[cfg(windows)]
mod hotkeys;
mod library;
#[cfg(windows)]
mod output;
mod spectrogram;
mod storage;
mod sylt;
mod tags;

use std::sync::atomic::{AtomicBool, Ordering};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, WindowEvent,
};
use tauri_plugin_dialog::DialogExt;

static READY: AtomicBool = AtomicBool::new(false);
static MINIMIZED: AtomicBool = AtomicBool::new(false);

#[cfg(windows)]
fn rounded_corners(app: &AppHandle) -> tauri::Result<()> {
    use std::ffi::c_void;
    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            attr: u32,
            value: *const c_void,
            size: u32,
        ) -> i32;
    }
    let hwnd = app
        .get_webview_window("main")
        .expect("main window")
        .hwnd()?;
    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    let round = 2u32;
    // SAFETY: DWM copies this four-byte preference during the call on our live window.
    let status = unsafe {
        DwmSetWindowAttribute(
            hwnd.0 as _,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            std::ptr::from_ref(&round).cast(),
            std::mem::size_of_val(&round) as u32,
        )
    };
    if status < 0 {
        eprintln!("DWM corner preference unavailable: {status:#x}");
    }
    Ok(())
}

fn visibility(app: &AppHandle, toggle: bool) -> tauri::Result<()> {
    if !READY.load(Ordering::Acquire) {
        return Ok(());
    }
    let win = app.get_webview_window("main").expect("main window");
    if toggle && win.is_visible()? && !win.is_minimized()? {
        win.hide()
    } else {
        if win.is_minimized()? {
            win.unminimize()?;
        }
        win.emit("restore", ())?;
        win.show()?;
        win.set_focus()
    }
}

fn report(result: tauri::Result<()>) {
    if let Err(error) = result {
        eprintln!("{error}");
    }
}

#[tauri::command]
fn ready(app: AppHandle) -> Result<(), String> {
    let win = app.get_webview_window("main").expect("main window");
    if !READY.load(Ordering::Acquire) && storage::start_maximized(&win.as_ref().window()) {
        report(win.maximize());
    }
    READY.store(true, Ordering::Release);
    visibility(&app, false).map_err(|e| e.to_string())
}

#[tauri::command]
async fn quit(app: AppHandle) -> Result<(), String> {
    let win = app.get_webview_window("main").expect("main window");
    storage::save_window(&win.as_ref().window(), true).map_err(|e| e.to_string())?;
    analysis_cache::shutdown().await;
    audio::release(&app.state::<std::sync::mpsc::Sender<audio::Command>>())
        .await
        .map_err(|e| e.to_string())?;
    app.exit(0);
    Ok(())
}

#[tauri::command]
async fn pick_folder(app: AppHandle, tools: Option<bool>) -> Result<Option<String>, String> {
    tauri::async_runtime::spawn_blocking(move || {
        app.dialog()
            .file()
            .set_title(if tools == Some(true) {
                "选择工具目录"
            } else {
                "选择音乐文件夹"
            })
            .blocking_pick_folder()
            .map(|f| {
                f.into_path()
                    .map(|p| p.to_string_lossy().into_owned())
                    .map_err(|e| e.to_string())
            })
            .transpose()
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn reveal(path: String) -> Result<(), String> {
    let target = std::path::Path::new(&path);
    if !target.is_absolute() {
        return Err("路径无效".into());
    }
    let mut cmd = std::process::Command::new("explorer.exe");
    if target.is_file() {
        cmd.args(["/select,", &path]);
    } else if target.is_dir() {
        cmd.arg(&path);
    } else {
        return Err("路径不存在".into());
    }
    cmd.spawn().map(|_| ()).map_err(|e| e.to_string())
}

fn tray(app: &AppHandle) -> tauri::Result<()> {
    let item =
        |id: &'static str, name: &'static str| MenuItem::with_id(app, id, name, true, None::<&str>);
    let toggle = item("window", "显示 / 隐藏")?;
    let play = item("toggle", "播放 / 暂停")?;
    let prev = item("prev", "上一首")?;
    let next = item("next", "下一首")?;
    let exit = item("quit", "退出")?;
    let menu = Menu::with_items(app, &[&toggle, &play, &prev, &next, &exit])?;
    TrayIconBuilder::new()
        .icon(app.default_window_icon().expect("bundled icon").clone())
        .tooltip("RoayMusic")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            let action = event.id.as_ref();
            if action == "window" {
                report(visibility(app, true));
            } else if action == "quit" && !READY.load(Ordering::Acquire) {
                app.exit(0);
            } else {
                report(app.emit("transport", action));
            }
        })
        .on_tray_icon_event(|icon, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                report(visibility(icon.app_handle(), true));
            }
        })
        .build(app)?;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let portable = storage::portable_paths(&std::env::current_exe()?)?;
    let webview_dir = portable.as_ref().map(storage::Paths::webview_dir);
    #[cfg(windows)]
    if let Some(dir) = &webview_dir {
        std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", dir);
    }

    // Build the configured window after setting its data directory and asset scope.
    let mut context = tauri::generate_context!();
    let main = context
        .config_mut()
        .app
        .windows
        .iter_mut()
        .find(|window| window.label == "main")
        .expect("main window");
    main.create = false;
    let main = main.clone();
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| {
            report(visibility(app, false))
        }))
        .plugin(tauri_plugin_dialog::init())
        .setup(move |app| {
            let paths = storage::Paths::resolve(app.handle(), portable)?;
            let scope = app.asset_protocol_scope();
            scope.allow_directory(&paths.covers, true)?;
            scope.allow_directory(&paths.analysis, true)?;
            app.manage(paths);
            let mut window = tauri::WebviewWindowBuilder::from_config(app, &main)?;
            if let Some(dir) = webview_dir {
                window = window.data_directory(dir);
            }
            let win = window.build()?;
            storage::restore_window(&win.as_ref().window())?;
            #[cfg(windows)]
            rounded_corners(app.handle())?;
            tray(app.handle())?;
            #[cfg(windows)]
            {
                app.manage(hotkeys::Service::start(app.handle().clone())?);
                app.manage(output::Live::default());
            }
            app.manage(audio::start(app.handle().clone())?);
            Ok(())
        })
        .on_window_event(|window, event| {
            if READY.load(Ordering::Acquire)
                && window.label() == "main"
                && matches!(
                    event,
                    WindowEvent::Resized(_)
                        | WindowEvent::Moved(_)
                        | WindowEvent::CloseRequested { .. }
                )
            {
                if let Err(e) = storage::save_window(
                    window,
                    matches!(event, WindowEvent::CloseRequested { .. }),
                ) {
                    eprintln!("Window save failed: {e}");
                }
            }
            if let WindowEvent::Resized(size) = event {
                let minimized =
                    size.width == 0 || size.height == 0 || window.is_minimized().unwrap_or(false);
                if MINIMIZED.swap(minimized, Ordering::AcqRel) && !minimized {
                    report(window.emit("restore", ()));
                }
            }
        })
        .invoke_handler(tauri::generate_handler![
            ready,
            quit,
            pick_folder,
            reveal,
            analysis_cache::analyze_track,
            analysis_cache::cancel_analysis,
            analysis_cache::save_spectrogram,
            analysis_cache::analysis_cache_stats,
            analysis_cache::clear_analysis_cache,
            aucdtect::inspect_tools,
            aucdtect::open_tools_dir,
            storage::load,
            storage::save,
            library::scan,
            library::prune_missing,
            library::modification_times,
            library::lyrics,
            details::track_details,
            details::pick_attachment,
            details::save_cover,
            details::sibling_lyrics,
            details::save_details,
            #[cfg(windows)]
            hotkeys::configure_hotkeys,
            #[cfg(windows)]
            output::output_devices,
            #[cfg(windows)]
            output::output_plugins,
            #[cfg(windows)]
            output::open_output_dir,
            #[cfg(windows)]
            output::output_status,
            audio::control,
            audio::pause_snapshot
        ])
        .build(context)?
        .run(|app, event| {
            #[cfg(windows)]
            if matches!(event, tauri::RunEvent::Exit) {
                app.state::<hotkeys::Service>().shutdown()
            }
        });
    Ok(())
}
