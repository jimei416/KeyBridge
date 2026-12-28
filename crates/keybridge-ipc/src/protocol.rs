//! v1 每条连接一条请求。订阅在确认后复用连接单向发送状态事件。
use keybridge_config::Diagnostic;
use serde::{Deserialize, Serialize};

pub const VERSION: u16 = 1;
pub const MAX_FRAME: usize = 2 * 1024 * 1024;
pub const DEFAULT_ENDPOINT: &str = "daemon";

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case", deny_unknown_fields)]
pub enum Request {
    GetStatus,
    GetCapabilities,
    GetPermissions,
    GetConfig,
    ValidateConfig {
        source: String,
    },
    ApplyConfig {
        expected_revision: String,
        source: String,
    },
    Pause,
    Resume,
    PreviewRule {
        key: u16,
        #[serde(default)]
        modifiers: Vec<String>,
        app_id: Option<String>,
        /// 省略时查询当前生效的基础层。提供时仅离线编译草稿。
        source: Option<String>,
    },
    SubscribeEvents,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Status {
    pub service: String,
    pub capture: String,
    pub power: String,
    pub devices: String,
    pub profile: String,
    pub schema_version: u32,
    pub active_revision: String,
    pub watcher_healthy: bool,
    pub reload_error: Option<String>,
    pub paused: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Permissions {
    pub listen: Option<bool>,
    pub post: Option<bool>,
    pub accessibility: Option<bool>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Capabilities {
    pub platform: String,
    pub keyboard: bool,
    pub mouse: bool,
    pub device_rules: bool,
    pub capture_verifiable: bool,
    pub caps_lock_via_f18: bool,
}

#[derive(Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Preview {
    Rule {
        rule_number: usize,
        app_specific: bool,
        priority: i32,
    },
    Pending {
        kind: String,
        timeout_ms: u64,
    },
    Forward,
    EmergencyPause,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    UnsupportedVersion,
    InvalidRequest,
    TooLarge,
    Busy,
    Conflict,
    Unavailable,
    Io,
    InvalidPreview,
}

/// 事件只含离散状态，不含配置、按键、命令参数或用户输入。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Event {
    Health {
        service: String,
        capture: String,
        watcher_healthy: bool,
        reload_failed: bool,
    },
    Applied {
        revision: String,
    },
    ReloadRejected,
    Dropped {
        count: u64,
    },
}

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reply {
    Status(Status),
    Permissions(Permissions),
    Capabilities(Capabilities),
    Config {
        source: String,
        active_revision: String,
        disk_revision: Option<String>,
        /// 只在磁盘与已生效快照不同时返回外部版本，允许用户显式处理冲突。
        disk_source: Option<String>,
    },
    Valid {
        revision: String,
    },
    Applied {
        revision: String,
    },
    Preview(Preview),
    Invalid(Diagnostic),
    Error(ErrorCode),
    Subscribed,
    Event(Event),
}
