use keybridge_engine::{
    Engine, InputPattern, KeyRule, MappingAction, Modifiers,
    OriginalDisposition::{Forward, Suppress},
    PatternKind::{self, Chord, Sequence},
    ProcessResult, ScopedRule,
};
use keybridge_model::{
    DeviceId, InputCode, InputEvent, KeyCode, OutputKeyEvent,
    PressState::{self, Down, Up},
};

fn engine(kind: PatternKind, keys: &[u16]) -> Engine {
    Engine::from_inputs([(
        ScopedRule {
            layer: None,
            apps: None,
            priority: 0,
            modifiers: Modifiers::default(),
            rule: KeyRule {
                from: KeyCode(keys[0]),
                action: MappingAction::Key(KeyCode(41)),
            },
        },
        Some(InputPattern {
            kind,
            keys: keys.iter().copied().map(KeyCode).collect(),
            timeout_ns: 100,
        }),
    )])
    .unwrap()
}

fn input(key: u16, state: PressState, timestamp_ns: u64) -> InputEvent {
    InputEvent {
        device: DeviceId(0),
        input: InputCode::Key(KeyCode(key)),
        state,
        timestamp_ns,
    }
}
fn key(e: &mut Engine, key: u16, state: PressState, now: u64) -> ProcessResult {
    e.process(input(key, state, now)).unwrap()
}
fn out(key: u16, state: PressState) -> OutputKeyEvent {
    OutputKeyEvent {
        key: KeyCode(key),
        state,
    }
}

#[test]
fn chord_permutations_release_on_first_up_and_swallow_remaining_events() {
    for a in 4..=6 {
        for b in 4..=6 {
            if a == b {
                continue;
            }
            let c = 15 - a - b;
            for first in 4..=6 {
                let mut e = engine(Chord, &[4, 5, 6]);
                for k in [a, b] {
                    let r = key(&mut e, k, Down, 1);
                    assert_eq!(r.original, Suppress);
                    assert!(r.outputs.is_empty());
                }
                assert_eq!(key(&mut e, c, Down, 100).outputs, [out(41, Down)]);
                assert_eq!(e.next_deadline_ns(), None);
                assert_eq!(key(&mut e, first, Up, 101).outputs, [out(41, Up)]);
                for k in [a, b, c].into_iter().filter(|&k| k != first) {
                    for state in [Down, Up] {
                        let r = key(&mut e, k, state, 102);
                        assert_eq!(r.original, Suppress);
                        assert!(r.outputs.is_empty());
                    }
                }
                assert!(e.release_all().outputs.is_empty());
            }
        }
    }
}

#[test]
fn early_release_timeout_and_mismatch_balance_original_holds() {
    let mut e = engine(Chord, &[4, 5, 6]);
    key(&mut e, 5, Down, 1);
    key(&mut e, 4, Down, 99);
    assert_eq!(e.next_deadline_ns(), Some(101));
    let mut early = e.clone();
    assert_eq!(
        key(&mut early, 5, Up, 100).outputs,
        [out(5, Down), out(4, Down), out(5, Up)]
    );
    assert_eq!(early.release_all().outputs, [out(4, Up)]);
    let mut mismatch = e.clone();
    let r = key(&mut mismatch, 9, Down, 100);
    assert_eq!(r.original, Forward);
    assert_eq!(r.outputs, [out(5, Down), out(4, Down)]);
    assert_eq!(e.tick(101).unwrap().outputs, [out(5, Down), out(4, Down)]);
    assert_eq!(key(&mut e, 5, Down, 102).outputs, [out(5, Down)]);
    assert_eq!(key(&mut e, 4, Up, 103).outputs, [out(4, Up)]);
    assert_eq!(e.pause().outputs, [out(5, Up)]);
}

#[test]
fn sequence_requires_release_and_resets_deadline_on_each_step() {
    let mut e = engine(Sequence, &[4, 4, 5]);
    for time in [0, 90] {
        for state in [Down, Up] {
            assert!(key(&mut e, 4, state, time).outputs.is_empty());
        }
        assert_eq!(e.next_deadline_ns(), Some(time + 100));
    }
    let mut late = e.clone();
    let r = key(&mut late, 5, Down, 190);
    assert_eq!(r.original, Forward);
    assert_eq!(
        r.outputs,
        [out(4, Down), out(4, Up), out(4, Down), out(4, Up)]
    );
    assert_eq!(key(&mut e, 5, Down, 189).outputs, [out(41, Down)]);
    assert_eq!(key(&mut e, 5, Up, 200).outputs, [out(41, Up)]);
    key(&mut e, 4, Down, 210);
    assert_eq!(
        key(&mut e, 4, Down, 211).outputs,
        [out(4, Down), out(4, Down)]
    );
    assert_eq!(key(&mut e, 4, Up, 212).outputs, [out(4, Up)]);
}

#[test]
fn mismatch_can_start_another_sequence_and_preserves_order() {
    let mut e = engine(Sequence, &[4, 5]);
    key(&mut e, 4, Down, 0);
    key(&mut e, 4, Up, 1);
    assert_eq!(key(&mut e, 4, Down, 2).outputs, [out(4, Down), out(4, Up)]);
    key(&mut e, 4, Up, 3);
    assert_eq!(key(&mut e, 5, Down, 4).outputs, [out(41, Down)]);
    assert_eq!(e.release_all().outputs, [out(41, Up)]);
}

#[test]
fn device_removal_pause_and_focus_do_not_replay_pending_keys() {
    let mut e = engine(Chord, &[4, 5]);
    let foreground = e.bind_foreground().unwrap();
    foreground.publish(Some("one"));
    key(&mut e, 4, Down, 0);
    let mut paused = e.clone();
    assert!(paused.pause().outputs.is_empty());
    assert_eq!(key(&mut paused, 4, Up, 20).original, Suppress);
    assert_eq!(paused.next_deadline_ns(), None);
    let mut other = input(5, Down, 10);
    other.device = DeviceId(1);
    assert!(e.process(other).unwrap().outputs.is_empty());
    assert!(e.release_device(DeviceId(1)).outputs.is_empty());
    assert_eq!(e.next_deadline_ns(), Some(100));
    foreground.publish(Some("two"));
    assert!(e.tick(100).unwrap().outputs.is_empty());
    assert_eq!(key(&mut e, 4, Up, 101).original, Suppress);
    assert!(e.release_all().outputs.is_empty());
}

#[test]
fn modifier_interrupts_before_escape_and_emergency_wins() {
    let mut e = engine(Sequence, &[4, 41]);
    key(&mut e, 4, Down, 0);
    key(&mut e, 4, Up, 1);
    assert_eq!(
        key(&mut e, 224, Down, 2).outputs,
        [out(4, Down), out(4, Up)]
    );
    assert_eq!(key(&mut e, 4, Down, 3).original, Forward);
    key(&mut e, 225, Down, 4);
    key(&mut e, 226, Down, 5);
    assert_eq!(key(&mut e, 41, Down, 6).original, Forward);
    assert!(e.is_paused());
}

#[test]
fn unknown_press_interrupts_a_sequence_without_becoming_a_member() {
    let mut e = engine(Sequence, &[4, 5]);
    key(&mut e, 4, Down, 0);
    key(&mut e, 4, Up, 1);
    let r = e.interrupt_pattern(DeviceId(0)).unwrap();
    assert_eq!(r.original, Forward);
    assert_eq!(r.outputs, [out(4, Down), out(4, Up)]);
    assert_eq!(e.next_deadline_ns(), None);
    let r = key(&mut e, 5, Down, 2);
    assert_eq!(r.original, Forward);
    assert!(r.outputs.is_empty());
}
