export type ModifierName = "Primary" | "Ctrl" | "Shift" | "Alt" | "Meta";

export const ALL_MODIFIERS: ModifierName[] = [
  "Primary",
  "Ctrl",
  "Shift",
  "Alt",
  "Meta",
];

export interface Diagnostic {
  code: string;
  path: string;
  rule_number: number | null;
  line: number | null;
  column: number | null;
  message: string;
}

export interface UiError {
  kind: string;
  message: string;
  code: string | null;
  diagnostic: Diagnostic | null;
}

export interface Status {
  service: string;
  capture: string;
  power: string;
  devices: string;
  profile: string;
  schema_version: number;
  active_revision: string;
  watcher_healthy: boolean;
  reload_error: string | null;
  paused: boolean;
}

export interface Capabilities {
  platform: string;
  keyboard: boolean;
  mouse: boolean;
  device_rules: boolean;
  capture_verifiable: boolean;
  caps_lock_via_f18: boolean;
}

export interface Permissions {
  listen: boolean | null;
  post: boolean | null;
  accessibility: boolean | null;
}

export interface AppAlias {
  macos: string[];
  windows: string[];
}

export interface Program {
  program: string;
  args: string[];
}

export interface CommandTargets {
  macos: Program | null;
  windows: Program | null;
}

export type ActionDocument =
  | { type: "key"; to: number }
  | { type: "shortcut"; to: number; modifiers: string[] }
  | {
      type: "tap_hold";
      tap: number;
      hold: number;
      timeout_ms: number;
      hold_on_other_key: boolean;
    }
  | {
      type: "tap_layer";
      tap: number;
      target: number;
      timeout_ms: number;
      hold_on_other_key: boolean;
    }
  | { type: "momentary"; target: number }
  | { type: "toggle"; target: number }
  | { type: "one_shot"; target: number }
  | { type: "on_release"; to: number }
  | { type: "text"; text: string }
  | { type: "command"; name: string };

export interface RuleDocument {
  app: string | null;
  priority: number;
  layer: number | null;
  from: number | null;
  chord: number[] | null;
  sequence: number[] | null;
  timeout_ms: number | null;
  modifiers: string[];
  action: ActionDocument;
}

export interface ConfigDocument {
  schema_version: number;
  profile: string;
  apps: Record<string, AppAlias>;
  commands: Record<string, CommandTargets>;
  rules: RuleDocument[];
}

export interface ConfigPayload {
  source: string;
  active_revision: string;
  disk_revision: string | null;
  disk_source: string | null;
  document: ConfigDocument | null;
  parse_diagnostic: Diagnostic | null;
}

export interface DaemonSnapshot {
  endpoint: string;
  status: Status;
  capabilities: Capabilities;
  permissions: Permissions;
  config: ConfigPayload;
}

export interface ValidateOutcome {
  valid: boolean;
  revision: string | null;
  document: ConfigDocument | null;
  diagnostic: Diagnostic | null;
}

export type ApplyOutcome =
  | { outcome: "applied"; revision: string }
  | { outcome: "invalid"; diagnostic: Diagnostic }
  | { outcome: "conflict" };

export interface DocumentEditOutcome {
  source: string;
  revision: string;
  diagnostic: Diagnostic | null;
}

export interface DocumentParseOutcome {
  document: ConfigDocument | null;
  diagnostic: Diagnostic | null;
}

export type PreviewResult =
  | { rule: { rule_number: number; app_specific: boolean; priority: number } }
  | { pending: { kind: string; timeout_ms: number } }
  | "forward"
  | "emergency_pause";

export interface ConnectionPayload {
  connected: boolean;
  endpoint: string;
  reason: string | null;
}

export type DaemonEvent =
  | {
      health: {
        service: string;
        capture: string;
        watcher_healthy: boolean;
        reload_failed: boolean;
      };
    }
  | { applied: { revision: string } }
  | "reload_rejected"
  | { dropped: { count: number } };

export interface ActivityEntry {
  id: number;
  time: string;
  level: "info" | "success" | "warn" | "error";
  text: string;
}

export type PermissionTarget = "listen" | "accessibility";

export interface OpenSettingsOutcome {
  opened: boolean;
  requires_manual_guide: boolean;
  platform: string;
  target: string;
  message: string;
}
