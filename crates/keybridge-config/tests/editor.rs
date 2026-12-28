use keybridge_config::{
    ActionDocument, ConfigDocument, SaveError, revision, save_atomic, validate_toml,
};

const SOURCE: &str = "# 说明\nschema_version=1\nprofile='示例'\n[[rules]]\nfrom=4 # 来源\naction={ type='key', to=5 } # 保留\n";
const SECOND: &str = "# 高级\n[[rules]]\nsequence=[6,7]\naction={ type='text', text='示例' }\n";

#[test]
fn examples_round_trip_and_keep_source() {
    for source in [
        include_str!("../../../examples/apps.toml"),
        include_str!("../../../examples/patterns.toml"),
        include_str!("../../../examples/minimal-config.toml"),
        include_str!("../../../examples/navigation.toml"),
        include_str!("../../../examples/shortcuts.toml"),
        include_str!("../../../examples/windows-notepad.toml"),
    ] {
        let doc = validate_toml(source).unwrap();
        assert_eq!(ConfigDocument::parse(&doc.to_toml().unwrap()).unwrap(), doc);
        assert_eq!(doc.edit_toml(source).unwrap(), source);
    }
}

#[test]
fn edits_only_changed_fields_and_rechecks_structure() {
    let source = format!("{SOURCE}{SECOND}");
    let mut doc = validate_toml(&source).unwrap();
    doc.rules[0].action = ActionDocument::Key { to: 8 };
    let text = doc.edit_toml(&source).unwrap();
    assert_eq!(text, source.replace("to=5", "to=8"));
    doc.rules.remove(0);
    let smaller = doc.edit_toml(&text).unwrap();
    assert!(smaller.contains(SECOND));
    doc.rules
        .push(validate_toml(SOURCE).unwrap().rules.remove(0));
    let added = doc.edit_toml(&smaller).unwrap();
    assert_eq!(validate_toml(&added).unwrap(), doc);
    doc.rules.clear();
    assert_eq!(validate_toml(&doc.edit_toml(&added).unwrap()).unwrap(), doc);
}

#[test]
fn errors_include_field_and_unicode_position_without_raw_lines() {
    let err = validate_toml(&SOURCE.replace("to=5", "to=0")).unwrap_err();
    assert_eq!(err.path, "rules[0].action.to");
    assert_eq!(
        (err.rule_number, err.line, err.column),
        (Some(1), Some(6), Some(25))
    );
    let dup = validate_toml(&format!(
        "{SOURCE}[[rules]]\nfrom=4\naction={{type='key',to=6}}"
    ))
    .unwrap_err();
    assert_eq!((dup.rule_number, dup.line), (Some(2), Some(8)));
    let err = validate_toml(&SOURCE.replace("from=4", "from='敏感'")).unwrap_err();
    assert_eq!(err.path, "rules[0].from");
    assert_eq!(err.line, Some(5));
    assert!(!err.message.contains("敏感"));
}

#[test]
fn save_rejects_invalid_and_stale_versions_and_cleans_temp_files() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("config.toml");
    let base = save_atomic(&path, None, SOURCE).unwrap();
    assert_eq!(base, revision(SOURCE));
    assert!(matches!(
        save_atomic(&path, None, SOURCE),
        Err(SaveError::Conflict)
    ));
    assert!(matches!(
        save_atomic(&path, Some(&base), "invalid"),
        Err(SaveError::Invalid(_))
    ));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), SOURCE);
    let next = format!("{SOURCE}{SECOND}");
    assert_eq!(
        save_atomic(&path, Some(&base), &next).unwrap(),
        revision(&next)
    );
    assert!(matches!(
        save_atomic(&path, Some(&base), SOURCE),
        Err(SaveError::Conflict)
    ));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), next);
    assert_eq!(dir.path().read_dir().unwrap().count(), 1);
}
