//! 服务控制线程独占后端生命周期，IPC 线程和文件监听器只提交请求或已编译的候选快照。
use super::{BackendHealthKey, BackendHealthSnapshot, ConfigHealth, Service, StopError};
use keybridge_config::{
    CompiledConfig, ConfigFileWatcher, SaveError, ShortcutPreview, WatchStatus,
    compile_with_diagnostics, revision, save_snapshot,
};
use keybridge_ipc::{
    Capabilities, ErrorCode, Event, Permissions, Preview, Reply, Request, Server, Status,
};
use std::{
    fs,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, TryRecvError},
    },
    time::Duration,
};

enum Capture {
    Active(Box<Service>),
    Idle,
    Paused,
    Unavailable,
    ReleaseFailed,
}

impl Capture {
    fn start(config: &CompiledConfig, bridge: bool) -> Result<Self, String> {
        if !config.engine.has_keyboard_rules() {
            return Ok(Self::Idle);
        }
        Service::start(config, bridge).map(|service| Self::Active(Box::new(service)))
    }

    fn stop(&mut self) -> Result<bool, String> {
        if matches!(self, Self::ReleaseFailed) {
            return Err("按键释放失败，已停止捕获".into());
        }
        let paused = self.paused();
        if let Self::Active(service) = std::mem::replace(self, Self::Paused) {
            match service.stop() {
                Ok(final_pause) => return Ok(paused || final_pause),
                Err(StopError::ReleaseUnconfirmed(e)) => {
                    *self = Self::ReleaseFailed;
                    return Err(e);
                }
                Err(StopError::Unavailable(e)) => {
                    *self = if paused {
                        Self::Paused
                    } else {
                        Self::Unavailable
                    };
                    return Err(e);
                }
            }
        }
        Ok(paused)
    }

    fn paused(&self) -> bool {
        match self {
            Self::Paused | Self::ReleaseFailed => true,
            Self::Active(service) => match &service.backend {
                #[cfg(target_os = "macos")]
                super::RunningBackend::Mac(thread) => {
                    thread.emergency_paused()
                        || matches!(
                            thread.health().capture,
                            keybridge_macos::CaptureState::SafePaused { .. }
                        )
                }
                #[cfg(target_os = "windows")]
                super::RunningBackend::Windows(thread) => thread.emergency_paused(),
            },
            _ => false,
        }
    }

    fn health(&self, config: &ConfigHealth) -> BackendHealthSnapshot {
        let (service, capture) = match self {
            Self::Active(service) => return service.backend.health_snapshot(config),
            Self::Idle => (
                if config.watcher_healthy {
                    "running"
                } else {
                    "degraded"
                },
                "NotRequested",
            ),
            Self::Paused => ("paused", "Paused"),
            Self::Unavailable => ("degraded", "Unavailable"),
            Self::ReleaseFailed => ("degraded", "ReleaseFailed"),
        };
        BackendHealthSnapshot {
            key: BackendHealthKey {
                service,
                capture: capture.into(),
                power: "Unknown".into(),
                devices: "NotRequested".into(),
                permissions: "NotProbed".into(),
                config_watcher_healthy: config.watcher_healthy,
                config_profile: config.profile.clone(),
                config_last_error: config.last_reload_error.clone(),
            },
            last_event_age: None,
            counters: None,
        }
    }

    fn wait_timeout(&mut self) -> Duration {
        let timeout = Duration::from_millis(250);
        if let Self::Active(service) = self {
            if service.backend.is_finished()
                || service
                    .worker
                    .as_ref()
                    .is_some_and(super::actions::Worker::finished)
            {
                eprintln!("keyboard backend stopped unexpectedly");
                if self.stop().is_ok() {
                    *self = Self::Unavailable;
                }
                return timeout;
            }
            #[cfg(target_os = "macos")]
            {
                let super::RunningBackend::Mac(thread) = &mut service.backend;
                if let Err(e) = thread.sync_caps_lock() {
                    eprintln!("Caps Lock bridge unavailable: {e}");
                    if self.stop().is_ok() {
                        *self = Self::Unavailable;
                    }
                    return timeout;
                }
                return thread.wait_for_workspace(timeout);
            }
        }
        timeout
    }
}

struct Controller<'a> {
    path: &'a Path,
    bridge: bool,
    capture: Capture,
    start: fn(&CompiledConfig, bool) -> Result<Capture, String>,
    active: Arc<CompiledConfig>,
    version: String,
    health: ConfigHealth,
    // 自己保存后也会收到文件通知。启动失败时不能由该通知再次切换后端。
    failed_revision: Option<String>,
}

fn source(config: &CompiledConfig) -> &str {
    config.source.as_deref().expect("文件和 IPC 快照都保留源码")
}

impl<'a> Controller<'a> {
    fn new(path: &'a Path, bridge: bool, paused: bool, active: Arc<CompiledConfig>) -> Self {
        let capture = if paused {
            Capture::Paused
        } else {
            Capture::start(&active, bridge).unwrap_or_else(|error| {
                eprintln!("keyboard backend unavailable: {error}");
                Capture::Unavailable
            })
        };
        Self {
            path,
            bridge,
            capture,
            start: Capture::start,
            version: revision(source(&active)),
            health: ConfigHealth {
                profile: active.profile.clone(),
                watcher_healthy: true,
                last_reload_error: None,
            },
            active,
            failed_revision: None,
        }
    }

    fn status(&self) -> Reply {
        let key = self.capture.health(&self.health).key;
        Reply::Status(Status {
            service: key.service.into(),
            capture: key.capture,
            power: key.power,
            devices: key.devices,
            profile: self.active.profile.clone(),
            schema_version: self.active.schema_version,
            active_revision: self.version.clone(),
            watcher_healthy: key.config_watcher_healthy,
            reload_error: key.config_last_error,
            paused: self.capture.paused(),
        })
    }

    fn resume(&mut self) -> Result<(), String> {
        let retry = matches!(self.capture, Capture::Unavailable);
        #[cfg(target_os = "macos")]
        let retry = if let Capture::Active(service) = &self.capture {
            let super::RunningBackend::Mac(thread) = &service.backend;
            matches!(
                thread.health().capture,
                keybridge_macos::CaptureState::PermissionDenied
            )
        } else {
            retry
        };
        if !self.capture.paused() && !retry {
            return Ok(());
        }
        self.capture.stop()?;
        self.capture = Capture::Unavailable;
        self.capture = (self.start)(&self.active, self.bridge)?;
        Ok(())
    }

    fn install(&mut self, next: Arc<CompiledConfig>) -> Result<(), String> {
        let paused = self.capture.stop()?;
        if !paused {
            self.capture = match (self.start)(&next, self.bridge) {
                Ok(capture) => capture,
                Err(e) => {
                    self.capture = (self.start)(&self.active, self.bridge).unwrap_or_else(|err| {
                        eprintln!("previous backend unavailable: {err}");
                        Capture::Unavailable
                    });
                    return Err(e);
                }
            };
        }
        self.active = next;
        self.health.profile.clone_from(&self.active.profile);
        Ok(())
    }

    fn apply(&mut self, next: Arc<CompiledConfig>, server: &Server) -> Reply {
        let version = revision(source(&next));
        if version != self.version
            || matches!(self.capture, Capture::Unavailable | Capture::ReleaseFailed)
        {
            if let Err(e) = self.install(next) {
                eprintln!("configuration saved but backend switch failed: {e}");
                self.failed_revision = Some(version);
                self.health.last_reload_error = Some("backend_switch_failed".into());
                server.publish(Event::ReloadRejected);
                return Reply::Error(ErrorCode::Unavailable);
            }
            self.version.clone_from(&version);
            server.publish(Event::Applied {
                revision: version.clone(),
            });
            println!("configuration applied, profile {}", self.active.profile);
        }
        self.failed_revision = None;
        self.health.last_reload_error = None;
        Reply::Applied { revision: version }
    }

    fn request(&mut self, request: &Request, server: &Server) -> Reply {
        match request {
            Request::GetStatus => self.status(),
            Request::GetCapabilities => Reply::Capabilities(Capabilities {
                platform: std::env::consts::OS.into(),
                keyboard: true,
                mouse: false,
                device_rules: false,
                capture_verifiable: cfg!(target_os = "macos"),
                caps_lock_via_f18: self.bridge,
            }),
            Request::GetPermissions => permissions(),
            Request::GetConfig => {
                let disk = fs::read_to_string(self.path).ok();
                let disk_revision = disk.as_deref().map(revision);
                Reply::Config {
                    source: source(&self.active).into(),
                    active_revision: self.version.clone(),
                    disk_source: disk.filter(|s| s != source(&self.active)),
                    disk_revision,
                }
            }
            Request::ValidateConfig { source } => match compile_with_diagnostics(source) {
                Ok(_) => Reply::Valid {
                    revision: revision(source),
                },
                Err(error) => Reply::Invalid(error),
            },
            Request::ApplyConfig {
                expected_revision,
                source,
            } => {
                if matches!(self.capture, Capture::ReleaseFailed) {
                    return Reply::Error(ErrorCode::Unavailable);
                }
                match save_snapshot(self.path, Some(expected_revision), source) {
                    Ok(next) => self.apply(Arc::new(next), server),
                    Err(SaveError::Invalid(error)) => Reply::Invalid(error),
                    Err(SaveError::Conflict) => Reply::Error(ErrorCode::Conflict),
                    Err(SaveError::Io(_)) => Reply::Error(ErrorCode::Io),
                }
            }
            Request::Pause | Request::Resume => {
                let result = if matches!(request, Request::Pause) {
                    self.capture.stop().map(|_| ())
                } else {
                    self.resume()
                };
                if let Err(e) = result {
                    eprintln!("capture control failed: {e}");
                    return Reply::Error(ErrorCode::Unavailable);
                }
                self.status()
            }
            Request::PreviewRule {
                key,
                modifiers,
                app_id,
                source,
            } => {
                let draft;
                let config = if let Some(text) = source {
                    draft = match compile_with_diagnostics(text) {
                        Ok(config) => config,
                        Err(e) => return Reply::Invalid(e),
                    };
                    &draft
                } else {
                    &self.active
                };
                Reply::Preview(
                    match config.preview_base_shortcut(*key, modifiers, app_id.as_deref()) {
                        Ok(ShortcutPreview::Rule(rule)) => Preview::Rule {
                            rule_number: rule.rule_number,
                            app_specific: rule.is_app_specific(),
                            priority: rule.priority,
                        },
                        Ok(ShortcutPreview::Pending(kind, timeout_ms)) => Preview::Pending {
                            kind: format!("{kind:?}"),
                            timeout_ms,
                        },
                        Ok(ShortcutPreview::EmergencyPause) => Preview::EmergencyPause,
                        Ok(ShortcutPreview::Forward) => Preview::Forward,
                        Err(_) => return Reply::Error(ErrorCode::InvalidPreview),
                    },
                )
            }
            Request::SubscribeEvents => Reply::Error(ErrorCode::InvalidRequest),
        }
    }

    fn watch(&mut self, status: WatchStatus, watcher: &ConfigFileWatcher, server: &Server) {
        match status {
            WatchStatus::Reloaded { .. } => {
                let candidate = watcher.store().snapshot();
                let text = source(&candidate);
                // 排队的旧通知不能覆盖刚由 IPC 保存的版本。
                if !fs::read_to_string(self.path).is_ok_and(|disk| disk == text) {
                    return;
                }
                self.health.watcher_healthy = true;
                if self
                    .failed_revision
                    .as_ref()
                    .is_some_and(|failed| *failed == revision(text))
                {
                    return;
                }
                if text == source(&self.active) {
                    // 自己保存的通知可能在用户尝试恢复之后才到达，不能以此重试捕获。
                    self.failed_revision = None;
                    self.health.last_reload_error = None;
                    return;
                }
                self.apply(candidate, server);
            }
            WatchStatus::ReloadRejected { .. } => {
                self.failed_revision = None;
                self.health.last_reload_error = Some("configuration_rejected".into());
                server.publish(Event::ReloadRejected);
                eprintln!("configuration rejected, previous rules remain active");
            }
            WatchStatus::WatchError { .. } => {
                self.health.watcher_healthy = false;
                self.health.last_reload_error = Some("watcher_error".into());
            }
        }
    }

    fn report(&self, server: &Server, last: &mut Option<BackendHealthKey>) {
        let snapshot = self.capture.health(&self.health);
        if last.as_ref() != Some(&snapshot.key) {
            println!("{}", snapshot.format_line());
            server.publish(Event::Health {
                service: snapshot.key.service.into(),
                capture: snapshot.key.capture.clone(),
                watcher_healthy: snapshot.key.config_watcher_healthy,
                reload_failed: snapshot.key.config_last_error.is_some(),
            });
            *last = Some(snapshot.key);
        }
    }
}

fn permissions() -> Reply {
    #[cfg(target_os = "macos")]
    if let Ok(status) = keybridge_macos::probe_permissions() {
        return Reply::Permissions(Permissions {
            listen: Some(status.listen_event_access),
            post: Some(status.post_event_access),
            accessibility: Some(status.accessibility_trusted),
        });
    }
    Reply::Permissions(Permissions {
        listen: None,
        post: None,
        accessibility: None,
    })
}

pub(super) fn run(
    path: &Path,
    bridge: bool,
    paused: bool,
    endpoint: &str,
    stop: &AtomicBool,
) -> Result<(), String> {
    // 多次通知只需一个唤醒信号。真实工作保存在 IPC 有界队列和 watcher 状态队列。
    let (tx, wake) = mpsc::sync_channel(1);
    let notify = move || {
        let _ = tx.try_send(());
        #[cfg(target_os = "macos")]
        keybridge_macos::wake_workspace();
    };
    let server = Server::bind_with_notify(endpoint, notify.clone())
        .map_err(|e| format!("无法启动本机 IPC，请检查是否已运行服务：{e}"))?;
    let watcher = ConfigFileWatcher::start_with_notify(path, notify)
        .map_err(|error| format!("cannot start config watcher: {error:?}"))?;
    let mut state = Controller::new(path, bridge, paused, watcher.store().snapshot());
    let mut last = None;
    state.report(&server, &mut last);
    while !stop.load(Ordering::Acquire) {
        // 限制每轮控制请求数量，为前台通知、配置监听和退出留出处理机会。
        for _ in 0..16 {
            let call = match server.try_recv() {
                Ok(call) => call,
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => return Err("IPC worker stopped".into()),
            };
            let reply = state.request(&call.request, &server);
            call.respond(reply);
            state.report(&server, &mut last);
        }
        loop {
            match watcher.try_status() {
                Ok(status) => state.watch(status, &watcher, &server),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    return Err("configuration watcher stopped unexpectedly".into());
                }
            }
        }
        state.report(&server, &mut last);
        if wake.try_recv().is_err() {
            let timeout = state.capture.wait_timeout();
            if !timeout.is_zero() {
                let _ = wake.recv_timeout(timeout);
            }
        }
    }
    state.capture.stop()?;
    println!("KeyBridge stopped");
    Ok(())
}

#[cfg(test)]
mod tests;
