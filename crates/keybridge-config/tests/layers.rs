use keybridge_config::{ConfigStore, compile_toml};
use keybridge_engine::{
    Engine,
    OriginalDisposition::{Forward, Suppress},
    ProcessResult,
};
use keybridge_model::{
    DeviceId, InputCode, InputEvent, KeyCode, OutputKeyEvent,
    PressState::{self, Down, Up},
};
use std::sync::Arc;

const NAV: &str = include_str!("../../../examples/navigation.toml");

fn with_mode(mode: &str) -> Engine {
    let config = NAV.replace(
        "type = \"tap_layer\", tap = 41, target = 1, timeout_ms = 180",
        &format!("type = \"{mode}\", target = 1"),
    );
    compile_toml(&config).unwrap().new_engine()
}
fn key(engine: &mut Engine, code: u16, state: PressState) -> ProcessResult {
    engine
        .process(InputEvent {
            device: DeviceId(1),
            input: InputCode::Key(KeyCode(code)),
            state,
            timestamp_ns: 0,
        })
        .unwrap()
}
fn output(code: u16, state: PressState) -> OutputKeyEvent {
    OutputKeyEvent {
        key: KeyCode(code),
        state,
    }
}
#[test]
fn navigation_tap_timeout_and_interrupt() {
    let mut e = compile_toml(NAV).unwrap().new_engine();
    assert!(e.requires_timed_actions() && e.maps_source(KeyCode(11)));
    assert_eq!(key(&mut e, 57, Down).original, Suppress);
    assert_eq!(
        key(&mut e, 57, Up).outputs,
        [output(41, Down), output(41, Up)]
    );
    key(&mut e, 57, Down);
    assert_eq!(e.next_deadline_ns(), Some(180_000_000));
    assert!(e.tick(180_000_000).unwrap().outputs.is_empty());
    assert_eq!(e.next_deadline_ns(), None);
    for (source, target) in [(11, 80), (13, 81), (14, 82), (15, 79)] {
        for state in [Down, Up] {
            assert_eq!(key(&mut e, source, state).outputs, [output(target, state)]);
        }
    }
    assert!(key(&mut e, 57, Up).outputs.is_empty());
    key(&mut e, 57, Down);
    assert_eq!(key(&mut e, 13, Down).outputs, [output(81, Down)]);
    assert!(key(&mut e, 57, Up).outputs.is_empty());
    assert_eq!(key(&mut e, 13, Up).outputs, [output(81, Up)]);
}
#[test]
fn momentary_keeps_original_repeat_and_release() {
    let mut e = with_mode("momentary");
    assert_eq!(key(&mut e, 11, Down).original, Forward);
    key(&mut e, 57, Down);
    assert_eq!(key(&mut e, 11, Down).original, Forward);
    assert_eq!(key(&mut e, 11, Up).original, Forward);
    assert_eq!(key(&mut e, 11, Down).outputs, [output(80, Down)]);
    key(&mut e, 57, Up);
    assert_eq!(key(&mut e, 11, Down).outputs, [output(80, Down)]);
    assert_eq!(key(&mut e, 11, Up).outputs, [output(80, Up)]);
    assert_eq!(key(&mut e, 11, Down).original, Forward);
}
#[test]
fn toggle_ignores_repeat() {
    let mut e = with_mode("toggle");
    for state in [Down, Down, Up] {
        assert_eq!(key(&mut e, 57, state).original, Suppress);
    }
    assert_eq!(key(&mut e, 13, Down).outputs, [output(81, Down)]);
    key(&mut e, 13, Up);
    key(&mut e, 57, Down);
    assert_eq!(key(&mut e, 13, Down).original, Forward);
}
#[test]
fn one_shot_skips_modifiers_and_consumes_unmapped_key() {
    let mut e = with_mode("one_shot");
    for (code, expected) in [(13, Suppress), (4, Forward)] {
        key(&mut e, 57, Down);
        key(&mut e, 57, Up);
        key(&mut e, 225, Down);
        assert_eq!(key(&mut e, code, Down).original, expected);
        key(&mut e, code, Up);
        key(&mut e, 225, Up);
        assert_eq!(key(&mut e, 13, Down).original, Forward);
        key(&mut e, 13, Up);
    }
}
#[test]
fn cleanup_clears_layer_and_releases_outputs() {
    for mode in ["momentary", "toggle", "one_shot"] {
        let mut e = with_mode(mode);
        key(&mut e, 57, Down);
        let mut disconnected = e.clone();
        disconnected.release_device(DeviceId(1));
        assert_eq!(key(&mut disconnected, 13, Down).original, Forward);
        key(&mut e, 13, Down);
        assert_eq!(e.pause().outputs, [output(81, Up)]);
        assert_eq!(key(&mut e, 57, Up).original, Suppress);
        e.resume();
        assert_eq!(key(&mut e, 13, Down).original, Forward);
    }
}
#[test]
fn invalid_layers_leave_snapshot_intact() {
    let store = ConfigStore::new(compile_toml(NAV).unwrap());
    let before = store.snapshot();
    for invalid in [
        NAV.replace("target = 1", "target = 2"),
        NAV.replace("from = 11", "from = 57"),
        NAV.replace("from = 11", "from = 13"),
        NAV.replace("layer = 1", "layer = 0"),
        NAV.replacen("layer = 1", "layer = 2", 1),
        NAV.replace("180", "0"),
    ] {
        assert!(store.reload_toml(&invalid).is_err());
        assert!(Arc::ptr_eq(&before, &store.snapshot()));
    }
}
#[test]
fn newest_layer_wins_then_falls_back() {
    let mut e = compile_toml(&format!(
        r#"{NAV}
[[rules]]
from=7
action={{type="momentary",target=2}}
[[rules]]
layer=2
from=11
action={{type="key",to=9}}
[[rules]]
from=11
action={{type="key",to=10}}
"#
    ))
    .unwrap()
    .new_engine();
    key(&mut e, 57, Down);
    key(&mut e, 7, Down);
    for (code, target) in [(11, 9), (13, 81)] {
        assert_eq!(key(&mut e, code, Down).outputs, [output(target, Down)]);
        key(&mut e, code, Up);
    }
    key(&mut e, 7, Up);
    assert_eq!(key(&mut e, 11, Down).outputs, [output(80, Down)]);
    key(&mut e, 11, Up);
    key(&mut e, 57, Up);
    assert_eq!(key(&mut e, 11, Down).outputs, [output(10, Down)]);
}
