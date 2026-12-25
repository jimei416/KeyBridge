//! Platform-independent lifecycle state machine and health model for the macOS backend.

#![forbid(unsafe_code)]

use std::time::Duration;

use super::MacBackendError;

/// Snapshot of the macOS privacy permissions relevant to session-level keyboard capture.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MacPermissionStatus {
    pub listen_event_access: bool,
    pub post_event_access: bool,
    pub accessibility_trusted: bool,
}

impl MacPermissionStatus {
    /// Returns whether the process likely has permission to install a keyboard event tap.
    ///
    /// Actual entitlement requirements vary by macOS version, signing identity,
    /// and launch context, so callers must still treat `CGEventTapCreate` as the
    /// final source of truth.
    pub fn capture_likely_permitted(self) -> bool {
        self.accessibility_trusted || self.listen_event_access
    }
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum PowerState {
    #[default]
    Awake,
    Sleeping,
    Waking,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum DeviceEnumerationState {
    #[default]
    NotStarted,
    Enumerated {
        keyboard_count: usize,
    },
    Unavailable {
        io_return: i32,
    },
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RecoveryReason {
    TapDisabledByTimeout,
    TapDisabledByUserInput,
    SystemWake,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum SafePauseReason {
    EmergencyEscape,
    ReleaseVerificationFailed,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FailureReason {
    TapUnavailable,
    RecoveryExhausted,
    EngineError,
    OutputInjectionFailed,
    ThreadFailed,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub enum CaptureState {
    #[default]
    Starting,
    Active,
    Sleeping,
    Recovering {
        attempt: u32,
        max_attempts: u32,
        reason: RecoveryReason,
    },
    PermissionDenied,
    SafePaused {
        reason: SafePauseReason,
    },
    Stopped,
    Failed {
        reason: FailureReason,
    },
}

/// Structured runtime health snapshot for the macOS keyboard backend.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MacBackendHealth {
    pub capture: CaptureState,
    pub power: PowerState,
    pub devices: DeviceEnumerationState,
    pub permissions: MacPermissionStatus,
    pub uptime: Duration,
    pub last_valid_event_since_start: Option<Duration>,
    pub processed_events: u64,
    pub tap_creations: u64,
    pub tap_teardowns: u64,
    pub tap_recreations: u64,
    pub sleep_cycles: u64,
    pub wake_cycles: u64,
    pub device_removals: u64,
    pub release_failures: u64,
}

impl MacBackendHealth {
    pub fn is_capturing(&self) -> bool {
        matches!(self.capture, CaptureState::Active)
    }

    pub fn last_valid_event_age(&self) -> Option<Duration> {
        self.last_valid_event_since_start
            .map(|ts| self.uptime.saturating_sub(ts))
    }
}

/// Result of a one-shot macOS backend environment probe.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct MacDiagnostics {
    pub permissions: MacPermissionStatus,
    pub devices: DeviceEnumerationState,
    pub power_notifier_ok: bool,
    pub event_tap_ok: bool,
    pub tap_teardown_balanced: bool,
    pub note: String,
}

/// Bounded retry policy for recreating disabled or waking event taps.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct BackoffPolicy {
    pub delays_ms: &'static [u64],
    pub stable_active_window: Duration,
}

impl BackoffPolicy {
    pub const DEFAULT: Self = Self {
        delays_ms: &[100, 250, 500, 1000, 2000],
        stable_active_window: Duration::from_secs(5),
    };

    pub fn max_attempts(self) -> u32 {
        u32::try_from(self.delays_ms.len()).unwrap_or(u32::MAX)
    }

    pub fn delay_for_attempt(self, attempt: u32) -> Option<Duration> {
        let index = attempt.checked_sub(1)? as usize;
        let ms = *self.delays_ms.get(index)?;
        Some(Duration::from_millis(ms))
    }
}

impl Default for BackoffPolicy {
    fn default() -> Self {
        Self::DEFAULT
    }
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum LifecycleDecision {
    WaitForEvents,
    RecreateAfter(Duration),
    EnterPassthroughPark,
    Exit(Result<(), MacBackendError>),
}

/// Deterministic state machine governing tap recovery, power transitions, and safe pauses.
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
#[derive(Clone, Debug)]
pub(crate) struct MacLifecycleMachine {
    capture: CaptureState,
    power: PowerState,
    devices: DeviceEnumerationState,
    permissions: MacPermissionStatus,
    policy: BackoffPolicy,
    tap_activated_at: Option<Duration>,
    recovery_attempt: u32,
    ever_activated: bool,
    tap_creations: u64,
    tap_teardowns: u64,
    tap_recreations: u64,
    sleep_cycles: u64,
    wake_cycles: u64,
    device_removals: u64,
    release_failures: u64,
}

#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
impl MacLifecycleMachine {
    pub(crate) fn new(policy: BackoffPolicy) -> Self {
        Self {
            capture: CaptureState::Starting,
            power: PowerState::Awake,
            devices: DeviceEnumerationState::NotStarted,
            permissions: MacPermissionStatus::default(),
            policy,
            tap_activated_at: None,
            recovery_attempt: 0,
            ever_activated: false,
            tap_creations: 0,
            tap_teardowns: 0,
            tap_recreations: 0,
            sleep_cycles: 0,
            wake_cycles: 0,
            device_removals: 0,
            release_failures: 0,
        }
    }

    pub(crate) fn set_permissions(&mut self, permissions: MacPermissionStatus) {
        self.permissions = permissions;
    }

    pub(crate) fn set_devices(&mut self, devices: DeviceEnumerationState) {
        self.devices = devices;
    }

    pub(crate) fn on_tap_created(&mut self, now: Duration) {
        self.tap_creations = self.tap_creations.saturating_add(1);
        if self.ever_activated {
            self.tap_recreations = self.tap_recreations.saturating_add(1);
        } else {
            self.ever_activated = true;
        }
        self.tap_activated_at = Some(now);
        self.capture = CaptureState::Active;
    }

    pub(crate) fn on_tap_torn_down(&mut self) {
        self.tap_teardowns = self.tap_teardowns.saturating_add(1);
    }

    pub(crate) fn on_tap_disabled(
        &mut self,
        reason: RecoveryReason,
        now: Duration,
        release_ok: bool,
        permissions: MacPermissionStatus,
    ) -> LifecycleDecision {
        self.permissions = permissions;
        if !release_ok {
            return self.enter_release_failure_pause();
        }
        if !permissions.capture_likely_permitted() {
            self.capture = CaptureState::PermissionDenied;
            return LifecycleDecision::EnterPassthroughPark;
        }
        if self.tap_activated_at.is_some_and(|activated| {
            now.saturating_sub(activated) >= self.policy.stable_active_window
        }) {
            self.recovery_attempt = 0;
        }
        self.schedule_recovery(reason)
    }

    pub(crate) fn on_tap_create_failed(
        &mut self,
        reason: RecoveryReason,
        permissions: MacPermissionStatus,
    ) -> LifecycleDecision {
        self.permissions = permissions;
        if !permissions.capture_likely_permitted() {
            self.capture = CaptureState::PermissionDenied;
            return LifecycleDecision::EnterPassthroughPark;
        }
        self.schedule_recovery(reason)
    }

    pub(crate) fn on_system_will_sleep(&mut self, release_ok: bool) {
        self.power = PowerState::Sleeping;
        self.sleep_cycles = self.sleep_cycles.saturating_add(1);
        if !release_ok {
            self.release_failures = self.release_failures.saturating_add(1);
            self.capture = CaptureState::SafePaused {
                reason: SafePauseReason::ReleaseVerificationFailed,
            };
        } else if !matches!(
            self.capture,
            CaptureState::SafePaused {
                reason: SafePauseReason::ReleaseVerificationFailed
            }
        ) {
            self.capture = CaptureState::Sleeping;
        }
    }

    pub(crate) fn on_system_will_power_on(&mut self) {
        self.power = PowerState::Waking;
    }

    pub(crate) fn on_system_wake(
        &mut self,
        is_full_wake: bool,
        permissions: MacPermissionStatus,
    ) -> LifecycleDecision {
        self.power = PowerState::Awake;
        if is_full_wake {
            self.wake_cycles = self.wake_cycles.saturating_add(1);
        }
        self.permissions = permissions;

        if matches!(
            self.capture,
            CaptureState::SafePaused {
                reason: SafePauseReason::ReleaseVerificationFailed
            }
        ) {
            return LifecycleDecision::EnterPassthroughPark;
        }

        self.recovery_attempt = 0;
        if !permissions.capture_likely_permitted() {
            self.capture = CaptureState::PermissionDenied;
            return LifecycleDecision::EnterPassthroughPark;
        }

        self.recovery_attempt = 1;
        let max_attempts = self.policy.max_attempts();
        self.capture = CaptureState::Recovering {
            attempt: 1,
            max_attempts,
            reason: RecoveryReason::SystemWake,
        };
        let delay = self.policy.delay_for_attempt(1).unwrap_or(Duration::ZERO);
        LifecycleDecision::RecreateAfter(delay)
    }

    pub(crate) fn on_device_removed(&mut self, release_ok: bool) -> LifecycleDecision {
        self.device_removals = self.device_removals.saturating_add(1);
        if !release_ok {
            return self.enter_release_failure_pause();
        }
        LifecycleDecision::WaitForEvents
    }

    pub(crate) fn on_fatal(
        &mut self,
        reason: FailureReason,
        release_ok: bool,
    ) -> LifecycleDecision {
        if !release_ok {
            return self.enter_release_failure_pause();
        }
        self.capture = CaptureState::Failed { reason };
        LifecycleDecision::Exit(Err(MacBackendError::BackendFailed))
    }

    pub(crate) fn on_stop(&mut self) {
        if !matches!(self.capture, CaptureState::Failed { .. }) {
            self.capture = CaptureState::Stopped;
        }
    }

    pub(crate) fn snapshot(
        &self,
        uptime: Duration,
        last_valid_event_since_start: Option<Duration>,
        processed_events: u64,
        emergency_paused: bool,
    ) -> MacBackendHealth {
        let capture = if emergency_paused && matches!(self.capture, CaptureState::Active) {
            CaptureState::SafePaused {
                reason: SafePauseReason::EmergencyEscape,
            }
        } else {
            self.capture
        };
        MacBackendHealth {
            capture,
            power: self.power,
            devices: self.devices,
            permissions: self.permissions,
            uptime,
            last_valid_event_since_start,
            processed_events,
            tap_creations: self.tap_creations,
            tap_teardowns: self.tap_teardowns,
            tap_recreations: self.tap_recreations,
            sleep_cycles: self.sleep_cycles,
            wake_cycles: self.wake_cycles,
            device_removals: self.device_removals,
            release_failures: self.release_failures,
        }
    }

    fn enter_release_failure_pause(&mut self) -> LifecycleDecision {
        self.release_failures = self.release_failures.saturating_add(1);
        self.capture = CaptureState::SafePaused {
            reason: SafePauseReason::ReleaseVerificationFailed,
        };
        LifecycleDecision::EnterPassthroughPark
    }

    fn schedule_recovery(&mut self, reason: RecoveryReason) -> LifecycleDecision {
        self.recovery_attempt = self.recovery_attempt.saturating_add(1);
        if let Some(delay) = self.policy.delay_for_attempt(self.recovery_attempt) {
            self.capture = CaptureState::Recovering {
                attempt: self.recovery_attempt,
                max_attempts: self.policy.max_attempts(),
                reason,
            };
            LifecycleDecision::RecreateAfter(delay)
        } else {
            self.capture = CaptureState::Failed {
                reason: FailureReason::RecoveryExhausted,
            };
            LifecycleDecision::Exit(Err(MacBackendError::RecoveryExhausted))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn permitted() -> MacPermissionStatus {
        MacPermissionStatus {
            listen_event_access: true,
            post_event_access: true,
            accessibility_trusted: true,
        }
    }

    fn denied() -> MacPermissionStatus {
        MacPermissionStatus::default()
    }

    #[test]
    fn stable_active_tap_recovers_and_resets_backoff() {
        let policy = BackoffPolicy {
            delays_ms: &[100, 250],
            stable_active_window: Duration::from_secs(5),
        };
        let mut machine = MacLifecycleMachine::new(policy);
        machine.on_tap_created(Duration::from_secs(0));

        // First disable within the stable window advances attempt to 1.
        let d1 = machine.on_tap_disabled(
            RecoveryReason::TapDisabledByTimeout,
            Duration::from_secs(1),
            true,
            permitted(),
        );
        assert_eq!(
            d1,
            LifecycleDecision::RecreateAfter(Duration::from_millis(100))
        );
        machine.on_tap_torn_down();
        machine.on_tap_created(Duration::from_secs(2));

        // Disable after running cleanly past stable_active_window resets to attempt 1.
        let d2 = machine.on_tap_disabled(
            RecoveryReason::TapDisabledByTimeout,
            Duration::from_secs(10),
            true,
            permitted(),
        );
        assert_eq!(
            d2,
            LifecycleDecision::RecreateAfter(Duration::from_millis(100))
        );
        let snap = machine.snapshot(
            Duration::from_secs(10),
            Some(Duration::from_secs(9)),
            42,
            false,
        );
        assert_eq!(snap.tap_creations, 2);
        assert_eq!(snap.tap_teardowns, 1);
        assert_eq!(snap.tap_recreations, 1);
        assert_eq!(snap.last_valid_event_age(), Some(Duration::from_secs(1)));
        assert_eq!(
            snap.capture,
            CaptureState::Recovering {
                attempt: 1,
                max_attempts: 2,
                reason: RecoveryReason::TapDisabledByTimeout,
            }
        );
    }

    #[test]
    fn rapid_flapping_exhausts_backoff_and_fails() {
        let policy = BackoffPolicy {
            delays_ms: &[50, 100],
            stable_active_window: Duration::from_secs(5),
        };
        let mut machine = MacLifecycleMachine::new(policy);
        machine.on_tap_created(Duration::from_secs(0));

        assert_eq!(
            machine.on_tap_disabled(
                RecoveryReason::TapDisabledByTimeout,
                Duration::from_millis(100),
                true,
                permitted(),
            ),
            LifecycleDecision::RecreateAfter(Duration::from_millis(50))
        );
        machine.on_tap_torn_down();
        machine.on_tap_created(Duration::from_millis(150));

        assert_eq!(
            machine.on_tap_disabled(
                RecoveryReason::TapDisabledByUserInput,
                Duration::from_millis(200),
                true,
                permitted(),
            ),
            LifecycleDecision::RecreateAfter(Duration::from_millis(100))
        );
        machine.on_tap_torn_down();
        machine.on_tap_created(Duration::from_millis(300));

        assert_eq!(
            machine.on_tap_disabled(
                RecoveryReason::TapDisabledByTimeout,
                Duration::from_millis(350),
                true,
                permitted(),
            ),
            LifecycleDecision::Exit(Err(MacBackendError::RecoveryExhausted))
        );
        let snap = machine.snapshot(Duration::from_millis(350), None, 0, false);
        assert_eq!(
            snap.capture,
            CaptureState::Failed {
                reason: FailureReason::RecoveryExhausted
            }
        );
    }

    #[test]
    fn missing_permissions_parks_without_spinning() {
        let mut machine = MacLifecycleMachine::new(BackoffPolicy::DEFAULT);
        machine.on_tap_created(Duration::from_secs(0));

        let decision = machine.on_tap_disabled(
            RecoveryReason::TapDisabledByTimeout,
            Duration::from_secs(1),
            true,
            denied(),
        );
        assert_eq!(decision, LifecycleDecision::EnterPassthroughPark);
        let snap = machine.snapshot(Duration::from_secs(1), None, 0, false);
        assert_eq!(snap.capture, CaptureState::PermissionDenied);
        assert!(!snap.is_capturing());
    }

    #[test]
    fn release_failure_pauses_safely_and_does_not_resume_on_wake() {
        let mut machine = MacLifecycleMachine::new(BackoffPolicy::DEFAULT);
        machine.on_tap_created(Duration::from_secs(0));

        // Failure on disable.
        let decision = machine.on_tap_disabled(
            RecoveryReason::TapDisabledByTimeout,
            Duration::from_secs(1),
            false,
            permitted(),
        );
        assert_eq!(decision, LifecycleDecision::EnterPassthroughPark);
        machine.on_system_will_sleep(true);
        machine.on_system_will_power_on();
        let wake_decision = machine.on_system_wake(true, permitted());
        assert_eq!(wake_decision, LifecycleDecision::EnterPassthroughPark);

        let snap = machine.snapshot(Duration::from_secs(5), None, 0, false);
        assert_eq!(snap.release_failures, 1);
        assert_eq!(
            snap.capture,
            CaptureState::SafePaused {
                reason: SafePauseReason::ReleaseVerificationFailed
            }
        );

        // Failure on sleep and device removal also park safely.
        let mut sleep_machine = MacLifecycleMachine::new(BackoffPolicy::DEFAULT);
        sleep_machine.on_tap_created(Duration::from_secs(0));
        sleep_machine.on_system_will_sleep(false);
        assert_eq!(
            sleep_machine.on_system_wake(true, permitted()),
            LifecycleDecision::EnterPassthroughPark
        );
        assert_eq!(
            sleep_machine
                .snapshot(Duration::from_secs(2), None, 0, false)
                .release_failures,
            1
        );

        let mut device_machine = MacLifecycleMachine::new(BackoffPolicy::DEFAULT);
        device_machine.on_tap_created(Duration::from_secs(0));
        assert_eq!(
            device_machine.on_device_removed(false),
            LifecycleDecision::EnterPassthroughPark
        );
        assert_eq!(
            device_machine
                .snapshot(Duration::from_secs(2), None, 0, false)
                .device_removals,
            1
        );
    }

    #[test]
    fn repeated_sleep_wake_cycles_track_counts_and_balance_taps() {
        let mut machine = MacLifecycleMachine::new(BackoffPolicy::DEFAULT);
        machine.on_tap_created(Duration::from_secs(0));

        for cycle in 1..=3u64 {
            machine.on_tap_torn_down();
            machine.on_system_will_sleep(true);
            assert_eq!(
                machine
                    .snapshot(Duration::from_secs(cycle * 10), None, 0, false)
                    .power,
                PowerState::Sleeping
            );
            machine.on_system_will_power_on();
            assert_eq!(
                machine
                    .snapshot(Duration::from_secs(cycle * 10 + 1), None, 0, false)
                    .power,
                PowerState::Waking
            );
            let decision = machine.on_system_wake(true, permitted());
            assert_eq!(
                decision,
                LifecycleDecision::RecreateAfter(Duration::from_millis(100))
            );
            machine.on_tap_created(Duration::from_secs(cycle * 10 + 2));
        }

        machine.on_tap_torn_down();
        machine.on_stop();
        let snap = machine.snapshot(Duration::from_secs(40), None, 0, false);
        assert_eq!(snap.sleep_cycles, 3);
        assert_eq!(snap.wake_cycles, 3);
        assert_eq!(snap.tap_creations, snap.tap_teardowns);
        assert_eq!(snap.tap_recreations, 3);
        assert_eq!(snap.capture, CaptureState::Stopped);
        assert_eq!(snap.power, PowerState::Awake);
    }

    #[test]
    fn emergency_escape_atomic_overrides_active_in_snapshot() {
        let mut machine = MacLifecycleMachine::new(BackoffPolicy::DEFAULT);
        machine.on_tap_created(Duration::from_secs(0));

        let active = machine.snapshot(Duration::from_secs(2), None, 5, false);
        assert_eq!(active.capture, CaptureState::Active);
        assert!(active.is_capturing());

        let paused = machine.snapshot(Duration::from_secs(2), None, 5, true);
        assert_eq!(
            paused.capture,
            CaptureState::SafePaused {
                reason: SafePauseReason::EmergencyEscape
            }
        );
        assert!(!paused.is_capturing());
    }

    #[test]
    fn metadata_and_failure_transitions_update_health() {
        let mut machine = MacLifecycleMachine::new(BackoffPolicy {
            delays_ms: &[50],
            stable_active_window: Duration::from_secs(5),
        });
        machine.set_permissions(permitted());
        machine.set_devices(DeviceEnumerationState::Enumerated { keyboard_count: 2 });
        let d = machine.on_tap_create_failed(RecoveryReason::SystemWake, permitted());
        assert_eq!(
            d,
            LifecycleDecision::RecreateAfter(Duration::from_millis(50))
        );
        assert_eq!(
            machine.on_tap_create_failed(RecoveryReason::SystemWake, permitted()),
            LifecycleDecision::Exit(Err(MacBackendError::RecoveryExhausted))
        );

        let mut fatal_machine = MacLifecycleMachine::new(BackoffPolicy::DEFAULT);
        fatal_machine.on_tap_created(Duration::from_secs(0));
        assert_eq!(
            fatal_machine.on_fatal(FailureReason::OutputInjectionFailed, true),
            LifecycleDecision::Exit(Err(MacBackendError::BackendFailed))
        );
        let snap = fatal_machine.snapshot(Duration::from_secs(1), None, 0, false);
        assert_eq!(
            snap.capture,
            CaptureState::Failed {
                reason: FailureReason::OutputInjectionFailed
            }
        );
        fatal_machine.on_stop();
        assert_eq!(
            fatal_machine
                .snapshot(Duration::from_secs(1), None, 0, false)
                .capture,
            CaptureState::Failed {
                reason: FailureReason::OutputInjectionFailed
            }
        );
    }
}
