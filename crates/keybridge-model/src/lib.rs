//! Platform-independent input and output types shared by KeyBridge crates.

#![forbid(unsafe_code)]

/// Runtime identifier assigned to an input device by a platform backend.
///
/// This identifier is session-local. Persisted device matching belongs in the
/// configuration model and must use platform-specific stable identifiers.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DeviceId(pub u64);

/// A USB HID keyboard usage ID understood by the shared engine.
///
/// Platform backends translate native key codes to and from the keyboard
/// usage page (0x07). Persisted configuration and mapping rules must use this
/// platform-independent namespace, never a macOS virtual keycode or Windows
/// virtual-key value directly.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct KeyCode(pub u16);

/// A mouse button supported by the shared engine.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
    Other(u16),
}

/// A keyboard or mouse input that can participate in a rule.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum InputCode {
    Key(KeyCode),
    MouseButton(MouseButton),
}

/// Physical input transition.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum PressState {
    Down,
    Up,
}

/// Normalized event received from a platform input backend.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InputEvent {
    pub device: DeviceId,
    pub input: InputCode,
    pub state: PressState,
    /// Monotonic timestamp in nanoseconds from the platform backend.
    pub timestamp_ns: u64,
}

/// Key transition requested by the shared engine.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct OutputKeyEvent {
    pub key: KeyCode,
    pub state: PressState,
}
