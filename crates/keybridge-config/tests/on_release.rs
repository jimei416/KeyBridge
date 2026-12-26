use keybridge_config::compile_toml;
use keybridge_engine::{
    Engine,
    OriginalDisposition::{Forward, Suppress},
    ProcessResult,
};
use keybridge_model::{
    DeviceId, InputCode, InputEvent, KeyCode, OutputKeyEvent,
    PressState::{self, Down, Up},
};

fn engine() -> Engine {
    compile_toml(
        r#"
schema_version=1
profile="release"
[[rules]]
from=4
action={type="on_release",to=41}
[[rules]]
from=5
action={type="key",to=41}
"#,
    )
    .unwrap()
    .new_engine()
}
fn event(e: &mut Engine, key: u16, state: PressState) -> ProcessResult {
    e.process(InputEvent {
        device: DeviceId(1),
        input: InputCode::Key(KeyCode(key)),
        state,
        timestamp_ns: 0,
    })
    .unwrap()
}
#[test]
fn only_matched_up_emits_one_tap() {
    let mut e = engine();
    assert!(!e.requires_timed_actions());
    for _ in 0..3 {
        let result = event(&mut e, 4, Down);
        assert_eq!(result.original, Suppress);
        assert!(result.outputs.is_empty());
    }
    let result = event(&mut e, 4, Up);
    assert_eq!(result.original, Suppress);
    assert_eq!(
        result.outputs,
        [Down, Up].map(|state| OutputKeyEvent {
            key: KeyCode(41),
            state
        })
    );
    assert_eq!(event(&mut e, 4, Up).original, Forward);
}
#[test]
fn cancellation_never_fires_release() {
    let mut e = engine();
    event(&mut e, 4, Down);
    let mut removed = e.clone();
    assert!(removed.release_device(DeviceId(1)).outputs.is_empty());
    assert!(event(&mut removed, 4, Up).outputs.is_empty());
    assert!(e.pause().outputs.is_empty());
    assert_eq!(
        event(&mut e, 4, Up),
        ProcessResult {
            action: None,
            original: Suppress,
            outputs: vec![]
        }
    );
    e.resume();
    assert!(event(&mut e, 4, Up).outputs.is_empty());
}
#[test]
fn held_target_is_never_released_early() {
    let mut e = engine();
    event(&mut e, 5, Down);
    event(&mut e, 4, Down);
    assert!(event(&mut e, 4, Up).outputs.is_empty());
    assert_eq!(
        event(&mut e, 5, Up).outputs,
        [OutputKeyEvent {
            key: KeyCode(41),
            state: Up
        }]
    );
}
