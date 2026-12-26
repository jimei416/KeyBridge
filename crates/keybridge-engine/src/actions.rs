//! 回调在本批键盘输出成功后才提交动作。队列只传递规则编号和失效标记。
use super::*;
use std::sync::{
    Weak,
    mpsc::{Receiver, SyncSender, sync_channel},
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ActionTrigger {
    pub rule_number: usize,
    pub(crate) generation: usize,
}

pub struct QueuedAction {
    trigger: ActionTrigger,
    generation: Weak<AtomicUsize>,
    lifecycle: Weak<AtomicUsize>,
    epoch: usize,
}

impl QueuedAction {
    pub fn rule_number(&self) -> usize {
        self.trigger.rule_number
    }

    pub fn is_current(&self) -> bool {
        self.lifecycle
            .upgrade()
            .is_some_and(|current| current.load(Ordering::Acquire) == self.epoch)
            && self
                .generation
                .upgrade()
                .is_some_and(|epoch| epoch.load(Ordering::Acquire) == self.trigger.generation)
    }
}

#[derive(Clone)]
pub(crate) struct Sender {
    tx: SyncSender<QueuedAction>,
    lifecycle: Arc<AtomicUsize>,
    dropped: Arc<AtomicUsize>,
}

impl Engine {
    /// 仅给实际运行的引擎绑定队列，离线查询不会创建工作线程。
    pub fn bind_actions(
        &mut self,
        capacity: usize,
        dropped: Arc<AtomicUsize>,
    ) -> Receiver<QueuedAction> {
        let (tx, rx) = sync_channel(capacity);
        self.actions = Some(Sender {
            tx,
            dropped,
            lifecycle: Arc::default(),
        });
        rx
    }

    pub(crate) fn cancel_actions(&self) {
        if let Some(sender) = &self.actions {
            sender.lifecycle.fetch_add(1, Ordering::Release);
        }
    }

    pub fn dispatch_action(&self, trigger: ActionTrigger) {
        if let Some(sender) = &self.actions {
            let request = QueuedAction {
                trigger,
                generation: Arc::downgrade(&self.generation),
                lifecycle: Arc::downgrade(&sender.lifecycle),
                epoch: sender.lifecycle.load(Ordering::Acquire),
            };
            if sender.tx.try_send(request).is_err() {
                sender.dropped.fetch_add(1, Ordering::Relaxed);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keybridge_model::PressState::{Down, Up};

    fn input(engine: &mut Engine, state: PressState) -> ProcessResult {
        engine
            .process(InputEvent {
                device: DeviceId(1),
                input: InputCode::Key(KeyCode(4)),
                state,
                timestamp_ns: 0,
            })
            .unwrap()
    }

    #[test]
    fn triggers_once_and_invalidates_queued_work_on_pause_or_focus_change() {
        for action in [MappingAction::Text, MappingAction::Command] {
            let mut engine = Engine::from_rules([KeyRule {
                from: KeyCode(4),
                action,
            }])
            .unwrap();
            let foreground = engine.bind_foreground().unwrap();
            let dropped = Arc::default();
            let rx = engine.bind_actions(1, Arc::clone(&dropped));
            let first = input(&mut engine, Down).action.unwrap();
            assert_eq!(first.rule_number, 1);
            let repeat = input(&mut engine, Down);
            assert_eq!(repeat.original, OriginalDisposition::Suppress);
            assert!(repeat.action.is_none());
            let up = input(&mut engine, Up);
            assert_eq!(up.original, OriginalDisposition::Suppress);
            assert!(up.action.is_none());
            engine.dispatch_action(first);
            engine.dispatch_action(first);
            assert_eq!(dropped.load(Ordering::Relaxed), 1);
            let work = rx.try_recv().unwrap();
            assert!(work.is_current());
            foreground.publish(None);
            assert!(!work.is_current());
            let second = input(&mut engine, Down).action.unwrap();
            engine.dispatch_action(second);
            engine.pause();
            assert!(!rx.try_recv().unwrap().is_current());
            assert_eq!(
                input(&mut engine, Up).original,
                OriginalDisposition::Suppress
            );
            assert!(input(&mut engine, Down).action.is_none());
        }
    }
}
