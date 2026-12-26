//! 多键输入只暂存已配置的前缀。组合按集合查找，序列按原顺序查找。
use super::*;
use crate::rules::Slot;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum PatternKind {
    Chord,
    Sequence,
}

pub struct InputPattern {
    pub kind: PatternKind,
    pub keys: Vec<KeyCode>,
    pub timeout_ns: u64,
}

impl InputPattern {
    pub(crate) fn validate(&mut self, rule: &ScopedRule<'_>) -> Result<(), MappingError> {
        let invalid = MappingError::InvalidPattern(rule.rule.from);
        let max = match self.kind {
            PatternKind::Chord => 5,
            PatternKind::Sequence => 16,
        };
        if !(2..=max).contains(&self.keys.len())
            || self.keys[0] != rule.rule.from
            || self.timeout_ns == 0
            || self.keys.iter().any(|key| {
                matches!(key.0, 0x39 | 0xe0..=0xe7)
                    || Engine::is_emergency_shortcut(*key, rule.modifiers)
            })
        {
            return Err(invalid);
        }
        match rule.rule.action {
            MappingAction::Key(_) | MappingAction::Text | MappingAction::Command => (),
            MappingAction::Shortcut { key, modifiers }
                if !modifiers.is_empty() && !matches!(key.0, 0xe0..=0xe7) => {}
            _ => return Err(invalid),
        }
        if self.kind == PatternKind::Chord {
            self.keys.sort_unstable();
            if self.keys.windows(2).any(|pair| pair[0] == pair[1]) {
                return Err(invalid);
            }
        }
        Ok(())
    }

    pub(crate) fn starts(&self) -> &[KeyCode] {
        match self.kind {
            PatternKind::Chord => &self.keys,
            PatternKind::Sequence => &self.keys[..1],
        }
    }
}

#[derive(Default)]
pub(crate) struct PrefixIndex {
    // None 是合法的非终结前缀。终结点与非终结点不能重合。
    entries: HashMap<Vec<KeyCode>, Option<RuleMatch>>,
}

impl PrefixIndex {
    pub(crate) fn insert(
        &mut self,
        first: KeyCode,
        pattern: &InputPattern,
        rule: RuleMatch,
    ) -> Result<(), MappingError> {
        let keys = &pattern.keys;
        let mut add = |prefix: Vec<KeyCode>| {
            let complete = prefix.len() == keys.len();
            let entry = self
                .entries
                .entry(prefix)
                .or_insert(complete.then_some(rule));
            if entry.is_some() != complete {
                return Err(MappingError::AmbiguousPrefix(first));
            }
            if let Some(old) = entry {
                if rule.priority > old.priority {
                    *old = rule;
                }
            }
            Ok(())
        };
        match pattern.kind {
            PatternKind::Sequence => {
                for end in 2..=keys.len() {
                    add(keys[..end].to_vec())?;
                }
            }
            PatternKind::Chord => {
                // 只索引包含首键的子集，避免展开所有按下顺序。
                for mask in 1u32..(1 << keys.len()) {
                    if mask.count_ones() < 2 {
                        continue;
                    }
                    let subset: Vec<_> = keys
                        .iter()
                        .enumerate()
                        .filter_map(|(i, &key)| (mask & (1 << i) != 0).then_some(key))
                        .collect();
                    if subset.contains(&first) {
                        add(subset)?;
                    }
                }
            }
        }
        Ok(())
    }
}

#[derive(Clone)]
pub(crate) struct PendingPattern {
    pub slot: Slot,
    pub kind: PatternKind,
    pub generation: usize,
    pub keys: Vec<KeyCode>,
    pub last_released: bool,
    pub deadline_ns: u64,
    pub timeout_ns: u64,
}

impl PendingPattern {
    pub fn held(&self) -> &[KeyCode] {
        match self.kind {
            PatternKind::Chord => &self.keys,
            PatternKind::Sequence if self.last_released => &[],
            PatternKind::Sequence => &self.keys[self.keys.len() - 1..],
        }
    }
}

impl Engine {
    /// 平台收到未归一化的按键时打断前缀，不能将未知键当成序列中的空白。
    pub fn interrupt_pattern(
        &mut self,
        device: DeviceId,
    ) -> Result<ProcessResult, EngineStateError> {
        let mut result = forward_original();
        if let Some(pending) = self.patterns.remove(&device) {
            if pending.generation == self.generation.load(Ordering::Acquire) {
                result.outputs = self.replay(device, pending)?;
            } else {
                self.consumed.extend(
                    pending
                        .held()
                        .iter()
                        .map(|&key| PhysicalKey { device, key }),
                );
            }
        }
        Ok(result)
    }

    fn replay(
        &mut self,
        device: DeviceId,
        pending: PendingPattern,
    ) -> Result<Vec<OutputKeyEvent>, EngineStateError> {
        let mut outputs = Vec::new();
        let taps = pending.keys.len() - pending.held().len();
        for (index, key) in pending.keys.into_iter().enumerate() {
            let source = PhysicalKey { device, key };
            outputs.extend(self.press_output(source, key)?.outputs);
            if index < taps {
                outputs.extend(self.process_key_up(source)?.outputs);
            }
        }
        Ok(outputs)
    }

    pub(super) fn expire_patterns(
        &mut self,
        now: u64,
    ) -> Result<Vec<OutputKeyEvent>, EngineStateError> {
        let mut expired: Vec<_> = self
            .patterns
            .iter()
            .filter_map(|(&device, p)| {
                (now >= p.deadline_ns || p.generation != self.generation.load(Ordering::Acquire))
                    .then_some((p.deadline_ns, device))
            })
            .collect();
        expired.sort_unstable();
        let mut outputs = Vec::new();
        for (_, device) in expired {
            outputs.extend(self.interrupt_pattern(device)?.outputs);
        }
        Ok(outputs)
    }

    /// 返回 true 表示当前事件属于待决或已完成的输入，否则继续普通查表。
    pub(super) fn advance_pattern(
        &mut self,
        source: PhysicalKey,
        state: PressState,
        repeat: bool,
        now: u64,
        result: &mut ProcessResult,
    ) -> Result<bool, EngineStateError> {
        let PhysicalKey { device, key } = source;
        if let Some(&owner) = self.chord_owners.get(&source) {
            if state == PressState::Up {
                self.chord_owners.retain(|_, value| *value != owner);
                self.consumed.remove(&source);
                result.outputs.extend(self.process_key_up(owner)?.outputs);
            }
            return Ok(true);
        }
        if self.consumed.contains(&source) {
            if state == PressState::Up {
                self.consumed.remove(&source);
            }
            return Ok(true);
        }
        let Some(mut pending) = self.patterns.remove(&device) else {
            return Ok(false);
        };
        let chord = pending.kind == PatternKind::Chord;
        if state == PressState::Up {
            if pending.held().contains(&key) {
                if !chord {
                    pending.last_released = true;
                    self.patterns.insert(device, pending);
                    return Ok(true);
                }
            } else if !matches!(key.0, 0xe0..=0xe7)
                && !self.is_control_down(source)
                && !self.active_mappings.contains_key(&source)
            {
                self.patterns.insert(device, pending);
                return Ok(false);
            }
        } else if !repeat && (chord || pending.last_released) {
            let mut lookup = pending.keys.clone();
            lookup.push(key);
            if chord {
                lookup.sort_unstable();
            }
            if let Some(winner) = self.rules.patterns[&pending.slot]
                .entries
                .get(&lookup)
                .copied()
            {
                pending.keys.push(key);
                pending.last_released = false;
                if let Some(rule) = winner {
                    if chord {
                        for &member in &pending.keys {
                            let member = PhysicalKey {
                                device,
                                key: member,
                            };
                            self.chord_owners.insert(member, source);
                            self.consumed.insert(member);
                        }
                    }
                    let output = self.apply_rule(source, now, rule, pending.generation)?;
                    result.action = output.action;
                    result.outputs.extend(output.outputs);
                } else {
                    if !chord {
                        pending.deadline_ns = now.saturating_add(pending.timeout_ns);
                    }
                    self.patterns.insert(device, pending);
                }
                return Ok(true);
            }
        }
        result.outputs.extend(self.replay(device, pending)?);
        Ok(false)
    }
}
