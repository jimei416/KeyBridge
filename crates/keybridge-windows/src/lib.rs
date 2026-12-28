//! Windows keyboard backend using a low-level user-mode hook and SendInput.
//!
//! The hook callback performs the Keep/Drop decision synchronously. The first
//! implementation intentionally handles the keyboard path only. Mouse Raw
//! Input and mouse hook support will be added after the keyboard lifecycle is
//! validated on real Windows hardware.

#![deny(unsafe_code)]

#[cfg(target_os = "windows")]
mod foreground;
#[cfg(target_os = "windows")]
pub use foreground::diagnose_foreground;

/// 在注册退出处理器后调用，清除当前进程从启动器继承的 Ctrl+C 忽略状态。
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
pub fn enable_ctrl_c() -> std::io::Result<()> {
    use windows_sys::Win32::System::Console::SetConsoleCtrlHandler;

    // 空处理器配合 FALSE 只恢复 Ctrl+C 分发，不会移除已注册的处理器。
    if unsafe { SetConsoleCtrlHandler(None, 0) } == 0 {
        return Err(std::io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(not(target_os = "windows"))]
use keybridge_engine::Engine;
#[cfg(any(target_os = "windows", test))]
use keybridge_engine::OutputTracker;
use keybridge_model::KeyCode;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowsBackendError {
    UnsupportedPlatform,
    HookUnavailable,
    ReleaseFailed,
    MessageLoopFailed,
}

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
mod platform {
    use std::{
        cell::RefCell,
        mem::size_of,
        ptr::null_mut,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
            mpsc,
        },
        thread::{self, JoinHandle},
        time::Instant,
    };

    use keybridge_engine::{Engine, ModifierKeys, OriginalDisposition};
    use keybridge_model::{DeviceId, InputCode, InputEvent, KeyCode, OutputKeyEvent, PressState};
    use windows_sys::Win32::{
        Foundation::{LPARAM, LRESULT, WPARAM},
        UI::{
            Input::KeyboardAndMouse::{
                GetAsyncKeyState, INPUT, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
                KEYEVENTF_KEYUP, KEYEVENTF_SCANCODE, KEYEVENTF_UNICODE, SendInput, VK_LCONTROL,
                VK_LMENU, VK_LSHIFT, VK_LWIN, VK_RCONTROL, VK_RMENU, VK_RSHIFT, VK_RWIN,
            },
            WindowsAndMessaging::{
                CallNextHookEx, DispatchMessageW, GetMessageW, KBDLLHOOKSTRUCT, KillTimer,
                LLKHF_EXTENDED, LLKHF_INJECTED, MSG, PM_NOREMOVE, PeekMessageW, PostQuitMessage,
                PostThreadMessageW, SetTimer, SetWindowsHookExW, TranslateMessage,
                UnhookWindowsHookEx, WH_KEYBOARD_LL, WM_KEYDOWN, WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN,
                WM_SYSKEYUP, WM_TIMER,
            },
        },
    };

    use super::WindowsBackendError;

    const DEVICE_ID: DeviceId = DeviceId(0);
    const INJECTED_EVENT_TAG: usize = 0x4B_4252_4944_4745;
    struct HookState {
        paused: Arc<AtomicBool>,
        engine: Engine,
        device: DeviceId,
        origin: Instant,
        timer_id: Option<usize>,
        output_tracker: super::OutputTracker,
    }

    thread_local! {
        static HOOK_STATE: RefCell<Option<HookState>> = const { RefCell::new(None) };
    }

    /// A keyboard backend that owns one Windows LL hook on its run-loop thread.
    pub struct WindowsKeyboardBackend {
        engine: Engine,
        device: DeviceId,
    }

    impl WindowsKeyboardBackend {
        pub fn new(engine: Engine) -> Self {
            Self {
                engine,
                device: DEVICE_ID,
            }
        }

        /// Starts an owned hook thread and waits until its message queue is ready.
        ///
        /// Shutdown posts WM_QUIT to the hook thread, which wakes GetMessageW.
        /// This avoids polling an atomic stop flag while the backend is idle.
        pub fn spawn(self) -> Result<WindowsKeyboardThread, WindowsBackendError> {
            let paused = Arc::new(AtomicBool::new(false));
            let flag = Arc::clone(&paused);
            let (ready_sender, ready_receiver) = mpsc::sync_channel(1);
            let thread = thread::Builder::new()
                .name("keybridge-win-keyboard-hook".to_owned())
                .spawn(move || run_hook_thread(self, ready_sender, flag))
                .map_err(|_| WindowsBackendError::MessageLoopFailed)?;
            let thread_id = ready_receiver
                .recv()
                .map_err(|_| WindowsBackendError::MessageLoopFailed)??;
            Ok(WindowsKeyboardThread {
                paused,
                thread_id,
                thread: Some(thread),
            })
        }
    }

    pub struct WindowsKeyboardThread {
        paused: Arc<AtomicBool>,
        thread_id: u32,
        thread: Option<JoinHandle<Result<(), WindowsBackendError>>>,
    }

    impl WindowsKeyboardThread {
        /// 仅表示引擎触发了紧急暂停。线程存活无法验证 Hook 是否仍在接收事件。
        pub fn emergency_paused(&self) -> bool {
            self.paused.load(Ordering::Acquire)
        }

        pub fn is_finished(&self) -> bool {
            self.thread.as_ref().is_none_or(JoinHandle::is_finished)
        }

        pub fn stop(self) -> Result<(), WindowsBackendError> {
            self.stop_and_read_pause().map(|_| ())
        }

        /// 等待最后一次输入回调结束后读取暂停标记，避免热重载覆盖紧急暂停。
        pub fn stop_and_read_pause(mut self) -> Result<bool, WindowsBackendError> {
            if !self.is_finished() {
                let posted = unsafe { PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0) };
                if posted == 0 && !self.is_finished() {
                    return Err(WindowsBackendError::MessageLoopFailed);
                }
            }
            self.join()?;
            Ok(self.emergency_paused())
        }

        fn join(&mut self) -> Result<(), WindowsBackendError> {
            let Some(thread) = self.thread.take() else {
                return Ok(());
            };
            thread
                .join()
                .map_err(|_| WindowsBackendError::MessageLoopFailed)?
        }
    }

    impl Drop for WindowsKeyboardThread {
        fn drop(&mut self) {
            if self.thread.is_some() {
                unsafe {
                    PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
                }
                let _ = self.join();
            }
        }
    }

    fn run_hook_thread(
        mut backend: WindowsKeyboardBackend,
        ready_sender: mpsc::SyncSender<Result<u32, WindowsBackendError>>,
        paused: Arc<AtomicBool>,
    ) -> Result<(), WindowsBackendError> {
        // 独立线程处理窗口切换和进程查询，键盘 Hook 仅读原子快照。
        let _observer = backend.engine.bind_foreground().and_then(|publisher| {
            let observer = super::foreground::Observer::start(publisher);
            if observer.is_none() {
                eprintln!("foreground observer unavailable, using global rules");
            }
            observer
        });
        // 只在安装 Hook 前读取一次。回调中仅依据按下与松开事件维护状态。
        let mut output_tracker = super::OutputTracker::default();
        let mut keys = ModifierKeys::default();
        let virtual_keys = [
            VK_LCONTROL,
            VK_LSHIFT,
            VK_LMENU,
            VK_LWIN,
            VK_RCONTROL,
            VK_RSHIFT,
            VK_RMENU,
            VK_RWIN,
        ];
        for (hid, vk) in (224..=231).zip(virtual_keys) {
            if unsafe { GetAsyncKeyState(i32::from(vk)) } < 0 {
                keys = keys.with(KeyCode(hid), PressState::Down);
            }
        }
        backend.engine.seed_modifiers(backend.device, keys);
        output_tracker.seed(keys);
        HOOK_STATE.with(|state| {
            *state.borrow_mut() = Some(HookState {
                paused,
                engine: backend.engine,
                device: backend.device,
                origin: Instant::now(),
                timer_id: None,
                output_tracker,
            });
        });

        let hook = unsafe { SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook), null_mut(), 0) };
        if hook.is_null() {
            HOOK_STATE.with(|state| *state.borrow_mut() = None);
            let _ = ready_sender.send(Err(WindowsBackendError::HookUnavailable));
            return Err(WindowsBackendError::HookUnavailable);
        }

        let mut message = MSG::default();
        unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE) };
        let thread_id = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
        if ready_sender.send(Ok(thread_id)).is_err() {
            unsafe { UnhookWindowsHookEx(hook) };
            HOOK_STATE.with(|state| *state.borrow_mut() = None);
            return Ok(());
        }

        let loop_result = loop {
            let result = unsafe { GetMessageW(&mut message, null_mut(), 0, 0) };
            if result == -1 {
                break Err(WindowsBackendError::MessageLoopFailed);
            }
            if result == 0 {
                break Ok(());
            }
            let timer_matches = HOOK_STATE.with(|cell| {
                cell.borrow().as_ref().and_then(|state| state.timer_id) == Some(message.wParam)
            });
            if message.message == WM_TIMER && timer_matches {
                HOOK_STATE.with(|cell| {
                    let mut state_ref = cell.borrow_mut();
                    let Some(hook_state) = state_ref.as_mut() else {
                        return;
                    };
                    stop_timer(hook_state);
                    let now_ns = hook_state
                        .origin
                        .elapsed()
                        .as_nanos()
                        .try_into()
                        .unwrap_or(u64::MAX);
                    match hook_state.engine.tick(now_ns) {
                        Ok(result) => {
                            if !send_outputs(
                                &mut hook_state.engine,
                                &mut hook_state.output_tracker,
                                result.outputs,
                            ) {
                                unsafe { PostQuitMessage(0) };
                                return;
                            }
                            if !update_tap_hold_timer(hook_state) {
                                release_engine_outputs(
                                    &mut hook_state.engine,
                                    &mut hook_state.output_tracker,
                                );
                                stop_timer(hook_state);
                                unsafe { PostQuitMessage(0) };
                            }
                        }
                        Err(_) => {
                            release_engine_outputs(
                                &mut hook_state.engine,
                                &mut hook_state.output_tracker,
                            );
                            stop_timer(hook_state);
                            unsafe { PostQuitMessage(0) };
                        }
                    }
                });
                continue;
            }
            unsafe {
                TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        };

        HOOK_STATE.with(|cell| {
            if let Some(state) = cell.borrow_mut().as_mut() {
                stop_timer(state);
            }
        });
        unsafe { UnhookWindowsHookEx(hook) };
        let state = HOOK_STATE.with(|state| state.borrow_mut().take());
        if let Some(mut state) = state {
            if !release_engine_outputs(&mut state.engine, &mut state.output_tracker) {
                return Err(WindowsBackendError::ReleaseFailed);
            }
        }
        loop_result
    }

    unsafe extern "system" fn keyboard_hook(code: i32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
        if code < 0 || lparam == 0 {
            return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
        }

        let data = unsafe { &*(lparam as *const KBDLLHOOKSTRUCT) };
        if data.flags & LLKHF_INJECTED != 0 || data.dwExtraInfo == INJECTED_EVENT_TAG {
            return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
        }

        let state = match wparam as u32 {
            WM_KEYDOWN | WM_SYSKEYDOWN => PressState::Down,
            WM_KEYUP | WM_SYSKEYUP => PressState::Up,
            _ => return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) },
        };
        let key = super::scan_code_to_hid(data.scanCode as u16, data.flags & LLKHF_EXTENDED != 0);
        if key.is_none() && state == PressState::Up {
            return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
        }

        HOOK_STATE.with(|cell| {
            let mut state_ref = cell.borrow_mut();
            let Some(hook_state) = state_ref.as_mut() else {
                return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
            };
            let processed = if let Some(key) = key {
                hook_state.engine.process(InputEvent {
                    device: hook_state.device,
                    input: InputCode::Key(key),
                    state,
                    timestamp_ns: hook_state
                        .origin
                        .elapsed()
                        .as_nanos()
                        .try_into()
                        .unwrap_or(u64::MAX),
                })
            } else {
                hook_state.engine.interrupt_pattern(hook_state.device)
            };
            let result = match processed {
                Ok(result) => result,
                Err(_) => {
                    release_engine_outputs(&mut hook_state.engine, &mut hook_state.output_tracker);
                    stop_timer(hook_state);
                    unsafe { PostQuitMessage(0) };
                    return unsafe { CallNextHookEx(null_mut(), code, wparam, lparam) };
                }
            };
            if hook_state.engine.is_paused() {
                hook_state.paused.store(true, Ordering::Release);
            }
            let disposition = result.original;

            if !send_outputs(
                &mut hook_state.engine,
                &mut hook_state.output_tracker,
                result.outputs,
            ) {
                stop_timer(hook_state);
                unsafe { PostQuitMessage(0) };
                return callback_result(disposition, code, wparam, lparam);
            }

            if let Some(key) = key {
                hook_state.output_tracker.observe_input(
                    key,
                    state,
                    disposition,
                    hook_state.engine.physical_modifiers(),
                );
            }
            if !update_tap_hold_timer(hook_state) {
                release_engine_outputs(&mut hook_state.engine, &mut hook_state.output_tracker);
                stop_timer(hook_state);
                unsafe { PostQuitMessage(0) };
                return callback_result(disposition, code, wparam, lparam);
            }
            if let Some(action) = result.action {
                hook_state.engine.dispatch_action(action);
            }
            callback_result(disposition, code, wparam, lparam)
        })
    }

    fn callback_result(
        disposition: OriginalDisposition,
        code: i32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        match disposition {
            OriginalDisposition::Forward => unsafe {
                CallNextHookEx(null_mut(), code, wparam, lparam)
            },
            OriginalDisposition::Suppress => 1,
        }
    }

    fn update_tap_hold_timer(state: &mut HookState) -> bool {
        let Some(deadline_ns) = state.engine.next_deadline_ns() else {
            stop_timer(state);
            return true;
        };
        stop_timer(state);
        let elapsed_ns = state
            .origin
            .elapsed()
            .as_nanos()
            .try_into()
            .unwrap_or(u64::MAX);
        let remaining_ns = deadline_ns.saturating_sub(elapsed_ns);
        let delay_ms = super::timer_delay_ms(remaining_ns);
        // With a null window, SetTimer returns the actual identifier. The
        // requested ID is ignored when it does not already name a timer on
        // this thread, so always retain the returned ID for WM_TIMER cleanup.
        let timer_id = unsafe { SetTimer(null_mut(), 0, delay_ms, None) };
        if timer_id == 0 {
            return false;
        }
        state.timer_id = Some(timer_id);
        true
    }

    fn stop_timer(state: &mut HookState) {
        if let Some(timer_id) = state.timer_id.take() {
            unsafe { KillTimer(null_mut(), timer_id) };
        }
    }

    fn send_outputs(
        engine: &mut Engine,
        tracker: &mut super::OutputTracker,
        outputs: Vec<OutputKeyEvent>,
    ) -> bool {
        // 通常一次发送整个组合，避免多次 SendInput 之间混入其他输入。
        // 同一批到期的 Tap-Hold 可能较多，因此固定栈缓冲区分批处理。
        for batch in outputs.chunks(16) {
            let mut inputs = [INPUT::default(); 16];
            for (slot, &event) in inputs.iter_mut().zip(batch) {
                let Some(input) = keyboard_input(event) else {
                    release_engine_outputs(engine, tracker);
                    return false;
                };
                *slot = input;
            }
            let sent = unsafe {
                SendInput(
                    batch.len() as u32,
                    inputs.as_ptr(),
                    size_of::<INPUT>() as i32,
                )
            } as usize;
            for &event in batch.iter().take(sent) {
                tracker.record_sent(event);
            }
            if sent != batch.len() {
                release_engine_outputs(engine, tracker);
                return false;
            }
        }
        true
    }

    fn release_engine_outputs(engine: &mut Engine, tracker: &mut super::OutputTracker) -> bool {
        engine.release_all();
        tracker.release_all(|event, _| {
            let Some(input) = keyboard_input(event) else {
                return false;
            };
            unsafe { SendInput(1, &input, size_of::<INPUT>() as i32) == 1 }
        })
    }

    fn unicode_input(unit: u16, up: bool) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: unit,
                    dwFlags: KEYEVENTF_UNICODE | if up { KEYEVENTF_KEYUP } else { 0 },
                    time: 0,
                    dwExtraInfo: INJECTED_EVENT_TAG,
                },
            },
        }
    }

    /// Unicode 输入独立于扫描码路径。一次提交整段，部分成功时仅补齐未配对的松开。
    pub fn post_text(text: &str, current: impl Fn() -> bool) -> bool {
        let inputs: Vec<_> = text
            .encode_utf16()
            .flat_map(|unit| [unicode_input(unit, false), unicode_input(unit, true)])
            .collect();
        if inputs.is_empty() || !current() {
            return false;
        }
        // SAFETY: 输入缓冲区在同步调用结束前一直存活，配置限制为 1024 个 UTF-16 单元。
        let sent = unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                size_of::<INPUT>() as i32,
            )
        } as usize;
        if sent % 2 == 1 && sent < inputs.len() {
            unsafe { SendInput(1, &inputs[sent], size_of::<INPUT>() as i32) };
        }
        sent == inputs.len()
    }

    #[test]
    fn unicode_inputs_use_packet_flags_and_preserve_surrogate_units() {
        for unit in "汉🌲".encode_utf16() {
            for up in [false, true] {
                let input = unicode_input(unit, up);
                assert_eq!(input.r#type, INPUT_KEYBOARD);
                let ki = unsafe { input.Anonymous.ki };
                assert_eq!(ki.wVk, 0);
                assert_eq!(ki.wScan, unit);
                assert_eq!(ki.dwFlags & KEYEVENTF_UNICODE, KEYEVENTF_UNICODE);
                assert_eq!(ki.dwFlags & KEYEVENTF_KEYUP != 0, up);
                assert_eq!(ki.dwExtraInfo, INJECTED_EVENT_TAG);
            }
        }
        assert!(!post_text("取消", || false));
    }

    fn keyboard_input(OutputKeyEvent { key, state }: OutputKeyEvent) -> Option<INPUT> {
        let (scan_code, extended) = super::hid_to_scan_code(key)?;
        let mut flags = KEYEVENTF_SCANCODE;
        if state == PressState::Up {
            flags |= KEYEVENTF_KEYUP;
        }
        if extended {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        Some(INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: windows_sys::Win32::UI::Input::KeyboardAndMouse::INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: 0,
                    wScan: scan_code,
                    dwFlags: flags,
                    time: 0,
                    dwExtraInfo: INJECTED_EVENT_TAG,
                },
            },
        })
    }
}

#[cfg(target_os = "windows")]
pub use platform::{WindowsKeyboardBackend, WindowsKeyboardThread, post_text};

#[cfg(not(target_os = "windows"))]
pub struct WindowsKeyboardBackend;

#[cfg(not(target_os = "windows"))]
impl WindowsKeyboardBackend {
    pub fn new(_engine: Engine) -> Self {
        Self
    }

    pub fn spawn(self) -> Result<WindowsKeyboardThread, WindowsBackendError> {
        Err(WindowsBackendError::UnsupportedPlatform)
    }
}

#[cfg(not(target_os = "windows"))]
pub struct WindowsKeyboardThread;

#[cfg(not(target_os = "windows"))]
impl WindowsKeyboardThread {
    pub fn stop(self) -> Result<(), WindowsBackendError> {
        Err(WindowsBackendError::UnsupportedPlatform)
    }
}

/// Converts a Windows Set-1 scan code to USB HID keyboard usage.
pub fn scan_code_to_hid(scan_code: u16, extended: bool) -> Option<KeyCode> {
    let hid = match (scan_code, extended) {
        (0x1e, false) => 0x04,
        (0x30, false) => 0x05,
        (0x2e, false) => 0x06,
        (0x20, false) => 0x07,
        (0x12, false) => 0x08,
        (0x21, false) => 0x09,
        (0x22, false) => 0x0a,
        (0x23, false) => 0x0b,
        (0x17, false) => 0x0c,
        (0x24, false) => 0x0d,
        (0x25, false) => 0x0e,
        (0x26, false) => 0x0f,
        (0x32, false) => 0x10,
        (0x31, false) => 0x11,
        (0x18, false) => 0x12,
        (0x19, false) => 0x13,
        (0x10, false) => 0x14,
        (0x13, false) => 0x15,
        (0x1f, false) => 0x16,
        (0x14, false) => 0x17,
        (0x16, false) => 0x18,
        (0x2f, false) => 0x19,
        (0x11, false) => 0x1a,
        (0x2d, false) => 0x1b,
        (0x15, false) => 0x1c,
        (0x2c, false) => 0x1d,
        (0x02, false) => 0x1e,
        (0x03, false) => 0x1f,
        (0x04, false) => 0x20,
        (0x05, false) => 0x21,
        (0x06, false) => 0x22,
        (0x07, false) => 0x23,
        (0x08, false) => 0x24,
        (0x09, false) => 0x25,
        (0x0a, false) => 0x26,
        (0x0b, false) => 0x27,
        (0x1c, false) => 0x28,
        (0x01, false) => 0x29,
        (0x0e, false) => 0x2a,
        (0x0f, false) => 0x2b,
        (0x39, false) => 0x2c,
        (0x0c, false) => 0x2d,
        (0x0d, false) => 0x2e,
        (0x1a, false) => 0x2f,
        (0x1b, false) => 0x30,
        (0x2b, false) => 0x31,
        (0x27, false) => 0x33,
        (0x28, false) => 0x34,
        (0x29, false) => 0x35,
        (0x33, false) => 0x36,
        (0x34, false) => 0x37,
        (0x35, false) => 0x38,
        (0x3a, false) => 0x39,
        (0x3b, false) => 0x3a,
        (0x3c, false) => 0x3b,
        (0x3d, false) => 0x3c,
        (0x3e, false) => 0x3d,
        (0x3f, false) => 0x3e,
        (0x40, false) => 0x3f,
        (0x41, false) => 0x40,
        (0x42, false) => 0x41,
        (0x43, false) => 0x42,
        (0x44, false) => 0x43,
        (0x57, false) => 0x44,
        (0x58, false) => 0x45,
        (0x37, true) => 0x46,
        (0x46, false) => 0x47,
        (0x45, false) => 0x53,
        (0x35, true) => 0x54,
        (0x37, false) => 0x55,
        (0x4a, false) => 0x56,
        (0x4e, false) => 0x57,
        (0x1c, true) => 0x58,
        (0x4f, false) => 0x59,
        (0x50, false) => 0x5a,
        (0x51, false) => 0x5b,
        (0x4b, false) => 0x5c,
        (0x4c, false) => 0x5d,
        (0x4d, false) => 0x5e,
        (0x47, false) => 0x5f,
        (0x48, false) => 0x60,
        (0x49, false) => 0x61,
        (0x52, false) => 0x62,
        (0x53, false) => 0x63,
        (0x56, false) => 0x64,
        (0x5d, true) => 0x65,
        (0x48, true) => 0x52,
        (0x50, true) => 0x51,
        (0x4b, true) => 0x50,
        (0x4d, true) => 0x4f,
        (0x47, true) => 0x4a,
        (0x4f, true) => 0x4d,
        (0x49, true) => 0x4b,
        (0x51, true) => 0x4e,
        (0x53, true) => 0x4c,
        (0x1d, false) => 0xe0,
        (0x2a, false) => 0xe1,
        (0x38, false) => 0xe2,
        (0x5b, true) => 0xe3,
        (0x1d, true) => 0xe4,
        (0x36, false) => 0xe5,
        (0x38, true) => 0xe6,
        (0x5c, true) => 0xe7,
        _ => return None,
    };
    Some(KeyCode(hid))
}

/// Converts USB HID keyboard usage to a Windows Set-1 scan code.
pub fn hid_to_scan_code(key: KeyCode) -> Option<(u16, bool)> {
    (0..=0xff).find_map(|scan_code| {
        for extended in [false, true] {
            if scan_code_to_hid(scan_code, extended) == Some(key) {
                return Some((scan_code, extended));
            }
        }
        None
    })
}

#[cfg(any(target_os = "windows", test))]
fn timer_delay_ms(remaining_ns: u64) -> u32 {
    let rounded_ms = remaining_ns
        .saturating_add(999_999)
        .checked_div(1_000_000)
        .unwrap_or(1);
    rounded_ms.clamp(10, 0x7fff_ffff) as u32
}

#[cfg(test)]
mod tests {
    use super::{OutputTracker, hid_to_scan_code, scan_code_to_hid, timer_delay_ms};
    use keybridge_model::{KeyCode, OutputKeyEvent, PressState};

    #[test]
    fn common_scan_codes_round_trip() {
        for key in [
            KeyCode(0x04),
            KeyCode(0x1d),
            KeyCode(0x28),
            KeyCode(0x29),
            KeyCode(0x46),
            KeyCode(0x53),
            KeyCode(0x54),
            KeyCode(0x58),
            KeyCode(0x5f),
            KeyCode(0x62),
            KeyCode(0x63),
            KeyCode(0xe0),
            KeyCode(0xe4),
            KeyCode(0xe6),
        ] {
            let (scan, extended) = hid_to_scan_code(key).expect("key should have a scan code");
            assert_eq!(scan_code_to_hid(scan, extended), Some(key));
        }
    }

    #[test]
    fn modifier_sides_round_trip_through_set_one_and_extended_bit() {
        for (code, expected) in (224..=231).zip([
            (0x1d, false),
            (0x2a, false),
            (0x38, false),
            (0x5b, true),
            (0x1d, true),
            (0x36, false),
            (0x38, true),
            (0x5c, true),
        ]) {
            assert_eq!(hid_to_scan_code(KeyCode(code)), Some(expected));
            assert_eq!(
                scan_code_to_hid(expected.0, expected.1),
                Some(KeyCode(code))
            );
        }
    }

    #[test]
    fn right_alt_and_extended_navigation_keys_are_distinct() {
        assert_eq!(scan_code_to_hid(0x38, false), Some(KeyCode(0xe2)));
        assert_eq!(scan_code_to_hid(0x38, true), Some(KeyCode(0xe6)));
        assert_eq!(scan_code_to_hid(0x4b, true), Some(KeyCode(0x50)));
        assert_eq!(scan_code_to_hid(0x4b, false), Some(KeyCode(0x5c)));
    }

    #[test]
    fn keypad_and_navigation_scancodes_remain_distinct() {
        assert_eq!(scan_code_to_hid(0x4f, false), Some(KeyCode(0x59)));
        assert_eq!(scan_code_to_hid(0x4f, true), Some(KeyCode(0x4d)));
        assert_eq!(scan_code_to_hid(0x1c, false), Some(KeyCode(0x28)));
        assert_eq!(scan_code_to_hid(0x1c, true), Some(KeyCode(0x58)));
        assert_eq!(scan_code_to_hid(0x35, true), Some(KeyCode(0x54)));
        assert_eq!(scan_code_to_hid(0x37, true), Some(KeyCode(0x46)));
    }

    #[test]
    fn unknown_scan_codes_are_not_guessed() {
        assert_eq!(scan_code_to_hid(0xffff, false), None);
        assert_eq!(hid_to_scan_code(KeyCode(0xffff)), None);
    }

    #[test]
    fn timer_delay_respects_windows_bounds_and_rounds_up() {
        assert_eq!(timer_delay_ms(0), 10);
        assert_eq!(timer_delay_ms(1), 10);
        assert_eq!(timer_delay_ms(10_000_000), 10);
        assert_eq!(timer_delay_ms(10_000_001), 11);
        assert_eq!(timer_delay_ms(u64::MAX), 0x7fff_ffff);
    }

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
}
