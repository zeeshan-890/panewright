#![windows_subsystem = "windows"]

mod bridge;
mod local_speech;
mod speech;
mod window;

fn main() -> std::process::ExitCode {
    let result = match std::env::args().nth(1).as_deref() {
        Some("host") => kk_host::run().map_err(|error| error.to_string()),
        Some("speech") => local_speech::serve(),
        _ => window::run().map_err(|error| error.to_string()),
    };
    match result {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            // There is no console, so leave a trace where a bug report can find it.
            let folder = kk_store::data_folder().join("logs");
            let _ = std::fs::create_dir_all(&folder);
            let _ = std::fs::write(folder.join("last-error.txt"), error);
            std::process::ExitCode::FAILURE
        }
    }
}
