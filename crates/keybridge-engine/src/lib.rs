//! Deterministic, platform-independent keyboard mapping state machine.

#![forbid(unsafe_code)]

mod actions;
pub use actions::{ActionTrigger, QueuedAction};
mod modifiers;
mod output;
pub use output::OutputTracker;
mod pattern;
mod rules;
pub use modifiers::{ModifierKeys, Modifiers};
use pattern::PendingPattern;
pub use pattern::{InputPattern, PatternKind};

use rules::Rules;
pub use rules::{Foreground, RuleMatch, ScopedRule};
use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
};

use keybridge_model::{DeviceId, InputCode, InputEvent, KeyCode, OutputKeyEvent, PressState};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyMapping {
    pub from: KeyCode,
    pub to: KeyCode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TapHoldMapping {
    pub tap: KeyCode,
    pub hold: KeyCode,
    /// Duration after key-down before the hold action is selected.
    pub timeout_ns: u64,
    /// If true, another key-down resolves this key as hold immediately.
    pub hold_on_other_key: bool,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LayerMode {
    Momentary,
    Toggle,
    OneShot,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MappingAction {
    /// 编译器产生的首键查找结果，不能用作用户动作。
    AwaitPattern(PatternKind, u64),
    Text,
    Command,
    OnRelease(KeyCode),
    Layer {
        target: u8,
        mode: LayerMode,
    },
    TapLayer {
        tap: KeyCode,
        target: u8,
        timeout_ns: u64,
        hold_on_other_key: bool,
    },
    Shortcut {
        key: KeyCode,
        modifiers: Modifiers,
    },
    Key(KeyCode),
    TapHold(TapHoldMapping),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct KeyRule {
    pub from: KeyCode,
    pub action: MappingAction,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum MappingError {
    DuplicateSource(KeyCode),
    InvalidPattern(KeyCode),
    AmbiguousPrefix(KeyCode),
    InvalidLayer(u8),
    UnreachableLayer(u8),
    DuplicateLayerSource(u8, KeyCode),
    LayerControlConflict(KeyCode),
    IdentityMapping(KeyCode),
    InvalidShortcut(KeyCode),
    ZeroTapHoldTimeout(KeyCode),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum EngineStateError {
    OutputReferenceCountOverflow(KeyCode),
    MissingOutputReference(KeyCode),
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ReleaseResult {
    pub outputs: Vec<OutputKeyEvent>,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OriginalDisposition {
    Forward,
    Suppress,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ProcessResult {
    pub action: Option<ActionTrigger>,
    pub original: OriginalDisposition,
    pub outputs: Vec<OutputKeyEvent>,
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
struct PhysicalKey {
    device: DeviceId,
    key: KeyCode,
}

const ESCAPE_KEY: KeyCode = KeyCode(0x29);
const LEFT_CONTROL: KeyCode = KeyCode(0xe0);
const RIGHT_CONTROL: KeyCode = KeyCode(0xe4);
const LEFT_SHIFT: KeyCode = KeyCode(0xe1);
const RIGHT_SHIFT: KeyCode = KeyCode(0xe5);
const LEFT_ALT: KeyCode = KeyCode(0xe2);
const RIGHT_ALT: KeyCode = KeyCode(0xe6);

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Hold {
    Key(KeyCode),
    Layer(u8, usize),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct ActiveLayer {
    app: usize,
    source: PhysicalKey,
    target: u8,
    mode: LayerMode,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
struct PendingTapHold {
    tap: KeyCode,
    hold: Hold,
    deadline_ns: u64,
    hold_on_other_key: bool,
}

#[derive(Clone, Copy)]
struct HeldOutput {
    key: KeyCode,
    modifiers: ModifierKeys,
    masked: ModifierKeys,
}

/// Applies keyboard mappings and tracks output keys held by each device.
///
/// The mapping selected on key-down is stored until the matching key-up. This
/// keeps a held key balanced even if configuration replacement is added later.
/// Tap-Hold mappings remain pending until their timer expires or the source key
/// is released.
#[derive(Clone)]
pub struct Engine {
    actions: Option<actions::Sender>,
    rules: Arc<Rules>,
    foreground: Arc<AtomicUsize>,
    generation: Arc<AtomicUsize>,
    active_layers: Vec<ActiveLayer>,
    layer_keys: HashSet<PhysicalKey>,
    patterns: HashMap<DeviceId, PendingPattern>,
    consumed: HashSet<PhysicalKey>,
    chord_owners: HashMap<PhysicalKey, PhysicalKey>,
    release_actions: HashMap<PhysicalKey, KeyCode>,
    active_mappings: HashMap<PhysicalKey, HeldOutput>,
    // 原本应由系统收到的物理修饰键。与被映射的输入和虚拟输出分开记录。
    forwarded: HashMap<DeviceId, ModifierKeys>,
    pending_tap_holds: HashMap<PhysicalKey, PendingTapHold>,
    output_holders: HashMap<KeyCode, usize>,
    observed_down: HashSet<PhysicalKey>,
    paused_suppressed_keys: HashSet<PhysicalKey>,
    paused: bool,
}

impl Engine {
    pub fn new(mappings: impl IntoIterator<Item = KeyMapping>) -> Result<Self, MappingError> {
        Self::from_rules(mappings.into_iter().map(|mapping| KeyRule {
            from: mapping.from,
            action: MappingAction::Key(mapping.to),
        }))
    }

    pub fn from_rules(rules: impl IntoIterator<Item = KeyRule>) -> Result<Self, MappingError> {
        Self::from_layered_rules(rules.into_iter().map(|rule| (None, rule)))
    }

    pub fn from_layered_rules(
        rules: impl IntoIterator<Item = (Option<u8>, KeyRule)>,
    ) -> Result<Self, MappingError> {
        Self::from_scoped_rules(rules.into_iter().map(|(layer, rule)| ScopedRule {
            layer,
            rule,
            modifiers: Modifiers::default(),
            priority: 0,
            apps: None,
        }))
    }

    pub fn from_scoped_rules<'a>(
        rules: impl IntoIterator<Item = ScopedRule<'a>>,
    ) -> Result<Self, MappingError> {
        Self::from_inputs(rules.into_iter().map(|rule| (rule, None)))
    }

    pub fn from_inputs<'a>(
        rules: impl IntoIterator<Item = (ScopedRule<'a>, Option<InputPattern>)>,
    ) -> Result<Self, MappingError> {
        Ok(Self {
            actions: None,
            patterns: HashMap::new(),
            consumed: HashSet::new(),
            chord_owners: HashMap::new(),
            rules: Arc::new(Rules::compile(rules)?),
            foreground: Arc::default(),
            generation: Arc::default(),
            layer_keys: HashSet::new(),
            release_actions: HashMap::new(),
            active_layers: Vec::new(),
            active_mappings: HashMap::new(),
            forwarded: HashMap::new(),
            pending_tap_holds: HashMap::new(),
            output_holders: HashMap::new(),
            observed_down: HashSet::new(),
            paused_suppressed_keys: HashSet::new(),
            paused: false,
        })
    }

    /// 只计算本平台展开后可命中的规则。空配置或仅含异平台规则时无需捕获输入。
    pub fn has_keyboard_rules(&self) -> bool {
        !self.rules.is_empty()
    }

    /// 平台适配层据此决定是否需要启用特定输入路径。
    pub fn maps_source(&self, key: KeyCode) -> bool {
        self.rules.maps_source(key)
    }

    /// 只在启动后端时绑定。每次绑定都隔离旧观察器和配置快照。
    pub fn bind_foreground(&mut self) -> Option<Foreground> {
        self.foreground = Arc::default();
        self.generation = Arc::default();
        self.rules
            .bind(self.foreground.clone(), self.generation.clone())
    }

    pub fn requires_modifiers(&self) -> bool {
        self.rules.needs_modifiers
    }

    /// 后端启动时只登记已经按住的修饰键，避免重载时把它们当作新映射。
    pub fn seed_modifiers(&mut self, device: DeviceId, keys: ModifierKeys) {
        self.forwarded.insert(device, keys);
        self.observed_down
            .extend(keys.keys().map(|key| PhysicalKey { device, key }));
    }

    pub fn physical_modifiers(&self) -> ModifierKeys {
        self.forwarded
            .values()
            .copied()
            .fold(ModifierKeys::default(), ModifierKeys::union)
    }

    /// 实际观察到的物理修饰键，包括已被规则拦截的按键。
    pub fn observed_modifiers(&self, device: DeviceId) -> ModifierKeys {
        self.observed_down
            .iter()
            .filter(|key| key.device == device)
            .fold(ModifierKeys::default(), |keys, source| {
                keys.with(source.key, PressState::Down)
            })
    }

    // 同一修饰键可同时由多个组合、Tap-Hold 和物理键持有。
    fn visible_modifiers(&self) -> ModifierKeys {
        let mut keys = ModifierKeys::default();
        for (&device, &physical) in &self.forwarded {
            let mut visible = physical;
            for (source, held) in &self.active_mappings {
                if source.device == device {
                    visible = visible.without(held.masked);
                }
            }
            keys = keys.union(visible);
        }
        for held in self.active_mappings.values() {
            keys = keys.union(held.modifiers).with(held.key, PressState::Down);
        }
        keys
    }

    pub fn process(&mut self, event: InputEvent) -> Result<ProcessResult, EngineStateError> {
        let mut result = self.process_input(event)?;
        if let InputCode::Key(key @ KeyCode(0xe0..=0xe7)) = event.input {
            if result.original == OriginalDisposition::Forward {
                let before = self.visible_modifiers();
                let physical = self.forwarded.entry(event.device).or_default();
                let known = physical.contains(key);
                *physical = physical.with(key, event.state);
                let visible = self.visible_modifiers().contains(key);
                if match event.state {
                    PressState::Down => !visible || (!known && before.contains(key)),
                    PressState::Up => visible || (known && !before.contains(key)),
                } {
                    // 虚拟键仍按住或输入修饰键被组合占用，不能让物理松开打断它。
                    result.original = OriginalDisposition::Suppress;
                }
            }
        }
        Ok(result)
    }

    fn process_input(&mut self, event: InputEvent) -> Result<ProcessResult, EngineStateError> {
        if self.paused {
            let InputCode::Key(key) = event.input else {
                return Ok(forward_original());
            };
            let physical_key = PhysicalKey {
                device: event.device,
                key,
            };
            if self.paused_suppressed_keys.contains(&physical_key) {
                return match event.state {
                    PressState::Down if self.active_mappings.contains_key(&physical_key) => {
                        self.process_key_down(physical_key, event.timestamp_ns)
                    }
                    PressState::Down => Ok(suppress_with(Vec::new())),
                    PressState::Up if self.active_mappings.contains_key(&physical_key) => {
                        let result = self.process_key_up(physical_key)?;
                        self.paused_suppressed_keys.remove(&physical_key);
                        Ok(result)
                    }
                    PressState::Up => {
                        self.paused_suppressed_keys.remove(&physical_key);
                        Ok(suppress_with(Vec::new()))
                    }
                };
            }
            return Ok(forward_original());
        }
        let InputCode::Key(key) = event.input else {
            return Ok(forward_original());
        };

        let physical_key = PhysicalKey {
            device: event.device,
            key,
        };
        let repeat = match event.state {
            PressState::Down => !self.observed_down.insert(physical_key),
            PressState::Up => {
                self.observed_down.remove(&physical_key);
                false
            }
        };
        if event.state == PressState::Down
            && key == ESCAPE_KEY
            && Self::is_emergency_shortcut(key, self.observed_modifiers(event.device).categories())
        {
            let replay_modifiers = [
                LEFT_CONTROL,
                RIGHT_CONTROL,
                LEFT_SHIFT,
                RIGHT_SHIFT,
                LEFT_ALT,
                RIGHT_ALT,
            ]
            .into_iter()
            .map(|key| PhysicalKey {
                device: physical_key.device,
                key,
            })
            .filter(|modifier| {
                self.observed_down.contains(modifier)
                    && (self.active_mappings.contains_key(modifier)
                        || self.is_control_down(*modifier))
            })
            .collect::<Vec<_>>();
            let mut outputs = self.pause().outputs;
            for modifier in replay_modifiers {
                let replayed = self.press_output(modifier, modifier.key)?;
                outputs.extend(replayed.outputs);
            }
            return Ok(ProcessResult {
                action: None,
                original: OriginalDisposition::Forward,
                outputs,
            });
        }
        let mut result = self.expire_until(event.timestamp_ns)?;

        if (!self.rules.patterns.is_empty() || !self.consumed.is_empty())
            && self.advance_pattern(
                physical_key,
                event.state,
                repeat,
                event.timestamp_ns,
                &mut result,
            )?
        {
            return Ok(result);
        }
        // 原本透传的按键保持透传，连发不能触发新层或提前判定长按。
        if repeat && !self.active_mappings.contains_key(&physical_key) {
            if !self.is_control_down(physical_key) {
                result.original = OriginalDisposition::Forward;
            }
            return Ok(result);
        }
        if !repeat && event.state == PressState::Down {
            result
                .outputs
                .extend(self.resolve_for_other_key(physical_key)?);
        }

        let current = match event.state {
            PressState::Down => self.process_key_down(physical_key, event.timestamp_ns)?,
            PressState::Up => self.process_key_up(physical_key)?,
        };
        result.action = current.action;
        result.original = current.original;
        result.outputs.extend(current.outputs);
        Ok(result)
    }

    /// Resolves all pending inputs whose deadline has passed.
    pub fn tick(&mut self, timestamp_ns: u64) -> Result<ProcessResult, EngineStateError> {
        if self.paused {
            return Ok(ProcessResult {
                action: None,
                original: OriginalDisposition::Forward,
                outputs: Vec::new(),
            });
        }
        self.expire_until(timestamp_ns)
    }

    /// Pauses mapping and releases every output currently held by the engine.
    ///
    /// The operation is idempotent. Callers should emit the returned key-up
    /// events before disabling their platform capture backend.
    pub fn pause(&mut self) -> ReleaseResult {
        let suppressed = self
            .active_mappings
            .keys()
            .chain(self.pending_tap_holds.keys())
            .chain(self.layer_keys.iter())
            .chain(self.release_actions.keys())
            .chain(self.consumed.iter())
            .copied()
            .chain(self.patterns.iter().flat_map(|(&device, p)| {
                p.held().iter().map(move |&key| PhysicalKey { device, key })
            }))
            .collect::<Vec<_>>();
        self.paused = true;
        let forwarded = self.forwarded.clone();
        let released = self.release_all();
        self.forwarded = forwarded;
        self.paused_suppressed_keys.extend(suppressed);
        released
    }

    /// Resumes mapping after a complete configuration or lifecycle check.
    pub fn resume(&mut self) {
        self.paused = false;
        for (&device, keys) in &self.forwarded {
            self.observed_down
                .extend(keys.keys().map(|key| PhysicalKey { device, key }));
        }
        self.paused_suppressed_keys.clear();
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn is_emergency_shortcut(key: KeyCode, modifiers: Modifiers) -> bool {
        key == ESCAPE_KEY && modifiers.without(Modifiers::META) == Modifiers::EMERGENCY
    }

    /// Returns whether this engine contains rules that require a timer source.
    pub fn requires_timed_actions(&self) -> bool {
        self.rules.requires_timed_actions()
    }

    /// Returns the earliest pending input deadline, if one is active.
    pub fn next_deadline_ns(&self) -> Option<u64> {
        self.pending_tap_holds
            .values()
            .map(|pending| pending.deadline_ns)
            .chain(self.patterns.values().map(|pending| pending.deadline_ns))
            .min()
    }

    /// Releases every output held on behalf of a physical device.
    ///
    /// Pending Tap-Hold entries are discarded without emitting their tap action
    /// because device removal cannot be treated as an intentional short press.
    pub fn release_device(&mut self, device: DeviceId) -> ReleaseResult {
        self.cancel_actions();
        self.active_layers
            .retain(|entry| entry.source.device != device);
        self.layer_keys.retain(|key| key.device != device);
        self.patterns.remove(&device);
        self.chord_owners.retain(|key, _| key.device != device);
        self.consumed.retain(|key| key.device != device);
        self.release_actions.retain(|key, _| key.device != device);
        self.observed_down
            .retain(|physical_key| physical_key.device != device);
        self.paused_suppressed_keys
            .retain(|physical_key| physical_key.device != device);
        self.pending_tap_holds
            .retain(|physical_key, _| physical_key.device != device);
        let before = self.visible_modifiers();
        self.forwarded.remove(&device);
        let physical_keys: Vec<_> = self
            .active_mappings
            .keys()
            .copied()
            .filter(|physical_key| physical_key.device == device)
            .collect();
        let mut outputs = Vec::new();

        for physical_key in physical_keys {
            if let Some(held) = self.active_mappings.remove(&physical_key) {
                if let Ok(Some(output)) = self.release_main(held.key) {
                    outputs.push(output);
                }
            }
        }
        transition_modifiers(before, self.visible_modifiers(), &mut outputs);
        ReleaseResult { outputs }
    }

    /// Releases all currently held mapped outputs and clears device state.
    pub fn release_all(&mut self) -> ReleaseResult {
        self.cancel_actions();
        let mut outputs: Vec<_> = self
            .output_holders
            .keys()
            .copied()
            .filter(|key| !matches!(key.0, 0xe0..=0xe7))
            .map(|key| OutputKeyEvent {
                key,
                state: PressState::Up,
            })
            .collect();
        outputs.sort_unstable_by_key(|output| output.key);
        transition_modifiers(
            self.visible_modifiers(),
            self.physical_modifiers(),
            &mut outputs,
        );
        self.forwarded.clear();
        self.active_layers.clear();
        self.layer_keys.clear();
        self.release_actions.clear();
        self.patterns.clear();
        self.chord_owners.clear();
        self.consumed.clear();
        self.active_mappings.clear();
        self.pending_tap_holds.clear();
        self.output_holders.clear();
        self.observed_down.clear();
        self.paused_suppressed_keys.clear();
        ReleaseResult { outputs }
    }

    fn is_control_down(&self, key: PhysicalKey) -> bool {
        self.consumed.contains(&key)
            || self.layer_keys.contains(&key)
            || self.release_actions.contains_key(&key)
            || self.pending_tap_holds.contains_key(&key)
    }

    fn activate(&mut self, source: PhysicalKey, target: u8, mode: LayerMode, app: usize) {
        self.layer_keys.insert(source);
        if mode != LayerMode::Momentary {
            if let Some(index) = self.active_layers.iter().position(|entry| {
                entry.source.device == source.device
                    && entry.target == target
                    && entry.mode == mode
                    && entry.app == app
            }) {
                self.active_layers.remove(index);
                if mode == LayerMode::Toggle {
                    return;
                }
            }
        }
        self.active_layers.push(ActiveLayer {
            app,
            source,
            target,
            mode,
        });
    }

    /// 只读查询当前层和前台下的规则，不消费单次层，不模拟连发、逃生或待决长按。
    pub fn lookup_rule(&self, device: DeviceId, key: KeyCode) -> Option<RuleMatch> {
        self.lookup_with_modifiers(device, key, self.observed_modifiers(device).categories())
    }

    pub fn lookup_with_modifiers(
        &self,
        device: DeviceId,
        key: KeyCode,
        modifiers: Modifiers,
    ) -> Option<RuleMatch> {
        if Self::is_emergency_shortcut(key, modifiers) {
            return None;
        }
        self.lookup(
            PhysicalKey { device, key },
            modifiers,
            self.foreground.load(Ordering::Acquire),
        )
    }

    fn lookup(&self, key: PhysicalKey, modifiers: Modifiers, app: usize) -> Option<RuleMatch> {
        if self.paused {
            return None;
        }
        self.active_layers
            .iter()
            .rev()
            .filter(|entry| {
                entry.source.device == key.device && (entry.app == 0 || entry.app == app)
            })
            .find_map(|entry| {
                self.rules
                    .lookup(Some(entry.target), key.key, modifiers, app)
            })
            .or_else(|| self.rules.lookup(None, key.key, modifiers, app))
    }

    fn consume_one_shot(&mut self, key: PhysicalKey, app: usize, action: Option<MappingAction>) {
        // 单次层在下一次普通键首次按下后消费，包括透传键。
        if !matches!(key.key.0, 0xe0..=0xe7)
            && !matches!(
                action,
                Some(MappingAction::Layer { .. } | MappingAction::TapLayer { .. })
            )
        {
            self.active_layers.retain(|entry| {
                entry.source.device != key.device
                    || entry.mode != LayerMode::OneShot
                    || (entry.app != 0 && entry.app != app)
            });
        }
    }

    fn resolve_hold(
        &mut self,
        key: PhysicalKey,
        hold: Hold,
    ) -> Result<Vec<OutputKeyEvent>, EngineStateError> {
        match hold {
            Hold::Key(output) => Ok(self.press_output(key, output)?.outputs),
            Hold::Layer(target, app) => {
                self.activate(key, target, LayerMode::Momentary, app);
                Ok(Vec::new())
            }
        }
    }

    fn process_key_down(
        &mut self,
        physical_key: PhysicalKey,
        timestamp_ns: u64,
    ) -> Result<ProcessResult, EngineStateError> {
        if let Some(&HeldOutput {
            key: output_key, ..
        }) = self.active_mappings.get(&physical_key)
        {
            // HID 左右 Ctrl、Shift、Alt、GUI 只需一次按下。源键连发不能重发修饰状态。
            if matches!(output_key.0, 0xe0..=0xe7) {
                return Ok(suppress_with(Vec::new()));
            }
            // Repeated key-down events preserve the platform's normal key
            // repeat behavior without adding another output holder.
            return Ok(suppress_with(vec![OutputKeyEvent {
                key: output_key,
                state: PressState::Down,
            }]));
        }
        if self.pending_tap_holds.contains_key(&physical_key) {
            return Ok(suppress_with(Vec::new()));
        }

        let generation = self.generation.load(Ordering::Acquire);
        let app = self.foreground.load(Ordering::Acquire);
        let modifiers = if self.rules.needs_modifiers {
            self.observed_modifiers(physical_key.device).categories()
        } else {
            Modifiers::default()
        };
        let selected = self.lookup(physical_key, modifiers, app);
        self.consume_one_shot(physical_key, app, selected.map(|winner| winner.action));
        let Some(rule) = selected else {
            return Ok(forward_original());
        };
        if let MappingAction::AwaitPattern(kind, timeout_ns) = rule.action {
            self.patterns.insert(
                physical_key.device,
                PendingPattern {
                    slot: (rule.layer, physical_key.key, rule.modifiers, rule.app),
                    generation,
                    kind,
                    timeout_ns,
                    keys: vec![physical_key.key],
                    last_released: false,
                    deadline_ns: timestamp_ns.saturating_add(timeout_ns),
                },
            );
            return Ok(suppress_with([]));
        }
        self.apply_rule(physical_key, timestamp_ns, rule, generation)
    }

    fn apply_rule(
        &mut self,
        physical_key: PhysicalKey,
        timestamp_ns: u64,
        rule: RuleMatch,
        generation: usize,
    ) -> Result<ProcessResult, EngineStateError> {
        let RuleMatch {
            action,
            app,
            modifiers,
            ..
        } = rule;
        match action {
            MappingAction::Text | MappingAction::Command => {
                self.consumed.insert(physical_key);
                let mut result = suppress_with([]);
                result.action = Some(ActionTrigger {
                    rule_number: rule.rule_number,
                    generation,
                });
                Ok(result)
            }
            MappingAction::AwaitPattern(..) => unreachable!("前缀不能作为终结动作"),
            MappingAction::Layer { target, mode } => {
                self.activate(physical_key, target, mode, app);
                Ok(suppress_with(Vec::new()))
            }
            MappingAction::TapLayer {
                tap,
                target,
                timeout_ns,
                hold_on_other_key,
            } => {
                self.pending_tap_holds.insert(
                    physical_key,
                    PendingTapHold {
                        tap,
                        hold: Hold::Layer(target, app),
                        deadline_ns: timestamp_ns.saturating_add(timeout_ns),
                        hold_on_other_key,
                    },
                );
                Ok(suppress_with(Vec::new()))
            }
            MappingAction::OnRelease(output_key) => {
                self.release_actions.insert(physical_key, output_key);
                Ok(suppress_with(Vec::new()))
            }
            MappingAction::Key(output_key) => {
                self.press_combination(physical_key, output_key, modifiers, Modifiers::default())
            }
            MappingAction::Shortcut {
                key,
                modifiers: target,
            } => self.press_combination(physical_key, key, modifiers, target),
            MappingAction::TapHold(config) => {
                let deadline_ns = timestamp_ns.saturating_add(config.timeout_ns);
                self.pending_tap_holds.insert(
                    physical_key,
                    PendingTapHold {
                        tap: config.tap,
                        hold: Hold::Key(config.hold),
                        deadline_ns,
                        hold_on_other_key: config.hold_on_other_key,
                    },
                );
                Ok(suppress_with(Vec::new()))
            }
        }
    }

    fn process_key_up(
        &mut self,
        physical_key: PhysicalKey,
    ) -> Result<ProcessResult, EngineStateError> {
        if self.layer_keys.remove(&physical_key) {
            self.active_layers
                .retain(|entry| entry.mode != LayerMode::Momentary || entry.source != physical_key);
            return Ok(suppress_with(Vec::new()));
        }
        if let Some(tap) = self.release_actions.remove(&physical_key).or_else(|| {
            self.pending_tap_holds
                .remove(&physical_key)
                .map(|pending| pending.tap)
        }) {
            // 其他规则仍在持有目标时，不能用瞬时按键提前释放它。
            if self.output_holders.contains_key(&tap) || self.visible_modifiers().contains(tap) {
                return Ok(suppress_with(Vec::new()));
            }
            return Ok(suppress_with([
                OutputKeyEvent {
                    key: tap,
                    state: PressState::Down,
                },
                OutputKeyEvent {
                    key: tap,
                    state: PressState::Up,
                },
            ]));
        }

        if !self.active_mappings.contains_key(&physical_key) {
            // The key may have been pressed before the backend started or
            // before this mapping became active. Forwarding the unmatched up
            // avoids leaving the original physical key logically held.
            return Ok(forward_original());
        }

        let before = self.visible_modifiers();
        let held = self.active_mappings.remove(&physical_key).unwrap();
        let mut outputs = Vec::new();
        outputs.extend(self.release_main(held.key)?);
        transition_modifiers(before, self.visible_modifiers(), &mut outputs);
        Ok(suppress_with(outputs))
    }

    fn expire_until(&mut self, timestamp_ns: u64) -> Result<ProcessResult, EngineStateError> {
        let mut outputs = if self.patterns.is_empty() {
            Vec::new()
        } else {
            self.expire_patterns(timestamp_ns)?
        };
        outputs.extend(self.resolve_pending(|_, pending| pending.deadline_ns <= timestamp_ns)?);
        Ok(suppress_with(outputs))
    }

    fn resolve_for_other_key(
        &mut self,
        current_key: PhysicalKey,
    ) -> Result<Vec<OutputKeyEvent>, EngineStateError> {
        self.resolve_pending(|key, pending| key != current_key && pending.hold_on_other_key)
    }

    fn resolve_pending(
        &mut self,
        matches: impl Fn(PhysicalKey, &PendingTapHold) -> bool,
    ) -> Result<Vec<OutputKeyEvent>, EngineStateError> {
        let mut resolved: Vec<_> = self
            .pending_tap_holds
            .iter()
            .filter_map(|(&key, pending)| matches(key, pending).then_some(key))
            .collect();
        // 同一批到期的层按截止时间、设备和键码依次激活，避免哈希遍历顺序决定优先级。
        resolved.sort_unstable_by_key(|key| {
            (self.pending_tap_holds[key].deadline_ns, key.device, key.key)
        });
        let mut outputs = Vec::new();

        for physical_key in resolved {
            if let Some(pending) = self.pending_tap_holds.remove(&physical_key) {
                outputs.extend(self.resolve_hold(physical_key, pending.hold)?);
            }
        }

        Ok(outputs)
    }

    fn press_output(
        &mut self,
        physical_key: PhysicalKey,
        output_key: KeyCode,
    ) -> Result<ProcessResult, EngineStateError> {
        self.press_combination(
            physical_key,
            output_key,
            Modifiers::default(),
            Modifiers::default(),
        )
    }

    fn press_combination(
        &mut self,
        source: PhysicalKey,
        key: KeyCode,
        input: Modifiers,
        target: Modifiers,
    ) -> Result<ProcessResult, EngineStateError> {
        let before = self.visible_modifiers();
        let holders = self.output_holders.entry(key).or_default();
        *holders = holders
            .checked_add(1)
            .ok_or(EngineStateError::OutputReferenceCountOverflow(key))?;
        let first = *holders == 1;
        self.active_mappings.insert(
            source,
            HeldOutput {
                key,
                modifiers: target.select(before),
                masked: input.without(target).both_sides(),
            },
        );
        let mut outputs = Vec::new();
        transition_modifiers(before, self.visible_modifiers(), &mut outputs);
        if first && !matches!(key.0, 0xe0..=0xe7) {
            outputs.push(OutputKeyEvent {
                key,
                state: PressState::Down,
            });
        }
        Ok(suppress_with(outputs))
    }

    fn release_main(&mut self, key: KeyCode) -> Result<Option<OutputKeyEvent>, EngineStateError> {
        let holders = self
            .output_holders
            .get_mut(&key)
            .ok_or(EngineStateError::MissingOutputReference(key))?;
        *holders = holders
            .checked_sub(1)
            .ok_or(EngineStateError::MissingOutputReference(key))?;
        if *holders != 0 {
            return Ok(None);
        }
        self.output_holders.remove(&key);
        Ok((!matches!(key.0, 0xe0..=0xe7)).then_some(OutputKeyEvent {
            key,
            state: PressState::Up,
        }))
    }
}

fn transition_modifiers(
    before: ModifierKeys,
    after: ModifierKeys,
    outputs: &mut Vec<OutputKeyEvent>,
) {
    if before == after {
        return;
    }
    outputs.extend(
        before
            .without(after)
            .keys()
            .rev()
            .map(|key| OutputKeyEvent {
                key,
                state: PressState::Up,
            }),
    );
    outputs.extend(after.without(before).keys().map(|key| OutputKeyEvent {
        key,
        state: PressState::Down,
    }));
}

fn validate_action(
    source: KeyCode,
    input: Modifiers,
    action: MappingAction,
) -> Result<(), MappingError> {
    if !input.is_empty() && matches!(source.0, 0xe0..=0xe7) {
        return Err(MappingError::InvalidShortcut(source));
    }
    match action {
        MappingAction::AwaitPattern(..) => Err(MappingError::InvalidPattern(source)),
        MappingAction::Shortcut { key, modifiers }
            if modifiers.is_empty() || matches!(key.0, 0xe0..=0xe7) =>
        {
            Err(MappingError::InvalidShortcut(source))
        }
        MappingAction::Shortcut { key, modifiers } if key == source && modifiers == input => {
            Err(MappingError::IdentityMapping(source))
        }
        MappingAction::Key(output) if source == output && input.is_empty() => {
            Err(MappingError::IdentityMapping(source))
        }
        MappingAction::TapLayer { timeout_ns: 0, .. } => {
            Err(MappingError::ZeroTapHoldTimeout(source))
        }
        MappingAction::TapHold(config) if config.timeout_ns == 0 => {
            Err(MappingError::ZeroTapHoldTimeout(source))
        }
        _ => Ok(()),
    }
}

fn forward_original() -> ProcessResult {
    ProcessResult {
        action: None,
        original: OriginalDisposition::Forward,
        outputs: Vec::new(),
    }
}

fn suppress_with(outputs: impl IntoIterator<Item = OutputKeyEvent>) -> ProcessResult {
    ProcessResult {
        action: None,
        original: OriginalDisposition::Suppress,
        outputs: outputs.into_iter().collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use keybridge_model::MouseButton;

    const KEY_A: KeyCode = KeyCode(4);
    const KEY_B: KeyCode = KeyCode(5);
    const KEY_C: KeyCode = KeyCode(6);
    const DEVICE_ONE: DeviceId = DeviceId(1);
    const DEVICE_TWO: DeviceId = DeviceId(2);

    fn event(device: DeviceId, key: KeyCode, state: PressState, timestamp_ns: u64) -> InputEvent {
        InputEvent {
            device,
            input: InputCode::Key(key),
            state,
            timestamp_ns,
        }
    }

    fn engine() -> Engine {
        Engine::new([KeyMapping {
            from: KEY_A,
            to: KEY_B,
        }])
        .expect("test mapping should be valid")
    }

    fn tap_hold_engine(hold_on_other_key: bool) -> Engine {
        Engine::from_rules([KeyRule {
            from: KEY_A,
            action: MappingAction::TapHold(TapHoldMapping {
                tap: KEY_B,
                hold: KEY_C,
                timeout_ns: 100,
                hold_on_other_key,
            }),
        }])
        .expect("test tap-hold mapping should be valid")
    }

    #[test]
    fn unmapped_key_is_forwarded() {
        let result = engine()
            .process(event(DEVICE_ONE, KEY_C, PressState::Down, 0))
            .expect("engine state should remain valid");

        assert_eq!(result.original, OriginalDisposition::Forward);
        assert!(result.outputs.is_empty());
    }

    #[test]
    fn mapped_key_emits_balanced_down_and_up() {
        let mut engine = engine();

        let down = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 0))
            .expect("key-down should succeed");
        let up = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Up, 1))
            .expect("key-up should succeed");

        assert_eq!(down.original, OriginalDisposition::Suppress);
        assert_eq!(
            down.outputs,
            vec![OutputKeyEvent {
                key: KEY_B,
                state: PressState::Down
            }]
        );
        assert_eq!(up.original, OriginalDisposition::Suppress);
        assert_eq!(
            up.outputs,
            vec![OutputKeyEvent {
                key: KEY_B,
                state: PressState::Up
            }]
        );
    }

    #[test]
    fn shared_output_stays_down_until_every_device_releases_it() {
        let mut engine = engine();
        let first_down = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 0))
            .expect("first key-down should succeed");
        let second_down = engine
            .process(event(DEVICE_TWO, KEY_A, PressState::Down, 1))
            .expect("second key-down should succeed");
        let first_up = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Up, 2))
            .expect("first key-up should succeed");
        let second_up = engine
            .process(event(DEVICE_TWO, KEY_A, PressState::Up, 3))
            .expect("second key-up should succeed");

        assert_eq!(first_down.outputs[0].state, PressState::Down);
        assert!(second_down.outputs.is_empty());
        assert!(first_up.outputs.is_empty());
        assert_eq!(second_up.outputs[0].state, PressState::Up);
    }

    #[test]
    fn repeated_down_from_one_physical_key_preserves_repeat_without_extra_holder() {
        let mut engine = engine();
        let first_down = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 0))
            .expect("first key-down should succeed");
        let repeated_down = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 1))
            .expect("repeated key-down should succeed");
        let up = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Up, 2))
            .expect("key-up should succeed");

        assert_eq!(first_down.outputs[0].state, PressState::Down);
        assert_eq!(repeated_down.outputs[0].state, PressState::Down);
        assert_eq!(up.outputs[0].state, PressState::Up);
    }

    #[test]
    fn tap_hold_modifier_ignores_auto_repeat_until_release() {
        for modifier in 0xe0..=0xe7 {
            let key = KeyCode(modifier);
            let mut engine = Engine::from_rules([KeyRule {
                from: KEY_A,
                action: MappingAction::TapHold(TapHoldMapping {
                    tap: ESCAPE_KEY,
                    hold: key,
                    timeout_ns: 180,
                    hold_on_other_key: true,
                }),
            }])
            .unwrap();
            let press = |state, time| event(DEVICE_ONE, KEY_A, state, time);
            engine.process(press(PressState::Down, 0)).unwrap();
            assert_eq!(
                engine.tick(180).unwrap().outputs,
                [OutputKeyEvent {
                    key,
                    state: PressState::Down
                }]
            );
            for time in 181..201 {
                let repeated = engine.process(press(PressState::Down, time)).unwrap();
                assert_eq!(repeated.original, OriginalDisposition::Suppress);
                assert!(repeated.outputs.is_empty());
            }
            assert_eq!(
                engine.process(press(PressState::Up, 201)).unwrap().outputs,
                [OutputKeyEvent {
                    key,
                    state: PressState::Up
                }]
            );
            assert!(engine.release_all().outputs.is_empty());
        }
    }

    #[test]
    fn unmatched_key_up_is_forwarded() {
        let result = engine()
            .process(event(DEVICE_ONE, KEY_A, PressState::Up, 0))
            .expect("unmatched key-up should not corrupt state");

        assert_eq!(result.original, OriginalDisposition::Forward);
        assert!(result.outputs.is_empty());
    }

    #[test]
    fn mouse_button_is_not_changed_by_keyboard_mapping() {
        let mut engine = engine();
        let result = engine
            .process(InputEvent {
                device: DEVICE_ONE,
                input: InputCode::MouseButton(MouseButton::Middle),
                state: PressState::Down,
                timestamp_ns: 0,
            })
            .expect("mouse event should pass through");

        assert_eq!(result.original, OriginalDisposition::Forward);
        assert!(result.outputs.is_empty());
    }

    #[test]
    fn timer_deadline_exists_only_while_a_tap_hold_is_pending() {
        let mut engine = tap_hold_engine(false);
        assert!(engine.requires_timed_actions());
        assert_eq!(engine.next_deadline_ns(), None);

        engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 50))
            .expect("tap-hold down should succeed");
        assert_eq!(engine.next_deadline_ns(), Some(150));

        engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Up, 60))
            .expect("tap-hold up should succeed");
        assert_eq!(engine.next_deadline_ns(), None);
    }

    #[test]
    fn timer_deadline_advances_to_next_pending_device() {
        let mut engine = tap_hold_engine(false);
        engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 0))
            .expect("first tap-hold down should succeed");
        engine
            .process(event(DEVICE_TWO, KEY_A, PressState::Down, 20))
            .expect("second tap-hold down should succeed");
        assert_eq!(engine.next_deadline_ns(), Some(100));

        engine.tick(100).expect("first timer should resolve");
        assert_eq!(engine.next_deadline_ns(), Some(120));
    }

    #[test]
    fn tap_hold_releases_as_tap_before_deadline() {
        let mut engine = tap_hold_engine(false);
        let down = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 0))
            .expect("tap-hold down should succeed");
        let up = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Up, 99))
            .expect("tap-hold up should succeed");

        assert!(down.outputs.is_empty());
        assert_eq!(
            up.outputs,
            vec![
                OutputKeyEvent {
                    key: KEY_B,
                    state: PressState::Down
                },
                OutputKeyEvent {
                    key: KEY_B,
                    state: PressState::Up
                }
            ]
        );
    }

    #[test]
    fn tap_hold_tick_emits_hold_down_and_release_emits_hold_up() {
        let mut engine = tap_hold_engine(false);
        engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 0))
            .expect("tap-hold down should succeed");
        let hold = engine.tick(100).expect("timer should resolve");
        let up = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Up, 101))
            .expect("hold release should succeed");

        assert_eq!(
            hold.outputs,
            vec![OutputKeyEvent {
                key: KEY_C,
                state: PressState::Down
            }]
        );
        assert_eq!(
            up.outputs,
            vec![OutputKeyEvent {
                key: KEY_C,
                state: PressState::Up
            }]
        );
    }

    #[test]
    fn tap_hold_resolves_on_other_key_when_policy_requests_it() {
        let mut engine = tap_hold_engine(true);
        engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 0))
            .expect("tap-hold down should succeed");
        let other = engine
            .process(event(DEVICE_ONE, KEY_B, PressState::Down, 10))
            .expect("other key should succeed");

        assert_eq!(
            other.outputs,
            vec![OutputKeyEvent {
                key: KEY_C,
                state: PressState::Down
            }]
        );
    }

    #[test]
    fn tap_hold_does_not_resolve_on_other_key_when_policy_is_disabled() {
        let mut engine = tap_hold_engine(false);
        engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 0))
            .expect("tap-hold down should succeed");
        let other = engine
            .process(event(DEVICE_ONE, KEY_B, PressState::Down, 10))
            .expect("other key should succeed");

        assert!(other.outputs.is_empty());
    }

    #[test]
    fn release_device_discards_pending_tap_hold_without_tapping() {
        let mut engine = tap_hold_engine(false);
        engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 0))
            .expect("tap-hold down should succeed");

        let released = engine.release_device(DEVICE_ONE);
        let tick = engine.tick(100).expect("tick should succeed");

        assert!(released.outputs.is_empty());
        assert!(tick.outputs.is_empty());
    }

    #[test]
    fn release_all_emits_each_held_output_once_and_resets_state() {
        let mut engine = Engine::new([
            KeyMapping {
                from: KEY_A,
                to: KEY_B,
            },
            KeyMapping {
                from: KEY_C,
                to: KeyCode(7),
            },
        ])
        .expect("test mappings should be valid");
        engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 0))
            .expect("first key-down should succeed");
        engine
            .process(event(DEVICE_ONE, KEY_C, PressState::Down, 1))
            .expect("second key-down should succeed");
        engine
            .process(event(DEVICE_TWO, KEY_A, PressState::Down, 2))
            .expect("shared key-down should succeed");

        let released = engine.release_all();
        let next_up = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Up, 3))
            .expect("post-reset key-up should be forwarded");

        assert_eq!(released.outputs.len(), 2);
        assert!(
            released
                .outputs
                .iter()
                .all(|event| event.state == PressState::Up)
        );
        assert_eq!(next_up.original, OriginalDisposition::Forward);
    }

    #[test]
    fn pause_releases_held_outputs_and_forwards_until_resumed() {
        let mut engine = Engine::new([KeyMapping {
            from: KEY_A,
            to: KEY_B,
        }])
        .expect("mapping should be valid");
        let down = event(DEVICE_ONE, KEY_A, PressState::Down, 0);
        assert_eq!(engine.process(down).expect("down").outputs.len(), 1);

        let released = engine.pause();
        assert_eq!(
            released.outputs,
            vec![OutputKeyEvent {
                key: KEY_B,
                state: PressState::Up
            }]
        );
        assert!(engine.is_paused());
        let paused_down = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 1))
            .expect("repeated paused input");
        assert_eq!(paused_down.original, OriginalDisposition::Suppress);
        assert!(paused_down.outputs.is_empty());
        let unmapped_while_paused = engine
            .process(event(DEVICE_ONE, KEY_C, PressState::Down, 1))
            .expect("unmapped paused input");
        assert_eq!(unmapped_while_paused.original, OriginalDisposition::Forward);

        engine.resume();
        let resumed_down = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 2))
            .expect("resumed input");
        assert_eq!(resumed_down.original, OriginalDisposition::Suppress);
        assert_eq!(
            resumed_down.outputs,
            vec![OutputKeyEvent {
                key: KEY_B,
                state: PressState::Down
            }]
        );
    }

    #[test]
    fn emergency_escape_pauses_before_user_rules_and_releases_outputs() {
        let mut engine = Engine::new([
            KeyMapping {
                from: KEY_A,
                to: KEY_B,
            },
            KeyMapping {
                from: ESCAPE_KEY,
                to: KEY_C,
            },
        ])
        .expect("mapping should be valid");
        engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 0))
            .expect("held output should be created");
        for modifier in [LEFT_CONTROL, RIGHT_SHIFT, LEFT_ALT] {
            engine
                .process(event(DEVICE_ONE, modifier, PressState::Down, 1))
                .expect("modifier should be observed");
        }

        let emergency = engine
            .process(event(DEVICE_ONE, ESCAPE_KEY, PressState::Down, 2))
            .expect("emergency input should be handled");
        assert!(engine.is_paused());
        assert_eq!(emergency.original, OriginalDisposition::Forward);
        assert_eq!(
            emergency.outputs,
            vec![OutputKeyEvent {
                key: KEY_B,
                state: PressState::Up
            }]
        );
        let mapped_key_up = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Up, 3))
            .expect("paused key-up should be balanced");
        assert_eq!(mapped_key_up.original, OriginalDisposition::Suppress);
        assert!(mapped_key_up.outputs.is_empty());
        let after = engine
            .process(event(DEVICE_ONE, KEY_A, PressState::Down, 4))
            .expect("paused input should pass through");
        assert_eq!(after.original, OriginalDisposition::Forward);
        assert!(after.outputs.is_empty());
    }

    #[test]
    fn emergency_escape_replays_mapped_modifiers_then_releases_them() {
        let mut engine = Engine::new([
            KeyMapping {
                from: LEFT_CONTROL,
                to: KEY_A,
            },
            KeyMapping {
                from: LEFT_SHIFT,
                to: KEY_B,
            },
            KeyMapping {
                from: LEFT_ALT,
                to: KEY_C,
            },
        ])
        .expect("modifier mappings should be valid");
        for modifier in [LEFT_CONTROL, LEFT_SHIFT, LEFT_ALT] {
            let result = engine
                .process(event(DEVICE_ONE, modifier, PressState::Down, 0))
                .expect("mapped modifier should be suppressed");
            assert_eq!(result.original, OriginalDisposition::Suppress);
        }

        let emergency = engine
            .process(event(DEVICE_ONE, ESCAPE_KEY, PressState::Down, 1))
            .expect("emergency chord should be handled");
        assert_eq!(emergency.original, OriginalDisposition::Forward);
        for modifier in [LEFT_CONTROL, LEFT_SHIFT, LEFT_ALT] {
            assert!(emergency.outputs.contains(&OutputKeyEvent {
                key: modifier,
                state: PressState::Down
            }));
        }
        for mapped_output in [KEY_A, KEY_B, KEY_C] {
            assert!(emergency.outputs.contains(&OutputKeyEvent {
                key: mapped_output,
                state: PressState::Up
            }));
        }

        for modifier in [LEFT_CONTROL, LEFT_SHIFT, LEFT_ALT] {
            let released = engine
                .process(event(DEVICE_ONE, modifier, PressState::Up, 2))
                .expect("replayed modifier should release");
            assert_eq!(released.original, OriginalDisposition::Suppress);
            assert_eq!(
                released.outputs,
                vec![OutputKeyEvent {
                    key: modifier,
                    state: PressState::Up
                }]
            );
        }
    }

    #[test]
    fn duplicate_source_identity_and_invalid_tap_hold_mappings_are_rejected() {
        assert_eq!(
            Engine::from_rules([
                KeyRule {
                    from: KEY_A,
                    action: MappingAction::Key(KEY_B),
                },
                KeyRule {
                    from: KEY_A,
                    action: MappingAction::Key(KEY_C),
                },
            ])
            .err(),
            Some(MappingError::DuplicateSource(KEY_A))
        );
        assert_eq!(
            Engine::from_rules([KeyRule {
                from: KEY_A,
                action: MappingAction::Key(KEY_A),
            }])
            .err(),
            Some(MappingError::IdentityMapping(KEY_A))
        );
        assert_eq!(
            Engine::from_rules([KeyRule {
                from: KEY_A,
                action: MappingAction::TapHold(TapHoldMapping {
                    tap: KEY_B,
                    hold: KEY_C,
                    timeout_ns: 0,
                    hold_on_other_key: false,
                }),
            }])
            .err(),
            Some(MappingError::ZeroTapHoldTimeout(KEY_A))
        );
    }
}
