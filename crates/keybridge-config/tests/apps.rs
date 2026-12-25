use keybridge_config::{ConfigStore, compile_toml};
use keybridge_engine::{Engine, OriginalDisposition::Forward};
use keybridge_model::{
    DeviceId, InputCode, InputEvent, KeyCode,
    PressState::{self, Down, Up},
};
use std::sync::Arc;

const CONFIG: &str = r#"
schema_version = 1
profile = "work"
[apps.browser]
macos = ["A", "B"]
windows = ["A", "B"]
[apps.editor]
macos = ["C"]
windows = ["C"]

[[rules]]
from = 4
priority = 100
action = { type = "key", to = 5 }

[[rules]]
from = 4
app = "browser"
action = { type = "key", to = 6 }

[[rules]]
from = 4
app = "editor"
action = { type = "key", to = 7 }

[[rules]]
from = 8
app = "browser"
action = { type = "one_shot", target = 1 }

[[rules]]
layer = 1
from = 4
action = { type = "key", to = 9 }
"#;

fn key(e: &mut Engine, code: u16, state: PressState) -> keybridge_engine::ProcessResult {
    e.process(InputEvent {
        device: DeviceId(1),
        input: InputCode::Key(KeyCode(code)),
        state,
        timestamp_ns: 0,
    })
    .unwrap()
}

#[test]
fn alias_lookup_and_priority_apply_per_identifier() {
    let extra = r#"
[apps.overlap]
macos = ["b"]
windows = ["b"]
[[rules]]
from = 4
app = "overlap"
priority = 1
action = {type="key", to=10}
"#;
    let mut engine = compile_toml(&format!("{CONFIG}{extra}"))
        .unwrap()
        .new_engine();
    let observer = engine.bind_foreground().unwrap();
    for (id, output) in [
        (Some("a"), 6),
        (Some("B"), 10),
        (Some("C"), 7),
        (Some("other"), 5),
        (None, 5),
    ] {
        observer.publish(id);
        for state in [Down, Up] {
            assert_eq!(key(&mut engine, 4, state).outputs[0].key, KeyCode(output));
        }
    }
}

#[test]
fn preview_and_other_apps_do_not_consume_an_app_one_shot() {
    let mut e = compile_toml(CONFIG).unwrap().new_engine();
    let foreground = e.bind_foreground().unwrap();
    assert_eq!(key(&mut e, 8, Down).original, Forward);
    foreground.publish(Some("A"));
    assert_eq!(key(&mut e, 8, Down).original, Forward);
    assert_eq!(key(&mut e, 8, Up).original, Forward);
    key(&mut e, 8, Down);
    key(&mut e, 8, Up);
    foreground.publish(Some("C"));
    assert_eq!(key(&mut e, 4, Down).outputs[0].key, KeyCode(7));
    key(&mut e, 4, Up);
    foreground.publish(Some("A"));
    assert_eq!(
        e.lookup_rule(DeviceId(1), KeyCode(4)).unwrap().layer,
        Some(1)
    );
    assert_eq!(key(&mut e, 4, Down).outputs[0].key, KeyCode(9));
    key(&mut e, 4, Up);
    assert_eq!(key(&mut e, 4, Down).outputs[0].key, KeyCode(6));
}

#[test]
fn invalid_alias_or_overlap_keeps_old_snapshot() {
    let store = ConfigStore::new(compile_toml(CONFIG).unwrap());
    let before = store.snapshot();
    for invalid in [
        CONFIG.replace("app = \"browser\"", "app = \"missing\""),
        CONFIG.replace("macos = [\"C\"]", "macos = [\"b\"]"),
        CONFIG.replace("windows = [\"C\"]", "windows = [\"a\"]"),
        CONFIG.replace("[\"C\"]", "[]"),
        CONFIG.replace("[\"C\"]", "[\" \"]"),
        CONFIG.replace("[\"C\"]", "[\"/tmp/program\"]"),
        CONFIG.replace("[\"C\"]", "[\"C\", \"c\"]"),
        CONFIG.replace("priority = 100", "priority = 2147483648"),
    ] {
        assert!(store.reload_toml(&invalid).is_err(), "{invalid}");
        assert!(Arc::ptr_eq(&before, &store.snapshot()));
    }
}

#[test]
fn unused_aliases_do_not_start_observation() {
    let mut e = compile_toml(CONFIG.split("[[rules]]").next().unwrap())
        .unwrap()
        .new_engine();
    assert!(e.bind_foreground().is_none());
}

#[test]
fn tap_hold_and_release_actions_survive_focus_change() {
    let mut e = compile_toml(&format!(
        r#"{CONFIG}
[[rules]]
from=11
app="editor"
action={{type="tap_hold",tap=41,hold=224,timeout_ms=180}}
[[rules]]
from=12
app="editor"
action={{type="on_release",to=13}}
"#
    ))
    .unwrap()
    .new_engine();
    let foreground = e.bind_foreground().unwrap();
    foreground.publish(Some("C"));
    key(&mut e, 11, Down);
    foreground.publish(None);
    assert_eq!(e.tick(180_000_000).unwrap().outputs[0].key, KeyCode(224));
    assert_eq!(key(&mut e, 11, Up).outputs[0].key, KeyCode(224));
    foreground.publish(Some("C"));
    key(&mut e, 12, Down);
    foreground.publish(Some("A"));
    let outputs = key(&mut e, 12, Up).outputs;
    assert_eq!(outputs.len(), 2);
    assert_eq!(outputs[0].key, KeyCode(13));
    assert_eq!(outputs[1].state, Up);
}

#[test]
fn layer_controls_and_entries_only_conflict_in_overlapping_apps() {
    // 8 在浏览器切换到层 1，编辑器在层 2 可以复用这个键。
    let extra = r#"
[[rules]]
app="editor"
from=10
action={type="momentary",target=2}
[[rules]]
app="editor"
layer=2
from=8
action={type="key",to=11}
"#;
    let config = format!("{CONFIG}{extra}");
    let mut e = compile_toml(&config).unwrap().new_engine();
    e.bind_foreground().unwrap().publish(Some("C"));
    key(&mut e, 10, Down);
    assert_eq!(key(&mut e, 8, Down).outputs[0].key, KeyCode(11));
    assert!(compile_toml(&config.replace("app=\"editor\"", "app=\"browser\"")).is_err());
    // 编辑器无法进入只在浏览器有入口的层。
    assert!(compile_toml(&CONFIG.replace("layer = 1", "layer = 1\napp = \"editor\"")).is_err());
}

#[test]
fn offline_preview_matches_example_and_keeps_the_snapshot_global() {
    let config = compile_toml(include_str!("../../../examples/apps.toml")).unwrap();
    let ids = if cfg!(target_os = "windows") {
        ["msedge.exe", "Code.exe", "chrome.exe"]
    } else {
        [
            "com.apple.Safari",
            "com.microsoft.VSCode",
            "com.google.Chrome",
        ]
    };
    for (i, id) in ids.iter().enumerate() {
        let rule = config.lookup_base_rule(63, Some(id)).unwrap().unwrap();
        assert_eq!(rule.rule_number, i + 2);
        assert!(rule.is_app_specific());
    }
    assert_eq!(
        config
            .engine
            .lookup_rule(DeviceId(0), KeyCode(63))
            .unwrap()
            .rule_number,
        1
    );
    assert!(config.lookup_base_rule(4, None).unwrap().is_none());
    assert!(config.lookup_base_rule(0, None).is_err());
}
