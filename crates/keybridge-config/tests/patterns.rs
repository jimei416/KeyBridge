use keybridge_config::{ConfigStore, ShortcutPreview, compile_toml};
use keybridge_engine::{Engine, OriginalDisposition, PatternKind};
use keybridge_model::{
    DeviceId, InputCode, InputEvent, KeyCode, OutputKeyEvent,
    PressState::{self, Down, Up},
};
use std::sync::Arc;

fn config(rules: &[&str]) -> String {
    let mut toml = String::from("schema_version=1\nprofile='patterns'\n");
    for rule in rules {
        toml.push_str(&format!("[[rules]]\n{rule}\naction={{type='key',to=41}}\n"));
    }
    toml
}
fn send(e: &mut Engine, key: u16, state: PressState) -> Vec<OutputKeyEvent> {
    let r = e
        .process(InputEvent {
            device: DeviceId(1),
            input: InputCode::Key(KeyCode(key)),
            state,
            timestamp_ns: 0,
        })
        .unwrap();
    assert_eq!(r.original, OriginalDisposition::Suppress);
    r.outputs
}

#[test]
fn invalid_patterns_and_prefix_collisions_reject_entire_reload() {
    let store = ConfigStore::new(compile_toml(&config(&["chord=[4,5]"])).unwrap());
    let snapshot = store.snapshot();
    for inputs in [
        vec!["sequence=[]"],
        vec!["chord=[4]"],
        vec!["chord=[4,4]"],
        vec!["sequence=[4,224]"],
        vec!["sequence=[4,57]"],
        vec!["chord=[4,999]"],
        vec!["chord=[4,5,6,7,8,9]"],
        vec!["sequence=[4,5]\ntimeout_ms=0"],
        vec!["chord=[4,5]\ntimeout_ms=5001"],
        vec!["from=4\ntimeout_ms=10"],
        vec!["from=4\nchord=[4,5]"],
        vec!["sequence=[4,5]\nchord=[4,5]"],
        vec!["chord=[4,5]", "chord=[5,4]"],
        vec!["chord=[4,5,6]", "chord=[6,4]"],
        vec!["sequence=[4,5]", "sequence=[4,5,6]"],
        vec!["sequence=[4,5]", "from=4"],
        vec!["from=5", "chord=[4,5]"],
        vec!["sequence=[4,5]", "chord=[6,4]"],
        vec!["sequence=[4,5]", "sequence=[4,6]\ntimeout_ms=100"],
        vec![
            "sequence=[4,5]\nmodifiers=['Primary']",
            "sequence=[4,5]\nmodifiers=['Ctrl']",
        ],
        vec!["sequence=[4,41]\nmodifiers=['Ctrl','Alt','Shift']"],
    ] {
        assert!(store.reload_toml(&config(&inputs)).is_err(), "{inputs:?}");
        assert!(Arc::ptr_eq(&snapshot, &store.snapshot()));
    }
}

#[test]
fn shared_prefix_selects_complete_input_and_highest_priority() {
    let src = config(&[
        "sequence=[4,5,6]",
        "sequence=[4,5,7]",
        "sequence=[4,5,6]\npriority=1",
    ])
    .replace(
        "priority=1\naction={type='key',to=41}",
        "priority=1\naction={type='key',to=40}",
    );
    let config = compile_toml(&src).unwrap();
    assert_eq!(
        config.preview_base_shortcut(4, &[], None).unwrap(),
        ShortcutPreview::Pending(PatternKind::Sequence, 400)
    );
    for (last, to) in [(6, 40), (7, 41)] {
        let mut e = config.new_engine();
        for k in [4, 5] {
            for state in [Down, Up] {
                assert!(send(&mut e, k, state).is_empty());
            }
        }
        for state in [Down, Up] {
            assert_eq!(
                send(&mut e, last, state),
                [OutputKeyEvent {
                    key: KeyCode(to),
                    state
                }]
            );
        }
    }
}

#[test]
fn scoped_chord_uses_one_shot_layer_and_balances_shortcut() {
    let mut e = compile_toml(
        r#"
schema_version=1
profile="editor"
[apps.dev]
macos=["A"]
windows=["A"]
[[rules]]
from=10
action={type="one_shot",target=1}
[[rules]]
layer=1
app="dev"
chord=[4,5]
action={type="shortcut",to=6,modifiers=["Shift"]}
"#,
    )
    .unwrap()
    .new_engine();
    e.bind_foreground().unwrap().publish(Some("a"));
    send(&mut e, 10, Down);
    send(&mut e, 10, Up);
    send(&mut e, 5, Down);
    assert_eq!(e.next_deadline_ns(), Some(60_000_000));
    assert_eq!(
        send(&mut e, 4, Down),
        [225, 6].map(|key| OutputKeyEvent {
            key: KeyCode(key),
            state: Down
        })
    );
    assert_eq!(
        send(&mut e, 5, Up),
        [6, 225].map(|key| OutputKeyEvent {
            key: KeyCode(key),
            state: Up
        })
    );
    assert!(send(&mut e, 4, Up).is_empty());
    assert!(e.lookup_rule(DeviceId(1), KeyCode(5)).is_none());
}
