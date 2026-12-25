//! 规则只比较修饰键类别，输出所有权和物理状态保留左右侧。
use keybridge_model::{KeyCode, PressState};
use std::fmt;

#[derive(Clone, Copy, Default, Eq, Hash, PartialEq)]
pub struct Modifiers(u8);

impl Modifiers {
    pub const CTRL: Self = Self(1);
    pub const SHIFT: Self = Self(2);
    pub const ALT: Self = Self(4);
    pub const META: Self = Self(8);
    pub(crate) const EMERGENCY: Self = Self(Self::CTRL.0 | Self::ALT.0 | Self::SHIFT.0);

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }

    pub fn insert(&mut self, modifier: Self) -> bool {
        let previous = self.0;
        self.0 |= modifier.0;
        self.0 != previous
    }

    pub(crate) fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub(crate) fn both_sides(self) -> ModifierKeys {
        ModifierKeys(self.0 | self.0 << 4)
    }

    // 已按住右侧时复用右侧，避免额外按下左侧。
    pub(crate) fn select(self, held: ModifierKeys) -> ModifierKeys {
        let right = (held.0 >> 4) & !held.0 & self.0;
        ModifierKeys((self.0 & !right) | (right << 4))
    }
}

impl fmt::Debug for Modifiers {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut names = f.debug_list();
        for (i, name) in ["Ctrl", "Shift", "Alt", "Meta"].iter().enumerate() {
            if self.0 & (1 << i) != 0 {
                names.entry(name);
            }
        }
        names.finish()
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct ModifierKeys(u8);

impl ModifierKeys {
    pub fn from_key(key: KeyCode) -> Self {
        match key.0 {
            0xe0..=0xe7 => Self(1 << (key.0 - 0xe0)),
            _ => Self::default(),
        }
    }

    pub fn categories(self) -> Modifiers {
        Modifiers((self.0 | self.0 >> 4) & 15)
    }

    pub fn contains(self, key: KeyCode) -> bool {
        self.0 & Self::from_key(key).0 != 0
    }

    pub fn with(self, key: KeyCode, state: PressState) -> Self {
        let bit = Self::from_key(key);
        match state {
            PressState::Down => self.union(bit),
            PressState::Up => self.without(bit),
        }
    }

    pub fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub fn without(self, other: Self) -> Self {
        Self(self.0 & !other.0)
    }

    pub fn keys(self) -> impl DoubleEndedIterator<Item = KeyCode> {
        (0xe0..=0xe7)
            .map(KeyCode)
            .filter(move |&key| self.contains(key))
    }
}
