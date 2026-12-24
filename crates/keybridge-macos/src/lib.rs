//! macOS keyboard backend built around a synchronous Core Graphics event tap.
//!
//! The callback makes the keep/drop decision synchronously. Slow work such as
//! configuration I/O and GUI communication is intentionally outside this crate.

#![forbid(unsafe_code)]

#[cfg(not(target_os = "macos"))]
use keybridge_engine::Engine;
use keybridge_model::KeyCode;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacBackendError {
    UnsupportedPlatform,
    TapUnavailable,
    OutputKeyUnsupported(KeyCode),
}

#[cfg(target_os = "macos")]
mod platform {
    use std::{
        cell::RefCell,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    };

    use core_foundation::{base::TCFType, runloop::CFRunLoop, string::CFString};
    use core_graphics::{
        event::{
            CGEvent, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
            CGEventType, CallbackResult, EventField,
        },
        event_source::{CGEventSource, CGEventSourceStateID},
    };

    use super::{MacBackendError, hid_to_mac_keycode, mac_keycode_to_hid};
    use keybridge_engine::{Engine, OriginalDisposition};
    use keybridge_model::{DeviceId, InputCode, InputEvent, KeyCode, PressState};

    const DEVICE_ID: DeviceId = DeviceId(0);
    const INJECTED_EVENT_TAG: i64 = 0x4B_4252_4944_4745;

    /// A synchronous keyboard backend for a single login session.
    pub struct MacKeyboardBackend {
        engine: Engine,
        device: DeviceId,
    }

    impl MacKeyboardBackend {
        pub fn new(engine: Engine) -> Self {
            Self {
                engine,
                device: DEVICE_ID,
            }
        }

        /// Runs the tap until `stop` is set. If macOS disables the tap, the
        /// current run loop is stopped and a fresh tap is created. This bounds
        /// the lifetime of every CFMachPort and avoids stacking taps after a
        /// sleep/wake or permission interruption.
        pub fn run_until(mut self, stop: Arc<AtomicBool>) -> Result<(), MacBackendError> {
            let source = CGEventSource::new(CGEventSourceStateID::Private)
                .map_err(|_| MacBackendError::TapUnavailable)?;
            let origin = Instant::now();
            let default_mode = CFString::from_static_string("kCFRunLoopDefaultMode");
            let engine = RefCell::new(self.engine);

            while !stop.load(Ordering::Acquire) {
                let disabled = Arc::new(AtomicBool::new(false));
                let disabled_for_callback = Arc::clone(&disabled);
                let stop_for_loop = Arc::clone(&stop);
                let source_for_callback = source.clone();
                let engine_ref = &engine;
                let origin_ref = origin;
                let device = self.device;

                let result = CGEventTap::with_enabled(
                    CGEventTapLocation::Session,
                    CGEventTapPlacement::HeadInsertEventTap,
                    CGEventTapOptions::Default,
                    vec![
                        CGEventType::KeyDown,
                        CGEventType::KeyUp,
                        CGEventType::TapDisabledByTimeout,
                        CGEventType::TapDisabledByUserInput,
                    ],
                    move |proxy, event_type, event| {
                        if matches!(
                            event_type,
                            CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
                        ) {
                            let releases = engine_ref.borrow_mut().release_all().outputs;
                            for release in releases {
                                post_key_event(
                                    &source_for_callback,
                                    proxy,
                                    release.key,
                                    release.state,
                                    true,
                                );
                            }
                            disabled_for_callback.store(true, Ordering::Release);
                            return CallbackResult::Keep;
                        }

                        if event.get_integer_value_field(EventField::EVENT_SOURCE_USER_DATA)
                            == INJECTED_EVENT_TAG
                        {
                            return CallbackResult::Keep;
                        }

                        let Some(keycode) = event
                            .get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE)
                            .try_into()
                            .ok()
                            .and_then(mac_keycode_to_hid)
                        else {
                            return CallbackResult::Keep;
                        };

                        let state = match event_type {
                            CGEventType::KeyDown => PressState::Down,
                            CGEventType::KeyUp => PressState::Up,
                            _ => return CallbackResult::Keep,
                        };
                        let input = InputEvent {
                            device,
                            input: InputCode::Key(keycode),
                            state,
                            timestamp_ns: origin_ref
                                .elapsed()
                                .as_nanos()
                                .try_into()
                                .unwrap_or(u64::MAX),
                        };
                        let result = match engine_ref.borrow_mut().process(input) {
                            Ok(result) => result,
                            Err(_) => {
                                let _ = engine_ref.borrow_mut().release_all();
                                return CallbackResult::Keep;
                            }
                        };

                        for output in result.outputs {
                            post_key_event(
                                &source_for_callback,
                                proxy,
                                output.key,
                                output.state,
                                false,
                            );
                        }

                        match result.original {
                            OriginalDisposition::Forward => CallbackResult::Keep,
                            OriginalDisposition::Suppress => CallbackResult::Drop,
                        }
                    },
                    || {
                        while !stop_for_loop.load(Ordering::Acquire)
                            && !disabled.load(Ordering::Acquire)
                        {
                            CFRunLoop::run_in_mode(
                                default_mode.as_concrete_TypeRef(),
                                Duration::from_millis(100),
                                false,
                            );
                        }
                    },
                );

                result.map_err(|_| MacBackendError::TapUnavailable)?;
            }

            self.engine = engine.into_inner();
            Ok(())
        }
    }

    fn post_key_event(
        source: &CGEventSource,
        proxy: core_graphics::event::CGEventTapProxy,
        key: KeyCode,
        state: PressState,
        use_session_post: bool,
    ) {
        let Some(mac_keycode) = hid_to_mac_keycode(key) else {
            return;
        };
        let Ok(event) =
            CGEvent::new_keyboard_event(source.clone(), mac_keycode, state == PressState::Down)
        else {
            return;
        };
        event.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, INJECTED_EVENT_TAG);
        if use_session_post {
            event.post(CGEventTapLocation::Session);
        } else {
            event.post_from_tap(proxy);
        }
    }
}

#[cfg(target_os = "macos")]
pub use platform::MacKeyboardBackend;

#[cfg(not(target_os = "macos"))]
pub struct MacKeyboardBackend;

#[cfg(not(target_os = "macos"))]
impl MacKeyboardBackend {
    pub fn new(_engine: Engine) -> Self {
        Self
    }

    pub fn run_until(
        self,
        _stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    ) -> Result<(), MacBackendError> {
        Err(MacBackendError::UnsupportedPlatform)
    }
}

/// Translates the macOS virtual keycode namespace to USB HID keyboard usage.
pub fn mac_keycode_to_hid(keycode: u16) -> Option<KeyCode> {
    let hid = match keycode {
        0x00 => 0x04,
        0x01 => 0x16,
        0x02 => 0x07,
        0x03 => 0x09,
        0x04 => 0x0b,
        0x05 => 0x0a,
        0x06 => 0x1d,
        0x07 => 0x1b,
        0x08 => 0x06,
        0x09 => 0x19,
        0x0b => 0x05,
        0x0c => 0x14,
        0x0d => 0x1a,
        0x0e => 0x08,
        0x0f => 0x15,
        0x10 => 0x1c,
        0x11 => 0x17,
        0x12 => 0x1e,
        0x13 => 0x1f,
        0x14 => 0x20,
        0x15 => 0x21,
        0x16 => 0x23,
        0x17 => 0x22,
        0x18 => 0x2e,
        0x19 => 0x26,
        0x1a => 0x24,
        0x1b => 0x2d,
        0x1c => 0x25,
        0x1d => 0x27,
        0x1e => 0x30,
        0x1f => 0x12,
        0x20 => 0x18,
        0x21 => 0x2f,
        0x22 => 0x0c,
        0x23 => 0x13,
        0x25 => 0x0f,
        0x26 => 0x0d,
        0x27 => 0x34,
        0x28 => 0x0e,
        0x29 => 0x33,
        0x2a => 0x31,
        0x2b => 0x36,
        0x2c => 0x38,
        0x2d => 0x11,
        0x2e => 0x10,
        0x2f => 0x37,
        0x30 => 0x2b,
        0x31 => 0x2c,
        0x32 => 0x35,
        0x33 => 0x2a,
        0x35 => 0x29,
        0x36 => 0xe7,
        0x37 => 0xe3,
        0x38 => 0xe1,
        0x39 => 0x39,
        0x3a => 0xe2,
        0x3b => 0xe0,
        0x3c => 0xe5,
        0x3d => 0xe6,
        0x3e => 0xe4,
        0x24 => 0x28,
        0x4c => 0x58,
        0x73 => 0x4a,
        0x74 => 0x4b,
        0x77 => 0x4d,
        0x79 => 0x4e,
        0x7b => 0x50,
        0x7c => 0x4f,
        0x7d => 0x51,
        0x7e => 0x52,
        0x7a => 0x3a,
        0x78 => 0x3b,
        0x63 => 0x3c,
        0x76 => 0x3d,
        0x60 => 0x3e,
        0x61 => 0x3f,
        0x62 => 0x40,
        0x64 => 0x41,
        0x65 => 0x42,
        0x6d => 0x43,
        0x67 => 0x44,
        0x6f => 0x45,
        _ => return None,
    };
    Some(KeyCode(hid))
}

/// Translates USB HID keyboard usage to the macOS virtual keycode namespace.
pub fn hid_to_mac_keycode(key: KeyCode) -> Option<u16> {
    (0..=0xff).find(|candidate| mac_keycode_to_hid(*candidate) == Some(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn translates_common_macos_keys_to_hid() {
        assert_eq!(mac_keycode_to_hid(0x00), Some(KeyCode(0x04)));
        assert_eq!(mac_keycode_to_hid(0x35), Some(KeyCode(0x29)));
        assert_eq!(mac_keycode_to_hid(0x24), Some(KeyCode(0x28)));
    }

    #[test]
    fn common_hid_keys_round_trip() {
        for keycode in [0x04, 0x1d, 0x28, 0x29, 0xe0, 0x52] {
            let mac = hid_to_mac_keycode(KeyCode(keycode)).expect("key should be mapped");
            assert_eq!(mac_keycode_to_hid(mac), Some(KeyCode(keycode)));
        }
    }

    #[test]
    fn unknown_keycodes_are_not_guessed() {
        assert_eq!(mac_keycode_to_hid(0xff), None);
        assert_eq!(hid_to_mac_keycode(KeyCode(0xffff)), None);
    }
}
