//! Deterministic, platform-independent keyboard mapping state machine.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use keybridge_model::{DeviceId, InputCode, InputEvent, KeyCode, OutputKeyEvent, PressState};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyMapping {
    pub from: KeyCode,
    pub to: KeyCode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MappingError {
    DuplicateSource(KeyCode),
    IdentityMapping(KeyCode),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EngineStateError {
    OutputReferenceCountOverflow(KeyCode),
    MissingOutputReference(KeyCode),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReleaseResult {
    pub outputs: Vec<OutputKeyEvent>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OriginalDisposition {
    Forward,
    Suppress,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProcessResult {
    pub original: OriginalDisposition,
    pub output: Option<OutputKeyEvent>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct PhysicalKey {
    device: DeviceId,
    key: KeyCode,
}

/// Applies single-key mappings and tracks the output keys held by each device.
///
/// The engine stores the mapping selected on key-down until the matching
/// key-up. This keeps a held key balanced even if mapping configuration is
/// replaced in a later implementation.
pub struct Engine {
    mappings: HashMap<KeyCode, KeyCode>,
    active_mappings: HashMap<PhysicalKey, KeyCode>,
    output_holders: HashMap<KeyCode, usize>,
}

impl Engine {
    pub fn new(mappings: impl IntoIterator<Item = KeyMapping>) -> Result<Self, MappingError> {
        let mut normalized = HashMap::new();

        for mapping in mappings {
            if mapping.from == mapping.to {
                return Err(MappingError::IdentityMapping(mapping.from));
            }
            if normalized.insert(mapping.from, mapping.to).is_some() {
                return Err(MappingError::DuplicateSource(mapping.from));
            }
        }

        Ok(Self {
            mappings: normalized,
            active_mappings: HashMap::new(),
            output_holders: HashMap::new(),
        })
    }

    pub fn process(&mut self, event: InputEvent) -> Result<ProcessResult, EngineStateError> {
        let InputCode::Key(key) = event.input else {
            return Ok(forward_original());
        };

        let physical_key = PhysicalKey {
            device: event.device,
            key,
        };

        match event.state {
            PressState::Down => self.process_key_down(physical_key),
            PressState::Up => self.process_key_up(physical_key),
        }
    }

    /// Releases every output held on behalf of a physical device.
    ///
    /// Output key-up events are emitted only when the released device was the
    /// final holder. This is used when a keyboard is removed or a session is
    /// reset, while another device may still be holding the same mapped key.
    pub fn release_device(&mut self, device: DeviceId) -> ReleaseResult {
        let physical_keys: Vec<_> = self
            .active_mappings
            .keys()
            .copied()
            .filter(|physical_key| physical_key.device == device)
            .collect();
        let mut outputs = Vec::new();

        for physical_key in physical_keys {
            if let Some(output_key) = self.active_mappings.remove(&physical_key) {
                let Some(holder_count) = self.output_holders.get_mut(&output_key) else {
                    continue;
                };
                *holder_count -= 1;
                if *holder_count == 0 {
                    self.output_holders.remove(&output_key);
                    outputs.push(OutputKeyEvent {
                        key: output_key,
                        state: PressState::Up,
                    });
                }
            }
        }

        ReleaseResult { outputs }
    }

    /// Releases all currently held mapped outputs and clears device state.
    pub fn release_all(&mut self) -> ReleaseResult {
        let outputs = self
            .output_holders
            .keys()
            .copied()
            .map(|key| OutputKeyEvent {
                key,
                state: PressState::Up,
            })
            .collect();
        self.active_mappings.clear();
        self.output_holders.clear();
        ReleaseResult { outputs }
    }

    fn process_key_down(
        &mut self,
        physical_key: PhysicalKey,
    ) -> Result<ProcessResult, EngineStateError> {
        if let Some(output_key) = self.active_mappings.get(&physical_key).copied() {
            // Repeated key-down events from the same physical key preserve the
            // platform's normal key-repeat behavior without adding a holder.
            return Ok(ProcessResult {
                original: OriginalDisposition::Suppress,
                output: Some(OutputKeyEvent {
                    key: output_key,
                    state: PressState::Down,
                }),
            });
        }

        let Some(output_key) = self.mappings.get(&physical_key.key).copied() else {
            return Ok(forward_original());
        };

        let current_holders = self.output_holders.get(&output_key).copied().unwrap_or(0);
        let next_holders = current_holders
            .checked_add(1)
            .ok_or(EngineStateError::OutputReferenceCountOverflow(output_key))?;

        self.active_mappings.insert(physical_key, output_key);
        self.output_holders.insert(output_key, next_holders);

        Ok(ProcessResult {
            original: OriginalDisposition::Suppress,
            output: (current_holders == 0).then_some(OutputKeyEvent {
                key: output_key,
                state: PressState::Down,
            }),
        })
    }

    fn process_key_up(
        &mut self,
        physical_key: PhysicalKey,
    ) -> Result<ProcessResult, EngineStateError> {
        let Some(output_key) = self.active_mappings.get(&physical_key).copied() else {
            // The key may have been pressed before the backend started or
            // before this mapping became active. Forwarding the unmatched up
            // avoids leaving the original physical key logically held.
            return Ok(forward_original());
        };

        let current_holders = self
            .output_holders
            .get(&output_key)
            .copied()
            .ok_or(EngineStateError::MissingOutputReference(output_key))?;

        if current_holders == 0 {
            return Err(EngineStateError::MissingOutputReference(output_key));
        }

        self.active_mappings.remove(&physical_key);

        let output = if current_holders == 1 {
            self.output_holders.remove(&output_key);
            Some(OutputKeyEvent {
                key: output_key,
                state: PressState::Up,
            })
        } else {
            self.output_holders.insert(output_key, current_holders - 1);
            None
        };

        Ok(ProcessResult {
            original: OriginalDisposition::Suppress,
            output,
        })
    }
}

fn forward_original() -> ProcessResult {
    ProcessResult {
        original: OriginalDisposition::Forward,
        output: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keybridge_model::MouseButton;

    const KEY_A: KeyCode = KeyCode(4);
    const KEY_B: KeyCode = KeyCode(5);
    const KEY_C: KeyCode = KeyCode(6);
    const DEVICE_ONE: DeviceId = DeviceId(1);
    const DEVICE_TWO: DeviceId = DeviceId(2);

    fn event(device: DeviceId, key: KeyCode, state: PressState) -> InputEvent {
        InputEvent {
            device,
            input: InputCode::Key(key),
            state,
            timestamp_ns: 0,
        }
    }

    fn engine() -> Engine {
        Engine::new([KeyMapping {
            from: KEY_A,
            to: KEY_B,
        }])
        .expect("test mapping should be valid")
    }

    #[test]
    fn unmapped_key_is_forwarded() {
        let result = engine()
            .process(event(DEVICE_ONE, KEY_C, PressState::Down))
            .expect("engine state should remain valid");

        assert_eq!(result.original, OriginalDisposition::Forward);
        assert_eq!(result.output, None);
    }

    #[test]
    fn mapped_key_emits_balanced_down_and_up() {
        let mut engine = engine();

        let down = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down))
            .expect("key-down should succeed");
        let up = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Up))
            .expect("key-up should succeed");

        assert_eq!(down.original, OriginalDisposition::Suppress);
        assert_eq!(
            down.output,
            Some(OutputKeyEvent {
                key: KEY_B,
                state: PressState::Down
            })
        );
        assert_eq!(up.original, OriginalDisposition::Suppress);
        assert_eq!(
            up.output,
            Some(OutputKeyEvent {
                key: KEY_B,
                state: PressState::Up
            })
        );
    }

    #[test]
    fn shared_output_stays_down_until_every_device_releases_it() {
        let mut engine = engine();
        let first_down = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down))
            .expect("first key-down should succeed");
        let second_down = engine
            .process(event(DEVICE_TWO, KEY_A, PressState::Down))
            .expect("second key-down should succeed");
        let first_up = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Up))
            .expect("first key-up should succeed");
        let second_up = engine
            .process(event(DEVICE_TWO, KEY_A, PressState::Up))
            .expect("second key-up should succeed");

        assert_eq!(first_down.output.unwrap().state, PressState::Down);
        assert_eq!(second_down.output, None);
        assert_eq!(first_up.output, None);
        assert_eq!(second_up.output.unwrap().state, PressState::Up);
    }

    #[test]
    fn repeated_down_from_one_physical_key_preserves_repeat_without_extra_holder() {
        let mut engine = engine();
        let first_down = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down))
            .expect("first key-down should succeed");
        let repeated_down = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down))
            .expect("repeated key-down should succeed");
        let up = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Up))
            .expect("key-up should succeed");

        assert_eq!(first_down.output.unwrap().state, PressState::Down);
        assert_eq!(repeated_down.output.unwrap().state, PressState::Down);
        assert_eq!(up.output.unwrap().state, PressState::Up);
    }

    #[test]
    fn unmatched_key_up_is_forwarded() {
        let result = engine()
            .process(event(DEVICE_ONE, KEY_A, PressState::Up))
            .expect("unmatched key-up should not corrupt state");

        assert_eq!(result.original, OriginalDisposition::Forward);
        assert_eq!(result.output, None);
    }

    #[test]
    fn mouse_button_is_not_changed_by_keyboard_mapping() {
        let mut engine = engine();
        let result = engine
            .process(InputEvent {
                device: DEVICE_ONE,
                input: InputCode::MouseButton(MouseButton::Middle),
                state: PressState::Down,
                timestamp_ns: 0,
            })
            .expect("mouse event should pass through");

        assert_eq!(result.original, OriginalDisposition::Forward);
        assert_eq!(result.output, None);
    }

    #[test]
    fn release_device_clears_only_that_devices_holds() {
        let mut engine = engine();
        engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down))
            .expect("first key-down should succeed");
        engine
            .process(event(DEVICE_TWO, KEY_A, PressState::Down))
            .expect("second key-down should succeed");

        let first_release = engine.release_device(DEVICE_ONE);
        let second_release = engine.release_device(DEVICE_TWO);

        assert!(first_release.outputs.is_empty());
        assert_eq!(
            second_release.outputs,
            vec![OutputKeyEvent {
                key: KEY_B,
                state: PressState::Up
            }]
        );
    }

    #[test]
    fn release_all_emits_each_held_output_once_and_resets_state() {
        let mut engine = Engine::new([
            KeyMapping {
                from: KEY_A,
                to: KEY_B,
            },
            KeyMapping {
                from: KEY_C,
                to: KeyCode(7),
            },
        ])
        .expect("test mappings should be valid");
        engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down))
            .expect("first key-down should succeed");
        engine
            .process(event(DEVICE_ONE, KEY_C, PressState::Down))
            .expect("second key-down should succeed");
        engine
            .process(event(DEVICE_TWO, KEY_A, PressState::Down))
            .expect("shared key-down should succeed");

        let released = engine.release_all();
        let next_up = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Up))
            .expect("post-reset key-up should be forwarded");

        assert_eq!(released.outputs.len(), 2);
        assert!(
            released
                .outputs
                .iter()
                .all(|event| event.state == PressState::Up)
        );
        assert_eq!(next_up.original, OriginalDisposition::Forward);
    }

    #[test]
    fn duplicate_source_and_identity_mappings_are_rejected() {
        assert_eq!(
            Engine::new([
                KeyMapping {
                    from: KEY_A,
                    to: KEY_B
                },
                KeyMapping {
                    from: KEY_A,
                    to: KEY_C
                },
            ])
            .err(),
            Some(MappingError::DuplicateSource(KEY_A))
        );
        assert_eq!(
            Engine::new([KeyMapping {
                from: KEY_A,
                to: KEY_A
            }])
            .err(),
            Some(MappingError::IdentityMapping(KEY_A))
        );
    }
}
