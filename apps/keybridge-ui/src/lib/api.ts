import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";
import type {
  ApplyOutcome,
  Capabilities,
  ConfigDocument,
  ConfigPayload,
  ConnectionPayload,
  DaemonEvent,
  DaemonSnapshot,
  DocumentEditOutcome,
  DocumentParseOutcome,
  OpenSettingsOutcome,
  Permissions,
  PermissionTarget,
  PreviewResult,
  Status,
  UiError,
  ValidateOutcome,
} from "./types";

export const CONNECTION_EVENT = "keybridge://connection";
export const DAEMON_EVENT = "keybridge://daemon-event";

export function isTauriRuntime(): boolean {
  return typeof window !== "undefined" && "__TAURI_INTERNALS__" in window;
}

export function normalizeUiError(err: unknown): UiError {
  if (err && typeof err === "object" && "message" in err && "kind" in err) {
    return err as UiError;
  }
  if (typeof err === "string") {
    return { kind: "unknown", message: err, code: null, diagnostic: null };
  }
  if (err instanceof Error) {
    return { kind: "unknown", message: err.message, code: null, diagnostic: null };
  }
  return { kind: "unknown", message: "发生未知错误", code: null, diagnostic: null };
}

export async function getSnapshot(): Promise<DaemonSnapshot> {
  return invoke<DaemonSnapshot>("get_snapshot");
}

export async function getStatus(): Promise<Status> {
  return invoke<Status>("get_status");
}

export async function getCapabilities(): Promise<Capabilities> {
  return invoke<Capabilities>("get_capabilities");
}

export async function getPermissions(): Promise<Permissions> {
  return invoke<Permissions>("get_permissions");
}

export async function getConfig(): Promise<ConfigPayload> {
  return invoke<ConfigPayload>("get_config");
}

export async function pauseDaemon(): Promise<Status> {
  return invoke<Status>("pause_daemon");
}

export async function resumeDaemon(): Promise<Status> {
  return invoke<Status>("resume_daemon");
}

export async function validateConfig(source: string): Promise<ValidateOutcome> {
  return invoke<ValidateOutcome>("validate_config", { source });
}

export async function applyConfig(
  expectedRevision: string,
  source: string,
): Promise<ApplyOutcome> {
  return invoke<ApplyOutcome>("apply_config", {
    expectedRevision,
    source,
  });
}

export async function previewRule(params: {
  key: number;
  modifiers: string[];
  appId: string | null;
  source: string | null;
}): Promise<PreviewResult> {
  return invoke<PreviewResult>("preview_rule", {
    key: params.key,
    modifiers: params.modifiers,
    appId: params.appId,
    source: params.source,
  });
}

export async function parseConfigDocument(
  source: string,
): Promise<DocumentParseOutcome> {
  return invoke<DocumentParseOutcome>("parse_config_document", { source });
}

export async function applyDocumentEdit(
  originalSource: string,
  document: ConfigDocument,
): Promise<DocumentEditOutcome> {
  return invoke<DocumentEditOutcome>("apply_document_edit", {
    originalSource,
    document,
  });
}

export async function openPermissionSettings(
  target: PermissionTarget,
): Promise<OpenSettingsOutcome> {
  return invoke<OpenSettingsOutcome>("open_permission_settings", { target });
}

export async function reconnectEvents(): Promise<void> {
  return invoke<void>("reconnect_events");
}

export async function onConnectionEvent(
  handler: (payload: ConnectionPayload) => void,
): Promise<UnlistenFn> {
  return listen<ConnectionPayload>(CONNECTION_EVENT, (event) => {
    handler(event.payload);
  });
}

export async function onDaemonEvent(
  handler: (payload: DaemonEvent) => void,
): Promise<UnlistenFn> {
  return listen<DaemonEvent>(DAEMON_EVENT, (event) => {
    handler(event.payload);
  });
}
