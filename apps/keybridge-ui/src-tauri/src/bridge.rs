//! 本机 IPC 客户端封装与配置双向编辑辅助。
//!
//! 所有输入设备控制均由 `keybridge-daemon` 持有，本模块仅通过同用户本机 IPC
//! 读取状态、校验或应用配置，并使用 `keybridge-config` 进行纯内存双向同步。

use keybridge_config::{ConfigDocument, Diagnostic, revision, validate_toml};
use keybridge_ipc::{
    Capabilities, DEFAULT_ENDPOINT, ErrorCode, Permissions, Preview, Reply, Request, Status, call,
};
use serde::{Deserialize, Serialize};
use std::io;

pub fn resolve_endpoint() -> String {
    match std::env::var("KEYBRIDGE_IPC_ENDPOINT") {
        Ok(value)
            if !value.is_empty()
                && value.len() <= 48
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-') =>
        {
            value
        }
        _ => DEFAULT_ENDPOINT.to_owned(),
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct UiError {
    pub kind: String,
    pub message: String,
    pub code: Option<String>,
    pub diagnostic: Option<Box<Diagnostic>>,
}

impl UiError {
    pub fn disconnected(detail: impl Into<String>) -> Self {
        Self {
            kind: "disconnected".into(),
            message: detail.into(),
            code: None,
            diagnostic: None,
        }
    }

    pub fn from_io(err: io::Error) -> Self {
        match err.kind() {
            io::ErrorKind::NotFound
            | io::ErrorKind::ConnectionRefused
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe
            | io::ErrorKind::UnexpectedEof => {
                Self::disconnected("无法连接到 keybridge-daemon，请确认后台服务已启动。")
            }
            io::ErrorKind::TimedOut => Self {
                kind: "timeout".into(),
                message: "与后台服务通信超时，请刷新状态确认操作结果。".into(),
                code: Some("timeout".into()),
                diagnostic: None,
            },
            io::ErrorKind::PermissionDenied => Self {
                kind: "permission_denied".into(),
                message: "本机 IPC 权限校验失败：仅允许同一系统用户访问服务。".into(),
                code: Some("permission_denied".into()),
                diagnostic: None,
            },
            _ => Self {
                kind: "io".into(),
                message: format!("本机通信失败：{err}"),
                code: None,
                diagnostic: None,
            },
        }
    }

    pub fn from_error_code(code: ErrorCode) -> Self {
        let (kind, code_str, message) = match code {
            ErrorCode::UnsupportedVersion => (
                "protocol",
                "unsupported_version",
                "IPC 协议版本不兼容，请确保 UI 与 keybridge-daemon 版本一致。",
            ),
            ErrorCode::InvalidRequest => {
                ("protocol", "invalid_request", "后台服务拒绝了无效请求。")
            }
            ErrorCode::TooLarge => (
                "protocol",
                "too_large",
                "配置内容超过单帧大小上限（2 MiB）。",
            ),
            ErrorCode::Busy => ("busy", "busy", "后台服务正忙，请稍后重试。"),
            ErrorCode::Conflict => (
                "conflict",
                "conflict",
                "配置文件已被外部修改，请先对比差异后再决定保存或重新加载。",
            ),
            ErrorCode::Unavailable => (
                "unavailable",
                "unavailable",
                "当前操作不可用（例如服务处于按键释放失败状态或后端未就绪）。",
            ),
            ErrorCode::Io => ("io", "io", "后台服务读写配置文件失败。"),
            ErrorCode::InvalidPreview => (
                "invalid_preview",
                "invalid_preview",
                "预览参数无效，请检查 HID 键码、修饰键名称或应用标识。",
            ),
        };
        Self {
            kind: kind.into(),
            message: message.into(),
            code: Some(code_str.into()),
            diagnostic: None,
        }
    }

    pub fn unexpected_reply() -> Self {
        Self {
            kind: "protocol".into(),
            message: "后台服务返回了意外的响应类型。".into(),
            code: Some("unexpected_reply".into()),
            diagnostic: None,
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ConfigPayload {
    pub source: String,
    pub active_revision: String,
    pub disk_revision: Option<String>,
    pub disk_source: Option<String>,
    pub document: Option<ConfigDocument>,
    pub parse_diagnostic: Option<Diagnostic>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DaemonSnapshot {
    pub endpoint: String,
    pub status: Status,
    pub capabilities: Capabilities,
    pub permissions: Permissions,
    pub config: ConfigPayload,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct ValidateOutcome {
    pub valid: bool,
    pub revision: Option<String>,
    pub document: Option<ConfigDocument>,
    pub diagnostic: Option<Diagnostic>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum ApplyOutcome {
    Applied { revision: String },
    Invalid { diagnostic: Diagnostic },
    Conflict,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentEditOutcome {
    pub source: String,
    pub revision: String,
    pub diagnostic: Option<Diagnostic>,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct DocumentParseOutcome {
    pub document: Option<ConfigDocument>,
    pub diagnostic: Option<Diagnostic>,
}

#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PermissionTarget {
    Listen,
    Accessibility,
}

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpenSettingsOutcome {
    pub opened: bool,
    pub requires_manual_guide: bool,
    pub platform: String,
    pub target: String,
    pub message: String,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
fn macos_privacy_url(target: PermissionTarget) -> &'static str {
    match target {
        PermissionTarget::Listen => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
        }
        PermissionTarget::Accessibility => {
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        }
    }
}

/// 打开系统隐私设置页（macOS）或返回人工引导标记（Windows 等平台）。
/// 仅使用编译期固定白名单 URL 与绝对路径 `/usr/bin/open`，不拼接 shell 命令。
pub fn open_permission_settings(target: PermissionTarget) -> OpenSettingsOutcome {
    let target_name = match target {
        PermissionTarget::Listen => "listen",
        PermissionTarget::Accessibility => "accessibility",
    };

    #[cfg(target_os = "macos")]
    {
        let url = macos_privacy_url(target);
        match std::process::Command::new("/usr/bin/open")
            .arg(url)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
        {
            Ok(status) if status.success() => OpenSettingsOutcome {
                opened: true,
                requires_manual_guide: false,
                platform: "macos".into(),
                target: target_name.into(),
                message: "已打开系统设置对应隐私页面，请授权后重启后台服务或点击重新检测。".into(),
            },
            Ok(status) => OpenSettingsOutcome {
                opened: false,
                requires_manual_guide: true,
                platform: "macos".into(),
                target: target_name.into(),
                message: format!(
                    "无法自动打开系统设置（退出码 {:?}），请手动前往「系统设置 → 隐私与安全性」。",
                    status.code()
                ),
            },
            Err(err) => OpenSettingsOutcome {
                opened: false,
                requires_manual_guide: true,
                platform: "macos".into(),
                target: target_name.into(),
                message: format!("无法启动系统设置跳转（{err}），请按下方步骤手动授权。"),
            },
        }
    }

    #[cfg(target_os = "windows")]
    {
        OpenSettingsOutcome {
            opened: false,
            requires_manual_guide: true,
            platform: "windows".into(),
            target: target_name.into(),
            message: "Windows 无单独输入监控开关，请按弹窗说明检查权限与 UIPI 限制。".into(),
        }
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        OpenSettingsOutcome {
            opened: false,
            requires_manual_guide: true,
            platform: std::env::consts::OS.into(),
            target: target_name.into(),
            message: "当前平台不支持自动跳转系统隐私设置，请参考文档配置权限。".into(),
        }
    }
}

async fn request(endpoint: &str, req: Request) -> Result<Reply, UiError> {
    call(endpoint, &req).await.map_err(UiError::from_io)
}

pub async fn get_status(endpoint: &str) -> Result<Status, UiError> {
    match request(endpoint, Request::GetStatus).await? {
        Reply::Status(status) => Ok(status),
        Reply::Error(code) => Err(UiError::from_error_code(code)),
        _ => Err(UiError::unexpected_reply()),
    }
}

pub async fn get_capabilities(endpoint: &str) -> Result<Capabilities, UiError> {
    match request(endpoint, Request::GetCapabilities).await? {
        Reply::Capabilities(capabilities) => Ok(capabilities),
        Reply::Error(code) => Err(UiError::from_error_code(code)),
        _ => Err(UiError::unexpected_reply()),
    }
}

pub async fn get_permissions(endpoint: &str) -> Result<Permissions, UiError> {
    match request(endpoint, Request::GetPermissions).await? {
        Reply::Permissions(permissions) => Ok(permissions),
        Reply::Error(code) => Err(UiError::from_error_code(code)),
        _ => Err(UiError::unexpected_reply()),
    }
}

pub async fn get_config(endpoint: &str) -> Result<ConfigPayload, UiError> {
    match request(endpoint, Request::GetConfig).await? {
        Reply::Config {
            source,
            active_revision,
            disk_revision,
            disk_source,
        } => {
            let (document, parse_diagnostic) = match validate_toml(&source) {
                Ok(doc) => (Some(doc), None),
                Err(diag) => (None, Some(diag)),
            };
            Ok(ConfigPayload {
                source,
                active_revision,
                disk_revision,
                disk_source,
                document,
                parse_diagnostic,
            })
        }
        Reply::Error(code) => Err(UiError::from_error_code(code)),
        _ => Err(UiError::unexpected_reply()),
    }
}

pub async fn get_snapshot(endpoint: &str) -> Result<DaemonSnapshot, UiError> {
    let status = get_status(endpoint).await?;
    let capabilities = get_capabilities(endpoint).await?;
    let permissions = get_permissions(endpoint).await?;
    let config = get_config(endpoint).await?;
    Ok(DaemonSnapshot {
        endpoint: endpoint.to_owned(),
        status,
        capabilities,
        permissions,
        config,
    })
}

pub async fn pause_daemon(endpoint: &str) -> Result<Status, UiError> {
    match request(endpoint, Request::Pause).await? {
        Reply::Status(status) => Ok(status),
        Reply::Error(code) => Err(UiError::from_error_code(code)),
        _ => Err(UiError::unexpected_reply()),
    }
}

pub async fn resume_daemon(endpoint: &str) -> Result<Status, UiError> {
    match request(endpoint, Request::Resume).await? {
        Reply::Status(status) => Ok(status),
        Reply::Error(code) => Err(UiError::from_error_code(code)),
        _ => Err(UiError::unexpected_reply()),
    }
}

pub async fn validate_config(endpoint: &str, source: String) -> Result<ValidateOutcome, UiError> {
    match request(
        endpoint,
        Request::ValidateConfig {
            source: source.clone(),
        },
    )
    .await?
    {
        Reply::Valid { revision } => {
            let document = validate_toml(&source).ok();
            Ok(ValidateOutcome {
                valid: true,
                revision: Some(revision),
                document,
                diagnostic: None,
            })
        }
        Reply::Invalid(diagnostic) => Ok(ValidateOutcome {
            valid: false,
            revision: None,
            document: None,
            diagnostic: Some(diagnostic),
        }),
        Reply::Error(code) => Err(UiError::from_error_code(code)),
        _ => Err(UiError::unexpected_reply()),
    }
}

pub async fn apply_config(
    endpoint: &str,
    expected_revision: String,
    source: String,
) -> Result<ApplyOutcome, UiError> {
    match request(
        endpoint,
        Request::ApplyConfig {
            expected_revision,
            source,
        },
    )
    .await?
    {
        Reply::Applied { revision } => Ok(ApplyOutcome::Applied { revision }),
        Reply::Invalid(diagnostic) => Ok(ApplyOutcome::Invalid { diagnostic }),
        Reply::Error(ErrorCode::Conflict) => Ok(ApplyOutcome::Conflict),
        Reply::Error(code) => Err(UiError::from_error_code(code)),
        _ => Err(UiError::unexpected_reply()),
    }
}

pub async fn preview_rule(
    endpoint: &str,
    key: u16,
    modifiers: Vec<String>,
    app_id: Option<String>,
    source: Option<String>,
) -> Result<Preview, UiError> {
    match request(
        endpoint,
        Request::PreviewRule {
            key,
            modifiers,
            app_id,
            source,
        },
    )
    .await?
    {
        Reply::Preview(preview) => Ok(preview),
        Reply::Invalid(diagnostic) => Err(UiError {
            kind: "invalid_config".into(),
            message: diagnostic.message.clone(),
            code: Some(diagnostic.code.clone()),
            diagnostic: Some(Box::new(diagnostic)),
        }),
        Reply::Error(code) => Err(UiError::from_error_code(code)),
        _ => Err(UiError::unexpected_reply()),
    }
}

pub fn parse_config_document(source: &str) -> DocumentParseOutcome {
    match validate_toml(source) {
        Ok(document) => DocumentParseOutcome {
            document: Some(document),
            diagnostic: None,
        },
        Err(diagnostic) => DocumentParseOutcome {
            document: None,
            diagnostic: Some(diagnostic),
        },
    }
}

/// 在原有 TOML 源码上无损合并卡片编辑变更，保留注释与字段顺序。
pub fn apply_document_edit(
    original_source: &str,
    document: &ConfigDocument,
) -> Result<DocumentEditOutcome, UiError> {
    let edited = if original_source.trim().is_empty() {
        document.to_toml()
    } else {
        document.edit_toml(original_source)
    };

    let source = edited.map_err(|diagnostic| UiError {
        kind: "invalid_config".into(),
        message: diagnostic.message.clone(),
        code: Some(diagnostic.code.clone()),
        diagnostic: Some(Box::new(diagnostic)),
    })?;

    let diagnostic = validate_toml(&source).err();
    Ok(DocumentEditOutcome {
        revision: revision(&source),
        source,
        diagnostic,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use keybridge_config::{ActionDocument, RuleDocument};
    use keybridge_ipc::Server;
    use std::{
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        thread,
        time::Duration,
    };

    fn unique_endpoint(prefix: &str) -> String {
        let pid = std::process::id();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .subsec_nanos();
        format!("{prefix}-{pid}-{nanos}")
    }

    #[test]
    fn permission_target_maps_to_fixed_macos_privacy_urls() {
        assert_eq!(
            macos_privacy_url(PermissionTarget::Listen),
            "x-apple.systempreferences:com.apple.preference.security?Privacy_ListenEvent"
        );
        assert_eq!(
            macos_privacy_url(PermissionTarget::Accessibility),
            "x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility"
        );
    }

    #[test]
    fn document_edit_preserves_comments_and_reports_diagnostics() {
        let original = "\
# 顶部注释必须保留
schema_version = 1
profile = \"default\"

# 规则注释
[[rules]]
from = 57
action = { type = \"key\", to = 41 }
";
        let parsed = parse_config_document(original);
        let mut doc = parsed.document.expect("valid config should parse");
        doc.rules.push(RuleDocument {
            app: None,
            priority: 0,
            layer: None,
            from: Some(63),
            chord: None,
            sequence: None,
            timeout_ms: None,
            modifiers: vec!["Primary".into()],
            action: ActionDocument::Shortcut {
                to: 19,
                modifiers: vec!["Primary".into(), "Shift".into()],
            },
        });

        let edited = apply_document_edit(original, &doc).expect("edit_toml should succeed");
        assert!(edited.diagnostic.is_none());
        assert!(edited.source.contains("# 顶部注释必须保留"));
        assert!(edited.source.contains("# 规则注释"));
        assert_eq!(edited.revision, revision(&edited.source));

        // 制造重复来源键冲突，验证 edit_toml 仍能写回并返回语义诊断
        doc.rules.push(RuleDocument {
            app: None,
            priority: 0,
            layer: None,
            from: Some(57),
            chord: None,
            sequence: None,
            timeout_ms: None,
            modifiers: Vec::new(),
            action: ActionDocument::Key { to: 42 },
        });
        let conflict_edit = apply_document_edit(&edited.source, &doc).expect("should serialize");
        assert!(conflict_edit.diagnostic.is_some());
    }

    #[tokio::test]
    async fn bridge_roundtrips_with_local_ipc_server() {
        let endpoint = unique_endpoint("ui-bridge");
        let server = Server::bind(&endpoint).expect("bind test server");
        let stop = Arc::new(AtomicBool::new(false));
        let worker_stop = Arc::clone(&stop);

        let initial_source = "schema_version = 1\nprofile = \"test\"\n\n[[rules]]\nfrom = 63\naction = { type = \"key\", to = 41 }\n".to_owned();
        let initial_rev = revision(&initial_source);

        let handle = thread::spawn(move || {
            let mut paused = false;
            let mut source = initial_source;
            let mut active_rev = revision(&source);

            while !worker_stop.load(Ordering::Relaxed) {
                if let Ok(call) = server.try_recv() {
                    let reply = match &call.request {
                        Request::GetStatus => Reply::Status(Status {
                            service: "Running".into(),
                            capture: if paused { "Paused" } else { "Active" }.into(),
                            power: "Awake".into(),
                            devices: "1".into(),
                            profile: "test".into(),
                            schema_version: 1,
                            active_revision: active_rev.clone(),
                            watcher_healthy: true,
                            reload_error: None,
                            paused,
                        }),
                        Request::GetCapabilities => Reply::Capabilities(Capabilities {
                            platform: "macos".into(),
                            keyboard: true,
                            mouse: false,
                            device_rules: false,
                            capture_verifiable: true,
                            caps_lock_via_f18: false,
                        }),
                        Request::GetPermissions => Reply::Permissions(Permissions {
                            listen: Some(true),
                            post: Some(true),
                            accessibility: Some(true),
                        }),
                        Request::GetConfig => Reply::Config {
                            source: source.clone(),
                            active_revision: active_rev.clone(),
                            disk_revision: Some(active_rev.clone()),
                            disk_source: None,
                        },
                        Request::Pause => {
                            paused = true;
                            Reply::Status(Status {
                                service: "Running".into(),
                                capture: "Paused".into(),
                                power: "Awake".into(),
                                devices: "1".into(),
                                profile: "test".into(),
                                schema_version: 1,
                                active_revision: active_rev.clone(),
                                watcher_healthy: true,
                                reload_error: None,
                                paused,
                            })
                        }
                        Request::Resume => {
                            paused = false;
                            Reply::Status(Status {
                                service: "Running".into(),
                                capture: "Active".into(),
                                power: "Awake".into(),
                                devices: "1".into(),
                                profile: "test".into(),
                                schema_version: 1,
                                active_revision: active_rev.clone(),
                                watcher_healthy: true,
                                reload_error: None,
                                paused,
                            })
                        }
                        Request::ValidateConfig { source } => match validate_toml(source) {
                            Ok(_) => Reply::Valid {
                                revision: revision(source),
                            },
                            Err(diag) => Reply::Invalid(diag),
                        },
                        Request::ApplyConfig {
                            expected_revision,
                            source: next,
                        } => {
                            if *expected_revision != active_rev {
                                Reply::Error(ErrorCode::Conflict)
                            } else {
                                match validate_toml(next) {
                                    Ok(_) => {
                                        source = next.clone();
                                        active_rev = revision(&source);
                                        Reply::Applied {
                                            revision: active_rev.clone(),
                                        }
                                    }
                                    Err(diag) => Reply::Invalid(diag),
                                }
                            }
                        }
                        Request::PreviewRule { key, .. } => {
                            if *key == 63 {
                                Reply::Preview(Preview::Rule {
                                    rule_number: 1,
                                    app_specific: false,
                                    priority: 0,
                                })
                            } else {
                                Reply::Preview(Preview::Forward)
                            }
                        }
                        Request::SubscribeEvents => Reply::Error(ErrorCode::InvalidRequest),
                    };
                    call.respond(reply);
                } else {
                    thread::sleep(Duration::from_millis(5));
                }
            }
        });

        let snapshot = get_snapshot(&endpoint).await.expect("snapshot");
        assert_eq!(snapshot.status.profile, "test");
        assert!(!snapshot.capabilities.mouse);
        assert_eq!(snapshot.config.active_revision, initial_rev);
        assert_eq!(snapshot.config.document.as_ref().unwrap().rules.len(), 1);

        let paused = pause_daemon(&endpoint).await.expect("pause");
        assert!(paused.paused);
        let resumed = resume_daemon(&endpoint).await.expect("resume");
        assert!(!resumed.paused);

        let preview = preview_rule(&endpoint, 63, Vec::new(), None, None)
            .await
            .expect("preview");
        assert_eq!(
            preview,
            Preview::Rule {
                rule_number: 1,
                app_specific: false,
                priority: 0,
            }
        );

        let conflict = apply_config(&endpoint, "stale".into(), snapshot.config.source.clone())
            .await
            .expect("conflict outcome");
        assert_eq!(conflict, ApplyOutcome::Conflict);

        let valid = validate_config(&endpoint, "schema_version = 99\nprofile = \"bad\"".into())
            .await
            .expect("validate invalid");
        assert!(!valid.valid);
        assert!(valid.diagnostic.is_some());

        stop.store(true, Ordering::Relaxed);
        handle.join().expect("server thread exit");
    }
}
