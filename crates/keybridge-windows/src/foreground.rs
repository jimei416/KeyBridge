//! 使用进程外 WinEvent 通知，在独立消息循环中解析当前前台程序名。

#![allow(unsafe_code)]

use std::{
    cell::OnceCell,
    ptr::null_mut,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use keybridge_engine::{Engine, Foreground};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HWND},
    System::Threading::{
        GetCurrentThreadId, OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    },
    UI::{
        Accessibility::{HWINEVENTHOOK, SetWinEventHook, UnhookWinEvent},
        WindowsAndMessaging::{
            DispatchMessageW, EVENT_SYSTEM_FOREGROUND, GetForegroundWindow, GetMessageW,
            GetWindowThreadProcessId, MSG, PM_NOREMOVE, PeekMessageW, PostThreadMessageW,
            WINEVENT_OUTOFCONTEXT, WM_QUIT,
        },
    },
};

thread_local! {
    static PUBLISHER: OnceCell<Foreground> = const { OnceCell::new() };
}

fn executable() -> Option<String> {
    let window = unsafe { GetForegroundWindow() };
    let mut pid = 0;
    if window.is_null() || unsafe { GetWindowThreadProcessId(window, &mut pid) } == 0 || pid == 0 {
        return None;
    }
    let mut path = vec![0u16; 32768];
    let mut len = path.len() as u32;
    // 仅查询映像名称，权限不足时回落到全局。句柄不跨越查询生命周期。
    let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if process.is_null() {
        return None;
    }
    let ok = unsafe {
        let ok =
            QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, path.as_mut_ptr(), &mut len);
        CloseHandle(process);
        ok
    };
    if ok == 0 || window != unsafe { GetForegroundWindow() } {
        return None;
    }
    let name = path[..len as usize].rsplit(|&c| c == b'\\' as u16).next()?;
    String::from_utf16(name)
        .ok()
        .filter(|name| !name.is_empty())
}

fn refresh(publisher: &Foreground) {
    publisher.publish(None);
    publisher.publish(executable().as_deref());
}

unsafe extern "system" fn changed(
    _: HWINEVENTHOOK,
    _: u32,
    _: HWND,
    _: i32,
    _: i32,
    _: u32,
    _: u32,
) {
    // 只安装 EVENT_SYSTEM_FOREGROUND，重新读取最新窗口，避免使用排队期间已过期的 HWND。
    PUBLISHER.with(|slot| {
        if let Some(publisher) = slot.get() {
            refresh(publisher);
        }
    });
}

pub(crate) struct Observer {
    id: u32,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Observer {
    pub fn start(publisher: Foreground) -> Option<Self> {
        let (ready, received) = mpsc::sync_channel(1);
        let stop = Arc::new(AtomicBool::new(false));
        let requested = Arc::clone(&stop);
        let thread = thread::Builder::new()
            .name("keybridge-win-foreground".into())
            .spawn(move || {
                let mut message = MSG::default();
                unsafe { PeekMessageW(&mut message, null_mut(), 0, 0, PM_NOREMOVE) };
                PUBLISHER.with(|slot| {
                    let _ = slot.set(publisher.clone());
                });
                let hook = unsafe {
                    SetWinEventHook(
                        EVENT_SYSTEM_FOREGROUND,
                        EVENT_SYSTEM_FOREGROUND,
                        null_mut(),
                        Some(changed),
                        0,
                        0,
                        WINEVENT_OUTOFCONTEXT,
                    )
                };
                if hook.is_null() {
                    return;
                }
                refresh(&publisher);
                if ready.send(unsafe { GetCurrentThreadId() }).is_ok() {
                    while !requested.load(Ordering::Acquire) {
                        if unsafe { GetMessageW(&mut message, null_mut(), 0, 0) } <= 0 {
                            break;
                        }
                        unsafe { DispatchMessageW(&message) };
                    }
                    if !requested.load(Ordering::Acquire) {
                        eprintln!("foreground observer stopped, using global rules");
                    }
                }
                unsafe { UnhookWinEvent(hook) };
                publisher.publish(None);
            })
            .ok()?;
        match received.recv() {
            Ok(id) => Some(Self {
                id,
                stop,
                thread: Some(thread),
            }),
            Err(_) => {
                let _ = thread.join();
                None
            }
        }
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        if let Some(thread) = self.thread.take() {
            // 消息队列满时 WM_QUIT 可能无法入队，循环处理下一条消息前也检查停止标记。
            self.stop.store(true, Ordering::Release);
            if !thread.is_finished() && unsafe { PostThreadMessageW(self.id, WM_QUIT, 0, 0) } == 0 {
                eprintln!("could not post WM_QUIT to foreground observer");
            }
            let _ = thread.join();
        }
    }
}

pub fn diagnose_foreground(mut engine: Engine) -> &'static str {
    if engine.bind_foreground().is_none() {
        "not_requested"
    } else if executable().is_some() {
        "identified"
    } else {
        "unknown"
    }
}
