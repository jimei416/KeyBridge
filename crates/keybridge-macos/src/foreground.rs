//! 在服务主线程接收 NSWorkspace 通知。EventTap 线程不调用 AppKit。

#![allow(unsafe_code)]

use block2::RcBlock;
use core_foundation::runloop::{CFRunLoop, CFRunLoopRunResult};
use core_foundation_sys::runloop::kCFRunLoopDefaultMode;
use keybridge_engine::{Engine, Foreground};
use objc2::{
    MainThreadMarker,
    rc::{Retained, autoreleasepool},
    runtime::ProtocolObject,
};
use objc2_app_kit::{
    NSWorkspace, NSWorkspaceDidActivateApplicationNotification,
    NSWorkspaceDidDeactivateApplicationNotification, NSWorkspaceDidWakeNotification,
    NSWorkspaceSessionDidBecomeActiveNotification, NSWorkspaceSessionDidResignActiveNotification,
    NSWorkspaceWillSleepNotification,
};
use objc2_foundation::{NSNotificationCenter, NSObjectProtocol, NSOperationQueue};
use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    thread,
    time::Duration,
};

static WAITING: AtomicBool = AtomicBool::new(false);

/// 仅唤醒主线程的前台通知等待，不停止输入线程的 RunLoop。
pub fn wake_workspace() {
    if WAITING.load(Ordering::Acquire) {
        CFRunLoop::get_main().stop();
    }
}

pub(crate) struct Observer {
    center: Retained<NSNotificationCenter>,
    tokens: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

fn refresh(foreground: &Foreground) -> bool {
    let bundle = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
        .filter(|app| app.isActive())
        .and_then(|app| app.bundleIdentifier())
        .map(|id| id.to_string());
    foreground.publish(bundle.as_deref());
    bundle.is_some()
}

impl Observer {
    pub fn start(foreground: Foreground) -> Option<(Self, bool)> {
        MainThreadMarker::new()?;
        autoreleasepool(|_| {
            let center = NSWorkspace::sharedWorkspace().notificationCenter();
            let queue = NSOperationQueue::mainQueue();
            let observer = Self::subscribe(center, Some(&queue), &foreground, refresh);
            Some((observer, refresh(&foreground)))
        })
    }

    fn subscribe(
        center: Retained<NSNotificationCenter>,
        queue: Option<&NSOperationQueue>,
        foreground: &Foreground,
        read: fn(&Foreground) -> bool,
    ) -> Self {
        // 新应用激活和旧应用失活没有固定先后顺序，两者都以当前前台为准。
        // 睡眠和会话失活分别阻止迟到的应用通知恢复规则。
        const SLEEP: u8 = 1;
        const INACTIVE_SESSION: u8 = 2;
        let suspended = Arc::new(AtomicU8::new(0));
        let notifications = unsafe {
            [
                (NSWorkspaceDidActivateApplicationNotification, 0, 0),
                (NSWorkspaceDidDeactivateApplicationNotification, 0, 0),
                (NSWorkspaceDidWakeNotification, 0, SLEEP),
                (NSWorkspaceWillSleepNotification, SLEEP, 0),
                (
                    NSWorkspaceSessionDidBecomeActiveNotification,
                    0,
                    INACTIVE_SESSION,
                ),
                (
                    NSWorkspaceSessionDidResignActiveNotification,
                    INACTIVE_SESSION,
                    0,
                ),
            ]
        };
        let mut tokens = Vec::with_capacity(notifications.len());
        for (name, set, clear) in notifications {
            let publisher = foreground.clone();
            let suspended = Arc::clone(&suspended);
            let block = RcBlock::new(move |_| {
                // 通知在主队列串行执行，状态只在这些闭包之间共享。
                let state = (suspended.load(Ordering::Relaxed) | set) & !clear;
                suspended.store(state, Ordering::Relaxed);
                if state == 0 {
                    read(&publisher);
                } else {
                    publisher.publish(None);
                }
            });
            // 闭包不借用观察器或引擎。
            tokens.push(unsafe {
                center.addObserverForName_object_queue_usingBlock(Some(name), None, queue, &block)
            });
        }
        Self { center, tokens }
    }

    pub fn wait(&self, timeout: Duration) {
        autoreleasepool(|_| {
            // 使用服务原有的等待窗口处理通知，不按固定间隔查询前台应用。
            WAITING.store(true, Ordering::Release);
            let result = CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, timeout, false);
            WAITING.store(false, Ordering::Release);
            if result == CFRunLoopRunResult::Finished {
                thread::sleep(timeout);
            }
        });
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        for token in self.tokens.drain(..) {
            // token 仅来自同一个通知中心的注册结果。
            unsafe { self.center.removeObserver(token.as_ref()) };
        }
    }
}

/// 只报告初次读取结果，不输出应用标识，也不表示已验证切换通知。
pub fn diagnose_foreground(mut engine: Engine) -> &'static str {
    let Some(foreground) = engine.bind_foreground() else {
        return "not_requested";
    };
    match Observer::start(foreground) {
        Some((_, true)) => "identified",
        Some((_, false)) => "unknown",
        None => "unavailable",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keybridge_engine::{KeyRule, MappingAction, ScopedRule};
    use keybridge_model::{DeviceId, KeyCode};

    #[test]
    fn private_notifications_publish_clear_and_unregister() {
        autoreleasepool(|_| {
            let mut engine = Engine::from_scoped_rules([ScopedRule {
                modifiers: Default::default(),
                layer: None,
                rule: KeyRule {
                    from: KeyCode(4),
                    action: MappingAction::Key(KeyCode(5)),
                },
                priority: 0,
                apps: Some(&["test.app".into()]),
            }])
            .unwrap();
            let publisher = engine.bind_foreground().unwrap();
            let center = NSNotificationCenter::new();
            let matches = || engine.lookup_rule(DeviceId(0), KeyCode(4)).is_some();
            // macOS 27.2.1 实测会先激活新应用，再送达旧应用的失活通知。
            let observer = Observer::subscribe(center.clone(), None, &publisher, |f| {
                f.publish(Some("test.app"));
                true
            });
            // 只在进程内私有通知中心模拟事件，不影响桌面焦点。
            unsafe {
                let on = NSWorkspaceDidActivateApplicationNotification;
                let off = NSWorkspaceDidDeactivateApplicationNotification;
                center.postNotificationName_object(on, None);
                assert!(matches());
                center.postNotificationName_object(off, None);
                assert!(matches(), "旧应用的失活通知不能清空新应用");
                center.postNotificationName_object(NSWorkspaceWillSleepNotification, None);
                assert!(!matches());
                center.postNotificationName_object(off, None);
                assert!(!matches());
                center.postNotificationName_object(
                    NSWorkspaceSessionDidResignActiveNotification,
                    None,
                );
                center.postNotificationName_object(NSWorkspaceDidWakeNotification, None);
                center.postNotificationName_object(on, None);
                assert!(!matches());
                center.postNotificationName_object(
                    NSWorkspaceSessionDidBecomeActiveNotification,
                    None,
                );
                assert!(matches());
                drop(observer);
                let unknown = Observer::subscribe(center.clone(), None, &publisher, |f| {
                    f.publish(None);
                    false
                });
                center.postNotificationName_object(off, None);
                assert!(!matches());
                drop(unknown);
                center.postNotificationName_object(
                    NSWorkspaceDidActivateApplicationNotification,
                    None,
                );
                assert!(!matches());
            }
        });
    }
}
