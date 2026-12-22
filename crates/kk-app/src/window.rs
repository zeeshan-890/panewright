use std::path::Path;
use std::time::Duration;

use kk_ipc::{Call, Dictated};
use kk_platform::spawn_detached;
use serde_json::Value;
use tauri::ipc::{Channel, InvokeResponseBody};
use tauri::menu::{Menu, MenuItem};
use tauri::tray::TrayIconBuilder;
use tauri::{AppHandle, Manager, State, WindowEvent};
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

use crate::bridge::Bridge;
use crate::local_speech::{self, Transcriber};
use crate::speech::Microphone;

/// Works in every program, so that runaway sessions can be stopped from anywhere.
const EMERGENCY_STOP: &str = "ctrl+alt+shift+escape";
/// A dictation that nobody stops is ended after this.
const DICTATION_LIMIT: Duration = Duration::from_secs(5 * 60);

#[tauri::command]
async fn host(bridge: State<'_, Bridge>, call: Call) -> Result<Value, String> {
    bridge.call(call).await
}

/// The page calls this once when it loads. Everything the host reports arrives on `channel`, and
/// what terminals draw arrives on `terminals`.
#[tauri::command]
fn attach(
    bridge: State<'_, Bridge>,
    channel: Channel<Value>,
    terminals: Channel<InvokeResponseBody>,
) {
    bridge.attach(channel, terminals);
}

/// Opens Windows' voice typing, which writes into the focused text box.
#[tauri::command]
async fn voice_typing() -> Result<(), String> {
    kk_platform::start_voice_typing().map_err(|error| error.to_string())
}

/// Writes down what is said, reporting on `channel` until `dictate_stop`, silence or the limit.
#[tauri::command]
async fn dictate(
    microphone: State<'_, Microphone>,
    channel: Channel<Dictated>,
) -> Result<(), String> {
    let own = microphone.inner().clone();
    let work = tauri::async_runtime::spawn_blocking(move || {
        own.open(move |report| {
            // The page is gone if this fails, and then there is nobody to tell.
            let _ = channel.send(report);
        })
    });
    let number = match tokio::time::timeout(Duration::from_secs(15), work).await {
        Ok(done) => done.map_err(|error| error.to_string())?,
        Err(_) => {
            microphone.forget();
            return Err("Windows did not answer in time.".into());
        }
    };
    let Some(number) = number else { return Ok(()) };
    let own = microphone.inner().clone();
    tauri::async_runtime::spawn(async move {
        tokio::time::sleep(DICTATION_LIMIT).await;
        let _ = tauri::async_runtime::spawn_blocking(move || own.time_up(number)).await;
    });
    Ok(())
}

#[tauri::command]
async fn dictate_stop(microphone: State<'_, Microphone>) -> Result<(), String> {
    close(microphone.inner().clone()).await
}

async fn close(microphone: Microphone) -> Result<(), String> {
    let work = tauri::async_runtime::spawn_blocking(move || microphone.close());
    match tokio::time::timeout(Duration::from_secs(10), work).await {
        Ok(done) => done.map_err(|error| error.to_string()),
        Err(_) => Err("Windows did not answer in time.".into()),
    }
}

/// Whether dictation can be done on this PC, without Windows' online service.
#[tauri::command]
async fn local_speech(transcriber: State<'_, Transcriber>) -> Result<bool, String> {
    let installed = local_speech::installed().await;
    if installed {
        transcriber.open().await;
    }
    Ok(installed)
}

/// Lets the model on this PC go.
#[tauri::command]
async fn local_speech_end(transcriber: State<'_, Transcriber>) -> Result<(), String> {
    transcriber.close().await;
    Ok(())
}

/// Writes down one phrase. The body is the sound: 16 kHz, one channel, sixteen bits.
#[tauri::command]
async fn transcribe(
    transcriber: State<'_, Transcriber>,
    request: tauri::ipc::Request<'_>,
) -> Result<String, String> {
    let tauri::ipc::InvokeBody::Raw(sound) = request.body() else {
        return Err("No sound was sent.".into());
    };
    transcriber.write_down(sound.clone()).await
}

/// Opens the page of Windows' settings where online speech recognition is switched on.
#[tauri::command]
async fn speech_settings() -> Result<(), String> {
    spawn_detached(Path::new("explorer.exe"), &["ms-settings:privacy-speech"])
        .map_err(|error| error.to_string())
}

/// Listens once and returns which of the phrases was said, if any.
#[tauri::command]
async fn listen(phrases: Vec<String>) -> Result<Option<String>, String> {
    let work = tauri::async_runtime::spawn_blocking(move || crate::speech::listen(&phrases));
    // Recognition gives up by itself after silence. This is for a microphone that hangs.
    let limit = Duration::from_secs(20);
    match tokio::time::timeout(limit, work).await {
        Ok(done) => done.map_err(|error| error.to_string())?,
        Err(_) => Err("Windows did not answer in time.".into()),
    }
}

/// Shows a Windows notification. A click brings the window to the front and opens `session`.
#[tauri::command]
async fn notify(
    app: AppHandle,
    title: String,
    body: String,
    session: String,
) -> Result<(), String> {
    use tauri_winrt_notification::Toast;
    // Windows only accepts names of installed programs. Others borrow that of PowerShell.
    let installed = std::env::current_exe()
        .is_ok_and(|exe| exe.parent().is_some_and(|folder| folder.join("uninstall.exe").is_file()));
    let id = app.config().identifier.clone();
    let clicked = app.clone();
    Toast::new(if installed { &id } else { Toast::POWERSHELL_APP_ID })
        .title(&title)
        .text1(&body)
        .on_activated(move |_| {
            show(&clicked);
            clicked.state::<Bridge>().show(&session);
            Ok(())
        })
        .show()
        .map_err(|error| error.to_string())
}

fn show(app: &AppHandle) {
    if let Some(window) = app.get_webview_window("main") {
        let _ = window.show();
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

/// The folder in `karkhana <folder>`, made absolute.
fn folder_argument(arguments: &[String], from: &Path) -> Option<String> {
    let folder = from.join(arguments.get(1)?);
    let folder = std::path::absolute(folder).ok()?;
    folder.is_dir().then(|| folder.to_string_lossy().into_owned())
}

fn stop_all(app: &AppHandle) {
    let app = app.clone();
    tauri::async_runtime::spawn(async move { app.state::<Bridge>().call(Call::StopAll).await });
}

pub fn run() -> tauri::Result<()> {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, arguments, folder| {
            show(app);
            if let Some(folder) = folder_argument(&arguments, Path::new(&folder)) {
                app.state::<Bridge>().open(folder);
            }
        }))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(
            tauri_plugin_global_shortcut::Builder::new()
                .with_handler(|app, _, event| {
                    if event.state() == ShortcutState::Pressed {
                        stop_all(app);
                    }
                })
                .build(),
        )
        .manage(Microphone::default())
        .manage(Transcriber::default())
        .invoke_handler(tauri::generate_handler![
            host,
            attach,
            voice_typing,
            dictate,
            dictate_stop,
            speech_settings,
            local_speech,
            local_speech_end,
            transcribe,
            listen,
            notify
        ])
        .setup(|app| {
            let bridge = Bridge::start();
            let arguments: Vec<String> = std::env::args().collect();
            if let Some(folder) = folder_argument(&arguments, &std::env::current_dir()?) {
                bridge.open(folder);
            }
            app.manage(bridge);
            // Another program may own the shortcut. The button in the window still works then.
            let _ = app.global_shortcut().register(EMERGENCY_STOP);
            let open = MenuItem::with_id(app, "open", "Open Karkhana", true, None::<&str>)?;
            let quit =
                MenuItem::with_id(app, "quit", "Stop all sessions and quit", true, None::<&str>)?;
            let mut tray = TrayIconBuilder::new()
                .tooltip("Karkhana")
                .menu(&Menu::with_items(app, &[&open, &quit])?)
                .on_menu_event(|app, event| match event.id().as_ref() {
                    "quit" => {
                        let app = app.clone();
                        tauri::async_runtime::spawn(async move {
                            let _ = app.state::<Bridge>().call(Call::Quit).await;
                            app.exit(0);
                        });
                    }
                    _ => show(app),
                });
            if let Some(icon) = app.default_window_icon() {
                tray = tray.icon(icon.clone());
            }
            tray.build(app)?;
            Ok(())
        })
        .on_window_event(|window, event| {
            // While sessions work, closing only hides the window. The tray icon brings it back.
            if let WindowEvent::CloseRequested { api, .. } = event
                && window.state::<Bridge>().is_busy()
            {
                api.prevent_close();
                let _ = window.hide();
                // A hidden window must not keep listening.
                let microphone = window.state::<Microphone>().inner().clone();
                tauri::async_runtime::spawn(close(microphone));
            }
        })
        .run(tauri::generate_context!())
}
