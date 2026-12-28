//! macOS keyboard backend built around a synchronous Core Graphics event tap.
//!
//! The callback makes the keep/drop decision synchronously on the tap thread. Power recovery, HID keyboard
//! enumeration, permission preflight, and health transitions run on the owning
//! run loop outside the hot path.

#![deny(unsafe_code)]

#[cfg(target_os = "macos")]
mod caps_lock;
#[cfg(target_os = "macos")]
mod ffi;
#[cfg(target_os = "macos")]
mod foreground;
#[cfg(target_os = "macos")]
pub use foreground::{diagnose_foreground, wake_workspace};
mod lifecycle;

pub use lifecycle::{
    BackoffPolicy, CaptureState, DeviceEnumerationState, FailureReason, MacBackendHealth,
    MacDiagnostics, MacPermissionStatus, PowerState, RecoveryReason, SafePauseReason,
};

#[cfg(not(target_os = "macos"))]
use keybridge_engine::Engine;
#[cfg(any(target_os = "macos", test))]
use keybridge_engine::OutputTracker;
use keybridge_model::KeyCode;
#[cfg(test)]
use keybridge_model::{OutputKeyEvent, PressState};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MacBackendError {
    UnsupportedPlatform,
    PermissionDenied(MacPermissionStatus),
    TapUnavailable,
    ReleaseFailed,
    RecoveryExhausted,
    BackendFailed,
    ThreadFailed,
}

#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
mod platform {
    use std::{
        cell::{Cell, RefCell},
        collections::VecDeque,
        ffi::c_void,
        ptr::null_mut,
        sync::{
            Arc, Mutex,
            atomic::{AtomicBool, AtomicU64, Ordering},
            mpsc,
        },
        thread::{self, JoinHandle},
        time::{Duration, Instant},
    };

    use core_foundation::{
        array::CFArray,
        base::{TCFType, kCFAllocatorDefault},
        date::CFDate,
        dictionary::CFDictionary,
        number::CFNumber,
        runloop::{CFRunLoop, CFRunLoopSource, CFRunLoopTimer},
        string::CFString,
    };
    use core_foundation_sys::{
        base::CFTypeRef,
        runloop::{
            CFRunLoopAddSource, CFRunLoopRemoveSource, CFRunLoopSourceInvalidate,
            CFRunLoopTimerInvalidate, CFRunLoopTimerSetNextFireDate, kCFRunLoopCommonModes,
            kCFRunLoopDefaultMode,
        },
        set::CFSetGetCount,
    };
    use core_graphics::{
        event::{
            CGEvent, CGEventFlags, CGEventTap, CGEventTapLocation, CGEventTapOptions,
            CGEventTapPlacement, CGEventType, CallbackResult, EventField,
        },
        event_source::{CGEventSource, CGEventSourceStateID},
    };

    use super::{
        BackoffPolicy, DeviceEnumerationState, FailureReason, MacBackendError, MacBackendHealth,
        MacDiagnostics, MacPermissionStatus, RecoveryReason, ffi, hid_to_mac_keycode,
        lifecycle::{LifecycleDecision, MacLifecycleMachine},
        mac_keycode_to_hid,
    };
    use keybridge_engine::{Engine, ModifierKeys, OriginalDisposition};
    use keybridge_model::{DeviceId, InputCode, InputEvent, KeyCode, OutputKeyEvent, PressState};

    use super::caps_lock::CapsLockGuard;
    const CAPS_LOCK: KeyCode = KeyCode(0x39);
    const F18: u16 = 0x4f;

    fn input_key(raw: u16, bridge: bool) -> Option<KeyCode> {
        if bridge && raw == F18 {
            Some(CAPS_LOCK)
        } else {
            mac_keycode_to_hid(raw)
        }
    }

    const DEVICE_ID: DeviceId = DeviceId(0);
    const INJECTED_EVENT_TAG: i64 = 0x4B_4252_4944_4745;
    const TIMER_IDLE_DELAY_SECONDS: f64 = 31_536_000.0;
    const NO_EVENT_SENTINEL: u64 = u64::MAX;

    /// Checks macOS input monitoring, event posting, and accessibility status without prompting.
    pub fn probe_permissions() -> Result<MacPermissionStatus, MacBackendError> {
        let listen_event_access = unsafe { ffi::CGPreflightListenEventAccess() };
        let post_event_access = unsafe { ffi::CGPreflightPostEventAccess() };
        let accessibility_trusted = unsafe { ffi::AXIsProcessTrusted() } != 0;
        Ok(MacPermissionStatus {
            listen_event_access,
            post_event_access,
            accessibility_trusted,
        })
    }

    /// Runs a one-shot environment probe covering permissions, HID enumeration,
    /// power notifications, and balanced event-tap creation/teardown.
    pub fn diagnose_macos_environment() -> Result<MacDiagnostics, MacBackendError> {
        let permissions = probe_permissions()?;
        let run_loop = CFRunLoop::get_current();

        let mut hid_monitor = HidDeviceMonitor::create(&run_loop, None, null_mut());
        let devices = match hid_monitor.as_mut() {
            Some(monitor) => monitor.refresh(),
            None => DeviceEnumerationState::Unavailable { io_return: -1 },
        };
        drop(hid_monitor);

        let power_notifier =
            PowerNotifier::register(&run_loop, diagnostic_power_callback, null_mut());
        let power_notifier_ok = power_notifier.is_some();
        drop(power_notifier);

        let health = Arc::new(MacHealthTracker::new(
            BackoffPolicy::DEFAULT,
            Instant::now(),
        ));
        let event_tap = ActiveTap::create(&run_loop, Arc::clone(&health), false, |_, _, _| {
            CallbackResult::Keep
        });
        let event_tap_ok = event_tap.is_ok();
        drop(event_tap);
        let tap_health = health.snapshot();
        let tap_teardown_balanced = tap_health.tap_creations == tap_health.tap_teardowns;

        let note = if event_tap_ok {
            "event tap probe succeeded in current launch context; formal signing identity and LaunchAgent permissions still require separate validation"
                .to_owned()
        } else if !permissions.capture_likely_permitted() {
            "event tap unavailable because input monitoring / accessibility permissions are not granted to this launch context; verify with the final signed app or LaunchAgent identity"
                .to_owned()
        } else {
            "event tap creation failed despite preflight permissions; check launch context, WindowServer session, and macOS privacy settings"
                .to_owned()
        };

        Ok(MacDiagnostics {
            permissions,
            devices,
            power_notifier_ok,
            event_tap_ok,
            tap_teardown_balanced,
            note,
        })
    }

    extern "C" fn diagnostic_power_callback(
        _refcon: *mut c_void,
        service: u32,
        message_type: u32,
        message_argument: *mut c_void,
    ) {
        if matches!(
            message_type,
            ffi::K_IO_MESSAGE_CAN_SYSTEM_SLEEP | ffi::K_IO_MESSAGE_SYSTEM_WILL_SLEEP
        ) {
            // SAFETY: macOS passes the power notification token as message_argument.
            unsafe {
                let _ = ffi::IOAllowPowerChange(service, message_argument as isize);
            }
        }
    }

    struct MacHealthTracker {
        origin: Instant,
        last_valid_event_ns: AtomicU64,
        processed_events: AtomicU64,
        emergency_paused: AtomicBool,
        lifecycle: Mutex<MacLifecycleMachine>,
    }

    impl MacHealthTracker {
        fn new(policy: BackoffPolicy, origin: Instant) -> Self {
            Self {
                origin,
                last_valid_event_ns: AtomicU64::new(NO_EVENT_SENTINEL),
                processed_events: AtomicU64::new(0),
                emergency_paused: AtomicBool::new(false),
                lifecycle: Mutex::new(MacLifecycleMachine::new(policy)),
            }
        }

        fn record_valid_event(&self, timestamp_ns: u64, emergency_paused: bool) {
            self.processed_events.fetch_add(1, Ordering::Relaxed);
            self.last_valid_event_ns
                .store(timestamp_ns, Ordering::Relaxed);
            self.emergency_paused
                .store(emergency_paused, Ordering::Release);
        }

        fn with_lifecycle<R>(&self, f: impl FnOnce(&mut MacLifecycleMachine) -> R) -> R {
            let mut guard = self
                .lifecycle
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            f(&mut guard)
        }

        fn snapshot(&self) -> MacBackendHealth {
            let uptime = self.origin.elapsed();
            let raw_last = self.last_valid_event_ns.load(Ordering::Relaxed);
            let last_valid_event_since_start =
                (raw_last != NO_EVENT_SENTINEL).then(|| Duration::from_nanos(raw_last));
            let processed_events = self.processed_events.load(Ordering::Relaxed);
            let emergency_paused = self.emergency_paused.load(Ordering::Acquire);
            self.with_lifecycle(|machine| {
                machine.snapshot(
                    uptime,
                    last_valid_event_since_start,
                    processed_events,
                    emergency_paused,
                )
            })
        }
    }

    struct ActiveTap<'tap> {
        tap: CGEventTap<'tap>,
        source: CFRunLoopSource,
        run_loop: CFRunLoop,
        health: Arc<MacHealthTracker>,
    }

    impl<'tap> ActiveTap<'tap> {
        fn create(
            run_loop: &CFRunLoop,
            health: Arc<MacHealthTracker>,
            modifiers: bool,
            callback: impl Fn(
                core_graphics::event::CGEventTapProxy,
                CGEventType,
                &CGEvent,
            ) -> CallbackResult
            + 'tap,
        ) -> Result<Self, ()> {
            // SAFETY: The tap is disabled, removed from the run loop, its source
            // is invalidated, and the CGEventTap itself is dropped before `'tap`
            // ends. It runs only on the owning thread's run loop.
            let mut events = vec![CGEventType::KeyDown, CGEventType::KeyUp];
            if modifiers {
                events.push(CGEventType::FlagsChanged);
            }
            let tap = unsafe {
                CGEventTap::new_unchecked(
                    CGEventTapLocation::Session,
                    CGEventTapPlacement::HeadInsertEventTap,
                    CGEventTapOptions::Default,
                    events,
                    callback,
                )?
            };
            let source = tap.mach_port().create_runloop_source(0)?;
            unsafe {
                CFRunLoopAddSource(
                    run_loop.as_concrete_TypeRef(),
                    source.as_concrete_TypeRef(),
                    kCFRunLoopCommonModes,
                );
            }
            tap.enable();
            let now = health.origin.elapsed();
            health.with_lifecycle(|machine| machine.on_tap_created(now));
            Ok(Self {
                tap,
                source,
                run_loop: run_loop.clone(),
                health,
            })
        }
    }

    impl Drop for ActiveTap<'_> {
        fn drop(&mut self) {
            unsafe {
                ffi::CGEventTapEnable(self.tap.mach_port().as_concrete_TypeRef(), false);
                CFRunLoopRemoveSource(
                    self.run_loop.as_concrete_TypeRef(),
                    self.source.as_concrete_TypeRef(),
                    kCFRunLoopCommonModes,
                );
                CFRunLoopSourceInvalidate(self.source.as_concrete_TypeRef());
            }
            self.health
                .with_lifecycle(|machine| machine.on_tap_torn_down());
        }
    }

    struct TapHoldTimer {
        timer: Option<CFRunLoopTimer>,
    }

    impl TapHoldTimer {
        fn new(timer: Option<CFRunLoopTimer>) -> Self {
            Self { timer }
        }

        fn as_ptr(&self) -> usize {
            self.timer
                .as_ref()
                .map_or(0usize, |timer| timer.as_concrete_TypeRef() as usize)
        }

        fn set_idle(&self) {
            if let Some(timer) = self.timer.as_ref() {
                let fire_date = CFDate::now().abs_time() + TIMER_IDLE_DELAY_SECONDS;
                unsafe {
                    CFRunLoopTimerSetNextFireDate(timer.as_concrete_TypeRef(), fire_date);
                }
            }
        }
    }

    impl Drop for TapHoldTimer {
        fn drop(&mut self) {
            if let Some(timer) = self.timer.take() {
                unsafe {
                    CFRunLoopTimerInvalidate(timer.as_concrete_TypeRef());
                }
            }
        }
    }

    struct PowerNotifier {
        root_port: u32,
        notify_port: ffi::IONotificationPortRef,
        notifier: u32,
        source: core_foundation_sys::runloop::CFRunLoopSourceRef,
        run_loop: CFRunLoop,
    }

    impl PowerNotifier {
        fn register(
            run_loop: &CFRunLoop,
            callback: ffi::IOServiceInterestCallback,
            context: *mut c_void,
        ) -> Option<Self> {
            let mut notify_port: ffi::IONotificationPortRef = null_mut();
            let mut notifier: u32 = ffi::IO_OBJECT_NULL;
            let root_port = unsafe {
                ffi::IORegisterForSystemPower(context, &mut notify_port, callback, &mut notifier)
            };
            if root_port == ffi::IO_OBJECT_NULL
                || notify_port.is_null()
                || notifier == ffi::IO_OBJECT_NULL
            {
                if notifier != ffi::IO_OBJECT_NULL {
                    unsafe {
                        let _ = ffi::IODeregisterForSystemPower(&mut notifier);
                    }
                }
                if !notify_port.is_null() {
                    unsafe {
                        ffi::IONotificationPortDestroy(notify_port);
                    }
                }
                if root_port != ffi::IO_OBJECT_NULL {
                    unsafe {
                        let _ = ffi::IOServiceClose(root_port);
                    }
                }
                return None;
            }
            let source = unsafe { ffi::IONotificationPortGetRunLoopSource(notify_port) };
            if source.is_null() {
                unsafe {
                    let _ = ffi::IODeregisterForSystemPower(&mut notifier);
                    ffi::IONotificationPortDestroy(notify_port);
                    let _ = ffi::IOServiceClose(root_port);
                }
                return None;
            }
            unsafe {
                CFRunLoopAddSource(
                    run_loop.as_concrete_TypeRef(),
                    source,
                    kCFRunLoopDefaultMode,
                );
            }
            Some(Self {
                root_port,
                notify_port,
                notifier,
                source,
                run_loop: run_loop.clone(),
            })
        }

        fn ack_sleep(&self, notification_id: isize) {
            unsafe {
                let _ = ffi::IOAllowPowerChange(self.root_port, notification_id);
            }
        }
    }

    impl Drop for PowerNotifier {
        fn drop(&mut self) {
            unsafe {
                CFRunLoopRemoveSource(
                    self.run_loop.as_concrete_TypeRef(),
                    self.source,
                    kCFRunLoopDefaultMode,
                );
                let _ = ffi::IODeregisterForSystemPower(&mut self.notifier);
                ffi::IONotificationPortDestroy(self.notify_port);
                let _ = ffi::IOServiceClose(self.root_port);
            }
        }
    }

    struct HidDeviceMonitor {
        manager: ffi::IOHIDManagerRef,
        run_loop: CFRunLoop,
        opened: bool,
    }

    impl HidDeviceMonitor {
        fn create(
            run_loop: &CFRunLoop,
            callbacks: Option<(ffi::IOHIDDeviceCallback, ffi::IOHIDDeviceCallback)>,
            context: *mut c_void,
        ) -> Option<Self> {
            let manager = unsafe {
                ffi::IOHIDManagerCreate(kCFAllocatorDefault, ffi::K_IO_HID_OPTIONS_TYPE_NONE)
            };
            if manager.is_null() {
                return None;
            }

            let keyboard_match = hid_usage_dictionary(
                ffi::K_HID_PAGE_GENERIC_DESKTOP,
                ffi::K_HID_USAGE_GD_KEYBOARD,
            );
            let keypad_match =
                hid_usage_dictionary(ffi::K_HID_PAGE_GENERIC_DESKTOP, ffi::K_HID_USAGE_GD_KEYPAD);
            let matching = CFArray::from_CFTypes(&[keyboard_match, keypad_match]);
            unsafe {
                ffi::IOHIDManagerSetDeviceMatchingMultiple(manager, matching.as_concrete_TypeRef());
                if let Some((on_match, on_remove)) = callbacks {
                    ffi::IOHIDManagerRegisterDeviceMatchingCallback(
                        manager,
                        Some(on_match),
                        context,
                    );
                    ffi::IOHIDManagerRegisterDeviceRemovalCallback(
                        manager,
                        Some(on_remove),
                        context,
                    );
                }
                ffi::IOHIDManagerScheduleWithRunLoop(
                    manager,
                    run_loop.as_concrete_TypeRef(),
                    kCFRunLoopDefaultMode,
                );
            }
            let open_status =
                unsafe { ffi::IOHIDManagerOpen(manager, ffi::K_IO_HID_OPTIONS_TYPE_NONE) };
            Some(Self {
                manager,
                run_loop: run_loop.clone(),
                opened: open_status == ffi::K_IO_RETURN_SUCCESS,
            })
        }

        fn refresh(&mut self) -> DeviceEnumerationState {
            if !self.opened {
                let status =
                    unsafe { ffi::IOHIDManagerOpen(self.manager, ffi::K_IO_HID_OPTIONS_TYPE_NONE) };
                if status != ffi::K_IO_RETURN_SUCCESS {
                    return DeviceEnumerationState::Unavailable { io_return: status };
                }
                self.opened = true;
            }
            let devices_ref = unsafe { ffi::IOHIDManagerCopyDevices(self.manager) };
            if devices_ref.is_null() {
                return DeviceEnumerationState::Enumerated { keyboard_count: 0 };
            }
            let count = unsafe { CFSetGetCount(devices_ref) };
            unsafe {
                ffi::cf_release(devices_ref as CFTypeRef);
            }
            let keyboard_count = usize::try_from(count).unwrap_or(0);
            DeviceEnumerationState::Enumerated { keyboard_count }
        }
    }

    impl Drop for HidDeviceMonitor {
        fn drop(&mut self) {
            unsafe {
                ffi::IOHIDManagerRegisterDeviceMatchingCallback(self.manager, None, null_mut());
                ffi::IOHIDManagerRegisterDeviceRemovalCallback(self.manager, None, null_mut());
                ffi::IOHIDManagerUnscheduleFromRunLoop(
                    self.manager,
                    self.run_loop.as_concrete_TypeRef(),
                    kCFRunLoopDefaultMode,
                );
                if self.opened {
                    let _ = ffi::IOHIDManagerClose(self.manager, ffi::K_IO_HID_OPTIONS_TYPE_NONE);
                }
                ffi::cf_release(self.manager as CFTypeRef);
            }
        }
    }

    fn hid_usage_dictionary(page: i32, usage: i32) -> CFDictionary<CFString, CFNumber> {
        let page_key = CFString::from_static_string("DeviceUsagePage");
        let usage_key = CFString::from_static_string("DeviceUsage");
        CFDictionary::from_CFType_pairs(&[
            (page_key, CFNumber::from(page)),
            (usage_key, CFNumber::from(usage)),
        ])
    }

    enum PendingEvent {
        TapDisabled {
            reason: RecoveryReason,
            release_ok: bool,
        },
        WillSleep {
            notification_id: isize,
            release_ok: bool,
        },
        Wake {
            is_full_wake: bool,
        },
        DeviceRemovalReleaseFailed,
        Fatal {
            reason: FailureReason,
        },
    }

    pub struct MacKeyboardBackend {
        bridge: bool,
        engine: Engine,
        device: DeviceId,
    }

    impl MacKeyboardBackend {
        pub fn new(engine: Engine) -> Self {
            Self {
                engine,
                device: DEVICE_ID,
                bridge: false,
            }
        }

        pub fn caps_lock_via_f18(mut self, enabled: bool) -> Self {
            self.bridge = enabled && self.engine.maps_source(CAPS_LOCK);
            self
        }

        /// Creates the event tap, power notifier, and HID monitor on their owning thread.
        ///
        /// Core Graphics and IOKit objects remain on the thread that created them.
        /// The returned handle exposes lock-free/snapshot health reporting and calls
        /// only thread-safe `CFRunLoopStop`/`CFRunLoopWakeUp` during shutdown.
        pub fn spawn(mut self) -> Result<MacKeyboardThread, MacBackendError> {
            let observer = self.engine.bind_foreground().and_then(|foreground| {
                let result = super::foreground::Observer::start(foreground);
                if result.is_none() {
                    eprintln!("foreground observer requires the main thread, using global rules");
                }
                result.map(|(observer, _)| observer)
            });
            let bridge = self.bridge;
            let stop_requested = Arc::new(AtomicBool::new(false));
            let stop_for_thread = Arc::clone(&stop_requested);
            let health = Arc::new(MacHealthTracker::new(
                BackoffPolicy::DEFAULT,
                Instant::now(),
            ));
            let health_for_thread = Arc::clone(&health);
            let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
            let thread = thread::Builder::new()
                .name("keybridge-macos-keyboard-tap".to_owned())
                .spawn(move || {
                    run_tap_thread(self, stop_for_thread, health_for_thread, ready_sender)
                })
                .map_err(|_| MacBackendError::ThreadFailed)?;
            let run_loop = ready_receiver
                .recv()
                .map_err(|_| MacBackendError::ThreadFailed)??;
            Ok(MacKeyboardThread {
                observer,
                bridge,
                caps_guard: None,
                run_loop,
                stop_requested,
                health,
                thread: Some(thread),
            })
        }
    }

    pub struct MacKeyboardThread {
        observer: Option<super::foreground::Observer>,
        bridge: bool,
        caps_guard: Option<CapsLockGuard>,
        run_loop: CFRunLoop,
        stop_requested: Arc<AtomicBool>,
        health: Arc<MacHealthTracker>,
        thread: Option<JoinHandle<Result<(), MacBackendError>>>,
    }

    impl MacKeyboardThread {
        /// 仅在需要前台通知时用主 RunLoop 等待，返回服务仍需等待的时间。
        pub fn wait_for_workspace(&self, timeout: Duration) -> Duration {
            if let Some(observer) = &self.observer {
                observer.wait(timeout);
                Duration::ZERO
            } else {
                timeout
            }
        }

        /// 服务控制线程调用。禁止在输入回调或 Tap 所在的 RunLoop 上执行 hidutil。
        pub fn sync_caps_lock(&mut self) -> Result<(), String> {
            if !self.bridge {
                return Ok(());
            }
            if self.is_finished() || !matches!(self.health().capture, super::CaptureState::Active) {
                self.caps_guard.take();
            } else if self.caps_guard.is_none() {
                self.caps_guard = Some(CapsLockGuard::install()?);
            }
            Ok(())
        }

        pub fn is_finished(&self) -> bool {
            self.thread.as_ref().is_none_or(JoinHandle::is_finished)
        }

        pub fn health(&self) -> MacBackendHealth {
            self.health.snapshot()
        }

        pub fn emergency_paused(&self) -> bool {
            self.health.emergency_paused.load(Ordering::Acquire)
        }

        pub fn stop(self) -> Result<(), MacBackendError> {
            self.stop_and_read_pause().map(|_| ())
        }

        /// 等待最后一次输入回调结束后读取暂停标记，避免热重载覆盖紧急暂停。
        pub fn stop_and_read_pause(mut self) -> Result<bool, MacBackendError> {
            self.request_stop();
            self.join()?;
            Ok(self.emergency_paused())
        }

        fn request_stop(&mut self) {
            self.caps_guard.take();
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

    struct RuntimeContext {
        bridge: bool,
        engine: RefCell<Engine>,
        output_tracker: RefCell<super::OutputTracker>,
        source: CGEventSource,
        origin: Instant,
        run_loop: CFRunLoop,
        health: Arc<MacHealthTracker>,
        pending_events: RefCell<VecDeque<PendingEvent>>,
        pending_sleep_ack: Cell<Option<isize>>,
        devices_dirty: Cell<bool>,
        timer_ptr: Cell<usize>,
    }

    impl RuntimeContext {
        fn push_event(&self, event: PendingEvent) {
            self.pending_events.borrow_mut().push_back(event);
            self.run_loop.stop();
        }

        fn pop_event(&self) -> Option<PendingEvent> {
            self.pending_events.borrow_mut().pop_front()
        }

        fn has_pending_events(&self) -> bool {
            !self.pending_events.borrow().is_empty()
        }

        fn now_ns(&self) -> u64 {
            self.origin
                .elapsed()
                .as_nanos()
                .try_into()
                .unwrap_or(u64::MAX)
        }
    }

    fn run_tap_thread(
        backend: MacKeyboardBackend,
        stop_requested: Arc<AtomicBool>,
        health: Arc<MacHealthTracker>,
        ready_sender: mpsc::SyncSender<Result<CFRunLoop, MacBackendError>>,
    ) -> Result<(), MacBackendError> {
        let source = CGEventSource::new(CGEventSourceStateID::Private)
            .map_err(|_| MacBackendError::TapUnavailable)?;
        let default_mode = CFString::from_static_string("kCFRunLoopDefaultMode");
        let run_loop = CFRunLoop::get_current();
        let initial_permissions = probe_permissions().unwrap_or_default();
        health.with_lifecycle(|machine| machine.set_permissions(initial_permissions));

        let context = Box::new(RuntimeContext {
            bridge: backend.bridge,
            engine: RefCell::new(backend.engine),
            output_tracker: RefCell::new(super::OutputTracker::default()),
            source,
            origin: health.origin,
            run_loop: run_loop.clone(),
            health: Arc::clone(&health),
            pending_events: RefCell::new(VecDeque::new()),
            pending_sleep_ack: Cell::new(None),
            devices_dirty: Cell::new(false),
            timer_ptr: Cell::new(0),
        });
        let context_ptr = (&*context) as *const RuntimeContext as *mut c_void;

        let raw_timer = if context.engine.borrow().requires_timed_actions() {
            let mut timer_context = core_foundation_sys::runloop::CFRunLoopTimerContext {
                version: 0,
                info: context_ptr,
                retain: None,
                release: None,
                copyDescription: None,
            };
            let timer = CFRunLoopTimer::new(
                CFDate::now().abs_time() + TIMER_IDLE_DELAY_SECONDS,
                TIMER_IDLE_DELAY_SECONDS,
                0,
                0,
                tap_hold_timer_callback,
                &mut timer_context,
            );
            run_loop.add_timer(&timer, default_mode.as_concrete_TypeRef());
            Some(timer)
        } else {
            None
        };
        let timer = TapHoldTimer::new(raw_timer);
        context.timer_ptr.set(timer.as_ptr());

        let power_notifier =
            PowerNotifier::register(&run_loop, power_interest_callback, context_ptr);
        let mut hid_monitor = HidDeviceMonitor::create(
            &run_loop,
            Some((hid_device_matching_callback, hid_device_removal_callback)),
            context_ptr,
        );
        let initial_devices = match hid_monitor.as_mut() {
            Some(monitor) => monitor.refresh(),
            None => DeviceEnumerationState::Unavailable { io_return: -1 },
        };
        health.with_lifecycle(|machine| machine.set_devices(initial_devices));

        // Declared strictly after `context` so `active_tap` drops before `context`.
        let mut active_tap = match create_keyboard_tap(&run_loop, &context, backend.device) {
            Ok(tap) => Some(tap),
            Err(()) => {
                let perms = probe_permissions().unwrap_or_default();
                health.with_lifecycle(|machine| {
                    machine.set_permissions(perms);
                    machine.on_stop();
                });
                let err = if !perms.capture_likely_permitted() {
                    MacBackendError::PermissionDenied(perms)
                } else {
                    MacBackendError::TapUnavailable
                };
                let _ = ready_sender.send(Err(err));
                return Err(err);
            }
        };

        if ready_sender.send(Ok(run_loop.clone())).is_err() {
            let _ = release_engine_outputs(
                &context.engine,
                &context.output_tracker,
                &context.source,
                null_mut(),
                true,
            );
            drop(active_tap);
            health.with_lifecycle(|machine| machine.on_stop());
            return Ok(());
        }

        let mut pending_recovery: Option<(RecoveryReason, Duration)> = None;
        let mut exit_result = Ok(());

        while !stop_requested.load(Ordering::Acquire) {
            if context.devices_dirty.replace(false) {
                let refreshed = match hid_monitor.as_mut() {
                    Some(monitor) => monitor.refresh(),
                    None => DeviceEnumerationState::Unavailable { io_return: -1 },
                };
                health.with_lifecycle(|machine| machine.set_devices(refreshed));
            }

            if let Some(event) = context.pop_event() {
                match event {
                    PendingEvent::TapDisabled { reason, release_ok } => {
                        drop(active_tap.take());
                        timer.set_idle();
                        let verified_release = if release_ok {
                            true
                        } else {
                            release_engine_outputs(
                                &context.engine,
                                &context.output_tracker,
                                &context.source,
                                null_mut(),
                                true,
                            )
                        };
                        let perms = probe_permissions().unwrap_or_default();
                        let now = context.origin.elapsed();
                        let decision = health.with_lifecycle(|machine| {
                            machine.on_tap_disabled(reason, now, verified_release, perms)
                        });
                        match decision {
                            LifecycleDecision::RecreateAfter(delay) => {
                                pending_recovery = Some((reason, delay));
                            }
                            LifecycleDecision::EnterPassthroughPark => {
                                pending_recovery = None;
                            }
                            LifecycleDecision::Exit(result) => {
                                exit_result = result;
                                break;
                            }
                            LifecycleDecision::WaitForEvents => {}
                        }
                    }
                    PendingEvent::WillSleep {
                        notification_id,
                        release_ok,
                    } => {
                        pending_recovery = None;
                        drop(active_tap.take());
                        timer.set_idle();
                        let verified_release = if release_ok {
                            true
                        } else {
                            release_engine_outputs(
                                &context.engine,
                                &context.output_tracker,
                                &context.source,
                                null_mut(),
                                true,
                            )
                        };
                        health.with_lifecycle(|machine| {
                            machine.on_system_will_sleep(verified_release)
                        });
                        if let Some(notifier) = power_notifier.as_ref() {
                            notifier.ack_sleep(notification_id);
                        }
                        if context.pending_sleep_ack.get() == Some(notification_id) {
                            context.pending_sleep_ack.set(None);
                        }
                    }
                    PendingEvent::Wake { is_full_wake } => {
                        let refreshed = match hid_monitor.as_mut() {
                            Some(monitor) => monitor.refresh(),
                            None => DeviceEnumerationState::Unavailable { io_return: -1 },
                        };
                        let perms = probe_permissions().unwrap_or_default();
                        let decision = health.with_lifecycle(|machine| {
                            machine.set_devices(refreshed);
                            machine.on_system_wake(is_full_wake, perms)
                        });
                        match decision {
                            LifecycleDecision::RecreateAfter(delay) => {
                                pending_recovery = Some((RecoveryReason::SystemWake, delay));
                            }
                            LifecycleDecision::EnterPassthroughPark => {
                                pending_recovery = None;
                                drop(active_tap.take());
                                timer.set_idle();
                            }
                            LifecycleDecision::Exit(result) => {
                                exit_result = result;
                                break;
                            }
                            LifecycleDecision::WaitForEvents => {}
                        }
                    }
                    PendingEvent::DeviceRemovalReleaseFailed => {
                        pending_recovery = None;
                        drop(active_tap.take());
                        timer.set_idle();
                    }
                    PendingEvent::Fatal { reason } => {
                        pending_recovery = None;
                        drop(active_tap.take());
                        timer.set_idle();
                        let verified_release = release_engine_outputs(
                            &context.engine,
                            &context.output_tracker,
                            &context.source,
                            null_mut(),
                            true,
                        );
                        let decision = health
                            .with_lifecycle(|machine| machine.on_fatal(reason, verified_release));
                        if let LifecycleDecision::Exit(result) = decision {
                            exit_result = result;
                            break;
                        }
                    }
                }
                continue;
            }

            if let Some((reason, delay)) = pending_recovery.take() {
                if !run_loop_wait_for(delay, &stop_requested, &context) {
                    continue;
                }
                match create_keyboard_tap(&run_loop, &context, backend.device) {
                    Ok(tap) => {
                        active_tap = Some(tap);
                        update_tap_timer(timer.as_ptr(), &context);
                    }
                    Err(()) => {
                        let perms = probe_permissions().unwrap_or_default();
                        let decision = health
                            .with_lifecycle(|machine| machine.on_tap_create_failed(reason, perms));
                        match decision {
                            LifecycleDecision::RecreateAfter(next_delay) => {
                                pending_recovery = Some((reason, next_delay));
                            }
                            LifecycleDecision::EnterPassthroughPark => {
                                pending_recovery = None;
                            }
                            LifecycleDecision::Exit(result) => {
                                exit_result = result;
                                break;
                            }
                            LifecycleDecision::WaitForEvents => {}
                        }
                    }
                }
                continue;
            }

            CFRunLoop::run_current();
        }

        if !release_engine_outputs(
            &context.engine,
            &context.output_tracker,
            &context.source,
            null_mut(),
            true,
        ) {
            exit_result = Err(MacBackendError::ReleaseFailed);
        }
        drop(active_tap);
        if let (Some(token), Some(notifier)) =
            (context.pending_sleep_ack.take(), power_notifier.as_ref())
        {
            notifier.ack_sleep(token);
        }
        health.with_lifecycle(|machine| machine.on_stop());
        drop(hid_monitor);
        drop(power_notifier);
        drop(timer);
        exit_result
    }

    fn run_loop_wait_for(
        delay: Duration,
        stop_requested: &AtomicBool,
        context: &RuntimeContext,
    ) -> bool {
        let deadline = Instant::now() + delay;
        while !stop_requested.load(Ordering::Acquire) {
            if context.has_pending_events() {
                return false;
            }
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return true;
            };
            if remaining.is_zero() {
                return true;
            }
            unsafe {
                CFRunLoop::run_in_mode(kCFRunLoopDefaultMode, remaining, true);
            }
        }
        false
    }

    // SDK IOKit/hidsystem/IOLLEvent.h 的 NX_DEVICE*KEYMASK，按 HID 224..231 排列。
    const SIDE_BITS: [u64; 8] = [1, 2, 0x20, 8, 0x2000, 4, 0x40, 0x10];
    const FLAGS: [CGEventFlags; 4] = [
        CGEventFlags::CGEventFlagControl,
        CGEventFlags::CGEventFlagShift,
        CGEventFlags::CGEventFlagAlternate,
        CGEventFlags::CGEventFlagCommand,
    ];

    fn modifier_transition(key: KeyCode, flags: CGEventFlags) -> Option<PressState> {
        if !matches!(key.0, 0xe0..=0xe7) {
            return None;
        }
        let index = usize::from(key.0 - 0xe0);
        let sides = SIDE_BITS[index] | SIDE_BITS[index ^ 4];
        let down = if flags.bits() & sides != 0 {
            flags.bits() & SIDE_BITS[index] != 0
        } else {
            flags.contains(FLAGS[index % 4])
        };
        Some(if down {
            PressState::Down
        } else {
            PressState::Up
        })
    }

    fn with_modifiers(mut flags: CGEventFlags, keys: ModifierKeys) -> CGEventFlags {
        for (i, flag) in FLAGS.iter().enumerate() {
            let left = keys.contains(KeyCode(224 + i as u16));
            let right = keys.contains(KeyCode(228 + i as u16));
            flags.set(*flag, left || right);
            flags.set(CGEventFlags::from_bits_retain(SIDE_BITS[i]), left);
            flags.set(CGEventFlags::from_bits_retain(SIDE_BITS[i + 4]), right);
        }
        flags
    }

    fn held_modifiers() -> ModifierKeys {
        let mut keys = ModifierKeys::default();
        for key in (224..=231).map(KeyCode) {
            if let Some(code) = hid_to_mac_keycode(key) {
                // 只在启动或恢复捕获时查询硬件状态，避免把已按住的修饰键当成新输入。
                if unsafe {
                    ffi::CGEventSourceKeyState(CGEventSourceStateID::HIDSystemState as i32, code)
                } {
                    keys = keys.with(key, PressState::Down);
                }
            }
        }
        keys
    }

    fn create_keyboard_tap<'a>(
        run_loop: &CFRunLoop,
        context: &'a RuntimeContext,
        device: DeviceId,
    ) -> Result<ActiveTap<'a>, ()> {
        let track = context.engine.borrow().requires_modifiers();
        if track {
            let physical = held_modifiers();
            context.engine.borrow_mut().seed_modifiers(device, physical);
            context.output_tracker.borrow_mut().seed(physical);
        }
        ActiveTap::create(
            run_loop,
            Arc::clone(&context.health),
            track,
            move |proxy, event_type, event| {
                if matches!(
                    event_type,
                    CGEventType::TapDisabledByTimeout | CGEventType::TapDisabledByUserInput
                ) {
                    let reason = if matches!(event_type, CGEventType::TapDisabledByTimeout) {
                        RecoveryReason::TapDisabledByTimeout
                    } else {
                        RecoveryReason::TapDisabledByUserInput
                    };
                    let release_ok = release_engine_outputs(
                        &context.engine,
                        &context.output_tracker,
                        &context.source,
                        proxy,
                        true,
                    );
                    context.push_event(PendingEvent::TapDisabled { reason, release_ok });
                    return CallbackResult::Keep;
                }

                if event.get_integer_value_field(EventField::EVENT_SOURCE_USER_DATA)
                    == INJECTED_EVENT_TAG
                {
                    return CallbackResult::Keep;
                }

                let keycode = u16::try_from(
                    event.get_integer_value_field(EventField::KEYBOARD_EVENT_KEYCODE),
                )
                .ok()
                .and_then(|raw| input_key(raw, context.bridge));
                let transition = match event_type {
                    CGEventType::KeyDown => keycode.map(|key| (key, PressState::Down)),
                    CGEventType::KeyUp => {
                        let Some(key) = keycode else {
                            return CallbackResult::Keep;
                        };
                        Some((key, PressState::Up))
                    }
                    CGEventType::FlagsChanged => keycode.and_then(|key| {
                        modifier_transition(key, event.get_flags()).map(|state| (key, state))
                    }),
                    _ => return CallbackResult::Keep,
                };
                let timestamp_ns = context.now_ns();
                let Ok(mut engine_state) = context.engine.try_borrow_mut() else {
                    context.push_event(PendingEvent::Fatal {
                        reason: FailureReason::EngineError,
                    });
                    return CallbackResult::Keep;
                };
                let escape_flags = CGEventFlags::CGEventFlagControl
                    | CGEventFlags::CGEventFlagAlternate
                    | CGEventFlags::CGEventFlagShift;
                // 订阅了 FlagsChanged 时由引擎优先处理实体逃生键并重放被映射的修饰键。
                let processed = if !track
                    && transition == Some((KeyCode(0x29), PressState::Down))
                    && !engine_state.is_paused()
                    && event.get_flags().contains(escape_flags)
                {
                    Ok(keybridge_engine::ProcessResult {
                        action: None,
                        original: OriginalDisposition::Forward,
                        outputs: engine_state.pause().outputs,
                    })
                } else if let Some((key, state)) = transition {
                    engine_state.process(InputEvent {
                        device,
                        input: InputCode::Key(key),
                        state,
                        timestamp_ns,
                    })
                } else {
                    engine_state.interrupt_pattern(device)
                };
                let result = match processed {
                    Ok(result) => result,
                    Err(_) => {
                        drop(engine_state);
                        let _ = release_engine_outputs(
                            &context.engine,
                            &context.output_tracker,
                            &context.source,
                            proxy,
                            true,
                        );
                        context.push_event(PendingEvent::Fatal {
                            reason: FailureReason::EngineError,
                        });
                        return CallbackResult::Keep;
                    }
                };

                let disposition = result.original;
                let emergency_paused = engine_state.is_paused();
                let Ok(mut output_tracker) = context.output_tracker.try_borrow_mut() else {
                    context.push_event(PendingEvent::Fatal {
                        reason: FailureReason::OutputInjectionFailed,
                    });
                    return callback_result(disposition);
                };
                let output_ok = emit_engine_outputs(
                    &mut engine_state,
                    &mut output_tracker,
                    result.outputs,
                    |output, keys| {
                        // 源键的 Fn、数字小键盘等标志不属于目标键。
                        let mut flags = event.get_flags();
                        flags.remove(
                            CGEventFlags::CGEventFlagSecondaryFn
                                | CGEventFlags::CGEventFlagNumericPad
                                | CGEventFlags::CGEventFlagHelp,
                        );
                        if track {
                            flags = with_modifiers(flags, keys);
                        }
                        post_key_event(&context.source, proxy, output, flags, false)
                    },
                );
                if let Some((keycode, state)) = transition {
                    output_tracker.observe_input(
                        keycode,
                        state,
                        disposition,
                        engine_state.physical_modifiers(),
                    );
                }
                if transition.is_some()
                    && track
                    && output_ok
                    && disposition == OriginalDisposition::Forward
                    && !emergency_paused
                    && engine_state.observed_modifiers(device) != output_tracker.modifiers()
                {
                    let flags = event.get_flags();
                    let adjusted = with_modifiers(flags, output_tracker.modifiers());
                    if adjusted != flags {
                        event.set_flags(adjusted);
                    }
                }
                drop(output_tracker);
                if !output_ok {
                    context.push_event(PendingEvent::Fatal {
                        reason: FailureReason::OutputInjectionFailed,
                    });
                    return callback_result(disposition);
                }
                if let Some(action) = result.action {
                    engine_state.dispatch_action(action);
                }
                drop(engine_state);

                context
                    .health
                    .record_valid_event(timestamp_ns, emergency_paused);
                update_tap_timer(context.timer_ptr.get(), context);

                callback_result(disposition)
            },
        )
    }

    extern "C" fn power_interest_callback(
        refcon: *mut c_void,
        service: u32,
        message_type: u32,
        message_argument: *mut c_void,
    ) {
        if refcon.is_null() {
            return;
        }
        // SAFETY: `refcon` points to the live Box<RuntimeContext> for the entire
        // lifetime of the registered PowerNotifier on this run-loop thread.
        let context = unsafe { &*(refcon as *const RuntimeContext) };
        match message_type {
            ffi::K_IO_MESSAGE_CAN_SYSTEM_SLEEP => unsafe {
                let _ = ffi::IOAllowPowerChange(service, message_argument as isize);
            },
            ffi::K_IO_MESSAGE_SYSTEM_WILL_SLEEP => {
                let notification_id = message_argument as isize;
                context.pending_sleep_ack.set(Some(notification_id));
                let release_ok = release_engine_outputs(
                    &context.engine,
                    &context.output_tracker,
                    &context.source,
                    null_mut(),
                    true,
                );
                // release_all 不会恢复已暂停的引擎，健康状态也必须保留紧急暂停。
                context.push_event(PendingEvent::WillSleep {
                    notification_id,
                    release_ok,
                });
            }
            ffi::K_IO_MESSAGE_SYSTEM_WILL_POWER_ON => {
                context
                    .health
                    .with_lifecycle(|machine| machine.on_system_will_power_on());
            }
            ffi::K_IO_MESSAGE_SYSTEM_HAS_POWERED_ON => {
                context.push_event(PendingEvent::Wake { is_full_wake: true });
            }
            ffi::K_IO_MESSAGE_SYSTEM_WILL_NOT_SLEEP => {
                context.push_event(PendingEvent::Wake {
                    is_full_wake: false,
                });
            }
            _ => {}
        }
    }

    extern "C" fn hid_device_matching_callback(
        context_ptr: *mut c_void,
        _result: i32,
        _sender: *mut c_void,
        _device: ffi::IOHIDDeviceRef,
    ) {
        if context_ptr.is_null() {
            return;
        }
        // SAFETY: `context_ptr` points to the live Box<RuntimeContext> while callbacks are registered.
        let context = unsafe { &*(context_ptr as *const RuntimeContext) };
        context.devices_dirty.set(true);
        context.run_loop.stop();
    }

    extern "C" fn hid_device_removal_callback(
        context_ptr: *mut c_void,
        _result: i32,
        _sender: *mut c_void,
        _device: ffi::IOHIDDeviceRef,
    ) {
        if context_ptr.is_null() {
            return;
        }
        // SAFETY: `context_ptr` points to the live Box<RuntimeContext> while callbacks are registered.
        let context = unsafe { &*(context_ptr as *const RuntimeContext) };
        let physical = context
            .engine
            .borrow()
            .requires_modifiers()
            .then(held_modifiers);
        if let Some(keys) = physical {
            context.output_tracker.borrow_mut().set_physical(keys);
        }
        let release_ok = release_engine_outputs(
            &context.engine,
            &context.output_tracker,
            &context.source,
            null_mut(),
            true,
        );
        if let Some(keys) = physical {
            context.engine.borrow_mut().seed_modifiers(DEVICE_ID, keys);
        }
        let decision = context
            .health
            .with_lifecycle(|machine| machine.on_device_removed(release_ok));
        context.devices_dirty.set(true);
        if matches!(decision, LifecycleDecision::EnterPassthroughPark) {
            context.push_event(PendingEvent::DeviceRemovalReleaseFailed);
        } else {
            context.run_loop.stop();
        }
    }

    fn update_tap_timer(timer_ptr: usize, context: &RuntimeContext) {
        if timer_ptr == 0 {
            return;
        }
        let now_ns = context.now_ns();
        let delta_seconds = context
            .engine
            .borrow()
            .next_deadline_ns()
            .map(|deadline| deadline.saturating_sub(now_ns) as f64 / 1_000_000_000.0)
            .unwrap_or(TIMER_IDLE_DELAY_SECONDS);
        let fire_date = CFDate::now().abs_time() + delta_seconds;
        // SAFETY: `timer_ptr` references the live TapHoldTimer owned by run_tap_thread.
        // It is only updated on that timer's run-loop thread and invalidated on Drop.
        unsafe {
            CFRunLoopTimerSetNextFireDate(
                timer_ptr as core_foundation_sys::runloop::CFRunLoopTimerRef,
                fire_date,
            );
        }
    }

    extern "C" fn tap_hold_timer_callback(
        timer: core_foundation_sys::runloop::CFRunLoopTimerRef,
        info: *mut c_void,
    ) {
        if info.is_null() {
            return;
        }
        // SAFETY: the Box<RuntimeContext> lives until the timer is invalidated and dropped.
        let context = unsafe { &*(info as *const RuntimeContext) };
        let now_ns = context.now_ns();
        let Ok(mut engine) = context.engine.try_borrow_mut() else {
            context.push_event(PendingEvent::Fatal {
                reason: FailureReason::EngineError,
            });
            return;
        };
        let result = match engine.tick(now_ns) {
            Ok(result) => result,
            Err(_) => {
                drop(engine);
                let _ = release_engine_outputs(
                    &context.engine,
                    &context.output_tracker,
                    &context.source,
                    null_mut(),
                    true,
                );
                context.push_event(PendingEvent::Fatal {
                    reason: FailureReason::EngineError,
                });
                return;
            }
        };
        let Ok(mut output_tracker) = context.output_tracker.try_borrow_mut() else {
            context.push_event(PendingEvent::Fatal {
                reason: FailureReason::OutputInjectionFailed,
            });
            return;
        };
        let output_ok = emit_engine_outputs(
            &mut engine,
            &mut output_tracker,
            result.outputs,
            |output, keys| {
                post_key_event(
                    &context.source,
                    null_mut(),
                    output,
                    with_modifiers(CGEventFlags::empty(), keys),
                    true,
                )
            },
        );
        drop(output_tracker);
        if !output_ok {
            context.push_event(PendingEvent::Fatal {
                reason: FailureReason::OutputInjectionFailed,
            });
            return;
        }
        drop(engine);
        update_tap_timer(timer as usize, context);
    }

    fn wake_and_stop(run_loop: &CFRunLoop) {
        // Core Foundation documents CFRunLoopStop and CFRunLoopWakeUp as thread-safe.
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
    ) -> bool {
        let Ok(mut tracker) = output_tracker.try_borrow_mut() else {
            return false;
        };
        let Ok(mut engine) = engine.try_borrow_mut() else {
            return false;
        };
        engine.release_all();
        tracker.release_all(|output, keys| {
            post_key_event(
                source,
                proxy,
                output,
                with_modifiers(CGEventFlags::empty(), keys),
                use_session_post,
            )
        })
    }

    fn emit_engine_outputs(
        engine: &mut Engine,
        tracker: &mut super::OutputTracker,
        outputs: Vec<OutputKeyEvent>,
        mut post: impl FnMut(OutputKeyEvent, ModifierKeys) -> bool,
    ) -> bool {
        if tracker.emit(outputs, &mut post) {
            return true;
        }
        engine.release_all();
        let _ = tracker.release_all(post);
        false
    }

    fn callback_result(disposition: OriginalDisposition) -> CallbackResult {
        match disposition {
            OriginalDisposition::Forward => CallbackResult::Keep,
            OriginalDisposition::Suppress => CallbackResult::Drop,
        }
    }

    fn text_pair(source: &CGEventSource, ch: char) -> Result<[CGEvent; 2], ()> {
        let mut buffer = [0; 2];
        let units = ch.encode_utf16(&mut buffer);
        let create = |down| {
            let event = CGEvent::new_keyboard_event(source.clone(), 0, down)?;
            event.set_flags(CGEventFlags::empty());
            event.set_string_from_utf16_unchecked(units);
            event.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, INJECTED_EVENT_TAG);
            Ok::<_, ()>(event)
        };
        Ok([create(true)?, create(false)?])
    }

    /// 仅供动作线程调用。先构造完整按下/松开对，取消时不拆分代理对或按键对。
    /// CGEventPost 无接收回执，返回 true 仅表示已提交。
    pub fn post_text(text: &str, current: impl Fn() -> bool) -> bool {
        let Ok(source) = CGEventSource::new(CGEventSourceStateID::Private) else {
            return false;
        };
        for ch in text.chars() {
            let Ok(pair) = text_pair(&source, ch) else {
                return false;
            };
            if !current() {
                return false;
            }
            for event in pair {
                event.post(CGEventTapLocation::Session);
            }
        }
        true
    }

    fn post_key_event(
        source: &CGEventSource,
        proxy: core_graphics::event::CGEventTapProxy,
        OutputKeyEvent { key, state }: OutputKeyEvent,
        flags: CGEventFlags,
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
        if matches!(key.0, 0xe0..=0xe7) {
            event.set_type(CGEventType::FlagsChanged);
        }
        event.set_flags(flags);
        event.set_integer_value_field(EventField::EVENT_SOURCE_USER_DATA, INJECTED_EVENT_TAG);
        if use_session_post {
            event.post(CGEventTapLocation::Session);
        } else {
            event.post_from_tap(proxy);
        }
        true
    }

    #[cfg(test)]
    mod macos_tests {
        use super::*;

        #[test]
        fn unicode_events_are_paired_marked_and_cancellable_before_post() {
            let source = CGEventSource::new(CGEventSourceStateID::Private).unwrap();
            for ch in ['汉', '🌲'] {
                let [down, up] = text_pair(&source, ch).unwrap();
                assert!(matches!(down.get_type(), CGEventType::KeyDown));
                assert!(matches!(up.get_type(), CGEventType::KeyUp));
                for event in [down, up] {
                    assert_eq!(
                        event.get_integer_value_field(EventField::EVENT_SOURCE_USER_DATA),
                        INJECTED_EVENT_TAG
                    );
                    assert_eq!(event.get_flags(), CGEventFlags::empty());
                }
            }
            assert!(!post_text("取消", || false));
        }

        #[test]
        fn flags_distinguish_sides_and_preserve_unrelated_bits() {
            let base = CGEventFlags::CGEventFlagAlphaShift | CGEventFlags::CGEventFlagSecondaryFn;
            for (i, &flag) in FLAGS.iter().enumerate() {
                let left = KeyCode(224 + i as u16);
                let right = KeyCode(228 + i as u16);
                let keys = ModifierKeys::from_key(right);
                let flags = with_modifiers(base, keys);
                assert!(flags.contains(base | flag));
                assert_eq!(modifier_transition(right, flags), Some(PressState::Down));
                assert_eq!(modifier_transition(left, flags), Some(PressState::Up));
                assert_eq!(modifier_transition(left, flag), Some(PressState::Down));
                assert_eq!(with_modifiers(flags, ModifierKeys::default()), base);
            }
            assert_eq!(modifier_transition(CAPS_LOCK, base), None);
        }

        #[test]
        fn shortcut_flags_follow_each_successful_transition() {
            let mut tracker = super::super::OutputTracker::default();
            let mut flags = Vec::new();
            let events = [
                (225, true),
                (227, true),
                (5, true),
                (5, false),
                (227, false),
                (225, false),
            ];
            assert!(tracker.emit(
                events.map(|(code, down)| OutputKeyEvent {
                    key: KeyCode(code),
                    state: if down {
                        PressState::Down
                    } else {
                        PressState::Up
                    }
                }),
                |_, keys| {
                    flags.push(with_modifiers(CGEventFlags::empty(), keys));
                    true
                }
            ));
            let shift = CGEventFlags::CGEventFlagShift;
            let command = CGEventFlags::CGEventFlagCommand;
            assert!(flags[0].contains(shift));
            assert!(!flags[0].contains(command));
            assert!(flags[1..4].iter().all(|f| f.contains(shift | command)));
            assert_eq!(flags[4], flags[0]);
            assert!(flags[5].is_empty());
        }

        #[test]
        fn bridge_reserves_f18_only_when_requested() {
            assert_eq!(input_key(F18, false), None);
            assert_eq!(input_key(F18, true), Some(CAPS_LOCK));
            assert_eq!(input_key(0x0b, true), Some(KeyCode(5)));
            let backend = MacKeyboardBackend::new(Engine::new([]).unwrap()).caps_lock_via_f18(true);
            assert!(!backend.bridge);
        }

        #[test]
        fn probe_permissions_succeeds_without_prompting() {
            let status = probe_permissions().expect("permission probe should succeed on macOS");
            let _ = status.capture_likely_permitted();
        }

        #[test]
        fn power_notifier_registers_and_deregisters_cleanly() {
            let run_loop = CFRunLoop::get_current();
            let notifier =
                PowerNotifier::register(&run_loop, diagnostic_power_callback, null_mut());
            assert!(
                notifier.is_some(),
                "IORegisterForSystemPower should succeed in a user session"
            );
            drop(notifier);
        }

        #[test]
        fn hid_device_monitor_initializes_and_closes_cleanly() {
            let run_loop = CFRunLoop::get_current();
            let mut monitor = HidDeviceMonitor::create(&run_loop, None, null_mut());
            assert!(
                monitor.is_some(),
                "IOHIDManagerCreate should succeed on macOS"
            );
            let _ = monitor.as_mut().unwrap().refresh();
            drop(monitor);
        }

        #[test]
        fn diagnose_macos_environment_reports_balanced_tap_cleanup() {
            let diag = diagnose_macos_environment().expect("diagnostics should run on macOS");
            assert!(diag.power_notifier_ok);
            assert!(diag.tap_teardown_balanced);
            assert!(!diag.note.is_empty());
        }
    }
}

#[cfg(target_os = "macos")]
pub use platform::{
    MacKeyboardBackend, MacKeyboardThread, diagnose_macos_environment, post_text, probe_permissions,
};

#[cfg(not(target_os = "macos"))]
pub fn probe_permissions() -> Result<MacPermissionStatus, MacBackendError> {
    Err(MacBackendError::UnsupportedPlatform)
}

#[cfg(not(target_os = "macos"))]
pub fn diagnose_macos_environment() -> Result<MacDiagnostics, MacBackendError> {
    Err(MacBackendError::UnsupportedPlatform)
}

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
        let emitted = tracker.emit(tap, |event, _| event.state == PressState::Down);
        assert!(!emitted);
        let mut releases = Vec::new();
        assert!(tracker.release_all(|event, _| {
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
