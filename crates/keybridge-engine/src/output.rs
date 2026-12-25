//! 跟踪后端真实发出的事件。注入中途失败时，引擎计划的最终状态可能尚未到达。
use super::{ModifierKeys, OriginalDisposition, transition_modifiers};
use keybridge_model::{KeyCode, OutputKeyEvent, PressState};
use std::collections::HashSet;

#[derive(Default)]
pub struct OutputTracker {
    held: HashSet<KeyCode>,
    visible: ModifierKeys,
    physical: ModifierKeys,
}

impl OutputTracker {
    pub fn seed(&mut self, physical: ModifierKeys) {
        self.physical = physical;
        self.visible = physical;
    }

    /// 设备脱离时重新核对硬件基线，不改变已发出的状态。
    pub fn set_physical(&mut self, keys: ModifierKeys) {
        self.physical = keys;
    }

    pub fn modifiers(&self) -> ModifierKeys {
        self.visible
    }

    /// 原始事件在同批合成事件之后到达系统。
    pub fn observe_input(
        &mut self,
        key: KeyCode,
        state: PressState,
        disposition: OriginalDisposition,
        physical: ModifierKeys,
    ) {
        self.physical = physical;
        if disposition == OriginalDisposition::Forward {
            self.visible = self.visible.with(key, state);
        }
    }

    pub fn record_sent(&mut self, output: OutputKeyEvent) {
        if matches!(output.key.0, 0xe0..=0xe7) {
            self.visible = self.visible.with(output.key, output.state);
        } else if output.state == PressState::Down {
            self.held.insert(output.key);
        } else {
            self.held.remove(&output.key);
        }
    }

    pub fn emit(
        &mut self,
        outputs: impl IntoIterator<Item = OutputKeyEvent>,
        mut post: impl FnMut(OutputKeyEvent, ModifierKeys) -> bool,
    ) -> bool {
        for output in outputs {
            if !post(output, self.visible.with(output.key, output.state)) {
                return false;
            }
            self.record_sent(output);
        }
        true
    }

    /// 只清理已注入的按键，恢复仍由用户按住的修饰键。失败项保留以供重试。
    pub fn release_all(
        &mut self,
        mut post: impl FnMut(OutputKeyEvent, ModifierKeys) -> bool,
    ) -> bool {
        let mut releases: Vec<_> = self
            .held
            .iter()
            .map(|&key| OutputKeyEvent {
                key,
                state: PressState::Up,
            })
            .collect();
        transition_modifiers(self.visible, self.physical, &mut releases);
        let mut succeeded = true;
        for output in releases {
            succeeded &= self.emit([output], &mut post);
        }
        succeeded
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use PressState::{Down, Up};

    fn out(key: u16, state: PressState) -> OutputKeyEvent {
        OutputKeyEvent {
            key: KeyCode(key),
            state,
        }
    }

    #[test]
    fn partial_shortcut_releases_only_sent_keys_and_restores_physical_state() {
        let physical = ModifierKeys::from_key(KeyCode(228));
        let mut tracker = OutputTracker::default();
        tracker.seed(physical);
        let sequence = [out(228, Up), out(225, Down), out(227, Down), out(5, Down)];
        let mut seen = Vec::new();
        assert!(!tracker.emit(sequence, |event, keys| {
            seen.push(keys.keys().collect::<Vec<_>>());
            event.key != KeyCode(5)
        }));
        assert_eq!(seen[0], []);
        assert_eq!(seen[1], [KeyCode(225)]);
        assert_eq!(seen[2], [KeyCode(225), KeyCode(227)]);
        assert_eq!(seen[3], seen[2]);
        let mut releases = Vec::new();
        assert!(tracker.release_all(|event, _| {
            releases.push(event);
            true
        }));
        assert_eq!(releases, [out(227, Up), out(225, Up), out(228, Down)]);
        assert_eq!(tracker.modifiers(), physical);
        assert!(tracker.release_all(|_, _| panic!("重复释放")));
    }

    #[test]
    fn physical_takeover_survives_cleanup() {
        let mut tracker = OutputTracker::default();
        tracker.record_sent(out(224, Down));
        tracker.observe_input(
            KeyCode(224),
            Down,
            OriginalDisposition::Suppress,
            ModifierKeys::from_key(KeyCode(224)),
        );
        assert!(tracker.release_all(|_, _| panic!("不能释放用户按住的 Ctrl")));
    }
}
