//! Versioned TOML configuration parsing and compilation.
//!
//! Parsing and semantic validation happen before an [`Engine`] is created.
//! Platform services can therefore keep the currently active engine when a
//! file is malformed or contains an invalid rule.

#![forbid(unsafe_code)]

mod actions;
mod editor;
pub use actions::{CommandTargets, OutputAction, Program};
use editor::Location;
pub use editor::{
    Diagnostic, SaveError, compile_with_diagnostics, revision, save_atomic, save_snapshot,
    validate_toml,
};

use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc,
        mpsc::{self, Receiver, RecvTimeoutError, Sender, SyncSender},
    },
    thread::{self, JoinHandle},
    time::Duration,
};

use arc_swap::ArcSwap;
use keybridge_engine::{
    Engine, InputPattern, KeyMapping, KeyRule, LayerMode, MappingAction, Modifiers, PatternKind,
    ScopedRule, TapHoldMapping,
};
use keybridge_model::{DeviceId, KeyCode};
use notify::{Config as NotifyConfig, Event, RecommendedWatcher, RecursiveMode, Watcher};
use serde::{Deserialize, Serialize};

pub const CURRENT_SCHEMA_VERSION: u32 = 1;

pub struct CompiledConfig {
    /// 由 compile_toml 生成的快照保留与引擎一致的源码，不能用稍后重新读取的文件替代。
    pub source: Option<Arc<str>>,
    pub schema_version: u32,
    pub profile: String,
    pub engine: Engine,
    pub outputs: Arc<BTreeMap<usize, OutputAction>>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ShortcutPreview {
    Rule(keybridge_engine::RuleMatch),
    Pending(PatternKind, u64),
    EmergencyPause,
    Forward,
}

impl CompiledConfig {
    /// Creates a fresh runtime engine from this validated rule set.
    pub fn new_engine(&self) -> Engine {
        self.engine.clone()
    }

    /// 用独立前台快照查询新引擎的基础层，不依赖平台监听或输入权限。
    pub fn lookup_base_rule(
        &self,
        key: u16,
        app: Option<&str>,
    ) -> Result<Option<keybridge_engine::RuleMatch>, ConfigError> {
        Ok(match self.preview_base_shortcut(key, &[], app)? {
            ShortcutPreview::Rule(rule) => Some(rule),
            _ => None,
        })
    }

    pub fn preview_base_shortcut(
        &self,
        key: u16,
        names: &[String],
        app: Option<&str>,
    ) -> Result<ShortcutPreview, ConfigError> {
        let key = valid_key_code("from", key)?;
        let modifiers = Platform::current().resolve(names, "query")?;
        if Engine::is_emergency_shortcut(key, modifiers) {
            return Ok(ShortcutPreview::EmergencyPause);
        }
        let mut engine = self.new_engine();
        if let Some(foreground) = engine.bind_foreground() {
            foreground.publish(app);
        }
        Ok(engine
            .lookup_with_modifiers(DeviceId(0), key, modifiers)
            .map_or(ShortcutPreview::Forward, |rule| match rule.action {
                MappingAction::AwaitPattern(kind, timeout) => {
                    ShortcutPreview::Pending(kind, timeout / 1_000_000)
                }
                _ => ShortcutPreview::Rule(rule),
            }))
    }
}

/// Publishes complete, already-validated configuration snapshots.
///
/// Readers only clone an [`Arc`] and never wait for parsing, file I/O, or a
/// writer lock. A failed reload returns its validation error and leaves the
/// previous snapshot untouched.
pub struct ConfigStore {
    current: ArcSwap<CompiledConfig>,
}

enum WatchMessage {
    Change(notify::Result<Event>),
    Shutdown,
}

/// Outcome delivered by the configuration file watcher.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WatchStatus {
    Reloaded { profile: String },
    ReloadRejected { message: String },
    WatchError { message: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum WatchStartError {
    ThreadStart(String),
    WatchSetup(String),
    InitialRead(String),
    InitialConfig(ConfigError),
    WorkerStopped,
}

/// Watches the parent directory so editors that save with atomic rename are
/// handled, while still filtering notifications to the configured file.
pub struct ConfigFileWatcher {
    store: Arc<ConfigStore>,
    statuses: Receiver<WatchStatus>,
    shutdown: Sender<WatchMessage>,
    thread: Option<JoinHandle<()>>,
}

impl ConfigFileWatcher {
    /// Registers the native watcher, explicitly loads the initial file, and
    /// returns only after both startup steps succeed.
    pub fn start(path: impl AsRef<Path>) -> Result<Self, WatchStartError> {
        Self::start_with_notify(path, || {})
    }

    /// 状态排队后唤醒同时等待 IPC 的服务控制线程。
    pub fn start_with_notify(
        path: impl AsRef<Path>,
        notify: impl Fn() + Send + 'static,
    ) -> Result<Self, WatchStartError> {
        let path = absolute_path(path.as_ref()).map_err(WatchStartError::InitialRead)?;
        let parent = path
            .parent()
            .ok_or_else(|| WatchStartError::WatchSetup("config path has no parent".into()))?
            .to_path_buf();
        let target = path.clone();
        let (message_sender, message_receiver) = mpsc::channel();
        let (status_sender, status_receiver) = mpsc::channel();
        let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
        let shutdown_sender = message_sender.clone();

        let thread = thread::Builder::new()
            .name("keybridge-config-watch".into())
            .spawn(move || {
                run_config_watcher(
                    target,
                    parent,
                    message_sender,
                    message_receiver,
                    move |status| {
                        if status_sender.send(status).is_ok() {
                            notify();
                        }
                    },
                    ready_sender,
                );
            })
            .map_err(|error| WatchStartError::ThreadStart(error.to_string()))?;

        match ready_receiver.recv() {
            Ok(Ok(store)) => Ok(Self {
                store,
                statuses: status_receiver,
                shutdown: shutdown_sender,
                thread: Some(thread),
            }),
            Ok(Err(error)) => {
                let _ = thread.join();
                Err(error)
            }
            Err(_) => {
                let _ = thread.join();
                Err(WatchStartError::WorkerStopped)
            }
        }
    }

    pub fn store(&self) -> Arc<ConfigStore> {
        Arc::clone(&self.store)
    }

    pub fn try_status(&self) -> Result<WatchStatus, mpsc::TryRecvError> {
        self.statuses.try_recv()
    }

    pub fn recv_status_timeout(&self, timeout: Duration) -> Result<WatchStatus, RecvTimeoutError> {
        self.statuses.recv_timeout(timeout)
    }
}

impl Drop for ConfigFileWatcher {
    fn drop(&mut self) {
        let _ = self.shutdown.send(WatchMessage::Shutdown);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run_config_watcher(
    path: PathBuf,
    parent: PathBuf,
    callback_sender: Sender<WatchMessage>,
    messages: Receiver<WatchMessage>,
    publish: impl Fn(WatchStatus),
    ready: SyncSender<Result<Arc<ConfigStore>, WatchStartError>>,
) {
    let callback = move |result| {
        let _ = callback_sender.send(WatchMessage::Change(result));
    };
    let mut watcher = match RecommendedWatcher::new(callback, NotifyConfig::default()) {
        Ok(watcher) => watcher,
        Err(error) => {
            let _ = ready.send(Err(WatchStartError::WatchSetup(error.to_string())));
            return;
        }
    };
    if let Err(error) = watcher.watch(&parent, RecursiveMode::NonRecursive) {
        let _ = ready.send(Err(WatchStartError::WatchSetup(error.to_string())));
        return;
    }

    // The watcher is active before the initial read. Any concurrent change is
    // queued and processed after startup, so a rename cannot be missed.
    let source = match std::fs::read_to_string(&path) {
        Ok(source) => source,
        Err(error) => {
            let _ = ready.send(Err(WatchStartError::InitialRead(error.to_string())));
            return;
        }
    };
    let initial = match compile_toml(&source) {
        Ok(config) => config,
        Err(error) => {
            let _ = ready.send(Err(WatchStartError::InitialConfig(error)));
            return;
        }
    };
    let store = Arc::new(ConfigStore::new(initial));
    if ready.send(Ok(Arc::clone(&store))).is_err() {
        return;
    }
    while let Ok(message) = messages.recv() {
        let WatchMessage::Change(result) = message else {
            break;
        };
        let event = match result {
            Ok(event) => event,
            Err(error) => {
                publish(WatchStatus::WatchError {
                    message: error.to_string(),
                });
                continue;
            }
        };
        if !event.paths.iter().any(|changed| same_path(changed, &path)) {
            continue;
        }
        if wait_for_quiet_period(&messages) {
            break;
        }

        let mut last_error = None;
        let retry_delays = [
            Duration::ZERO,
            Duration::from_millis(40),
            Duration::from_millis(80),
            Duration::from_millis(160),
            Duration::from_millis(320),
        ];
        for delay in retry_delays {
            if !delay.is_zero() {
                thread::sleep(delay);
            }
            match std::fs::read_to_string(&path) {
                Ok(source) => match store.reload_toml(&source) {
                    Ok(config) => {
                        publish(WatchStatus::Reloaded {
                            profile: config.profile.clone(),
                        });
                        last_error = None;
                        break;
                    }
                    Err(error) => last_error = Some(error.to_string()),
                },
                Err(error) => last_error = Some(error.to_string()),
            }
        }
        if let Some(message) = last_error {
            publish(WatchStatus::ReloadRejected { message });
        }
    }
    let _ = watcher.unwatch(&parent);
}

fn wait_for_quiet_period(messages: &Receiver<WatchMessage>) -> bool {
    loop {
        match messages.recv_timeout(Duration::from_millis(80)) {
            Ok(WatchMessage::Shutdown) => return true,
            Ok(WatchMessage::Change(_)) => continue,
            Err(RecvTimeoutError::Timeout) => return false,
            Err(RecvTimeoutError::Disconnected) => return true,
        }
    }
}

fn absolute_path(path: &Path) -> Result<PathBuf, String> {
    let absolute = if path.is_absolute() {
        path.to_path_buf()
    } else {
        std::env::current_dir()
            .map_err(|error| error.to_string())?
            .join(path)
    };
    let parent = absolute
        .parent()
        .ok_or_else(|| "config path has no parent".to_owned())?
        .canonicalize()
        .map_err(|error| error.to_string())?;
    let file_name = absolute
        .file_name()
        .ok_or_else(|| "config path has no file name".to_owned())?;
    Ok(parent.join(file_name))
}

fn same_path(changed: &Path, target: &Path) -> bool {
    changed == target
}

impl ConfigStore {
    pub fn new(initial: CompiledConfig) -> Self {
        Self {
            current: ArcSwap::from_pointee(initial),
        }
    }

    pub fn snapshot(&self) -> Arc<CompiledConfig> {
        self.current.load_full()
    }

    pub fn reload_toml(&self, source: &str) -> Result<Arc<CompiledConfig>, ConfigError> {
        let compiled = Arc::new(compile_toml(source)?);
        self.current.store(Arc::clone(&compiled));
        Ok(compiled)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConfigError {
    Parse(String),
    UnsupportedSchemaVersion(u32),
    EmptyProfile,
    InvalidApp(String),
    InvalidKeyCode { field: &'static str, value: u16 },
    ZeroTimeout { from: u16 },
    TimeoutOverflow { from: u16 },
    Engine(String),
}

impl std::fmt::Display for ConfigError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Parse(message) => write!(formatter, "TOML parsing failed: {message}"),
            Self::UnsupportedSchemaVersion(version) => {
                write!(formatter, "unsupported schema version {version}")
            }
            Self::InvalidApp(reason) => write!(formatter, "invalid app alias: {reason}"),
            Self::EmptyProfile => formatter.write_str("profile name must not be empty"),
            Self::InvalidKeyCode { field, value } => {
                write!(formatter, "invalid HID key code {value} in {field}")
            }
            Self::ZeroTimeout { from } => {
                write!(
                    formatter,
                    "Tap-Hold timeout must be positive for source key {from}"
                )
            }
            Self::TimeoutOverflow { from } => {
                write!(
                    formatter,
                    "Tap-Hold timeout is too large for source key {from}"
                )
            }
            Self::Engine(message) => write!(formatter, "invalid mapping rules: {message}"),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct ConfigDocument {
    pub schema_version: u32,
    pub profile: String,
    #[serde(default)]
    pub apps: BTreeMap<String, AppAlias>,
    #[serde(default)]
    pub commands: BTreeMap<String, CommandTargets>,
    #[serde(default)]
    pub rules: Vec<RuleDocument>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct AppAlias {
    #[serde(default)]
    pub macos: Vec<String>,
    #[serde(default)]
    pub windows: Vec<String>,
}

impl AppAlias {
    fn validate(&self, name: &str) -> Result<(), ConfigError> {
        if name.is_empty()
            || name.trim() != name
            || name.chars().any(char::is_control)
            || (self.macos.is_empty() && self.windows.is_empty())
        {
            return Err(ConfigError::InvalidApp(format!(
                "{name:?} requires a name and at least one application"
            )));
        }
        for (platform, values) in [("macos", &self.macos), ("windows", &self.windows)] {
            let mut seen = HashSet::new();
            for id in values {
                if id.is_empty()
                    || id.trim() != id
                    || id.chars().any(char::is_control)
                    || id.contains(['/', '\\', ':', '*', '?'])
                    || (platform == "macos" && id.chars().any(char::is_whitespace))
                    || !seen.insert(id.to_lowercase())
                {
                    return Err(ConfigError::InvalidApp(format!(
                        "apps.{name}.{platform}: invalid or duplicate identifier {id:?}"
                    )));
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct RuleDocument {
    pub app: Option<String>,
    #[serde(default)]
    pub priority: i32,
    pub layer: Option<u8>,
    pub from: Option<u16>,
    pub chord: Option<Vec<u16>>,
    pub sequence: Option<Vec<u16>>,
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub modifiers: Vec<String>,
    pub action: ActionDocument,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum ActionDocument {
    Text {
        text: String,
    },
    Command {
        name: String,
    },
    OnRelease {
        to: u16,
    },
    Momentary {
        target: u8,
    },
    Toggle {
        target: u8,
    },
    OneShot {
        target: u8,
    },
    TapLayer {
        tap: u16,
        target: u8,
        timeout_ms: u64,
        #[serde(default = "default_hold_on_other_key")]
        hold_on_other_key: bool,
    },
    Shortcut {
        to: u16,
        modifiers: Vec<String>,
    },
    Key {
        to: u16,
    },
    TapHold {
        tap: u16,
        hold: u16,
        timeout_ms: u64,
        #[serde(default = "default_hold_on_other_key")]
        hold_on_other_key: bool,
    },
}

impl RuleDocument {
    fn input(
        &self,
        field: &str,
        at: &mut Location,
    ) -> Result<(KeyCode, Option<InputPattern>), ConfigError> {
        let (kind, raw, default_ms) = match (self.from, &self.chord, &self.sequence) {
            (Some(key), None, None) if self.timeout_ms.is_none() => {
                return Ok((valid_key_code("from", key)?, None));
            }
            (None, Some(keys), None) => (PatternKind::Chord, keys, 60),
            (None, None, Some(keys)) => (PatternKind::Sequence, keys, 400),
            _ => {
                return Err(ConfigError::Engine(format!(
                    "{field}: choose one of from, chord, sequence. Only multi-key inputs accept timeout_ms"
                )));
            }
        };
        let keys = raw
            .iter()
            .map(|&key| valid_key_code("pattern", key))
            .collect::<Result<Vec<_>, _>>()?;
        let first = *keys
            .first()
            .ok_or_else(|| ConfigError::Engine(format!("{field}: empty input")))?;
        let ms = self.timeout_ms.unwrap_or(default_ms);
        if !(1..=5000).contains(&ms) {
            at.field = "timeout_ms";
            return Err(ConfigError::Engine(format!(
                "{field}: timeout_ms must be 1..=5000"
            )));
        }
        Ok((
            first,
            Some(InputPattern {
                kind,
                keys,
                timeout_ns: ms * 1_000_000,
            }),
        ))
    }
}

fn default_hold_on_other_key() -> bool {
    true
}

fn timeout_ns(from: u16, ms: u64) -> Result<u64, ConfigError> {
    if ms == 0 {
        return Err(ConfigError::ZeroTimeout { from });
    }
    ms.checked_mul(1_000_000)
        .ok_or(ConfigError::TimeoutOverflow { from })
}

#[derive(Clone, Copy)]
enum Platform {
    MacOs,
    Windows,
}

impl Platform {
    fn current() -> Self {
        if cfg!(target_os = "windows") {
            Self::Windows
        } else {
            Self::MacOs
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::MacOs => "macos",
            Self::Windows => "windows",
        }
    }

    fn resolve(self, names: &[String], field: &str) -> Result<Modifiers, ConfigError> {
        let mut result = Modifiers::default();
        for name in names {
            let modifier = match name.as_str() {
                "Primary" => match self {
                    Self::MacOs => Modifiers::META,
                    Self::Windows => Modifiers::CTRL,
                },
                "Ctrl" => Modifiers::CTRL,
                "Shift" => Modifiers::SHIFT,
                "Alt" => Modifiers::ALT,
                "Meta" => Modifiers::META,
                _ => {
                    return Err(ConfigError::Engine(format!(
                        "{field}: unknown modifier {name:?}"
                    )));
                }
            };
            if !result.insert(modifier) {
                return Err(ConfigError::Engine(format!(
                    "{} {field}: duplicate modifier {name:?}",
                    self.name()
                )));
            }
        }
        Ok(result)
    }
}

impl ConfigDocument {
    pub fn parse(toml_source: &str) -> Result<Self, ConfigError> {
        toml::from_str(toml_source).map_err(|error| {
            // toml 的 Display 会包含原始配置行，不能直接进入守护进程日志。
            let location = error
                .span()
                .map(|range| {
                    let prefix = &toml_source.as_bytes()[..range.start];
                    let line = 1 + prefix.iter().filter(|&&byte| byte == b'\n').count();
                    format!(" at line {line}")
                })
                .unwrap_or_default();
            ConfigError::Parse(format!("invalid syntax or field{location}"))
        })
    }

    pub fn compile(self) -> Result<CompiledConfig, ConfigError> {
        self.compile_at(&mut Location::default())
    }

    fn compile_at(self, at: &mut Location) -> Result<CompiledConfig, ConfigError> {
        at.field = "schema_version";
        if self.schema_version != CURRENT_SCHEMA_VERSION {
            return Err(ConfigError::UnsupportedSchemaVersion(self.schema_version));
        }
        at.field = "profile";
        if self.profile.trim().is_empty() {
            return Err(ConfigError::EmptyProfile);
        }
        for (name, alias) in &self.apps {
            at.named("apps", name);
            alias.validate(name)?;
        }
        let outputs = Arc::new(self.outputs(at)?);
        // 两端共同校验，包括仅在另一平台展开后出现的冲突。
        let macos = self.build(Platform::MacOs, at)?;
        let windows = self.build(Platform::Windows, at)?;
        let engine = match Platform::current() {
            Platform::Windows => windows,
            Platform::MacOs => macos,
        };
        Ok(CompiledConfig {
            source: None,
            schema_version: self.schema_version,
            outputs,
            profile: self.profile,
            engine,
        })
    }

    fn build(&self, platform: Platform, at: &mut Location) -> Result<Engine, ConfigError> {
        let mut rules = Vec::with_capacity(self.rules.len());
        for (index, rule) in self.rules.iter().enumerate() {
            at.rule(index, "app");
            let alias = rule
                .app
                .as_ref()
                .map(|name| {
                    self.apps
                        .get(name)
                        .ok_or_else(|| ConfigError::InvalidApp(format!("undefined alias {name:?}")))
                })
                .transpose()?;
            let apps = alias.map(|alias| match platform {
                Platform::MacOs => alias.macos.as_slice(),
                Platform::Windows => alias.windows.as_slice(),
            });
            let apps = if let ActionDocument::Command { name } = &rule.action {
                let targets = &self.commands[name];
                if targets.target(platform).is_none() {
                    Some([].as_slice())
                } else {
                    apps
                }
            } else {
                apps
            };
            // 空作用域仍保留规则序号。仅在有匹配应用的平台展开 Primary，
            // 避免 macOS 专属的 Ctrl → Primary 在 Windows 被误判为恒等映射。
            let resolver = match (platform, apps) {
                (Platform::MacOs, Some([])) => Platform::Windows,
                (Platform::Windows, Some([])) => Platform::MacOs,
                _ => platform,
            };
            let field = format!("rule {}", index + 1);
            at.field = "modifiers";
            let modifiers = resolver.resolve(&rule.modifiers, &field)?;
            at.field = if rule.chord.is_some() {
                "chord"
            } else if rule.sequence.is_some() {
                "sequence"
            } else {
                "from"
            };
            let (from, pattern) = rule.input(&field, at)?;
            if matches!(
                rule.action,
                ActionDocument::Text { .. } | ActionDocument::Command { .. }
            ) && (matches!(from.0, 0xe0..=0xe7)
                || Engine::is_emergency_shortcut(from, modifiers))
            {
                return Err(ConfigError::Engine(format!(
                    "{field}: invalid extended action input"
                )));
            }
            at.field = "action";
            let action = match rule.action {
                ActionDocument::Text { .. } => MappingAction::Text,
                ActionDocument::Command { .. } => MappingAction::Command,
                ActionDocument::Shortcut { to, ref modifiers } => MappingAction::Shortcut {
                    key: valid_key_code("to", to)?,
                    modifiers: resolver.resolve(modifiers, &format!("{field} action"))?,
                },
                ActionDocument::OnRelease { to } => {
                    MappingAction::OnRelease(valid_key_code("to", to)?)
                }
                ActionDocument::Momentary { target } => MappingAction::Layer {
                    target,
                    mode: LayerMode::Momentary,
                },
                ActionDocument::Toggle { target } => MappingAction::Layer {
                    target,
                    mode: LayerMode::Toggle,
                },
                ActionDocument::OneShot { target } => MappingAction::Layer {
                    target,
                    mode: LayerMode::OneShot,
                },
                ActionDocument::TapLayer {
                    tap,
                    target,
                    timeout_ms,
                    hold_on_other_key,
                } => MappingAction::TapLayer {
                    tap: valid_key_code("tap", tap)?,
                    target,
                    timeout_ns: timeout_ns(from.0, timeout_ms)?,
                    hold_on_other_key,
                },
                ActionDocument::Key { to } => MappingAction::Key(valid_key_code("to", to)?),
                ActionDocument::TapHold {
                    tap,
                    hold,
                    timeout_ms,
                    hold_on_other_key,
                } => {
                    let timeout_ns = timeout_ns(from.0, timeout_ms)?;
                    MappingAction::TapHold(TapHoldMapping {
                        tap: valid_key_code("tap", tap)?,
                        hold: valid_key_code("hold", hold)?,
                        timeout_ns,
                        hold_on_other_key,
                    })
                }
            };
            rules.push((
                ScopedRule {
                    modifiers,
                    layer: rule.layer,
                    rule: KeyRule { from, action },
                    priority: rule.priority,
                    apps,
                },
                pattern,
            ));
        }
        // 引擎按顺序消费规则。跨规则层校验在迭代结束后执行，不能归因于最后一条。
        let mut inputs = rules.into_iter();
        Engine::from_inputs(&mut inputs).map_err(|error| {
            use keybridge_engine::MappingError::*;
            let index = self.rules.len().saturating_sub(inputs.len() + 1);
            match error {
                UnreachableLayer(_) | InvalidLayer(1..) | LayerControlConflict(_) => {
                    *at = Location {
                        field: "rules",
                        ..Default::default()
                    };
                }
                InvalidLayer(0) => at.rule(
                    index,
                    if self.rules[index].layer == Some(0) {
                        "layer"
                    } else {
                        "action.target"
                    },
                ),
                IdentityMapping(_) | InvalidShortcut(_) | ZeroTapHoldTimeout(_) => {
                    at.rule(index, "action")
                }
                _ => at.rule(
                    index,
                    if self.rules[index].chord.is_some() {
                        "chord"
                    } else if self.rules[index].sequence.is_some() {
                        "sequence"
                    } else {
                        "from"
                    },
                ),
            }
            ConfigError::Engine(format!("{}: {error:?}", platform.name()))
        })
    }
}

pub fn compile_toml(toml_source: &str) -> Result<CompiledConfig, ConfigError> {
    let mut config = ConfigDocument::parse(toml_source)?.compile()?;
    config.source = Some(Arc::from(toml_source));
    Ok(config)
}

fn valid_key_code(field: &'static str, value: u16) -> Result<KeyCode, ConfigError> {
    if !is_supported_v1_key_code(value) {
        return Err(ConfigError::InvalidKeyCode { field, value });
    }
    Ok(KeyCode(value))
}

fn is_supported_v1_key_code(value: u16) -> bool {
    matches!(
        value,
        0x04..=0x31 | 0x33..=0x45 | 0x4a..=0x4b | 0x4d..=0x63 | 0xe0..=0xe7
    )
}

/// Convenience constructor for callers generating a document programmatically.
pub fn key_mapping(from: u16, to: u16) -> Result<KeyMapping, ConfigError> {
    Ok(KeyMapping {
        from: valid_key_code("from", from)?,
        to: valid_key_code("to", to)?,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::{
        ActionDocument, CURRENT_SCHEMA_VERSION, ConfigDocument, ConfigError, compile_toml,
    };
    use keybridge_model::{DeviceId, InputCode, InputEvent, KeyCode, PressState};

    fn basic_config(action: &str) -> String {
        format!(
            "schema_version = {CURRENT_SCHEMA_VERSION}\nprofile = \"default\"\n\n[[rules]]\nfrom = 4\naction = {action}\n"
        )
    }

    #[test]
    fn parses_and_compiles_single_key_rule() {
        let mut config = compile_toml(&basic_config("{ type = \"key\", to = 5 }"))
            .expect("valid config should compile");
        assert_eq!(config.profile, "default");
        let result = config
            .engine
            .process(InputEvent {
                device: DeviceId(1),
                input: InputCode::Key(keybridge_model::KeyCode(4)),
                state: PressState::Down,
                timestamp_ns: 0,
            })
            .expect("engine should process compiled rule");
        assert!(matches!(result.outputs[0].key, keybridge_model::KeyCode(5)));
    }

    #[test]
    fn empty_rule_list_is_a_valid_passthrough_configuration() {
        let mut config = compile_toml("schema_version = 1\nprofile = \"passthrough\"\n")
            .expect("empty config should compile");
        let result = config
            .engine
            .process(InputEvent {
                device: DeviceId(1),
                input: InputCode::Key(KeyCode(4)),
                state: PressState::Down,
                timestamp_ns: 0,
            })
            .expect("passthrough engine should process input");
        assert_eq!(
            result.original,
            keybridge_engine::OriginalDisposition::Forward
        );
    }

    #[test]
    fn compiles_tap_hold_milliseconds_to_nanoseconds() {
        let mut config = compile_toml(&basic_config(
            "{ type = \"tap_hold\", tap = 41, hold = 224, timeout_ms = 175 }",
        ))
        .expect("valid tap-hold should compile");
        let down = config
            .engine
            .process(InputEvent {
                device: DeviceId(1),
                input: InputCode::Key(KeyCode(4)),
                state: PressState::Down,
                timestamp_ns: 0,
            })
            .expect("engine should process tap-hold");
        assert!(down.outputs.is_empty());
        let hold = config
            .engine
            .tick(175_000_000)
            .expect("timer should resolve tap-hold");
        assert_eq!(hold.outputs[0].key, KeyCode(224));
    }

    #[test]
    fn rejects_schema_profile_key_and_timeout_errors() {
        let invalid_version = basic_config("{ type = \"key\", to = 5 }")
            .replace("schema_version = 1", "schema_version = 99");
        assert!(matches!(
            compile_toml(&invalid_version),
            Err(ConfigError::UnsupportedSchemaVersion(99))
        ));

        let invalid_key = basic_config("{ type = \"key\", to = 256 }");
        assert!(matches!(
            compile_toml(&invalid_key),
            Err(ConfigError::InvalidKeyCode {
                field: "to",
                value: 256
            })
        ));

        let reserved_key = basic_config("{ type = \"key\", to = 0 }");
        assert!(matches!(
            compile_toml(&reserved_key),
            Err(ConfigError::InvalidKeyCode {
                field: "to",
                value: 0
            })
        ));

        let unsupported_key = basic_config("{ type = \"key\", to = 70 }");
        assert!(matches!(
            compile_toml(&unsupported_key),
            Err(ConfigError::InvalidKeyCode {
                field: "to",
                value: 70
            })
        ));

        let invalid_timeout =
            basic_config("{ type = \"tap_hold\", tap = 41, hold = 224, timeout_ms = 0 }");
        assert!(matches!(
            compile_toml(&invalid_timeout),
            Err(ConfigError::ZeroTimeout { from: 4 })
        ));
    }

    #[test]
    fn malformed_toml_is_reported_without_guessing() {
        assert!(matches!(
            ConfigDocument::parse("schema_version = ["),
            Err(ConfigError::Parse(_))
        ));
    }

    #[test]
    fn misspelled_schema_fields_are_rejected() {
        let source = "schema_version = 1\nprofile = \"default\"\n\n[[rules]]\nfrom = 4\naction = { type = \"key\", too = 5 }\n";
        assert!(matches!(compile_toml(source), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn duplicate_sources_are_rejected_by_engine_compilation() {
        let source = "schema_version = 1\nprofile = \"default\"\n\n[[rules]]\nfrom = 4\naction = { type = \"key\", to = 5 }\n\n[[rules]]\nfrom = 4\naction = { type = \"key\", to = 6 }\n"
            .to_owned();
        assert!(matches!(compile_toml(&source), Err(ConfigError::Engine(_))));
    }

    #[test]
    fn default_tap_hold_policy_is_hold_on_other_key() {
        let document = ConfigDocument::parse(&basic_config(
            "{ type = \"tap_hold\", tap = 41, hold = 224, timeout_ms = 175 }",
        ))
        .expect("valid TOML");
        assert!(matches!(
            document.rules[0].action,
            ActionDocument::TapHold {
                hold_on_other_key: true,
                ..
            }
        ));
    }

    #[test]
    fn invalid_reload_keeps_the_previous_snapshot() {
        let initial =
            compile_toml(&basic_config("{ type = \"key\", to = 5 }")).expect("initial config");
        let store = super::ConfigStore::new(initial);
        let before = store.snapshot();
        let result = store.reload_toml("schema_version = [");
        assert!(matches!(result, Err(ConfigError::Parse(_))));
        let after = store.snapshot();
        assert_eq!(before.profile, after.profile);
        assert_eq!(Arc::as_ptr(&before), Arc::as_ptr(&after));
    }

    #[test]
    fn valid_reload_publishes_a_complete_new_snapshot() {
        let initial =
            compile_toml(&basic_config("{ type = \"key\", to = 5 }")).expect("initial config");
        let store = super::ConfigStore::new(initial);
        let updated_source = basic_config("{ type = \"key\", to = 6 }");
        let updated = store.reload_toml(&updated_source).expect("reload config");
        assert_eq!(Arc::as_ptr(&updated), Arc::as_ptr(&store.snapshot()));
        assert_eq!(updated.profile, "default");
    }

    #[test]
    fn native_watcher_reloads_atomic_replace_and_keeps_last_good_snapshot() {
        use std::{
            fs,
            sync::atomic::{AtomicU64, Ordering},
            time::{Duration, Instant},
        };

        static NEXT_DIRECTORY: AtomicU64 = AtomicU64::new(1);
        let directory = std::env::temp_dir().join(format!(
            "keybridge-config-watch-{}-{}",
            std::process::id(),
            NEXT_DIRECTORY.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&directory).expect("temporary config directory");
        let path = directory.join("config.toml");
        fs::write(&path, basic_config("{ type = \"key\", to = 5 }")).expect("initial config file");
        let watcher = super::ConfigFileWatcher::start(&path).expect("watcher should start");
        let store = watcher.store();
        let initial = store.snapshot();
        fs::write(&path, "schema_version = [").expect("write invalid config");
        let deadline = Instant::now() + Duration::from_secs(5);
        let rejected = loop {
            assert!(
                Instant::now() < deadline,
                "watcher did not reject invalid config"
            );
            match watcher.recv_status_timeout(Duration::from_millis(250)) {
                Ok(super::WatchStatus::ReloadRejected { .. }) => break true,
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(error) => panic!("watcher status channel failed: {error}"),
            }
        };
        assert!(rejected);
        assert!(Arc::ptr_eq(&initial, &store.snapshot()));

        let replacement = directory.join("config.toml.new");
        fs::write(&replacement, basic_config("{ type = \"key\", to = 6 }"))
            .expect("write replacement config");
        fs::rename(&replacement, &path).expect("atomically replace config");
        let deadline = Instant::now() + Duration::from_secs(5);
        let updated = loop {
            assert!(
                Instant::now() < deadline,
                "watcher did not reload replacement"
            );
            match watcher.recv_status_timeout(Duration::from_millis(250)) {
                Ok(super::WatchStatus::Reloaded { .. }) => {
                    let snapshot = store.snapshot();
                    if !Arc::ptr_eq(&initial, &snapshot) {
                        break snapshot;
                    }
                }
                Ok(_) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => continue,
                Err(error) => panic!("watcher status channel failed: {error}"),
            }
        };
        assert!(!Arc::ptr_eq(&initial, &updated));
        drop(watcher);
        fs::remove_dir_all(directory).expect("remove temporary config directory");
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;
    use keybridge_model::{InputCode, InputEvent, PressState};

    const SOURCE: &str = r#"
schema_version = 1
profile = "shortcuts"
[[rules]]
from = 4
modifiers = ["Primary"]
action = { type = "shortcut", to = 5, modifiers = ["Shift", "Primary"] }
"#;

    #[test]
    fn primary_compiles_both_input_and_output_on_each_target() {
        let doc = ConfigDocument::parse(SOURCE).unwrap();
        for (platform, primary, other) in
            [(Platform::MacOs, 227, 224), (Platform::Windows, 224, 227)]
        {
            let mut engine = doc.build(platform, &mut Default::default()).unwrap();
            let event = |code| InputEvent {
                device: DeviceId(0),
                input: InputCode::Key(KeyCode(code)),
                state: PressState::Down,
                timestamp_ns: 0,
            };
            engine.process(event(primary)).unwrap();
            let result = engine.process(event(4)).unwrap();
            assert_eq!(
                result.outputs.iter().map(|o| o.key.0).collect::<Vec<_>>(),
                [225, 5]
            );
            let mut engine = doc.build(platform, &mut Default::default()).unwrap();
            engine.process(event(other)).unwrap();
            assert_eq!(
                engine.process(event(4)).unwrap().original,
                keybridge_engine::OriginalDisposition::Forward
            );
            let mut engine =
                ConfigDocument::parse(&SOURCE.replace("modifiers = [\"Primary\"]", ""))
                    .unwrap()
                    .build(platform, &mut Default::default())
                    .unwrap();
            let result = engine.process(event(4)).unwrap();
            assert_eq!(result.outputs.len(), 3);
            assert!(
                result.outputs[..2]
                    .iter()
                    .any(|event| event.key == KeyCode(primary))
            );
            assert_eq!(result.outputs[2].key, KeyCode(5));
        }
    }

    #[test]
    fn invalid_shortcuts_and_platform_collisions_do_not_replace_snapshot() {
        let store = ConfigStore::new(compile_toml(SOURCE).unwrap());
        let before = store.snapshot();
        for invalid in [
            SOURCE.replace("Primary", "Primay"),
            SOURCE.replace("Shift", "Ctrl"),
            SOURCE.replace("Shift", "Meta"),
            SOURCE.replace("from = 4", "from = 224"),
            SOURCE.replace("to = 5", "to = 225"),
            SOURCE.replace("[\"Shift\", \"Primary\"]", "[]"),
            SOURCE
                .replace("to = 5", "to = 4")
                .replace("\"Shift\", ", ""),
            SOURCE.replace("[\"Primary\"]", "[\"Alt\", \"Alt\"]"),
        ] {
            assert!(store.reload_toml(&invalid).is_err(), "{invalid}");
            assert!(Arc::ptr_eq(&before, &store.snapshot()));
        }
        for (name, platform) in [("Ctrl", "windows"), ("Meta", "macos")] {
            let collision = format!(
                "{SOURCE}\n[[rules]]\nfrom=4\nmodifiers=[\"{name}\"]\naction={{type=\"key\",to=6}}"
            );
            let error = store.reload_toml(&collision).err().unwrap().to_string();
            assert!(
                error.contains(platform) && error.contains("DuplicateSource"),
                "{error}"
            );
            assert!(Arc::ptr_eq(&before, &store.snapshot()));
        }
    }

    #[test]
    fn platform_only_alias_does_not_create_false_primary_conflicts() {
        for (platform, source) in [("macos", "Ctrl"), ("windows", "Meta")] {
            let config = format!(
                r#"
schema_version=1
profile="targeted"
[apps.editor]
{platform}=["editor"]
[[rules]]
app="editor"
from=6
modifiers=["{source}"]
action={{type="shortcut", to=6, modifiers=["Primary"]}}
[[rules]]
from=7
action={{type="key",to=8}}
"#
            );
            let compiled = compile_toml(&config).unwrap();
            let matched = compiled
                .preview_base_shortcut(6, &[source.into()], Some("editor"))
                .unwrap();
            assert_eq!(
                matches!(matched, ShortcutPreview::Rule(_)),
                Platform::current().name() == platform
            );
            assert_eq!(
                compiled
                    .lookup_base_rule(7, None)
                    .unwrap()
                    .unwrap()
                    .rule_number,
                2
            );
            assert_eq!(
                compiled.engine.requires_modifiers(),
                matches!(matched, ShortcutPreview::Rule(_))
            );
        }
    }

    #[test]
    fn shortcuts_in_a_one_shot_layer_use_normalized_modifier_sets() {
        let config = compile_toml(&format!(
            r#"{SOURCE}
[[rules]]
from=6
action={{type="one_shot", target=1}}
[[rules]]
layer=1
from=4
modifiers=["Shift","Alt"]
action={{type="key",to=7}}
"#
        ))
        .unwrap();
        let mut engine = config.new_engine();
        for key in [6, 230, 225] {
            engine
                .process(InputEvent {
                    device: DeviceId(1),
                    input: InputCode::Key(KeyCode(key)),
                    state: PressState::Down,
                    timestamp_ns: 0,
                })
                .unwrap();
        }
        assert_eq!(
            engine.lookup_rule(DeviceId(1), KeyCode(4)).unwrap().layer,
            Some(1)
        );
        let outputs = engine
            .process(InputEvent {
                device: DeviceId(1),
                input: InputCode::Key(KeyCode(4)),
                state: PressState::Down,
                timestamp_ns: 0,
            })
            .unwrap()
            .outputs;
        assert_eq!(outputs.last().unwrap().key, KeyCode(7));
        assert!(engine.lookup_rule(DeviceId(1), KeyCode(4)).is_none());
    }
}
