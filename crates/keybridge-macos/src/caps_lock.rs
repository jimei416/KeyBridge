//! 仅在服务控制线程调用 hidutil。输入回调只处理 F18 的普通按下和松开事件。
use std::process::Command;

const KEYBOARDS: &str = r#"{"PrimaryUsagePage":1,"PrimaryUsage":6}"#;
// USB HID Keyboard/Keypad page (0x07)，Caps Lock (0x39) → F18 (0x6d)。
const SET: &str = r#"{"UserKeyMapping":[{"HIDKeyboardModifierMappingSrc":30064771129,"HIDKeyboardModifierMappingDst":30064771181}]}"#;
const CLEAR: &str = r#"{"UserKeyMapping":[]}"#;

fn hidutil(args: &[&str]) -> Result<String, String> {
    let output = Command::new("/usr/bin/hidutil")
        .args(args)
        .output()
        .map_err(|e| e.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "hidutil failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    String::from_utf8(output.stdout).map_err(|e| e.to_string())
}

#[derive(Debug, PartialEq)]
enum Mapping {
    Empty,
    Bridge,
    Other,
}

fn mapping(text: &str, registry: &str) -> Mapping {
    let mut fields = text.split_whitespace();
    if fields
        .by_ref()
        .take(5)
        .ne(["RegistryID", "Key", "Value", registry, "UserKeyMapping"])
    {
        return Mapping::Other;
    }
    let value = fields.collect::<String>();
    match value.as_str() {
        "(null)" | "()" => Mapping::Empty,
        "({HIDKeyboardModifierMappingDst=30064771181;HIDKeyboardModifierMappingSrc=30064771129;})"
        | "({HIDKeyboardModifierMappingSrc=30064771129;HIDKeyboardModifierMappingDst=30064771181;})" => {
            Mapping::Bridge
        }
        _ => Mapping::Other,
    }
}

struct Keyboard {
    matcher: String,
    registry: String,
}

impl Keyboard {
    fn read(&self) -> Result<Mapping, String> {
        let text = hidutil(&[
            "property",
            "--matching",
            &self.matcher,
            "--get",
            "UserKeyMapping",
        ])?;
        Ok(mapping(&text, &self.registry))
    }

    fn write(&self, value: &str) -> Result<(), String> {
        hidutil(&["property", "--matching", &self.matcher, "--set", value])?;
        Ok(())
    }
}

fn keyboards(text: &str) -> Result<Vec<Keyboard>, String> {
    let mut devices = Vec::new();
    let mut lines = text.lines();
    let invalid = || "无法辨认 hidutil 键盘列表，保留系统映射".to_string();
    if lines.next() != Some("Services:")
        || !lines.next().is_some_and(|line| {
            line.split_whitespace().take(6).eq([
                "VendorID",
                "ProductID",
                "LocationID",
                "UsagePage",
                "Usage",
                "RegistryID",
            ])
        })
    {
        return Err(invalid());
    }
    for line in lines.take_while(|line| !line.trim().is_empty() && *line != "Devices:") {
        let mut parts = line.split_whitespace();
        let mut number = || {
            parts
                .next()
                .and_then(|s| s.strip_prefix("0x"))
                .and_then(|s| u32::from_str_radix(s, 16).ok())
                .ok_or_else(invalid)
        };
        let (vendor, product, location) = (number()?, number()?, number()?);
        if parts.next() != Some("1") || parts.next() != Some("6") {
            return Err(invalid());
        }
        // list 的 RegistryID 带 0x，property 的同一标识不带前缀。
        let registry = parts
            .next()
            .and_then(|s| s.strip_prefix("0x"))
            .and_then(|s| u64::from_str_radix(s, 16).ok())
            .ok_or_else(invalid)?;
        let registry = format!("{registry:x}");
        let matcher = format!(
            r#"{{"PrimaryUsagePage":1,"PrimaryUsage":6,"VendorID":{vendor},"ProductID":{product},"LocationID":{location}}}"#
        );
        devices.push(Keyboard { matcher, registry });
    }
    if devices.is_empty() {
        return Err(invalid());
    }
    Ok(devices)
}

pub(crate) struct CapsLockGuard(Vec<Keyboard>);
impl CapsLockGuard {
    pub(crate) fn install() -> Result<Self, String> {
        let devices = keyboards(&hidutil(&["list", "--matching", KEYBOARDS])?)?;
        let mut guard = Self(Vec::new());
        for device in devices {
            if device.read()? != Mapping::Empty {
                return Err("键盘已有映射或无法唯一识别，拒绝覆盖 UserKeyMapping".into());
            }
            guard.0.push(device);
            let current = guard.0.last().unwrap();
            current.write(SET)?;
            if current.read()? != Mapping::Bridge {
                return Err("Caps Lock → F18 写入后未通过校验".into());
            }
        }
        Ok(guard)
    }
}

impl Drop for CapsLockGuard {
    fn drop(&mut self) {
        for device in &self.0 {
            match device.read() {
                Ok(Mapping::Empty) => continue,
                Ok(Mapping::Bridge)
                    if device.write(CLEAR).is_ok() && device.read() == Ok(Mapping::Empty) =>
                {
                    continue;
                }
                _ => eprintln!(
                    "键盘 {} 已断开、映射已变化或清理失败，请检查 UserKeyMapping",
                    device.registry
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_exact_owned_mapping_can_be_removed() {
        let prefix = "RegistryID Key Value abc UserKeyMapping ";
        let entry = "{ HIDKeyboardModifierMappingDst = 30064771181; HIDKeyboardModifierMappingSrc = 30064771129; }";
        let single = format!("{prefix}({entry})");
        assert_eq!(mapping(&single, "abc"), Mapping::Bridge);
        assert_eq!(mapping(&single, "def"), Mapping::Other);
        for value in ["(null)", "( )"] {
            assert_eq!(mapping(&format!("{prefix}{value}"), "abc"), Mapping::Empty);
        }
        for text in [
            format!("{prefix}({entry},{entry})"),
            format!("{single}\ndef UserKeyMapping (null)"),
            single.replace("1181", "1180"),
            String::new(),
        ] {
            assert_eq!(mapping(&text, "abc"), Mapping::Other);
        }
    }

    #[test]
    fn target_only_keyboard_services() {
        let sample = "Services:\nVendorID ProductID LocationID UsagePage Usage RegistryID Transport\n0x1 0x2 0x33 1 6 0xabc USB\n\nDevices:\n...";
        let list = keyboards(sample).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].registry, "abc");
        assert!(list[0].matcher.contains("\"LocationID\":51"));
        assert!(keyboards(&sample.replace("0x1", "??")).is_err());
        assert!(keyboards("").is_err());
    }
}
