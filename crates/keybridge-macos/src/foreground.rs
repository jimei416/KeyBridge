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
use std::{thread, time::Duration};

pub(crate) struct Observer {
    center: Retained<NSNotificationCenter>,
    tokens: Vec<Retained<ProtocolObject<dyn NSObjectProtocol>>>,
}

fn refresh(foreground: &Foreground) -> bool {
    let bundle = NSWorkspace::sharedWorkspace()
        .frontmostApplication()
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
        // SDK 导出的通知名常量。失活时立即清空，避免沿用上一个应用。
        let notifications = unsafe {
            [
                (NSWorkspaceDidActivateApplicationNotification, true),
                (NSWorkspaceDidDeactivateApplicationNotification, false),
                (NSWorkspaceDidWakeNotification, true),
                (NSWorkspaceWillSleepNotification, false),
                (NSWorkspaceSessionDidBecomeActiveNotification, true),
                (NSWorkspaceSessionDidResignActiveNotification, false),
            ]
        };
        let mut tokens = Vec::with_capacity(notifications.len());
        for (name, active) in notifications {
            let publisher = foreground.clone();
            let block = RcBlock::new(move |_| {
                if active {
                    read(&publisher);
                } else {
                    publisher.publish(None);
                }
            });
            // 闭包只持有可跨线程的发布端，不借用观察器或引擎。回调在主队列串行执行。
            tokens.push(unsafe {
                center.addObserverForName_object_queue_usingBlock(Some(name), None, queue, &block)
            });
        }
        Self { center, tokens }
    }

    pub fn wait(&self, timeout: Duration) {
        autoreleasepool(|_| {
            // 使用服务原有的等待窗口处理通知，不按固定间隔查询前台应用。
            let result = CFRunLoop::run_in_mode(unsafe { kCFRunLoopDefaultMode }, timeout, false);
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
            let observer = Observer::subscribe(center.clone(), None, &publisher, |f| {
                f.publish(Some("test.app"));
                true
            });
            let matches = || engine.lookup_rule(DeviceId(0), KeyCode(4)).is_some();
            // 只在进程内私有通知中心模拟事件，不影响桌面焦点。
            unsafe {
                for (on, off) in [
                    (
                        NSWorkspaceDidActivateApplicationNotification,
                        NSWorkspaceDidDeactivateApplicationNotification,
                    ),
                    (
                        NSWorkspaceDidWakeNotification,
                        NSWorkspaceWillSleepNotification,
                    ),
                    (
                        NSWorkspaceSessionDidBecomeActiveNotification,
                        NSWorkspaceSessionDidResignActiveNotification,
                    ),
                ] {
                    center.postNotificationName_object(on, None);
                    assert!(matches());
                    center.postNotificationName_object(off, None);
                    assert!(!matches());
                }
                drop(observer);
                center.postNotificationName_object(
                    NSWorkspaceDidActivateApplicationNotification,
                    None,
                );
                assert!(!matches());
            }
        });
    }
}
