#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use coatype_lib::api::whisper::WhisperClient;
use coatype_lib::audio::recorder::Recorder;
use coatype_lib::commands::{
    bindings_to_registered, ActiveShortcut, DictPath, DoubleTapHandsFree, ListenerBindings,
    ListenerPaused, ListenerState, MicTest, SettingsPath, ShowOverlay,
};
use coatype_lib::config::settings::Settings;
use coatype_lib::dictionary::replace::Dictionary;
use coatype_lib::history::store::HistoryStore;
use coatype_lib::pipeline::{CurrentTask, Pipeline};
use coatype_lib::secrets::keychain::{self, ACCOUNT_COMMON};
use coatype_lib::shortcut::listener::{self, ShortcutEvent};
use coatype_lib::shortcut::state::{Config as TapConfig, Effect, Input as TapInput, TapMachine};
use coatype_lib::util::lock_or_recover;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{Emitter, Manager};

fn main() {
    dotenvy::dotenv().ok();
    init_logging();

    tauri::Builder::default()
        .plugin(tauri_plugin_shell::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            // AquaVoice 流: Dock / Cmd+Tab に出さない accessory app にする。
            // LSUIElement(Info.plist)は cold-launch 用。これは実行時に確実に効かせる保険で、
            // dev モードや LaunchServices キャッシュにも左右されない。
            #[cfg(target_os = "macos")]
            app.set_activation_policy(tauri::ActivationPolicy::Accessory);

            let app_data = app.path().app_data_dir().expect("app data dir");
            std::fs::create_dir_all(&app_data)?;

            let settings_path = app_data.join("settings.json");
            let dict_path = app_data.join("dictionary.json");
            let db_path = app_data.join("history.db");

            let settings = Settings::load(&settings_path);
            let dict = Dictionary::load(&dict_path);

            // visible:false の設定ウィンドウが起動直後に getSettings/getDictionary を invoke するため、
            // HistoryStore::open / keychain 照会 / reqwest 構築 (重い処理) より先に manage して
            // Windows WebView2 との起動レースを防ぐ。
            app.manage(SettingsPath(settings_path));
            app.manage(DictPath(dict_path));

            let history = Arc::new(HistoryStore::open(&db_path)?);

            let stt_key = keychain::resolve_api_key_for(ACCOUNT_COMMON).unwrap_or_default();

            let whisper = WhisperClient::new(
                settings.stt.base_url.clone(),
                settings.stt.model.clone(),
                settings.stt.auth_kind.clone(),
                stt_key,
            );

            let pipeline = Arc::new(Pipeline::new(
                whisper,
                dict,
                history,
                settings.language.clone(),
                settings.translate_mode,
                settings.input_device.clone(),
            ));
            {
                // STT 再試行を UI (オーバーレイ・設定画面の録音テスト) に知らせる
                let handle = app.handle().clone();
                pipeline.set_on_stt_retry(Arc::new(move || {
                    let _ = handle.emit("stt-retry", ());
                }));
            }

            let active_shortcut_state = Arc::new(Mutex::new(ActiveShortcut {
                status: "starting".to_string(),
                error: None,
            }));

            let registered_bindings = bindings_to_registered(&settings.bindings);
            let bindings_arc = Arc::new(Mutex::new(registered_bindings));
            let paused_arc = Arc::new(AtomicBool::new(false));

            app.manage(pipeline.clone());
            app.manage(ListenerState(active_shortcut_state.clone()));
            app.manage(ListenerBindings(bindings_arc.clone()));
            app.manage(ListenerPaused(paused_arc.clone()));

            let show_overlay_arc = Arc::new(AtomicBool::new(settings.show_overlay));
            app.manage(ShowOverlay(show_overlay_arc.clone()));

            let double_tap_hands_free_arc = Arc::new(AtomicBool::new(settings.double_tap_hands_free));
            app.manage(DoubleTapHandsFree(double_tap_hands_free_arc.clone()));
            coatype_lib::injector::set_direct_insert(settings.direct_insert);

            app.manage(MicTest(Mutex::new(Recorder::new())));

            // 設定ウィンドウの × は閉じる代わりに隠す
            // 設定ウィンドウを開いている間だけ Dock / Cmd+Tab にアイコンを出す
            // (Accessory のままだと最前面化が不安定なため、表示中は Regular に戻す)
            if let Some(settings_win) = app.get_webview_window("settings") {
                let settings_win2 = settings_win.clone();
                let app_handle_for_close = app.handle().clone();
                settings_win.on_window_event(move |event| {
                    if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                        api.prevent_close();
                        let _ = settings_win2.hide();
                        #[cfg(target_os = "macos")]
                        let _ = app_handle_for_close
                            .set_activation_policy(tauri::ActivationPolicy::Accessory);
                    }
                });
            }

            // メニューバートレイ
            let quit = MenuItem::with_id(app, "quit", "Quit CoAType", true, None::<&str>)?;
            let settings_item =
                MenuItem::with_id(app, "settings", "Settings…", true, None::<&str>)?;
            let feedback_item =
                MenuItem::with_id(app, "feedback", "Send Feedback…", true, None::<&str>)?;
            let menu = Menu::with_items(app, &[&settings_item, &feedback_item, &quit])?;
            let _tray = TrayIconBuilder::new()
                .icon(tauri::include_image!("icons/tray-icon.png"))
                .menu(&menu)
                .on_menu_event(|app, ev| match ev.id.as_ref() {
                    "quit" => app.exit(0),
                    "settings" => {
                        if let Some(w) = app.get_webview_window("settings") {
                            #[cfg(target_os = "macos")]
                            let _ = app.set_activation_policy(tauri::ActivationPolicy::Regular);
                            let _ = w.show();
                            let _ = w.set_focus();
                        }
                    }
                    "feedback" => {
                        std::process::Command::new("open")
                            .arg("https://github.com/cotapon/coatype/issues/new")
                            .spawn()
                            .ok();
                    }
                    _ => {}
                })
                .build(app)?;

            // ショートカット監視 → パイプライン
            // tokio 非同期チャンネルを使うことで recv().await が tokio スケジューラに
            // 制御を返し、spawn したタスクが同じスレッドで実行できるようになる。
            let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<ShortcutEvent>();
            app.manage(coatype_lib::commands::ShortcutSender(tx.clone()));
            listener::start(
                bindings_arc,
                paused_arc,
                tx,
                active_shortcut_state,
                app.handle().clone(),
            );

            let handle = app.handle().clone();
            let pipeline_clone = pipeline.clone();
            let prev_app_pid: Arc<Mutex<Option<i32>>> = Arc::new(Mutex::new(None));
            let prev_pid = prev_app_pid.clone();

            let show_overlay_for_task = show_overlay_arc.clone();
            let double_tap_for_task = double_tap_hands_free_arc.clone();
            tauri::async_runtime::spawn(async move {
                // PTT ダブルタップ → ハンズフリー確定 の状態機械。
                // HandsFree バインド (別キー・トグル型) もこの機械が一元管理する。
                let mut machine = TapMachine::new();

                loop {
                    let cfg = TapConfig {
                        double_tap_enabled: double_tap_for_task.load(Ordering::Relaxed),
                        ..TapConfig::default()
                    };

                    // ダブルタップ猶予切れ / 録音上限時間 のタイマーを待ちつつキー入力を受ける
                    let incoming = match machine.next_timer(cfg) {
                        Some((deadline, timer_input)) => tokio::select! {
                            ev = rx.recv() => match ev {
                                Some(e) => Ok(e),
                                None => break,
                            },
                            _ = tokio::time::sleep_until(tokio::time::Instant::from_std(deadline)) => {
                                Err(timer_input)
                            }
                        },
                        None => match rx.recv().await {
                            Some(e) => Ok(e),
                            None => break,
                        },
                    };
                    let input = match incoming {
                        Err(timer_input) => timer_input,
                        // 録音の状態機械とは独立に処理する (録音中に押しても録音は続く)
                        Ok(ShortcutEvent::PasteLast) => {
                            paste_last(&pipeline_clone, &handle);
                            continue;
                        }
                        Ok(e) => to_tap_input(e),
                    };

                    for effect in machine.handle(input, std::time::Instant::now(), cfg) {
                        match effect {
                            Effect::StartRecording => {
                                #[cfg(any(target_os = "macos", target_os = "windows"))]
                                {
                                    *lock_or_recover(&prev_pid) =
                                        coatype_lib::focus::capture_frontmost_pid();
                                }
                                // 音量通知は音声入力コールバックスレッド上で呼ばれるため、
                                // ここでは値をチャネルに送るだけにして、実際の emit (IPC) は
                                // 別スレッドで行う。録音停止でストリームが drop されると
                                // 送信側クロージャも drop され、recv が Err になってスレッドが終わる。
                                let (level_tx, level_rx) = std::sync::mpsc::channel::<f32>();
                                let on_level: coatype_lib::audio::recorder::LevelCb =
                                    Box::new(move |lvl: f32| {
                                        let _ = level_tx.send(lvl);
                                    });
                                let level_handle = handle.clone();
                                std::thread::spawn(move || {
                                    while let Ok(lvl) = level_rx.recv() {
                                        let _ = level_handle.emit("audio-level", lvl);
                                    }
                                });
                                match pipeline_clone.start(Some(on_level)) {
                                    Ok(()) => {
                                        let _ = handle.emit("recording-state", "started");
                                        if show_overlay_for_task.load(Ordering::Relaxed) {
                                            show_overlay_panel(&handle);
                                        }
                                    }
                                    Err(e) => {
                                        tracing::error!("record start error: {e}");
                                        let _ = handle.emit("error", format!("録音開始失敗: {e}"));
                                        // pipeline が実際には録音を開始していないため、機械を
                                        // Idle に戻して以後の Release/GraceTimeout の誤発火を防ぐ。
                                        machine.reset();
                                        // 後続の EmitHandsFree 等で録音していない状態を
                                        // UI に通知しないよう、残りの effect は捨てる。
                                        break;
                                    }
                                }
                            }
                            Effect::StopAndProcess => {
                                spawn_stop_and_process(
                                    &pipeline_clone,
                                    &handle,
                                    lock_or_recover(&prev_pid).take(),
                                    show_overlay_for_task.load(Ordering::Relaxed),
                                );
                            }
                            Effect::CancelRecording => {
                                pipeline_clone.cancel();
                                let _ = handle.emit("recording-state", "idle");
                                if let Some(w) = handle.get_webview_window("overlay") {
                                    let _ = w.hide();
                                }
                            }
                            Effect::EmitHandsFree => {
                                let _ = handle.emit("recording-state", "hands_free");
                            }
                        }
                    }
                }
            });

            // 起動時アップデートチェックは update-dialog ウィンドウ(React)が担当する。
            // visible:false で起動し、新バージョンがあれば show()、なければ close() する。

            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            coatype_lib::commands::cancel_recording,
            coatype_lib::commands::get_settings,
            coatype_lib::commands::save_settings,
            coatype_lib::commands::get_dictionary,
            coatype_lib::commands::save_dictionary,
            coatype_lib::commands::import_dictionary,
            coatype_lib::commands::export_dictionary,
            coatype_lib::commands::list_history,
            coatype_lib::commands::clear_history,
            coatype_lib::commands::save_api_key,
            coatype_lib::commands::has_api_key,
            coatype_lib::commands::check_accessibility,
            coatype_lib::commands::open_accessibility_settings,
            coatype_lib::commands::active_shortcut,
            coatype_lib::commands::set_listener_paused,
            coatype_lib::commands::start_test_recording,
            coatype_lib::commands::stop_test_recording,
            coatype_lib::commands::list_input_devices,
            coatype_lib::commands::start_mic_test,
            coatype_lib::commands::stop_mic_test,
            coatype_lib::commands::open_url,
            coatype_lib::commands::get_platform,
        ])
        .run(tauri::generate_context!())
        .expect("error while running CoAType");
}

/// カーソル座標を含むモニターを返す。
/// Tauri の monitor_from_point は macOS で座標系がズレてバグるため、
/// available_monitors() で自前ヒットテストし、
/// どのモニターにも入らない場合は最近傍モニターを返す。
fn find_monitor_for_cursor(handle: &tauri::AppHandle) -> Option<tauri::Monitor> {
    let cursor = handle.cursor_position().ok()?;
    let monitors = handle.available_monitors().ok().unwrap_or_default();
    if monitors.is_empty() {
        return None;
    }
    if let Some(m) = monitors.iter().find(|m| {
        let p = m.position();
        let s = m.size();
        cursor.x >= p.x as f64
            && cursor.x < (p.x as f64 + s.width as f64)
            && cursor.y >= p.y as f64
            && cursor.y < (p.y as f64 + s.height as f64)
    }) {
        return Some(m.clone());
    }
    // 座標系ズレで内包判定が失敗した場合は最近傍モニターを選ぶ
    monitors.into_iter().min_by(|a, b| {
        let da = cursor_dist_sq(cursor.x, cursor.y, a);
        let db = cursor_dist_sq(cursor.x, cursor.y, b);
        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
    })
}

fn cursor_dist_sq(cx: f64, cy: f64, m: &tauri::Monitor) -> f64 {
    let p = m.position();
    let s = m.size();
    let left = p.x as f64;
    let top = p.y as f64;
    let right = left + s.width as f64;
    let bottom = top + s.height as f64;
    let dx = if cx < left {
        left - cx
    } else if cx >= right {
        cx - right
    } else {
        0.0
    };
    let dy = if cy < top {
        top - cy
    } else if cy >= bottom {
        cy - bottom
    } else {
        0.0
    };
    dx * dx + dy * dy
}

fn show_overlay_panel(handle: &tauri::AppHandle) {
    let h = handle.clone();
    let _ = handle.run_on_main_thread(move || {
        if let Some(w) = h.get_webview_window("overlay") {
            // カーソル位置のモニター → 現在ウィンドウのモニター → プライマリ の順でフォールバック
            let monitor_opt = find_monitor_for_cursor(&h)
                .or_else(|| w.current_monitor().ok().flatten())
                .or_else(|| h.primary_monitor().ok().flatten());
            if let Some(monitor) = monitor_opt {
                let scale = monitor.scale_factor();
                // Dock/メニューバー/タスクバーを除いた領域を基準に配置
                let area = monitor.work_area();
                let screen_size = area.size;
                let screen_pos = area.position;
                let overlay_w = (220.0 * scale) as i32;
                let overlay_h = (60.0 * scale) as i32;
                let margin = (40.0 * scale) as i32;
                let x = screen_pos.x + (screen_size.width as i32 - overlay_w) / 2;
                let y = screen_pos.y + screen_size.height as i32 - overlay_h - margin;
                let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
            }
            #[cfg(target_os = "macos")]
            if let Ok(ns_win) = w.ns_window() {
                coatype_lib::focus::show_panel(ns_win);
                return;
            }
            #[cfg(target_os = "windows")]
            {
                coatype_lib::focus::show_panel(std::ptr::null_mut());
            }
            let _ = w.show();
        }
    });
}

/// ログを標準出力とログファイルの両方に出す。
///
/// 配布版の .app は標準出力が見えないため、「処理中のまま止まった」等の不具合を
/// 後から調べられるようファイルにも残す。起動時に 2MB を超えていたら 1 世代だけ退避する。
/// 保存先: macOS は ~/Library/Logs/jp.co.cotapon.coatype/coatype.log
///         Windows は %LOCALAPPDATA%\jp.co.cotapon.coatype\logs\coatype.log
fn init_logging() {
    use tracing_subscriber::layer::SubscriberExt;
    use tracing_subscriber::util::SubscriberInitExt;

    let stdout_layer = tracing_subscriber::fmt::layer();
    let file_layer = log_file_path().and_then(|path| {
        std::fs::create_dir_all(path.parent()?).ok()?;
        if std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0) > 2 * 1024 * 1024 {
            let _ = std::fs::rename(&path, path.with_extension("log.1"));
        }
        let file = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&path)
            .ok()?;
        Some(
            tracing_subscriber::fmt::layer()
                .with_ansi(false)
                .with_writer(Mutex::new(file)),
        )
    });
    let _ = tracing_subscriber::registry()
        .with(tracing_subscriber::filter::LevelFilter::INFO)
        .with(stdout_layer)
        .with(file_layer)
        .try_init();
}

fn log_file_path() -> Option<std::path::PathBuf> {
    const ID: &str = "jp.co.cotapon.coatype";
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        Some(
            std::path::PathBuf::from(home)
                .join("Library/Logs")
                .join(ID)
                .join("coatype.log"),
        )
    }
    #[cfg(target_os = "windows")]
    {
        let base = std::env::var_os("LOCALAPPDATA")?;
        Some(
            std::path::PathBuf::from(base)
                .join(ID)
                .join("logs")
                .join("coatype.log"),
        )
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let home = std::env::var_os("HOME")?;
        Some(
            std::path::PathBuf::from(home)
                .join(".local/state")
                .join(ID)
                .join("coatype.log"),
        )
    }
}

fn to_tap_input(ev: ShortcutEvent) -> TapInput {
    match ev {
        ShortcutEvent::StartRecording { binding_id, mode } => TapInput::Press { binding_id, mode },
        ShortcutEvent::StopRecording { binding_id } => TapInput::Release { binding_id },
        ShortcutEvent::Cancel => TapInput::Cancel,
        // main ループで先に処理するためここには来ない
        ShortcutEvent::PasteLast => TapInput::Cancel,
    }
}

/// 「直前の結果を貼り付け」: 履歴の最新の文字起こし結果を、今フォーカスしている場所に入力する。
fn paste_last(pipeline: &Arc<Pipeline>, handle: &tauri::AppHandle) {
    let text = match pipeline.history.list(1) {
        Ok(items) => items.into_iter().next().map(|i| i.text),
        Err(e) => {
            tracing::error!("paste_last: failed to read history: {e}");
            None
        }
    };
    let Some(text) = text.filter(|t| !t.is_empty()) else {
        tracing::info!("paste_last: no history");
        show_overlay_message(pipeline, handle, "履歴がありません");
        return;
    };
    tracing::info!(
        "paste_last: inserting last transcription ({} chars)",
        text.len()
    );
    let _ = handle.run_on_main_thread(move || {
        if let Err(e) = coatype_lib::injector::insert(&text) {
            tracing::error!("paste_last: inject error: {e}");
        }
    });
}

/// 録音していないときに、オーバーレイに短いメッセージを数秒表示する。
fn show_overlay_message(pipeline: &Arc<Pipeline>, handle: &tauri::AppHandle, msg: &str) {
    if pipeline.is_recording() {
        return;
    }
    let _ = handle.emit("overlay-error", msg.to_string());
    show_overlay_panel(handle);
    let pipeline = pipeline.clone();
    let handle = handle.clone();
    let gen_before = pipeline.current_task_gen();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        // 表示中に録音や処理が始まっていたら、そちらの表示を消さない
        if pipeline.is_recording() || pipeline.current_task_gen() != gen_before {
            return;
        }
        let _ = handle.emit("recording-state", "idle");
        if let Some(w) = handle.get_webview_window("overlay") {
            let _ = w.hide();
        }
    });
}

/// 処理エラーをオーバーレイに表示しておく時間。
const OVERLAY_ERROR_DURATION: std::time::Duration = std::time::Duration::from_secs(5);

fn spawn_stop_and_process(
    pipeline: &Arc<Pipeline>,
    handle: &tauri::AppHandle,
    pid: Option<i32>,
    show_overlay: bool,
) {
    tracing::info!("pipeline: processing start");
    let _ = handle.emit("recording-state", "processing");
    if show_overlay {
        show_overlay_panel(handle);
    }

    let pipeline_task = pipeline.clone();
    let handle_task = handle.clone();
    let gen = pipeline.next_task_gen();

    // ロックを保持したまま spawn → 登録することで、タスクが登録より先に完了して
    // 完了済みハンドルが残るレースを防ぐ (タスク側の最終クリーンアップは同じ
    // ロックを取るため、ここの解放を待ってから走る)。
    let mut slot = lock_or_recover(&pipeline.current_task);
    let join = tokio::spawn(async move {
        match pipeline_task.stop_and_process().await {
            Ok(text) if !text.is_empty() => {
                tracing::info!("pipeline: done, injecting text ({} chars)", text.len());
                let _ = handle_task.emit("transcribed", text.clone());
                let _ = handle_task.run_on_main_thread(move || {
                    #[cfg(any(target_os = "macos", target_os = "windows"))]
                    if let Some(p) = pid {
                        coatype_lib::focus::restore_frontmost(p);
                        std::thread::sleep(std::time::Duration::from_millis(80));
                    }
                    if let Err(e) = coatype_lib::injector::insert(&text) {
                        tracing::error!("inject error: {e}");
                    }
                });
            }
            Ok(_) => {
                tracing::info!("pipeline: done, no text to inject");
            }
            Err(e) => {
                tracing::error!("pipeline error: {e:#}");
                // 設定画面向けに詳細、オーバーレイ向けに短い要約を通知する
                let _ = handle_task.emit("error", e.to_string());
                let _ =
                    handle_task.emit("overlay-error", coatype_lib::api::error::short_message(&e));
                // オーバーレイを非表示設定にしていてもエラーは見せる
                show_overlay_panel(&handle_task);
                tokio::time::sleep(OVERLAY_ERROR_DURATION).await;
                // 表示中に次の録音・処理が始まっていたら、そちらの UI を消さない
                if !pipeline_task.is_latest_task_gen(gen) || pipeline_task.is_recording() {
                    let mut cur = lock_or_recover(&pipeline_task.current_task);
                    if cur.as_ref().map(|t| t.gen) == Some(gen) {
                        *cur = None;
                    }
                    return;
                }
            }
        }
        // タスク完了時に current_task を解放する。ただし自分が登録した世代の
        // ときだけ。無条件に None にすると、後から登録された新タスクのハンドルを
        // 握り潰して Cancel が効かなくなる。
        let is_latest = {
            let mut cur = lock_or_recover(&pipeline_task.current_task);
            if cur.as_ref().map(|t| t.gen) == Some(gen) {
                *cur = None;
                true
            } else {
                false
            }
        };
        // UI の idle 化とオーバーレイ非表示も、自分が最新のタスクで、かつ新しい
        // 録音が始まっていないときだけ行う。無条件に行うと、旧タスクの完了処理が
        // 進行中の新録音のオーバーレイを消してしまう (世代照合だけでは「新録音は
        // 開始済みだが停止前でタスク未登録」の窓を守れないため録音中判定も見る)。
        if is_latest && !pipeline_task.is_recording() {
            let _ = handle_task.emit("recording-state", "idle");
            if let Some(w) = handle_task.get_webview_window("overlay") {
                let _ = w.hide();
            }
        }
    });

    *slot = Some(CurrentTask { join, gen });
}
