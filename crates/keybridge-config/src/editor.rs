//! 配置编辑与保存只在控制线程运行，永远不在输入回调中执行。
use super::{CompiledConfig, ConfigDocument, ConfigError};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{self, Write},
    path::Path,
    sync::Mutex,
};
use toml::Value;
use toml_edit::{DocumentMut, ImDocument, Item, Table, ser::ValueSerializer};

#[derive(Default)]
pub(super) struct Location {
    pub field: &'static str,
    pub index: Option<usize>,
    pub name: Option<String>,
}
impl Location {
    pub fn named(&mut self, field: &'static str, name: &str) {
        *self = Self {
            field,
            name: Some(name.into()),
            index: None,
        };
    }
    pub fn rule(&mut self, index: usize, field: &'static str) {
        *self = Self {
            field,
            index: Some(index),
            name: None,
        };
    }
}

/// 行列和规则编号从 1 开始，path 使用从 0 开始的数组下标。列按 Unicode 字符计。
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub path: String,
    pub rule_number: Option<usize>,
    pub line: Option<usize>,
    pub column: Option<usize>,
    pub message: String,
}

impl Diagnostic {
    fn new(code: &str, message: &str) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
            path: String::new(),
            rule_number: None,
            line: None,
            column: None,
        }
    }

    fn position(mut self, source: &str, offset: usize) -> Self {
        if let Some(prefix) = source.get(..offset) {
            self.line = Some(prefix.bytes().filter(|&c| c == b'\n').count() + 1);
            self.column = Some(
                prefix
                    .rsplit('\n')
                    .next()
                    .unwrap_or_default()
                    .chars()
                    .count()
                    + 1,
            );
        }
        self
    }

    fn semantic(source: &str, mut at: Location, error: ConfigError) -> Self {
        let code = match error {
            ConfigError::InvalidKeyCode { field, .. } => {
                at.field = match field {
                    "to" => "action.to",
                    "tap" => "action.tap",
                    "hold" => "action.hold",
                    _ => at.field,
                };
                "invalid_key"
            }
            ConfigError::ZeroTimeout { .. } | ConfigError::TimeoutOverflow { .. } => {
                at.field = "action.timeout_ms";
                "invalid_timeout"
            }
            ConfigError::UnsupportedSchemaVersion(_) => "unsupported_schema",
            ConfigError::EmptyProfile => "empty_profile",
            ConfigError::InvalidApp(_) => "invalid_app",
            _ => "invalid_rule",
        };
        let mut result = Self::new(code, &error.to_string());
        result.rule_number = at.index.map(|i| i + 1);
        result.path = match (at.index, &at.name) {
            (Some(i), _) => format!("rules[{i}].{}", at.field),
            (_, Some(name)) => format!("{}[{name:?}]", at.field),
            _ => at.field.into(),
        };
        if let Ok(doc) = ImDocument::parse(source) {
            let mut item = doc.as_item();
            if let Some(i) = at.index {
                if let Some(rule) = item.get("rules").and_then(|r| r.get(i)) {
                    item = rule;
                }
            }
            for key in at.field.split('.').chain(at.name.as_deref()) {
                if let Some(child) = item.get(key) {
                    item = child;
                } else {
                    break;
                }
            }
            if let Some(span) = item.span() {
                return result.position(source, span.start);
            }
        }
        result
    }
}

fn parse(source: &str) -> Result<ConfigDocument, Diagnostic> {
    serde_path_to_error::deserialize(toml::Deserializer::new(source)).map_err(|err| {
        // TOML 错误的 Display 可能包含文本动作正文，不能直接交给日志和事件流。
        let mut diagnostic = Diagnostic::new("parse", "TOML 语法、字段或类型错误");
        diagnostic.path = err.path().to_string();
        diagnostic.rule_number = diagnostic
            .path
            .strip_prefix("rules[")
            .and_then(|s| s.split_once(']'))
            .and_then(|(i, _)| i.parse::<usize>().ok())
            .map(|i| i + 1);
        if let Some(span) = err.inner().span() {
            diagnostic = diagnostic.position(source, span.start);
        }
        diagnostic
    })
}

/// 返回首个错误，校验与运行时共用同一个双平台编译器。
pub fn validate_toml(source: &str) -> Result<ConfigDocument, Diagnostic> {
    let document = parse(source)?;
    compile(document.clone(), source)?;
    Ok(document)
}

fn compile(document: ConfigDocument, source: &str) -> Result<CompiledConfig, Diagnostic> {
    let mut at = Location::default();
    let mut config = document
        .compile_at(&mut at)
        .map_err(|e| Diagnostic::semantic(source, at, e))?;
    config.source = Some(source.into());
    Ok(config)
}

pub fn compile_with_diagnostics(source: &str) -> Result<CompiledConfig, Diagnostic> {
    compile(parse(source)?, source)
}

fn encode_error() -> Diagnostic {
    Diagnostic::new("encode", "无法无损写回该配置，请检查源码")
}

impl ConfigDocument {
    /// 新建文件可使用规范化导出。编辑已有文件请使用 edit_toml。
    pub fn to_toml(&self) -> Result<String, Diagnostic> {
        toml::to_string_pretty(self).map_err(|_| encode_error())
    }

    pub fn edit_toml(&self, original: &str) -> Result<String, Diagnostic> {
        let before = parse(original)?;
        if before == *self {
            return Ok(original.to_owned());
        }
        let mut doc = original
            .parse::<DocumentMut>()
            .map_err(|_| encode_error())?;
        let old = Value::try_from(before).map_err(|_| encode_error())?;
        let new = Value::try_from(self).map_err(|_| encode_error())?;
        merge(doc.as_item_mut(), &old, &new)?;
        let mut output = doc.to_string();
        if original.contains("\r\n") {
            output = output.replace("\r\n", "\n").replace('\n', "\r\n");
        }
        if parse(&output)? != *self {
            return Err(encode_error());
        }
        Ok(output)
    }
}

fn encoded(value: &Value) -> Result<toml_edit::Value, Diagnostic> {
    value
        .serialize(ValueSerializer::new())
        .map_err(|_| encode_error())
}

// 只修改值发生变化的节点，避免补写省略的默认字段或重排用户自定义的键。
fn merge(item: &mut Item, old: &Value, new: &Value) -> Result<(), Diagnostic> {
    if old == new {
        return Ok(());
    }
    match (old, new) {
        (Value::Table(a), Value::Table(b)) if item.is_table_like() => {
            let table = item.as_table_like_mut().ok_or_else(encode_error)?;
            for key in a.keys().filter(|k| !b.contains_key(*k)) {
                table.remove(key);
            }
            for (key, value) in b {
                if a.get(key) == Some(value) {
                    continue;
                }
                if let (Some(previous), Some(child)) = (a.get(key), table.get_mut(key)) {
                    merge(child, previous, value)?;
                } else {
                    table.insert(key, Item::Value(encoded(value)?));
                }
            }
        }
        (Value::Array(a), Value::Array(b)) => {
            // 删除中间规则时让后续未修改的表保留自己的注释。
            let suffix = if item.is_array_of_tables() && b.len() > a.len() {
                0
            } else {
                a.iter()
                    .rev()
                    .zip(b.iter().rev())
                    .take_while(|(x, y)| x == y)
                    .count()
            };
            let common = a.len().min(b.len()) - suffix;
            for i in 0..common {
                merge(item.get_mut(i).ok_or_else(encode_error)?, &a[i], &b[i])?;
            }
            if let Some(tables) = item.as_array_of_tables_mut() {
                for _ in b.len()..a.len() {
                    tables.remove(common);
                }
                if b.len() > a.len() {
                    for value in &b[a.len()..] {
                        let mut child = Item::Table(Table::new());
                        merge(&mut child, &Value::Table(Default::default()), value)?;
                        tables.push(child.into_table().map_err(|_| encode_error())?);
                    }
                }
            } else if let Some(array) = item.as_array_mut() {
                for _ in b.len()..a.len() {
                    array.remove(common);
                }
                for (i, value) in b.iter().enumerate().take(b.len() - suffix).skip(common) {
                    array.insert(i, encoded(value)?);
                }
            }
        }
        _ => {
            let mut value = encoded(new)?;
            if let Some(previous) = item.as_value() {
                *value.decor_mut() = previous.decor().clone();
            }
            *item = Item::Value(value);
        }
    }
    Ok(())
}

pub fn revision(source: &str) -> String {
    format!("{:x}", Sha256::digest(source.as_bytes()))
}

#[derive(Debug)]
pub enum SaveError {
    Invalid(Diagnostic),
    Conflict,
    Io(io::Error),
}
impl From<io::Error> for SaveError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// expected 为打开文件时的内容版本。None 仅允许新建。文件替换前再次核对外部修改。
pub fn save_atomic(path: &Path, expected: Option<&str>, source: &str) -> Result<String, SaveError> {
    save_snapshot(path, expected, source).map(|_| revision(source))
}

/// 返回与写入内容一致的编译结果，服务无需再次读取或解析刚保存的文件。
pub fn save_snapshot(
    path: &Path,
    expected: Option<&str>,
    source: &str,
) -> Result<CompiledConfig, SaveError> {
    let compiled = compile_with_diagnostics(source).map_err(SaveError::Invalid)?;
    static WRITER: Mutex<()> = Mutex::new(());
    let _guard = WRITER.lock().unwrap_or_else(|e| e.into_inner());
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    temp.write_all(source.as_bytes())?;
    temp.as_file().sync_all()?;
    if let Some(version) = expected {
        let metadata = match fs::symlink_metadata(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(SaveError::Conflict),
            result => result?,
        };
        if !metadata.is_file() || revision(&fs::read_to_string(path)?) != version {
            return Err(SaveError::Conflict);
        }
        temp.persist(path).map_err(|e| e.error)?;
    } else {
        temp.persist_noclobber(path).map_err(|e| {
            if e.error.kind() == io::ErrorKind::AlreadyExists {
                SaveError::Conflict
            } else {
                SaveError::Io(e.error)
            }
        })?;
    }
    Ok(compiled)
}
