import { domCodeToHid, isModifierHidCode } from "./hid";
import type { ModifierName } from "./types";

export interface RecordedKeyInput {
  code: string;
  ctrlKey: boolean;
  shiftKey: boolean;
  altKey: boolean;
  metaKey: boolean;
}

export interface RecordedCombo {
  key: number;
  modifiers: ModifierName[];
}

export interface RecordResult {
  ok: true;
  combo: RecordedCombo;
}

export interface RecordFailure {
  ok: false;
  reason: string;
}

export function extractModifiersFromEvent(
  event: RecordedKeyInput,
  platform: string,
  preferPrimary: boolean,
): ModifierName[] {
  const mods: ModifierName[] = [];
  const isMac = platform === "macos";

  if (preferPrimary) {
    if (isMac && event.metaKey) {
      mods.push("Primary");
    } else if (!isMac && event.ctrlKey) {
      mods.push("Primary");
    }
  }

  if (event.ctrlKey && !(!isMac && preferPrimary)) {
    mods.push("Ctrl");
  }
  if (event.shiftKey) {
    mods.push("Shift");
  }
  if (event.altKey) {
    mods.push("Alt");
  }
  if (event.metaKey && !(isMac && preferPrimary)) {
    mods.push("Meta");
  }

  return mods;
}

export function resolveRecordedKey(
  event: RecordedKeyInput,
  options: {
    mode: "key" | "combo";
    platform: string;
    preferPrimary: boolean;
    excludeModifiers?: boolean;
    excludeCapsLock?: boolean;
  },
): RecordResult | RecordFailure {
  const hid = domCodeToHid(event.code);
  if (hid === null) {
    return {
      ok: false,
      reason: `按键 ${event.code} 不在 v1 支持的 USB HID 键码范围内`,
    };
  }

  if (options.mode === "combo") {
    if (isModifierHidCode(hid)) {
      return {
        ok: false,
        reason: "请按住修饰键后再按下一个普通主键",
      };
    }
    if (options.excludeCapsLock && hid === 57) {
      return {
        ok: false,
        reason: "该字段不支持 Caps Lock",
      };
    }
    const modifiers = extractModifiersFromEvent(
      event,
      options.platform,
      options.preferPrimary,
    );
    return { ok: true, combo: { key: hid, modifiers } };
  }

  if (options.excludeModifiers && isModifierHidCode(hid)) {
    return { ok: false, reason: "该字段要求普通键，不能使用物理修饰键" };
  }
  if (options.excludeCapsLock && hid === 57) {
    return { ok: false, reason: "该字段不支持 Caps Lock" };
  }
  return { ok: true, combo: { key: hid, modifiers: [] } };
}
