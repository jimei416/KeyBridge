use keybridge_config::{ConfigStore, OutputAction, ShortcutPreview, compile_toml};
use keybridge_engine::{Engine, OriginalDisposition};
use keybridge_model::{
    DeviceId, InputCode, InputEvent, KeyCode,
    PressState::{self, Down, Up},
};

const SOURCE: &str = r#"
schema_version=1
profile="actions"
[commands.demo]
macos={program="/usr/bin/true",args=["a b", "$HOME", "a;b"]}
windows={program='C:\Windows\System32\notepad.exe',args=["a b", "$HOME", "a;b"]}
[[rules]]
chord=[4,5]
action={type="text",text="演示🌲"}
[[rules]]
sequence=[6,6]
action={type="command",name="demo"}
[[rules]]
from=7
action={type="text",text="PRIVATE"}
"#;

fn send(e: &mut Engine, key: u16, state: PressState) -> Option<usize> {
    let r = e
        .process(InputEvent {
            device: DeviceId(1),
            input: InputCode::Key(KeyCode(key)),
            state,
            timestamp_ns: 0,
        })
        .unwrap();
    assert_eq!(r.original, OriginalDisposition::Suppress);
    assert!(r.outputs.is_empty());
    r.action.map(|trigger| trigger.rule_number)
}

#[test]
fn complete_inputs_dispatch_once_without_exposing_contents() {
    let config = compile_toml(SOURCE).unwrap();
    assert!(matches!(&config.outputs[&1],OutputAction::Text(text) if text=="演示🌲"));
    assert!(
        matches!(&config.outputs[&2],OutputAction::Command(p) if p.args==["a b","$HOME","a;b"])
    );
    let mut e = config.new_engine();
    for (key, state, expected) in [
        (4, Down, None),
        (5, Down, Some(1)),
        (5, Down, None),
        (5, Up, None),
        (4, Up, None),
        (6, Down, None),
        (6, Up, None),
        (6, Down, Some(2)),
        (6, Down, None),
        (6, Up, None),
        (7, Down, Some(3)),
        (7, Up, None),
    ] {
        assert_eq!(send(&mut e, key, state), expected);
    }
    let preview = config.preview_base_shortcut(7, &[], None).unwrap();
    assert!(!format!("{preview:?}").contains("PRIVATE"));
    assert_eq!(
        config
            .preview_base_shortcut(7, &["Ctrl".into()], None)
            .unwrap(),
        ShortcutPreview::Forward
    );
}

#[test]
fn invalid_actions_keep_previous_snapshot_and_do_not_echo_raw_values() {
    let store = ConfigStore::new(compile_toml(SOURCE).unwrap());
    let old = store.snapshot();
    for invalid in [
        SOURCE.replace("/usr/bin/true", "true"),
        SOURCE.replace("/usr/bin/true", "/usr/bin/../bin/true"),
        SOURCE.replace("notepad.exe", "test.cmd"),
        SOURCE.replace("notepad.exe", "test.bat"),
        SOURCE.replace("name=\"demo\"", "name=\"missing\""),
        SOURCE.replace("PRIVATE", ""),
        SOURCE.replace("PRIVATE", &"🌲".repeat(513)),
        SOURCE.replace("PRIVATE", "abc\\u0000xyz"),
        SOURCE.replace("a b", "a\\u0000b"),
        SOURCE.replace("from=7", "from=224"),
        SOURCE.replace("PRIVATE\"", "PRIVATE\",bad=true"),
    ] {
        let err = store.reload_toml(&invalid).err().unwrap();
        assert!(!err.to_string().contains("PRIVATE"));
        assert!(std::sync::Arc::ptr_eq(&old, &store.snapshot()));
    }
}

#[test]
fn missing_platform_target_does_not_capture_input() {
    let platform = if cfg!(windows) { "windows=" } else { "macos=" };
    let source = SOURCE
        .lines()
        .filter(|line| !line.starts_with(platform))
        .collect::<Vec<_>>()
        .join("\n");
    let config = compile_toml(&source).unwrap();
    assert!(!config.outputs.contains_key(&2));
    assert_eq!(
        config.preview_base_shortcut(6, &[], None).unwrap(),
        ShortcutPreview::Forward
    );
}
