//! Foreground service host for the first macOS and Windows input backends.

#![forbid(unsafe_code)]

use std::{
    path::PathBuf,
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use keybridge_config::{ConfigFileWatcher, WatchStatus};

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

enum RunningBackend {
    #[cfg(target_os = "macos")]
    Mac(keybridge_macos::MacKeyboardThread),
    #[cfg(target_os = "windows")]
    Windows(keybridge_windows::WindowsKeyboardThread),
}

impl RunningBackend {
    fn is_finished(&self) -> bool {
        match self {
            #[cfg(target_os = "macos")]
            Self::Mac(thread) => thread.is_finished(),
            #[cfg(target_os = "windows")]
            Self::Windows(thread) => thread.is_finished(),
        }
    }

    fn stop(self) -> Result<(), String> {
        match self {
            #[cfg(target_os = "macos")]
            Self::Mac(thread) => thread
                .stop()
                .map_err(|error| format!("macOS backend: {error:?}")),
            #[cfg(target_os = "windows")]
            Self::Windows(thread) => thread
                .stop()
                .map_err(|error| format!("Windows backend: {error:?}")),
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("KeyBridge: {message}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let options = parse_arguments(std::env::args().skip(1))?;
    if options.help {
        print_help();
        return Ok(());
    }
    let config_path = options.config.unwrap_or_else(default_config_path);
    if options.check_config {
        let source = std::fs::read_to_string(&config_path)
            .map_err(|error| format!("cannot read {}: {error}", config_path.display()))?;
        let config = keybridge_config::compile_toml(&source)
            .map_err(|error| format!("invalid configuration: {error}"))?;
        println!(
            "configuration valid, schema {}, profile {}",
            config.schema_version, config.profile
        );
        return Ok(());
    }

    ctrlc::set_handler(|| STOP_REQUESTED.store(true, Ordering::Release))
        .map_err(|error| format!("cannot register shutdown handler: {error}"))?;

    let watcher = ConfigFileWatcher::start(&config_path)
        .map_err(|error| format!("cannot start config watcher: {error:?}"))?;
    let store = watcher.store();
    let mut active_config = store.snapshot();
    let mut backend = start_backend(active_config.new_engine())?;
    println!(
        "KeyBridge keyboard backend active, profile {}, config {}",
        active_config.profile,
        config_path.display()
    );

    while !STOP_REQUESTED.load(Ordering::Acquire) {
        if backend.is_finished() {
            let detail = match backend.stop() {
                Ok(()) => "thread exited cleanly".to_owned(),
                Err(error) => error,
            };
            return Err(format!("keyboard backend stopped unexpectedly: {detail}"));
        }
        match watcher.recv_status_timeout(Duration::from_millis(250)) {
            Ok(WatchStatus::Reloaded { profile }) => {
                let replacement = store.snapshot();
                let previous = Arc::clone(&active_config);
                if let Err(error) = backend.stop() {
                    eprintln!("previous keyboard backend stopped with an error: {error}");
                }
                match start_backend(replacement.new_engine()) {
                    Ok(restarted) => {
                        backend = restarted;
                        active_config = replacement;
                        println!("configuration applied, profile {profile}");
                    }
                    Err(error) => {
                        eprintln!("new configuration backend failed: {error}");
                        match start_backend(previous.new_engine()) {
                            Ok(recovered) => {
                                backend = recovered;
                                active_config = previous;
                                eprintln!("restored previous profile {}", active_config.profile);
                            }
                            Err(recovery_error) => {
                                return Err(format!(
                                    "backend restart and rollback failed: {recovery_error}"
                                ));
                            }
                        }
                    }
                }
            }
            Ok(WatchStatus::ReloadRejected { message }) => {
                eprintln!("configuration rejected, previous rules remain active: {message}");
            }
            Ok(WatchStatus::WatchError { message }) => {
                eprintln!("configuration watcher error: {message}");
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("configuration watcher stopped unexpectedly".into());
            }
        }
    }

    backend.stop()?;
    println!("KeyBridge stopped");
    Ok(())
}

fn start_backend(engine: keybridge_engine::Engine) -> Result<RunningBackend, String> {
    #[cfg(target_os = "macos")]
    {
        keybridge_macos::MacKeyboardBackend::new(engine)
            .spawn()
            .map(RunningBackend::Mac)
            .map_err(|error| format!("cannot start macOS keyboard backend: {error:?}"))
    }
    #[cfg(target_os = "windows")]
    {
        keybridge_windows::WindowsKeyboardBackend::new(engine)
            .spawn()
            .map(RunningBackend::Windows)
            .map_err(|error| format!("cannot start Windows keyboard backend: {error:?}"))
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = engine;
        Err("the first release supports macOS and Windows only".into())
    }
}

struct Options {
    config: Option<PathBuf>,
    check_config: bool,
    help: bool,
}

fn parse_arguments(arguments: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        config: None,
        check_config: false,
        help: false,
    };
    let mut arguments = arguments;
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            "--config" => {
                let path = arguments
                    .next()
                    .ok_or_else(|| "--config requires a file path".to_owned())?;
                options.config = Some(PathBuf::from(path));
            }
            "--check-config" => options.check_config = true,
            "--help" | "-h" => options.help = true,
            _ => return Err(format!("unknown argument {argument}")),
        }
    }
    Ok(options)
}

fn default_config_path() -> PathBuf {
    #[cfg(target_os = "macos")]
    {
        if let Some(home) = std::env::var_os("HOME") {
            return PathBuf::from(home)
                .join("Library")
                .join("Application Support")
                .join("KeyBridge")
                .join("config.toml");
        }
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(app_data) = std::env::var_os("APPDATA") {
            return PathBuf::from(app_data)
                .join("KeyBridge")
                .join("config.toml");
        }
    }
    PathBuf::from("config.toml")
}

fn print_help() {
    println!(
        "KeyBridge keyboard service\n\n\
         Usage: keybridge-daemon [--config <path>] [--check-config]\n\n\
         --config <path>  Use a TOML configuration file\n\
         --check-config   Validate the file and exit\n\
         --help           Show this help"
    );
}

#[cfg(test)]
mod tests {
    use super::parse_arguments;

    #[test]
    fn parses_config_and_validation_options() {
        let options = parse_arguments(
            ["--config", "./keys.toml", "--check-config"]
                .into_iter()
                .map(str::to_owned),
        )
        .expect("arguments should parse");
        assert_eq!(
            options.config.as_deref().unwrap().to_string_lossy(),
            "./keys.toml"
        );
        assert!(options.check_config);
    }

    #[test]
    fn rejects_missing_config_path_and_unknown_options() {
        assert!(parse_arguments(["--config".to_owned()].into_iter()).is_err());
        assert!(parse_arguments(["--wat".to_owned()].into_iter()).is_err());
    }
}
