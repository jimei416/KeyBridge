//! Versioned TOML configuration parsing and compilation.
//!
//! Parsing and semantic validation happen before an [`Engine`] is created.
//! Platform services can therefore keep the currently active engine when a
//! file is malformed or contains an invalid rule.

#![forbid(unsafe_code)]

use std::sync::Arc;

use arc_swap::ArcSwap;
use keybridge_engine::{Engine, KeyMapping, KeyRule, MappingAction, TapHoldMapping};
use keybridge_model::KeyCode;
use serde::Deserialize;

pub const CURRENT_SCHEMA_VERSION: u32 = 1;

pub struct CompiledConfig {
    pub schema_version: u32,
    pub profile: String,
    pub engine: Engine,
}

/// Publishes complete, already-validated configuration snapshots.
///
/// Readers only clone an [`Arc`] and never wait for parsing, file I/O, or a
/// writer lock. A failed reload returns its validation error and leaves the
/// previous snapshot untouched.
pub struct ConfigStore {
    current: ArcSwap<CompiledConfig>,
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

#[derive(Debug, Eq, PartialEq)]
pub enum ConfigError {
    Parse(String),
    UnsupportedSchemaVersion(u32),
    EmptyProfile,
    EmptyRules,
    InvalidKeyCode { field: &'static str, value: u16 },
    ZeroTimeout { from: u16 },
    TimeoutOverflow { from: u16 },
    Engine(String),
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct ConfigDocument {
    pub schema_version: u32,
    pub profile: String,
    pub rules: Vec<RuleDocument>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
pub struct RuleDocument {
    pub from: u16,
    pub action: ActionDocument,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ActionDocument {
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

fn default_hold_on_other_key() -> bool {
    true
}

impl ConfigDocument {
    pub fn parse(toml_source: &str) -> Result<Self, ConfigError> {
        toml::from_str(toml_source).map_err(|error| ConfigError::Parse(error.to_string()))
    }

    pub fn compile(self) -> Result<CompiledConfig, ConfigError> {
        if self.schema_version != CURRENT_SCHEMA_VERSION {
            return Err(ConfigError::UnsupportedSchemaVersion(self.schema_version));
        }
        if self.profile.trim().is_empty() {
            return Err(ConfigError::EmptyProfile);
        }
        if self.rules.is_empty() {
            return Err(ConfigError::EmptyRules);
        }

        let mut rules = Vec::with_capacity(self.rules.len());
        for rule in self.rules {
            let from = valid_key_code("from", rule.from)?;
            let action = match rule.action {
                ActionDocument::Key { to } => MappingAction::Key(valid_key_code("to", to)?),
                ActionDocument::TapHold {
                    tap,
                    hold,
                    timeout_ms,
                    hold_on_other_key,
                } => {
                    if timeout_ms == 0 {
                        return Err(ConfigError::ZeroTimeout { from: rule.from });
                    }
                    let timeout_ns = timeout_ms
                        .checked_mul(1_000_000)
                        .ok_or(ConfigError::TimeoutOverflow { from: rule.from })?;
                    MappingAction::TapHold(TapHoldMapping {
                        tap: valid_key_code("tap", tap)?,
                        hold: valid_key_code("hold", hold)?,
                        timeout_ns,
                        hold_on_other_key,
                    })
                }
            };
            rules.push(KeyRule { from, action });
        }

        let engine =
            Engine::from_rules(rules).map_err(|error| ConfigError::Engine(format!("{error:?}")))?;
        Ok(CompiledConfig {
            schema_version: self.schema_version,
            profile: self.profile,
            engine,
        })
    }
}

pub fn compile_toml(toml_source: &str) -> Result<CompiledConfig, ConfigError> {
    ConfigDocument::parse(toml_source)?.compile()
}

fn valid_key_code(field: &'static str, value: u16) -> Result<KeyCode, ConfigError> {
    if value == 0 || value > 0xff {
        return Err(ConfigError::InvalidKeyCode { field, value });
    }
    Ok(KeyCode(value))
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
}
