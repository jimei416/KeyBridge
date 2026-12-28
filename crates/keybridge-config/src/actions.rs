//! 平台命令以名称引用。解析时只校验，不启动进程，也不把正文交给规则索引。
use super::*;

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct CommandTargets {
    pub macos: Option<Program>,
    pub windows: Option<Program>,
}

#[derive(Clone, Debug, Deserialize, Serialize, Eq, PartialEq)]
#[serde(deny_unknown_fields)]
pub struct Program {
    pub program: String,
    #[serde(default)]
    pub args: Vec<String>,
}

pub enum OutputAction {
    Text(String),
    Command(Program),
}

impl CommandTargets {
    pub(super) fn target(&self, platform: Platform) -> Option<&Program> {
        match platform {
            Platform::MacOs => self.macos.as_ref(),
            Platform::Windows => self.windows.as_ref(),
        }
    }

    pub(super) fn validate(&self, name: &str) -> Result<(), ConfigError> {
        if name.is_empty()
            || name.trim() != name
            || name.chars().any(char::is_control)
            || (self.macos.is_none() && self.windows.is_none())
        {
            return Err(ConfigError::Engine(
                "commands require a name and at least one platform".into(),
            ));
        }
        for platform in [Platform::MacOs, Platform::Windows] {
            if let Some(target) = self.target(platform) {
                if !target.valid(platform) {
                    return Err(ConfigError::Engine(format!(
                        "invalid commands.{name}.{} program or arguments",
                        platform.name()
                    )));
                }
            }
        }
        Ok(())
    }
}

impl Program {
    /// 在编译配置及实际启动前检查本机文件。外部程序可被替换，路径校验不提供沙箱。
    pub fn available(&self) -> bool {
        let Ok(meta) = std::fs::metadata(&self.program) else {
            return false;
        };
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if meta.permissions().mode() & 0o111 == 0 {
                return false;
            }
        }
        meta.is_file()
    }

    fn valid(&self, platform: Platform) -> bool {
        let path = &self.program;
        if path.chars().any(char::is_control)
            || self.args.len() > 64
            || self
                .args
                .iter()
                .any(|arg| arg.contains('\0') || arg.len() > 4096)
        {
            return false;
        }
        let valid_part = |part: &str| !matches!(part, "" | "." | "..");
        match platform {
            Platform::MacOs => path
                .strip_prefix('/')
                .is_some_and(|rest| rest.split('/').all(valid_part)),
            Platform::Windows => {
                let bytes = path.as_bytes();
                bytes.len() > 3
                    && bytes[0].is_ascii_alphabetic()
                    && bytes[1] == b':'
                    && matches!(bytes[2], b'/' | b'\\')
                    && path.to_ascii_lowercase().ends_with(".exe")
                    && path[3..].split(['/', '\\']).all(|part| {
                        valid_part(part)
                            && !part.contains([':', '*', '?', '"', '<', '>', '|'])
                            && !part.ends_with([' ', '.'])
                    })
            }
        }
    }
}

impl ConfigDocument {
    pub(super) fn outputs(
        &self,
        at: &mut Location,
    ) -> Result<BTreeMap<usize, OutputAction>, ConfigError> {
        for (name, targets) in &self.commands {
            at.named("commands", name);
            targets.validate(name)?;
        }
        let mut outputs = BTreeMap::new();
        for (i, rule) in self.rules.iter().enumerate() {
            at.rule(i, "action");
            let number = i + 1;
            let alias = rule.app.as_ref().and_then(|name| self.apps.get(name));
            let applies = |platform| {
                alias.is_none_or(|a| match platform {
                    Platform::MacOs => !a.macos.is_empty(),
                    Platform::Windows => !a.windows.is_empty(),
                })
            };
            let action = match &rule.action {
                ActionDocument::Text { text } => {
                    at.field = "action.text";
                    if text.is_empty() || text.contains('\0') || text.encode_utf16().count() > 1024
                    {
                        return Err(ConfigError::Engine(format!(
                            "rule {number}: expected 1..=1024 UTF-16 units without NUL"
                        )));
                    }
                    OutputAction::Text(text.clone())
                }
                ActionDocument::Command { name } => {
                    at.field = "action.name";
                    let targets = self.commands.get(name).ok_or_else(|| {
                        ConfigError::Engine(format!("rule {number}: undefined command"))
                    })?;
                    if ![Platform::MacOs, Platform::Windows]
                        .into_iter()
                        .any(|platform| applies(platform) && targets.target(platform).is_some())
                    {
                        return Err(ConfigError::Engine(format!(
                            "rule {number}: command unavailable for this app alias"
                        )));
                    }
                    let Some(program) = targets.target(Platform::current()) else {
                        continue;
                    };
                    if applies(Platform::current()) && !program.available() {
                        return Err(ConfigError::Engine(format!(
                            "rule {number}: executable unavailable"
                        )));
                    }
                    OutputAction::Command(program.clone())
                }
                _ => continue,
            };
            if applies(Platform::current()) {
                outputs.insert(number, action);
            }
        }
        Ok(outputs)
    }
}
