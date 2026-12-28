//! 不可变规则索引。应用标识仅在编译和前台切换时解析，输入线程只读取数字 ID。

use super::{
    InputPattern, KeyCode, KeyRule, MappingAction, MappingError, Modifiers, pattern::PrefixIndex,
    validate_action,
};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

const GLOBAL: usize = 0;

#[derive(Clone, Copy)]
pub struct ScopedRule<'a> {
    pub layer: Option<u8>,
    pub modifiers: Modifiers,
    pub rule: KeyRule,
    pub priority: i32,
    /// None 表示全局，空列表表示此平台没有匹配项。
    pub apps: Option<&'a [String]>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct RuleMatch {
    /// 从 1 开始的配置规则序号。
    pub rule_number: usize,
    pub layer: Option<u8>,
    pub modifiers: Modifiers,
    pub priority: i32,
    pub action: MappingAction,
    pub(crate) app: usize,
}

impl RuleMatch {
    pub fn is_app_specific(&self) -> bool {
        self.app != GLOBAL
    }
}

/// 平台观察器持有的发布端。未知或未配置的应用只启用全局规则。
#[derive(Clone)]
pub struct Foreground {
    index: Arc<HashMap<String, usize>>,
    current: Arc<AtomicUsize>,
    generation: Arc<AtomicUsize>,
}

impl Foreground {
    pub fn publish(&self, identifier: Option<&str>) {
        let id = identifier
            .and_then(|name| self.index.get(&name.to_lowercase()))
            .copied()
            .unwrap_or(GLOBAL);
        self.current.store(id, Ordering::Release);
        // 未配置的两个应用都使用编号 0，仍需取消旧窗口的待决输入。
        self.generation.fetch_add(1, Ordering::Release);
    }
}

pub(crate) type Slot = (Option<u8>, KeyCode, Modifiers, usize);

#[derive(Default)]
pub(crate) struct Rules {
    apps: Arc<HashMap<String, usize>>,
    pub(crate) patterns: HashMap<Slot, PrefixIndex>,
    winners: HashMap<Slot, RuleMatch>,
    pub(crate) needs_modifiers: bool,
    needs_focus: bool,
}

impl Rules {
    pub fn compile<'a>(
        rules: impl IntoIterator<Item = (ScopedRule<'a>, Option<InputPattern>)>,
    ) -> Result<Self, MappingError> {
        let mut result = Self::default();
        let mut seen = HashSet::new();
        let mut seen_patterns = HashSet::new();
        for (index, (scoped, mut pattern)) in rules.into_iter().enumerate() {
            let ScopedRule {
                layer,
                modifiers,
                rule,
                priority,
                apps,
            } = scoped;
            if let Some(pattern) = &mut pattern {
                pattern.validate(&scoped)?;
            } else {
                validate_action(rule.from, modifiers, rule.action)?;
            }
            if layer == Some(0) {
                return Err(MappingError::InvalidLayer(0));
            }
            if let MappingAction::Layer { target, .. } | MappingAction::TapLayer { target, .. } =
                rule.action
            {
                if layer.is_some() {
                    return Err(MappingError::LayerControlConflict(rule.from));
                }
                if target == 0 {
                    return Err(MappingError::InvalidLayer(target));
                }
            }
            let mut insert = |app| {
                let candidate = RuleMatch {
                    rule_number: index + 1,
                    modifiers,
                    layer,
                    priority,
                    action: rule.action,
                    app,
                };
                if let Some(pattern) = &pattern {
                    if !seen_patterns.insert((
                        layer,
                        modifiers,
                        app,
                        priority,
                        pattern.kind,
                        pattern.keys.clone(),
                    )) {
                        return Err(MappingError::DuplicateSource(rule.from));
                    }
                    for &first in pattern.starts() {
                        let slot = (layer, first, modifiers, app);
                        let action = MappingAction::AwaitPattern(pattern.kind, pattern.timeout_ns);
                        let start = result.winners.entry(slot).or_insert(RuleMatch {
                            action,
                            ..candidate
                        });
                        if start.action != action {
                            return Err(MappingError::AmbiguousPrefix(first));
                        }
                        result
                            .patterns
                            .entry(slot)
                            .or_default()
                            .insert(first, pattern, candidate)?;
                    }
                    return Ok(());
                }
                let slot = (layer, rule.from, modifiers, app);
                if result.patterns.contains_key(&slot) {
                    return Err(MappingError::AmbiguousPrefix(rule.from));
                }
                if !seen.insert((slot, priority)) {
                    return Err(match layer {
                        Some(id) => MappingError::DuplicateLayerSource(id, rule.from),
                        None => MappingError::DuplicateSource(rule.from),
                    });
                }
                let winner = result.winners.entry(slot).or_insert(candidate);
                if priority > winner.priority {
                    *winner = candidate;
                }
                Ok(())
            };
            if matches!(rule.action, MappingAction::Text | MappingAction::Command)
                && apps != Some(&[])
            {
                result.needs_focus = true;
            }
            if let Some(names) = apps {
                for name in names {
                    let next = result.apps.len() + 1;
                    let id = *Arc::make_mut(&mut result.apps)
                        .entry(name.to_lowercase())
                        .or_insert(next);
                    insert(id)?;
                }
            } else {
                insert(GLOBAL)?;
            }
        }
        result.validate_layers()?;
        result.needs_modifiers = result
            .winners
            .iter()
            .any(|(&(_, key, modifiers, _), winner)| {
                let is_modifier = |key: KeyCode| matches!(key.0, 0xe0..=0xe7);
                !modifiers.is_empty()
                    || is_modifier(key)
                    || match winner.action {
                        MappingAction::Shortcut { .. }
                        | MappingAction::AwaitPattern(..)
                        | MappingAction::Text
                        | MappingAction::Command => true,
                        MappingAction::Key(key)
                        | MappingAction::OnRelease(key)
                        | MappingAction::TapLayer { tap: key, .. } => is_modifier(key),
                        MappingAction::TapHold(config) => {
                            is_modifier(config.tap) || is_modifier(config.hold)
                        }
                        MappingAction::Layer { .. } => false,
                    }
            });
        Ok(result)
    }

    fn validate_layers(&self) -> Result<(), MappingError> {
        let mut controls = HashMap::<KeyCode, HashSet<usize>>::new();
        let mut targets = HashMap::<u8, HashSet<usize>>::new();
        let mut layers = HashMap::<u8, HashSet<usize>>::new();
        for (&(layer, key, _, app), winner) in &self.winners {
            if let Some(id) = layer {
                layers.entry(id).or_default().insert(app);
            }
            if let MappingAction::Layer { target, .. } | MappingAction::TapLayer { target, .. } =
                winner.action
            {
                controls.entry(key).or_default().insert(app);
                targets.entry(target).or_default().insert(app);
            }
        }
        // 全局入口和层规则允许跨应用复用。专属入口只能激活同一应用内可见的层。
        let overlaps = |scope: &HashSet<usize>, app: usize| {
            app == GLOBAL || scope.contains(&GLOBAL) || scope.contains(&app)
        };
        for (&id, apps) in &targets {
            if !layers
                .get(&id)
                .is_some_and(|entries| apps.iter().all(|&app| overlaps(entries, app)))
            {
                return Err(MappingError::InvalidLayer(id));
            }
        }
        for &(layer, key, _, app) in self.winners.keys() {
            let Some(id) = layer else { continue };
            if !targets
                .get(&id)
                .is_some_and(|entries| overlaps(entries, app))
            {
                return Err(MappingError::UnreachableLayer(id));
            }
            if controls
                .get(&key)
                .is_some_and(|entries| overlaps(entries, app))
            {
                return Err(MappingError::LayerControlConflict(key));
            }
        }
        Ok(())
    }

    pub fn bind(
        &self,
        current: Arc<AtomicUsize>,
        generation: Arc<AtomicUsize>,
    ) -> Option<Foreground> {
        (!self.apps.is_empty() || !self.patterns.is_empty() || self.needs_focus).then(|| {
            Foreground {
                index: self.apps.clone(),
                current,
                generation,
            }
        })
    }

    pub fn is_empty(&self) -> bool {
        self.winners.is_empty()
    }

    pub fn maps_source(&self, key: KeyCode) -> bool {
        self.winners.keys().any(|&(_, source, _, _)| source == key)
    }

    pub fn requires_timed_actions(&self) -> bool {
        self.winners.values().any(|winner| {
            matches!(
                winner.action,
                MappingAction::TapHold(_)
                    | MappingAction::TapLayer { .. }
                    | MappingAction::AwaitPattern(..)
            )
        })
    }

    pub fn lookup(
        &self,
        layer: Option<u8>,
        key: KeyCode,
        modifiers: Modifiers,
        app: usize,
    ) -> Option<RuleMatch> {
        let in_scope = |scope| {
            self.winners
                .get(&(layer, key, modifiers, scope))
                .or_else(|| {
                    if modifiers.is_empty() {
                        None
                    } else {
                        self.winners
                            .get(&(layer, key, Modifiers::default(), scope))
                            .filter(|r| {
                                !matches!(
                                    r.action,
                                    MappingAction::AwaitPattern(..)
                                        | MappingAction::Text
                                        | MappingAction::Command
                                )
                            })
                    }
                })
                .copied()
        };
        if app != GLOBAL {
            if let Some(found) = in_scope(app) {
                return Some(found);
            }
        }
        in_scope(GLOBAL)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Engine, OriginalDisposition};
    use keybridge_model::{
        DeviceId, InputCode, InputEvent,
        PressState::{Down, Up},
    };

    fn rule(to: u16, priority: i32, apps: Option<&[String]>) -> ScopedRule<'_> {
        ScopedRule {
            layer: None,
            modifiers: Modifiers::default(),
            priority,
            apps,
            rule: KeyRule {
                from: KeyCode(4),
                action: MappingAction::Key(KeyCode(to)),
            },
        }
    }

    #[test]
    fn app_precedes_global_and_repeat_keeps_original_output() {
        let apps = ["Editor".into()];
        let mut engine = Engine::from_scoped_rules([
            rule(5, 100, None),
            rule(6, -1, Some(&apps)),
            rule(7, -2, Some(&apps)),
        ])
        .unwrap();
        let foreground = engine.bind_foreground().unwrap();
        let event = |state| InputEvent {
            device: DeviceId(0),
            input: InputCode::Key(KeyCode(4)),
            timestamp_ns: 0,
            state,
        };
        let lookup = |e: &Engine| e.lookup_rule(DeviceId(0), KeyCode(4)).unwrap().rule_number;
        assert_eq!(lookup(&engine), 1);
        foreground.publish(Some("EDITOR"));
        assert_eq!(lookup(&engine), 2);
        assert_eq!(
            engine.process(event(Down)).unwrap().outputs[0].key,
            KeyCode(6)
        );
        foreground.publish(None);
        assert_eq!(lookup(&engine), 1);
        for state in [Down, Up] {
            let output = engine.process(event(state)).unwrap().outputs[0];
            assert_eq!((output.key, output.state), (KeyCode(6), state));
        }
        engine.pause();
        foreground.publish(Some("Editor"));
        assert!(engine.lookup_rule(DeviceId(0), KeyCode(4)).is_none());
        assert_eq!(
            engine.process(event(Down)).unwrap().original,
            OriginalDisposition::Forward
        );
    }

    #[test]
    fn lower_priority_ties_are_rejected_even_if_shadowed() {
        let apps = ["editor".into(), "terminal".into()];
        let alias = ["TERMINAL".into()];
        assert!(matches!(
            Engine::from_scoped_rules([
                rule(5, 1, Some(&apps)),
                rule(6, 0, Some(&alias)),
                rule(7, 0, Some(&apps))
            ]),
            Err(MappingError::DuplicateSource(KeyCode(4)))
        ));
    }
}
