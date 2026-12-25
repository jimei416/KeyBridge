use keybridge_engine::{
    Engine, KeyRule, MappingAction, Modifiers as M,
    OriginalDisposition::{Forward, Suppress},
    ProcessResult, ScopedRule, TapHoldMapping,
};
use keybridge_model::{
    DeviceId, InputCode, InputEvent, KeyCode, OutputKeyEvent,
    PressState::{self, Down, Up},
};

fn rule(from: u16, modifiers: M, to: u16, target: M) -> ScopedRule<'static> {
    ScopedRule {
        modifiers,
        layer: None,
        apps: None,
        priority: 0,
        rule: KeyRule {
            from: KeyCode(from),
            action: if target.is_empty() {
                MappingAction::Key(KeyCode(to))
            } else {
                MappingAction::Shortcut {
                    key: KeyCode(to),
                    modifiers: target,
                }
            },
        },
    }
}

fn send(e: &mut Engine, key: u16, state: PressState) -> ProcessResult {
    e.process(InputEvent {
        device: DeviceId(1),
        input: InputCode::Key(KeyCode(key)),
        state,
        timestamp_ns: 0,
    })
    .unwrap()
}

fn out(key: u16, state: PressState) -> OutputKeyEvent {
    OutputKeyEvent {
        key: KeyCode(key),
        state,
    }
}

#[test]
fn exact_match_uses_either_side_and_falls_back_to_plain_rule() {
    let mut e = Engine::from_scoped_rules([
        rule(4, M::CTRL, 5, M::SHIFT),
        rule(4, M::default(), 6, M::default()),
    ])
    .unwrap();
    assert!(e.requires_modifiers());
    for ctrl in [224, 228] {
        assert_eq!(send(&mut e, ctrl, Down).original, Forward);
        assert_eq!(
            e.lookup_rule(DeviceId(2), KeyCode(4)).unwrap().rule_number,
            2
        );
        assert_eq!(
            send(&mut e, 4, Down).outputs,
            [out(ctrl, Up), out(225, Down), out(5, Down)]
        );
        assert_eq!(send(&mut e, 4, Down).outputs, [out(5, Down)]);
        assert_eq!(
            send(&mut e, 4, Up).outputs,
            [out(5, Up), out(225, Up), out(ctrl, Down)]
        );
        send(&mut e, 226, Down);
        assert_eq!(send(&mut e, 4, Down).outputs, [out(6, Down)]);
        send(&mut e, 4, Up);
        send(&mut e, 226, Up);
        assert_eq!(send(&mut e, ctrl, Up).original, Forward);
    }
}

#[test]
fn released_source_is_not_restored_and_repeat_survives_focus_change() {
    let apps = ["editor".into()];
    let mut e = Engine::from_scoped_rules([ScopedRule {
        apps: Some(&apps),
        ..rule(4, M::ALT, 4, M::default())
    }])
    .unwrap();
    let foreground = e.bind_foreground().unwrap();
    foreground.publish(Some("editor"));
    send(&mut e, 226, Down);
    assert_eq!(send(&mut e, 4, Down).outputs, [out(226, Up), out(4, Down)]);
    foreground.publish(None);
    assert_eq!(send(&mut e, 226, Up).original, Suppress);
    assert_eq!(send(&mut e, 4, Down).outputs, [out(4, Down)]);
    assert_eq!(send(&mut e, 4, Up).outputs, [out(4, Up)]);
    assert!(e.release_all().outputs.is_empty());
}

#[test]
fn borrowed_modifier_transfers_ownership_in_both_directions() {
    let mut e = Engine::from_scoped_rules([rule(4, M::default(), 5, M::CTRL)]).unwrap();
    send(&mut e, 228, Down);
    assert_eq!(send(&mut e, 4, Down).outputs, [out(5, Down)]);
    assert_eq!(send(&mut e, 228, Up).original, Suppress);
    assert_eq!(send(&mut e, 4, Up).outputs, [out(5, Up), out(228, Up)]);
    assert_eq!(
        send(&mut e, 4, Down).outputs,
        [out(224, Down), out(5, Down)]
    );
    assert_eq!(send(&mut e, 224, Down).original, Suppress);
    assert_eq!(send(&mut e, 4, Up).outputs, [out(5, Up)]);
    assert_eq!(send(&mut e, 224, Up).original, Forward);
}

#[test]
fn shortcuts_and_tap_hold_share_modifiers_without_triggering_virtual_input() {
    let mut tap = rule(8, M::default(), 5, M::default());
    tap.rule.action = MappingAction::TapHold(TapHoldMapping {
        tap: KeyCode(41),
        hold: KeyCode(224),
        timeout_ns: 50,
        hold_on_other_key: true,
    });
    let mut e = Engine::from_scoped_rules([
        tap,
        rule(4, M::default(), 5, M::CTRL),
        rule(6, M::default(), 7, M::CTRL),
        rule(4, M::CTRL, 9, M::ALT),
    ])
    .unwrap();
    send(&mut e, 8, Down);
    assert_eq!(
        send(&mut e, 4, Down).outputs,
        [out(224, Down), out(5, Down)]
    );
    assert_eq!(send(&mut e, 6, Down).outputs, [out(7, Down)]);
    assert!(send(&mut e, 8, Up).outputs.is_empty());
    assert_eq!(send(&mut e, 4, Up).outputs, [out(5, Up)]);
    assert_eq!(
        e.release_device(DeviceId(1)).outputs,
        [out(7, Up), out(224, Up)]
    );
}

#[test]
fn emergency_escape_restores_masked_physical_modifiers_after_releasing_shortcut() {
    let mut target = M::SHIFT;
    target.insert(M::META);
    let mut e = Engine::from_scoped_rules([rule(4, M::CTRL, 5, target)]).unwrap();
    send(&mut e, 224, Down);
    assert_eq!(
        send(&mut e, 4, Down).outputs,
        [out(224, Up), out(225, Down), out(227, Down), out(5, Down)]
    );
    send(&mut e, 226, Down);
    send(&mut e, 229, Down);
    let result = send(&mut e, 41, Down);
    assert_eq!(result.original, Forward);
    assert_eq!(
        result.outputs,
        [out(5, Up), out(227, Up), out(225, Up), out(224, Down)]
    );
    assert!(e.is_paused());
    assert_eq!(send(&mut e, 4, Up).original, Suppress);
    assert!(e.release_all().outputs.is_empty());
}

// 穷举左右 8 个实体键的 256 种状态和 16 种目标集合。分别测试先放主键、
// 先放修饰键，以及按住时停止后端。只观察交付给系统的事件。
#[test]
fn every_modifier_set_balances_across_release_orders_and_shutdown() {
    use keybridge_engine::ModifierKeys;

    let apply = |keys: &mut ModifierKeys, event: OutputKeyEvent| {
        if matches!(event.key.0, 224..=231) {
            assert_ne!(keys.contains(event.key), event.state == Down, "{event:?}");
            *keys = keys.with(event.key, event.state);
        }
    };
    for bits in 0..=255u16 {
        let physical = (0..8)
            .filter(|i| bits & (1 << i) != 0)
            .fold(ModifierKeys::default(), |keys, i| {
                keys.with(KeyCode(224 + i), Down)
            });
        for mask in 0..16 {
            let mut target = M::default();
            for (bit, modifier) in [M::CTRL, M::SHIFT, M::ALT, M::META].into_iter().enumerate() {
                if mask & (1 << bit) != 0 {
                    target.insert(modifier);
                }
            }
            let mut e =
                Engine::from_scoped_rules([rule(4, physical.categories(), 5, target)]).unwrap();
            e.seed_modifiers(DeviceId(1), physical);
            let mut keys = physical;
            let down = send(&mut e, 4, Down);
            assert_eq!(down.outputs.last(), Some(&out(5, Down)));
            for event in down.outputs {
                apply(&mut keys, event);
            }
            assert_eq!(keys.categories(), target);
            for releases in [
                e.clone().release_all().outputs,
                send(&mut e.clone(), 4, Up).outputs,
            ] {
                assert_eq!(releases.first(), Some(&out(5, Up)));
                let mut visible = keys;
                for event in releases {
                    apply(&mut visible, event);
                }
                assert_eq!(visible, physical);
            }
            for key in physical.keys() {
                let result = send(&mut e, key.0, Up);
                if result.original == Forward {
                    apply(&mut keys, out(key.0, Up));
                }
                assert_eq!(keys.categories(), target);
            }
            for event in send(&mut e, 4, Up).outputs {
                apply(&mut keys, event);
            }
            assert_eq!(keys, ModifierKeys::default());
            assert!(e.release_all().outputs.is_empty());
        }
    }
}
