//! Foreground service host for the first macOS and Windows input backends.

#![forbid(unsafe_code)]

mod actions;

use std::{
    path::{Path, PathBuf},
    process::ExitCode,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use keybridge_config::{ConfigFileWatcher, ShortcutPreview, WatchStatus};

static STOP_REQUESTED: AtomicBool = AtomicBool::new(false);

#[derive(Clone, Debug, Eq, PartialEq)]
struct ConfigHealth {
    schema_version: u32,
    profile: String,
    watcher_healthy: bool,
    last_reload_error: Option<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
struct BackendHealthKey {
    service: &'static str,
    capture: String,
    power: String,
    devices: String,
    permissions: String,
    config_watcher_healthy: bool,
    config_profile: String,
    config_last_error: Option<String>,
}

struct BackendHealthSnapshot {
    key: BackendHealthKey,
    last_event_age: Option<Duration>,
    counters: Option<String>,
}

impl BackendHealthSnapshot {
    fn format_line(&self) -> String {
        let age = match self.last_event_age {
            Some(duration) => format!("{}ms", duration.as_millis()),
            None => "none".to_owned(),
        };
        let error = self.key.config_last_error.as_deref().unwrap_or("none");
        let base = format!(
            "health service={} capture={} power={} devices={} permissions={} config_profile={} watcher_healthy={} last_reload_error=\"{}\" last_event_age={}",
            self.key.service,
            self.key.capture,
            self.key.power,
            self.key.devices,
            self.key.permissions,
            self.key.config_profile,
            self.key.config_watcher_healthy,
            error,
            age
        );
        match &self.counters {
            Some(counters) => format!("{base} {counters}"),
            None => base,
        }
    }
}

struct Service {
    backend: RunningBackend,
    worker: Option<actions::Worker>,
}

impl Service {
    fn start(config: &keybridge_config::CompiledConfig, bridge: bool) -> Result<Self, String> {
        let mut engine = config.new_engine();
        let worker = actions::Worker::start(&mut engine, config)?;
        let backend = start_backend(engine, bridge)?;
        Ok(Self { backend, worker })
    }

    fn stop(self) -> Result<(), String> {
        // 先注销捕获并丢弃发送端，再等待动作线程退出。不等待用户启动的应用退出。
        let result = self.backend.stop();
        if let Some(worker) = self.worker {
            worker.join()?;
        }
        result
    }
}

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

    fn health_snapshot(&self, config: &ConfigHealth) -> BackendHealthSnapshot {
        match self {
            #[cfg(target_os = "macos")]
            Self::Mac(thread) => {
                use keybridge_macos::CaptureState;
                let health = thread.health();
                let service = match health.capture {
                    CaptureState::Active => {
                        if config.watcher_healthy {
                            "running"
                        } else {
                            "degraded"
                        }
                    }
                    CaptureState::SafePaused { .. } | CaptureState::Sleeping => "paused",
                    CaptureState::Stopped => "stopped",
                    CaptureState::Starting
                    | CaptureState::Recovering { .. }
                    | CaptureState::PermissionDenied
                    | CaptureState::Failed { .. } => "degraded",
                };
                let devices = format_mac_devices(health.devices);
                let permissions = format_mac_permissions(health.permissions);
                let counters = format!(
                    "taps={}/{} recreations={} sleep_wake={}/{} removals={} release_failures={}",
                    health.tap_creations,
                    health.tap_teardowns,
                    health.tap_recreations,
                    health.sleep_cycles,
                    health.wake_cycles,
                    health.device_removals,
                    health.release_failures
                );
                BackendHealthSnapshot {
                    key: BackendHealthKey {
                        service,
                        capture: format!("{:?}", health.capture),
                        power: format!("{:?}", health.power),
                        devices,
                        permissions,
                        config_watcher_healthy: config.watcher_healthy,
                        config_profile: config.profile.clone(),
                        config_last_error: config.last_reload_error.clone(),
                    },
                    last_event_age: health.last_valid_event_age(),
                    counters: Some(counters),
                }
            }
            #[cfg(target_os = "windows")]
            Self::Windows(thread) => {
                let finished = thread.is_finished();
                let service = if finished {
                    "stopped"
                } else if config.watcher_healthy {
                    "running"
                } else {
                    "degraded"
                };
                let capture = if finished { "Stopped" } else { "Active" }.to_owned();
                BackendHealthSnapshot {
                    key: BackendHealthKey {
                        service,
                        capture,
                        power: "Awake".to_owned(),
                        devices: "UnsupportedByLlHook".to_owned(),
                        permissions: "NotApplicable".to_owned(),
                        config_watcher_healthy: config.watcher_healthy,
                        config_profile: config.profile.clone(),
                        config_last_error: config.last_reload_error.clone(),
                    },
                    last_event_age: None,
                    counters: None,
                }
            }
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
    if let Some(key) = options.explain_key {
        let config = load_and_compile_config(&config_path)?;
        let matched = config
            .preview_base_shortcut(key, &options.modifiers, options.app_id.as_deref())
            .map_err(|error| error.to_string())?;
        match matched {
            ShortcutPreview::Rule(rule) => println!(
                "layer=base rule={} scope={} priority={} modifiers={:?} action={:?}",
                rule.rule_number,
                if rule.is_app_specific() {
                    "app"
                } else {
                    "global"
                },
                rule.priority,
                rule.modifiers,
                rule.action
            ),
            ShortcutPreview::Pending(kind, ms) => {
                println!("layer=base rule=pending action={kind:?} timeout_ms={ms}")
            }
            ShortcutPreview::Forward => println!("layer=base rule=none action=forward"),
            ShortcutPreview::EmergencyPause => {
                println!("layer=base rule=none action=emergency_pause")
            }
        }
        return Ok(());
    }
    if options.check_config {
        let config = load_and_compile_config(&config_path)?;
        println!(
            "configuration valid, schema {}, profile {}",
            config.schema_version, config.profile
        );
        return Ok(());
    }
    if options.diagnose {
        return run_diagnostics(&config_path);
    }

    ctrlc::set_handler(|| STOP_REQUESTED.store(true, Ordering::Release))
        .map_err(|error| format!("cannot register shutdown handler: {error}"))?;
    #[cfg(target_os = "windows")]
    keybridge_windows::enable_ctrl_c()
        .map_err(|error| format!("cannot enable Ctrl+C handling: {error}"))?;

    let watcher = ConfigFileWatcher::start(&config_path)
        .map_err(|error| format!("cannot start config watcher: {error:?}"))?;
    let store = watcher.store();
    let mut active_config = store.snapshot();
    let mut config_health = ConfigHealth {
        schema_version: active_config.schema_version,
        profile: active_config.profile.clone(),
        watcher_healthy: true,
        last_reload_error: None,
    };
    let launch = |config: &keybridge_config::CompiledConfig| {
        Service::start(config, options.caps_lock_via_f18)
    };
    let mut service = launch(&active_config)?;
    println!(
        "KeyBridge keyboard backend active, schema {}, profile {}, config {}",
        active_config.schema_version,
        active_config.profile,
        config_path.display()
    );
    let initial_health = service.backend.health_snapshot(&config_health);
    println!("{}", initial_health.format_line());
    let mut last_health_key = initial_health.key;

    while !STOP_REQUESTED.load(Ordering::Acquire) {
        if service.backend.is_finished()
            || service
                .worker
                .as_ref()
                .is_some_and(actions::Worker::finished)
        {
            let detail = match service.stop() {
                Ok(()) => "thread exited cleanly".to_owned(),
                Err(error) => error,
            };
            return Err(format!("keyboard backend stopped unexpectedly: {detail}"));
        }
        let timeout = Duration::from_millis(250);
        #[cfg(target_os = "macos")]
        let timeout = {
            let RunningBackend::Mac(thread) = &service.backend;
            thread.wait_for_workspace(timeout)
        };
        match watcher.recv_status_timeout(timeout) {
            Ok(WatchStatus::Reloaded { profile }) => {
                let replacement = store.snapshot();
                let previous = Arc::clone(&active_config);
                if let Err(error) = service.stop() {
                    eprintln!("previous keyboard backend stopped with an error: {error}");
                }
                match launch(&replacement) {
                    Ok(restarted) => {
                        service = restarted;
                        active_config = replacement;
                        config_health.schema_version = active_config.schema_version;
                        config_health.profile = profile.clone();
                        config_health.watcher_healthy = true;
                        config_health.last_reload_error = None;
                        println!("configuration applied, profile {profile}");
                    }
                    Err(error) => {
                        eprintln!("new configuration backend failed: {error}");
                        config_health.last_reload_error = Some(error);
                        match launch(&previous) {
                            Ok(recovered) => {
                                service = recovered;
                                active_config = previous;
                                config_health.schema_version = active_config.schema_version;
                                config_health.profile = active_config.profile.clone();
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
                config_health.last_reload_error = Some(message.clone());
                eprintln!("configuration rejected, previous rules remain active: {message}");
            }
            Ok(WatchStatus::WatchError { message }) => {
                config_health.watcher_healthy = false;
                config_health.last_reload_error = Some(message.clone());
                eprintln!("configuration watcher error: {message}");
            }
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
            Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => {
                return Err("configuration watcher stopped unexpectedly".into());
            }
        }

        #[cfg(target_os = "macos")]
        {
            let RunningBackend::Mac(thread) = &mut service.backend;
            thread.sync_caps_lock()?;
        }
        let current_health = service.backend.health_snapshot(&config_health);
        if current_health.key != last_health_key {
            println!("{}", current_health.format_line());
            last_health_key = current_health.key;
        }
    }

    let final_health = service.backend.health_snapshot(&config_health);
    service.stop()?;
    println!("{}", final_health.format_line());
    println!("KeyBridge stopped");
    Ok(())
}

fn load_and_compile_config(config_path: &Path) -> Result<keybridge_config::CompiledConfig, String> {
    let source = std::fs::read_to_string(config_path)
        .map_err(|error| format!("cannot read {}: {error}", config_path.display()))?;
    keybridge_config::compile_toml(&source)
        .map_err(|error| format!("invalid configuration: {error}"))
}

fn run_diagnostics(config_path: &Path) -> Result<(), String> {
    let config = load_and_compile_config(config_path)?;
    #[cfg(target_os = "macos")]
    {
        let diag = keybridge_macos::diagnose_macos_environment()
            .map_err(|error| format!("macOS diagnostics failed: {error:?}"))?;
        let overall = if diag.power_notifier_ok && diag.event_tap_ok && diag.tap_teardown_balanced {
            "ready"
        } else {
            "degraded"
        };
        println!("overall={overall}");
        println!(
            "config=valid schema={} profile={}",
            config.schema_version, config.profile
        );
        println!(
            "permissions listen_event_access={} post_event_access={} accessibility_trusted={}",
            diag.permissions.listen_event_access,
            diag.permissions.post_event_access,
            diag.permissions.accessibility_trusted
        );
        println!(
            "foreground_initial={}",
            keybridge_macos::diagnose_foreground(config.new_engine())
        );
        println!("devices={}", format_mac_devices(diag.devices));
        println!(
            "power_notifier={}",
            if diag.power_notifier_ok {
                "ok"
            } else {
                "unavailable"
            }
        );
        println!(
            "event_tap={}",
            if diag.event_tap_ok {
                "ok"
            } else if !diag.permissions.capture_likely_permitted() {
                "unavailable (permission_denied)"
            } else {
                "unavailable"
            }
        );
        println!("tap_teardown_balanced={}", diag.tap_teardown_balanced);
        println!("note={}", diag.note);
        Ok(())
    }
    #[cfg(target_os = "windows")]
    {
        println!("overall=limited");
        println!(
            "config=valid schema={} profile={}",
            config.schema_version, config.profile
        );
        println!(
            "foreground_initial={}",
            keybridge_windows::diagnose_foreground(config.new_engine())
        );
        println!("devices=UnsupportedByLlHook");
        println!("power_notifier=not_implemented");
        println!("event_tap=not_applicable");
        println!(
            "note=Windows backend uses WH_KEYBOARD_LL and has not yet been validated on real Windows hardware"
        );
        Ok(())
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let _ = config;
        Err("the first release supports macOS and Windows only".into())
    }
}

#[cfg(target_os = "macos")]
fn format_mac_devices(devices: keybridge_macos::DeviceEnumerationState) -> String {
    match devices {
        keybridge_macos::DeviceEnumerationState::NotStarted => "not_started".to_owned(),
        keybridge_macos::DeviceEnumerationState::Enumerated { keyboard_count } => {
            format!("enumerated({keyboard_count})")
        }
        keybridge_macos::DeviceEnumerationState::Unavailable { io_return } => {
            format!("unavailable(io_return={io_return})")
        }
    }
}

#[cfg(target_os = "macos")]
fn format_mac_permissions(permissions: keybridge_macos::MacPermissionStatus) -> String {
    format!(
        "listen={},post={},ax={}",
        permissions.listen_event_access,
        permissions.post_event_access,
        permissions.accessibility_trusted
    )
}

fn start_backend(
    engine: keybridge_engine::Engine,
    _caps_lock_via_f18: bool,
) -> Result<RunningBackend, String> {
    #[cfg(target_os = "macos")]
    {
        let mut thread = keybridge_macos::MacKeyboardBackend::new(engine)
            .caps_lock_via_f18(_caps_lock_via_f18)
            .spawn()
            .map_err(|error| match error {
                keybridge_macos::MacBackendError::PermissionDenied(perms) => format!(
                    "macOS input permissions denied (listen_event_access={}, post_event_access={}, accessibility_trusted={}). Verify with the final signed app or LaunchAgent identity, not only terminal runs",
                    perms.listen_event_access, perms.post_event_access, perms.accessibility_trusted
                ),
                other => format!("cannot start macOS keyboard backend: {other:?}"),
            })?;
        thread.sync_caps_lock()?;
        Ok(RunningBackend::Mac(thread))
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
    caps_lock_via_f18: bool,
    config: Option<PathBuf>,
    check_config: bool,
    explain_key: Option<u16>,
    modifiers: Vec<String>,
    app_id: Option<String>,
    diagnose: bool,
    help: bool,
}

fn parse_arguments(arguments: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut options = Options {
        caps_lock_via_f18: false,
        config: None,
        check_config: false,
        explain_key: None,
        modifiers: Vec::new(),
        app_id: None,
        diagnose: false,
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
            #[cfg(target_os = "macos")]
            "--caps-lock-via-f18" => options.caps_lock_via_f18 = true,
            "--explain-key" => {
                let key = arguments
                    .next()
                    .and_then(|arg| arg.parse().ok())
                    .ok_or("--explain-key requires a decimal HID usage")?;
                options.explain_key = Some(key);
            }
            "--modifiers" => {
                let names = arguments
                    .next()
                    .filter(|arg| !arg.starts_with("--"))
                    .ok_or("--modifiers requires a comma-separated list")?;
                for name in names.split(',').map(str::trim) {
                    if name.is_empty() {
                        return Err("empty modifier name".into());
                    }
                    options.modifiers.push(name.to_owned());
                }
            }
            "--app-id" => {
                options.app_id = Some(
                    arguments
                        .next()
                        .filter(|id| !id.trim().is_empty() && !id.starts_with("--"))
                        .ok_or("--app-id requires a bundle ID or executable name")?,
                );
            }
            "--check-config" => options.check_config = true,
            "--diagnose" => options.diagnose = true,
            "--help" | "-h" => options.help = true,
            _ => return Err(format!("unknown argument {argument}")),
        }
    }
    if !options.modifiers.is_empty() && options.explain_key.is_none() {
        return Err("--modifiers requires --explain-key".into());
    }
    if options.app_id.is_some() && options.explain_key.is_none() {
        return Err("--app-id requires --explain-key".into());
    }
    if options.explain_key.is_some()
        && (options.check_config || options.diagnose || options.caps_lock_via_f18)
    {
        return Err("--explain-key cannot be combined with other modes".into());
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
         Usage: keybridge-daemon [--config <path>] [--check-config] [--diagnose]\n\n\
         --explain-key <HID> [--modifiers Primary,Shift] [--app-id <id>]  Preview a base-layer rule offline (decimal HID)\n\
         --config <path>  Use a TOML configuration file\n\
         --check-config   Validate the file and exit\n\
         --diagnose       Probe configuration, permissions, devices, and backend readiness\n\
         --caps-lock-via-f18  macOS only: temporarily reserve F18 for Caps Lock rules\n\
         --help           Show this help"
    );
}

#[cfg(test)]
mod tests {
    use super::{ShortcutPreview, parse_arguments};

    #[test]
    fn parses_config_and_validation_options() {
        let options = parse_arguments(
            ["--config", "./keys.toml", "--check-config", "--diagnose"]
                .into_iter()
                .map(str::to_owned),
        )
        .expect("arguments should parse");
        assert_eq!(
            options.config.as_deref().unwrap().to_string_lossy(),
            "./keys.toml"
        );
        assert!(options.check_config);
        assert!(options.diagnose);
    }

    #[test]
    fn parses_offline_preview_without_starting_a_backend() {
        let parse = |args: &[&str]| parse_arguments(args.iter().map(|s| s.to_string()));
        let options = parse(&["--explain-key", "63", "--app-id", "app.id"]).unwrap();
        assert_eq!(options.explain_key, Some(63));
        assert_eq!(options.app_id.as_deref(), Some("app.id"));
        assert!(parse(&["--explain-key", "F6"]).is_err());
        assert!(parse(&["--app-id", "app.id"]).is_err());
        assert!(parse(&["--explain-key", "63", "--app-id"]).is_err());
        assert!(parse(&["--explain-key", "63", "--diagnose"]).is_err());
    }

    #[test]
    fn previews_shortcuts_with_the_same_resolver_as_config() {
        let parse = |args: &[&str]| parse_arguments(args.iter().map(|s| s.to_string()));
        assert!(parse(&["--modifiers", "Shift"]).is_err());
        assert!(parse(&["--explain-key", "64", "--modifiers", "Primary,"]).is_err());
        assert!(parse(&["--explain-key", "64", "--modifiers", "--app-id"]).is_err());
        let config =
            keybridge_config::compile_toml(include_str!("../../../examples/shortcuts.toml"))
                .unwrap();
        let lookup = |names: &str| {
            let opts = parse(&["--explain-key", "64", "--modifiers", names]).unwrap();
            config.preview_base_shortcut(opts.explain_key.unwrap(), &opts.modifiers, None)
        };
        assert!(
            matches!(lookup("Primary").unwrap(), ShortcutPreview::Rule(rule) if rule.rule_number == 2)
        );
        assert_eq!(lookup("Primary, Shift").unwrap(), ShortcutPreview::Forward);
        assert!(lookup("Primary,Primary").is_err());
        assert!(lookup("Unknown").is_err());
        assert!(config.lookup_base_rule(64, None).unwrap().is_none());
    }

    #[test]
    fn preview_reserves_emergency_escape_even_with_extra_meta() {
        let config = keybridge_config::compile_toml(
            r#"
schema_version=1
profile="test"
[[rules]]
from=41
action={type="key",to=5}
"#,
        )
        .unwrap();
        let mut names = ["Shift", "Ctrl", "Alt"].map(String::from).to_vec();
        for _ in 0..2 {
            assert_eq!(
                config.preview_base_shortcut(41, &names, None).unwrap(),
                ShortcutPreview::EmergencyPause
            );
            names.push("Meta".into());
        }
        assert!(config.lookup_base_rule(41, None).unwrap().is_some());
    }

    #[test]
    fn rejects_missing_config_path_and_unknown_options() {
        assert!(parse_arguments(["--config".to_owned()].into_iter()).is_err());
        assert!(parse_arguments(["--wat".to_owned()].into_iter()).is_err());
    }
}
