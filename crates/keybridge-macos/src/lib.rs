//! macOS keyboard backend built around a synchronous Core Graphics event tap.
//!
//! The callback makes the keep/drop decision synchronously. Slow work such as
//! configuration I/O and GUI communication is intentionally outside this crate.

#![deny(unsafe_code)]

mod lifecycle;

pub use lifecycle::{
    BackoffPolicy, CaptureState, DeviceEnumerationState, FailureReason, MacBackendHealth,
    MacDiagnostics, MacPermissionStatus, PowerState, RecoveryReason, SafePauseReason,
};

#[cfg(not(target_os = "macos"))]
use keybridge_engine::Engine;
#[cfg(any(target_os = "macos", test))]
use std::collections::HashSet;

use keybridge_model::KeyCode;
#[cfg(any(target_os = "macos", test))]
use keybridge_model::{OutputKeyEvent, PressState};

#[cfg(any(target_os = "macos", test))]
#[derive(Default)]
struct OutputTracker {
    held: HashSet<KeyCode>,
}

#[cfg(any(target_os = "macos", test))]
impl OutputTracker {
    fn emit(
        &mut self,
        outputs: impl IntoIterator<Item = OutputKeyEvent>,
        mut post: impl FnMut(OutputKeyEvent) -> bool,
    ) -> bool {
        for output in outputs {
            if !post(output) {
                return false;
            }
            match output.state {
                PressState::Down => {
                    self.held.insert(output.key);
                }
                PressState::Up => {
                    self.held.remove(&output.key);
                }
            }
        }
        true
    }

    fn release_all(&mut self, mut post: impl FnMut(OutputKeyEvent) -> bool) -> bool {
        let mut succeeded = true;
        for key in self.held.iter().copied().collect::<Vec<_>>() {
            if post(OutputKeyEvent {
                key,
                state: PressState::Up,
            }) {
                self.held.remove(&key);
            } else {
                succeeded = false;
            }
        }
        succeeded
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacBackendError {
    UnsupportedPlatform,
    PermissionDenied(MacPermissionStatus),
    TapUnavailable,
    RecoveryExhausted,
    BackendFailed,
    ThreadFailed,
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod platform {
    use std::{
        cell::RefCell,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    };

    use core_foundation::{
        base::TCFType,
        date::CFDate,
        runloop::{CFRunLoop, CFRunLoopTimer},
        string::CFString,
    };
    use core_graphics::{
        event::{
            CGEvent, CGEventTap, CGEventTapLocation, CGEventTapOptions, CGEventTapPlacement,
            CGEventType, CallbackResult, EventField,
        },
        event_source::{CGEventSource, CGEventSourceStateID},
    };

    use super::{MacBackendError, hid_to_mac_keycode, mac_keycode_to_hid};
    use keybridge_engine::{Engine, OriginalDisposition};
    use keybridge_model::{DeviceId, InputCode, InputEvent, KeyCode, OutputKeyEvent, PressState};

    const DEVICE_ID: DeviceId = DeviceId(0);
    const INJECTED_EVENT_TAG: i64 = 0x4B_4252_4944_4745;
    const TIMER_IDLE_DELAY_SECONDS: f64 = 31_536_000.0;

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

        /// Creates the tap on its owning thread and returns a stop handle.
        ///
        /// Core Graphics objects remain on the thread that created them. The
        /// returned handle only calls the thread-safe CFRunLoop stop operation
        /// and joins the owner thread. A disabled tap stops its current loop,
        /// is dropped, and is recreated once by the owner thread.
        pub fn spawn(self) -> Result<MacKeyboardThread, MacBackendError> {
            let stop_requested = Arc::new(AtomicBool::new(false));
            let stop_for_thread = Arc::clone(&stop_requested);
            let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
            let thread = thread::Builder::new()
                .name("keybridge-macos-keyboard-tap".to_owned())
                .spawn(move || run_tap_thread(self, stop_for_thread, ready_sender))
                .map_err(|_| MacBackendError::ThreadFailed)?;
            let run_loop = ready_receiver
                .recv()
                .map_err(|_| MacBackendError::ThreadFailed)??;
            Ok(MacKeyboardThread {
                run_loop,
                stop_requested,
                thread: Some(thread),
            })
        }
    }

    pub struct MacKeyboardThread {
        run_loop: CFRunLoop,
        stop_requested: Arc<AtomicBool>,
        thread: Option<JoinHandle<Result<(), MacBackendError>>>,
    }

    impl MacKeyboardThread {
        pub fn is_finished(&self) -> bool {
            self.thread.as_ref().is_none_or(JoinHandle::is_finished)
        }

        pub fn stop(mut self) -> Result<(), MacBackendError> {
            self.request_stop();
            self.join()
        }

        fn request_stop(&mut self) {
            self.stop_requested.store(true, Ordering::Release);
            // CFRunLoopStop only affects an active run. Repeat the wake while
            // the owner is entering or recreating its tap so a stop request
            // cannot land in the gap before CFRunLoopRun begins.
            while self
                .thread
                .as_ref()
                .is_some_and(|thread| !thread.is_finished())
            {
                wake_and_stop(&self.run_loop);
                thread::sleep(Duration::from_millis(1));
            }
        }

        fn join(&mut self) -> Result<(), MacBackendError> {
            let Some(thread) = self.thread.take() else {
                return Ok(());
            };
            thread.join().map_err(|_| MacBackendError::ThreadFailed)?
        }
    }

    impl Drop for MacKeyboardThread {
        fn drop(&mut self) {
            if self.thread.is_some() {
                self.request_stop();
                let _ = self.join();
            }
        }
    }

    fn run_tap_thread(
        backend: MacKeyboardBackend,
        stop_requested: Arc<AtomicBool>,
        ready_sender: mpsc::SyncSender<Result<CFRunLoop, MacBackendError>>,
    ) -> Result<(), MacBackendError> {
        let source = CGEventSource::new(CGEventSourceStateID::Private)
            .map_err(|_| MacBackendError::TapUnavailable)?;
        let default_mode = CFString::from_static_string("kCFRunLoopDefaultMode");
        let run_loop = CFRunLoop::get_current();
        let context = Box::new(TimerContext {
            engine: RefCell::new(backend.engine),
            output_tracker: RefCell::new(super::OutputTracker::default()),
            source,
            origin: Instant::now(),
            run_loop: run_loop.clone(),
            fatal: Arc::new(AtomicBool::new(false)),
        });
        let context_ptr = (&*context) as *const TimerContext as *mut TimerContext;
        let timer = if context.engine.borrow().requires_timed_actions() {
            let timer = CFRunLoopTimer::new(
                CFDate::now().abs_time() + TIMER_IDLE_DELAY_SECONDS,
                TIMER_IDLE_DELAY_SECONDS,
                0,
                0,
                tap_hold_timer_callback,
                context_ptr.cast(),
            );
            run_loop.add_timer(&timer, default_mode.as_concrete_TypeRef());
            Some(timer)
        } else {
            None
        };
        let mut ready_sender = Some(ready_sender);

        loop {
            let disabled = Arc::new(AtomicBool::new(false));
            let disabled_for_callback = Arc::clone(&disabled);
            let stop_run_loop = run_loop.clone();
            let source_for_callback = &context.source;
            let engine_ref = &context.engine;
            let origin_ref = context.origin;
            let device = backend.device;
            let fatal_for_callback = Arc::clone(&context.fatal);
            let context_ref = &*context;
            let timer_ptr = timer
                .as_ref()
                .map_or(0usize, |timer| timer.as_concrete_TypeRef() as usize);

            let result = CGEventTap::with_enabled(
                CGEventTapLocation::Session,
                CGEventTapPlacement::HeadInsertEventTap,
                CGEventTapOptions::Default,
                vec![CGEventType::KeyDown, CGEventType::KeyUp],
                move |proxy, event_type, event| {
                    if matches!(
                        event_type,
                        CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
                    ) {
                        release_engine_outputs(
                            engine_ref,
                            &context_ref.output_tracker,
                            source_for_callback,
                            proxy,
                            true,
                        );
                        disabled_for_callback.store(true, Ordering::Release);
                        stop_run_loop.stop();
                        return CallbackResult::Keep;
                    }

                    if event.get_integer_value_field(EventField::EVENT_SOURCE_USER_DATA)
                        == INJECTED_EVENT_TAG
                    {
                        return CallbackResult::Keep;
                    }

                    let Some(keycode) = u16::try_from(
                        event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE),
                    )
                    .ok()
                    .and_then(mac_keycode_to_hid) else {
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
                    let Ok(mut engine_state) = engine_ref.try_borrow_mut() else {
                        return CallbackResult::Keep;
                    };
                    let result = match engine_state.process(input) {
                        Ok(result) => result,
                        Err(_) => {
                            let releases = engine_state.release_all().outputs;
                            if let Ok(mut tracker) = context_ref.output_tracker.try_borrow_mut() {
                                let _ = tracker.emit(releases, |output| {
                                    post_key_event(
                                        source_for_callback,
                                        proxy,
                                        output.key,
                                        output.state,
                                        true,
                                    )
                                });
                                let _ = tracker.release_all(|output| {
                                    post_key_event(
                                        source_for_callback,
                                        proxy,
                                        output.key,
                                        output.state,
                                        true,
                                    )
                                });
                            }
                            fatal_for_callback.store(true, Ordering::Release);
                            stop_run_loop.stop();
                            return CallbackResult::Keep;
                        }
                    };

                    let disposition = result.original;
                    let Ok(mut output_tracker) = context_ref.output_tracker.try_borrow_mut() else {
                        let _ = engine_state.release_all();
                        fatal_for_callback.store(true, Ordering::Release);
                        stop_run_loop.stop();
                        return callback_result(disposition);
                    };
                    let output_ok = emit_engine_outputs(
                        &mut engine_state,
                        &mut output_tracker,
                        result.outputs,
                        |output| {
                            post_key_event(
                                source_for_callback,
                                proxy,
                                output.key,
                                output.state,
                                false,
                            )
                        },
                    );
                    drop(output_tracker);
                    if !output_ok {
                        fatal_for_callback.store(true, Ordering::Release);
                        stop_run_loop.stop();
                        return callback_result(disposition);
                    }
                    drop(engine_state);
                    update_tap_timer(timer_ptr, context_ref);

                    callback_result(disposition)
                },
                || {
                    if let Some(ready_sender) = ready_sender.take() {
                        let _ = ready_sender.send(Ok(run_loop.clone()));
                    }
                    while !disabled.load(Ordering::Acquire)
                        && !context.fatal.load(Ordering::Acquire)
                        && !stop_requested.load(Ordering::Acquire)
                    {
                        CFRunLoop::run_current();
                    }
                    release_engine_outputs(
                        &context.engine,
                        &context.output_tracker,
                        &context.source,
                        std::ptr::null(),
                        true,
                    );
                },
            );

            if result.is_err() {
                if let Some(ready_sender) = ready_sender.take() {
                    let _ = ready_sender.send(Err(MacBackendError::TapUnavailable));
                }
                if let Some(timer) = timer.as_ref() {
                    unsafe {
                        core_foundation_sys::runloop::CFRunLoopTimerInvalidate(
                            timer.as_concrete_TypeRef(),
                        );
                    }
                }
                return Err(MacBackendError::TapUnavailable);
            }

            if let Some(timer) = timer.as_ref() {
                update_tap_timer(timer.as_concrete_TypeRef() as usize, &context);
            }
            if stop_requested.load(Ordering::Acquire) {
                release_engine_outputs(
                    &context.engine,
                    &context.output_tracker,
                    &context.source,
                    std::ptr::null(),
                    true,
                );
                if let Some(timer) = timer.as_ref() {
                    unsafe {
                        core_foundation_sys::runloop::CFRunLoopTimerInvalidate(
                            timer.as_concrete_TypeRef(),
                        );
                    }
                }
                return Ok(());
            }
            if context.fatal.load(Ordering::Acquire) {
                release_engine_outputs(
                    &context.engine,
                    &context.output_tracker,
                    &context.source,
                    std::ptr::null(),
                    true,
                );
                if let Some(timer) = timer.as_ref() {
                    unsafe {
                        core_foundation_sys::runloop::CFRunLoopTimerInvalidate(
                            timer.as_concrete_TypeRef(),
                        );
                    }
                }
                return Err(MacBackendError::BackendFailed);
            }
            if !disabled.load(Ordering::Acquire) {
                if let Some(timer) = timer.as_ref() {
                    unsafe {
                        core_foundation_sys::runloop::CFRunLoopTimerInvalidate(
                            timer.as_concrete_TypeRef(),
                        );
                    }
                }
                return Ok(());
            }
        }
    }

    struct TimerContext {
        engine: RefCell<Engine>,
        output_tracker: RefCell<super::OutputTracker>,
        source: CGEventSource,
        origin: Instant,
        run_loop: CFRunLoop,
        fatal: Arc<AtomicBool>,
    }

    fn update_tap_timer(timer_ptr: usize, context: &TimerContext) {
        if timer_ptr == 0 {
            return;
        }
        let now_ns = context
            .origin
            .elapsed()
            .as_nanos()
            .try_into()
            .unwrap_or(u64::MAX);
        let delta_seconds = context
            .engine
            .borrow()
            .next_deadline_ns()
            .map(|deadline| deadline.saturating_sub(now_ns) as f64 / 1_000_000_000.0)
            .unwrap_or(TIMER_IDLE_DELAY_SECONDS);
        let fire_date = CFDate::now().abs_time() + delta_seconds;
        // SAFETY: timer_ptr points to the live CFRunLoopTimer owned by this
        // run_tap_thread stack. It is only updated on that timer's run-loop
        // thread, and the timer is invalidated before TimerContext is dropped.
        unsafe {
            core_foundation_sys::runloop::CFRunLoopTimerSetNextFireDate(
                timer_ptr as core_foundation_sys::runloop::CFRunLoopTimerRef,
                fire_date,
            );
        }
    }

    extern "C" fn tap_hold_timer_callback(
        timer: core_foundation_sys::runloop::CFRunLoopTimerRef,
        info: *mut std::ffi::c_void,
    ) {
        if info.is_null() {
            return;
        }
        // SAFETY: the Box<TimerContext> lives until the timer is invalidated
        // and dropped on the owning run-loop thread.
        let context = unsafe { &*(info as *const TimerContext) };
        let now_ns = context
            .origin
            .elapsed()
            .as_nanos()
            .try_into()
            .unwrap_or(u64::MAX);
        let Ok(mut engine) = context.engine.try_borrow_mut() else {
            context.fatal.store(true, Ordering::Release);
            context.run_loop.stop();
            return;
        };
        let result = match engine.tick(now_ns) {
            Ok(result) => result,
            Err(_) => {
                let _ = engine.release_all();
                release_engine_outputs(
                    &context.engine,
                    &context.output_tracker,
                    &context.source,
                    std::ptr::null(),
                    true,
                );
                context.fatal.store(true, Ordering::Release);
                context.run_loop.stop();
                return;
            }
        };
        let Ok(mut output_tracker) = context.output_tracker.try_borrow_mut() else {
            let _ = engine.release_all();
            context.fatal.store(true, Ordering::Release);
            context.run_loop.stop();
            return;
        };
        let output_ok =
            emit_engine_outputs(&mut engine, &mut output_tracker, result.outputs, |output| {
                post_key_event(
                    &context.source,
                    std::ptr::null(),
                    output.key,
                    output.state,
                    true,
                )
            });
        drop(output_tracker);
        if !output_ok {
            context.fatal.store(true, Ordering::Release);
            context.run_loop.stop();
            return;
        }
        drop(engine);
        update_tap_timer(timer as usize, context);
    }

    fn wake_and_stop(run_loop: &CFRunLoop) {
        // Core Foundation documents CFRunLoopStop as callable from another
        // thread. WakeUp closes the race where stop arrives while the loop is
        // waiting in run_in_mode. The reference remains valid because the
        // thread handle is joined before the CFRunLoop is dropped.
        unsafe {
            core_foundation_sys::runloop::CFRunLoopStop(run_loop.as_concrete_TypeRef());
            core_foundation_sys::runloop::CFRunLoopWakeUp(run_loop.as_concrete_TypeRef());
        }
    }

    fn release_engine_outputs(
        engine: &RefCell<Engine>,
        output_tracker: &RefCell<super::OutputTracker>,
        source: &CGEventSource,
        proxy: core_graphics::event::CGEventTapProxy,
        use_session_post: bool,
    ) {
        let Ok(mut tracker) = output_tracker.try_borrow_mut() else {
            return;
        };
        let releases = match engine.try_borrow_mut() {
            Ok(mut engine) => engine.release_all().outputs,
            Err(_) => Vec::new(),
        };
        let _ = tracker.emit(releases, |output| {
            post_key_event(source, proxy, output.key, output.state, use_session_post)
        });
        let _ = tracker.release_all(|output| {
            post_key_event(source, proxy, output.key, output.state, use_session_post)
        });
    }

    fn emit_engine_outputs(
        engine: &mut Engine,
        tracker: &mut super::OutputTracker,
        outputs: Vec<OutputKeyEvent>,
        mut post: impl FnMut(OutputKeyEvent) -> bool,
    ) -> bool {
        if tracker.emit(outputs, &mut post) {
            return true;
        }
        let releases = engine.release_all().outputs;
        let _ = tracker.emit(releases, &mut post);
        let _ = tracker.release_all(post);
        false
    }

    fn callback_result(disposition: OriginalDisposition) -> CallbackResult {
        match disposition {
            OriginalDisposition::Forward => CallbackResult::Keep,
            OriginalDisposition::Suppress => CallbackResult::Drop,
        }
    }

    fn post_key_event(
        source: &CGEventSource,
        proxy: core_graphics::event::CGEventTapProxy,
        key: KeyCode,
        state: PressState,
        use_session_post: bool,
    ) -> bool {
        let Some(mac_keycode) = hid_to_mac_keycode(key) else {
            return false;
        };
        let Ok(event) =
            CGEvent::new_keyboard_event(source.clone(), mac_keycode, state == PressState::Down)
        else {
            return false;
        };
        event.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, INJECTED_EVENT_TAG);
        if use_session_post {
            event.post(CGEventTapLocation::Session);
        } else {
            event.post_from_tap(proxy);
        }
        true
    }
}

#[cfg(target_os = "macos")]
pub use platform::{MacKeyboardBackend, MacKeyboardThread};

#[cfg(not(target_os = "macos"))]
pub struct MacKeyboardBackend;

#[cfg(not(target_os = "macos"))]
impl MacKeyboardBackend {
    pub fn new(_engine: Engine) -> Self {
        Self
    }

    pub fn spawn(self) -> Result<MacKeyboardThread, MacBackendError> {
        Err(MacBackendError::UnsupportedPlatform)
    }
}

#[cfg(not(target_os = "macos"))]
pub struct MacKeyboardThread;

#[cfg(not(target_os = "macos"))]
impl MacKeyboardThread {
    pub fn stop(self) -> Result<(), MacBackendError> {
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
        0x41 => 0x63,
        0x43 => 0x55,
        0x45 => 0x57,
        0x47 => 0x53,
        0x4b => 0x54,
        0x4e => 0x56,
        0x51 => 0x67,
        0x52 => 0x62,
        0x53 => 0x59,
        0x54 => 0x5a,
        0x55 => 0x5b,
        0x56 => 0x5c,
        0x57 => 0x5d,
        0x58 => 0x5e,
        0x59 => 0x5f,
        0x5b => 0x60,
        0x5c => 0x61,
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
    fn tracker_releases_a_tap_when_its_key_up_injection_fails() {
        let mut tracker = OutputTracker::default();
        let tap = [
            OutputKeyEvent {
                key: KeyCode(0x29),
                state: PressState::Down,
            },
            OutputKeyEvent {
                key: KeyCode(0x29),
                state: PressState::Up,
            },
        ];
        let emitted = tracker.emit(tap, |event| event.state == PressState::Down);
        assert!(!emitted);
        let mut releases = Vec::new();
        assert!(tracker.release_all(|event| {
            releases.push(event);
            true
        }));
        assert_eq!(
            releases,
            vec![OutputKeyEvent {
                key: KeyCode(0x29),
                state: PressState::Up
            }]
        );
    }

    #[test]
    fn translates_common_macos_keys_to_hid() {
        assert_eq!(mac_keycode_to_hid(0x00), Some(KeyCode(0x04)));
        assert_eq!(mac_keycode_to_hid(0x35), Some(KeyCode(0x29)));
        assert_eq!(mac_keycode_to_hid(0x24), Some(KeyCode(0x28)));
    }

    #[test]
    fn common_hid_keys_round_trip() {
        for keycode in [
            0x04, 0x1d, 0x28, 0x29, 0x53, 0x54, 0x58, 0x5f, 0x62, 0x63, 0xe0, 0x52,
        ] {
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
