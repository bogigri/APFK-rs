mod commands;
mod proxy;
mod state;
mod uri;
mod xray;

use state::Shared;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::Duration;
use tauri::menu::{Menu, MenuItem};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Emitter, Manager, RunEvent, WindowEvent};

fn toggle_window(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        if window.is_visible().unwrap_or(false) {
            let _ = window.hide();
        } else {
            let _ = window.show();
            let _ = window.set_focus();
        }
    }
}

fn create_tray(app: &AppHandle) -> tauri::Result<()> {
    let show = MenuItem::with_id(app, "show", "Открыть APFK", true, None::<&str>)?;
    let toggle = MenuItem::with_id(
        app,
        "toggle",
        "Подключиться / Отключиться",
        true,
        None::<&str>,
    )?;
    let logs = MenuItem::with_id(app, "logs", "Показать лог", true, None::<&str>)?;
    let quit = MenuItem::with_id(app, "quit", "Выход", true, None::<&str>)?;
    let menu = Menu::with_items(app, &[&show, &toggle, &logs, &quit])?;

    let mut builder = TrayIconBuilder::with_id("main")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .tooltip("APFK — Отключено");
    if let Some(icon) = app.default_window_icon().cloned() {
        builder = builder.icon(icon);
    }

    builder
        .on_menu_event(|app, event| match event.id().as_ref() {
            "show" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
            }
            "toggle" => {
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let shared = app.state::<Arc<Shared>>().inner().clone();
                    let running = {
                        let rt = shared.rt.lock().unwrap();
                        rt.status == "running"
                    };
                    let result = if running {
                        xray::stop(&app, &shared).await
                    } else {
                        xray::start(&app, &shared).await
                    };
                    if let Err(err) = result {
                        state::log_line(&app, &shared, "err", err);
                    }
                });
            }
            "logs" => {
                if let Some(window) = app.get_webview_window("main") {
                    let _ = window.show();
                    let _ = window.set_focus();
                }
                let _ = app.emit("ui:open-logs", ());
            }
            "quit" => {
                let shared = app.state::<Arc<Shared>>().inner().clone();
                shared.quitting.store(true, Ordering::SeqCst);
                xray::shutdown(&shared);
                app.exit(0);
            }
            _ => {}
        })
        .on_tray_icon_event(|tray, event| {
            if let TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } = event
            {
                toggle_window(tray.app_handle());
            }
        })
        .build(app)?;
    Ok(())
}

pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            if let Some(window) = app.get_webview_window("main") {
                let _ = window.show();
                let _ = window.unminimize();
                let _ = window.set_focus();
            }
        }))
        .manage(Arc::new(Shared::new()))
        .invoke_handler(tauri::generate_handler![commands::api])
        .setup(|app| {
            let handle = app.handle().clone();
            let shared = app.state::<Arc<Shared>>().inner().clone();
            shared.load();

            if state::proxy_backup_file().is_file() {
                let _ = proxy::disable();
                state::log_line(
                    &handle,
                    &shared,
                    "app",
                    "Обнаружен незакрытый системный прокси — настройки восстановлены",
                );
            }

            let launch_at_login = {
                let data = shared.data.lock().unwrap();
                data.settings.launch_at_login
            };
            commands::apply_login_item(launch_at_login);

            create_tray(&handle)?;

            if let Some(window) = app.get_webview_window("main") {
                let shared = shared.clone();
                let app_handle = handle.clone();
                window.on_window_event(move |event| {
                    if let WindowEvent::CloseRequested { api, .. } = event {
                        let (close_to_tray, quitting) = {
                            let data = shared.data.lock().unwrap();
                            (
                                data.settings.close_to_tray,
                                shared.quitting.load(Ordering::SeqCst),
                            )
                        };
                        if close_to_tray && !quitting {
                            api.prevent_close();
                            if let Some(window) = app_handle.get_webview_window("main") {
                                let _ = window.hide();
                            }
                        } else {
                            shared.quitting.store(true, Ordering::SeqCst);
                        }
                    }
                });
            }

            let needs_core = {
                let data = shared.data.lock().unwrap();
                state::resolve_core_path(&handle, &data.settings).is_none()
            };

            if needs_core && !cfg!(debug_assertions) {
                let handle = handle.clone();
                let shared = shared.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(1200)).await;
                    let still_missing = {
                        let data = shared.data.lock().unwrap();
                        state::resolve_core_path(&handle, &data.settings).is_none()
                    };
                    if !still_missing {
                        return;
                    }
                    state::log_line(
                        &handle,
                        &shared,
                        "app",
                        "Ядро Xray не найдено — скачиваю автоматически",
                    );
                    match xray::download_core(&handle, &shared).await {
                        Ok(_) => {
                            state::log_line(
                                &handle,
                                &shared,
                                "app",
                                "Ядро Xray установлено автоматически",
                            );
                            let auto_connect = {
                                let data = shared.data.lock().unwrap();
                                data.settings.auto_connect && data.active_id.is_some()
                            };
                            if auto_connect {
                                if let Err(err) = xray::start(&handle, &shared).await {
                                    state::log_line(&handle, &shared, "err", err);
                                }
                            }
                        }
                        Err(err) => state::log_line(
                            &handle,
                            &shared,
                            "err",
                            format!("Автозагрузка ядра: {}", err),
                        ),
                    }
                });
            }

            let auto_connect = {
                let data = shared.data.lock().unwrap();
                data.settings.auto_connect && data.active_id.is_some() && !needs_core
            };
            if auto_connect {
                let handle = handle.clone();
                let shared = shared.clone();
                tauri::async_runtime::spawn(async move {
                    tokio::time::sleep(Duration::from_millis(700)).await;
                    if let Err(err) = xray::start(&handle, &shared).await {
                        state::log_line(&handle, &shared, "err", err);
                    }
                });
            }

            Ok(())
        })
        .build(tauri::generate_context!())
        .expect("failed to build APFK")
        .run(|app, event| {
            if let RunEvent::Exit = event {
                let shared = app.state::<Arc<Shared>>().inner().clone();
                xray::shutdown(&shared);
            }
        });
}
