/**
 * USB HID Usage Page 0x07 键码目录，与 crates/keybridge-config 的
 * is_supported_v1_key_code 保持严格一致：
 * 0x04..=0x31 | 0x33..=0x45 | 0x4a..=0x4b | 0x4d..=0x63 | 0xe0..=0xe7
 */

import type { ActionDocument, RuleDocument } from "./types";

export interface HidKeyInfo {
  code: number;
  label: string;
  shortLabel: string;
  domCode?: string;
  isModifier?: boolean;
  category: "letter" | "number" | "function" | "navigation" | "punctuation" | "modifier" | "numpad" | "control";
}

export function isSupportedV1KeyCode(code: number): boolean {
  return (
    (code >= 0x04 && code <= 0x31) ||
    (code >= 0x33 && code <= 0x45) ||
    (code >= 0x4a && code <= 0x4b) ||
    (code >= 0x4d && code <= 0x63) ||
    (code >= 0xe0 && code <= 0xe7)
  );
}

export function isModifierHidCode(code: number): boolean {
  return code >= 0xe0 && code <= 0xe7;
}

export const HID_KEYS: HidKeyInfo[] = [
  // A - Z (4..29)
  ...Array.from({ length: 26 }, (_, i): HidKeyInfo => {
    const ch = String.fromCharCode(65 + i);
    return {
      code: 4 + i,
      label: ch,
      shortLabel: ch,
      domCode: `Key${ch}`,
      category: "letter",
    };
  }),
  // 1 - 9, 0 (30..39)
  ...["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"].map(
    (digit, i): HidKeyInfo => ({
      code: 30 + i,
      label: digit,
      shortLabel: digit,
      domCode: `Digit${digit}`,
      category: "number",
    }),
  ),
  // Control & editing
  { code: 40, label: "Enter", shortLabel: "Enter", domCode: "Enter", category: "control" },
  { code: 41, label: "Escape", shortLabel: "Esc", domCode: "Escape", category: "control" },
  { code: 42, label: "Backspace", shortLabel: "Bksp", domCode: "Backspace", category: "control" },
  { code: 43, label: "Tab", shortLabel: "Tab", domCode: "Tab", category: "control" },
  { code: 44, label: "Space", shortLabel: "Space", domCode: "Space", category: "control" },
  // Punctuation
  { code: 45, label: "- (Minus)", shortLabel: "-", domCode: "Minus", category: "punctuation" },
  { code: 46, label: "= (Equal)", shortLabel: "=", domCode: "Equal", category: "punctuation" },
  { code: 47, label: "[ (Left Bracket)", shortLabel: "[", domCode: "BracketLeft", category: "punctuation" },
  { code: 48, label: "] (Right Bracket)", shortLabel: "]", domCode: "BracketRight", category: "punctuation" },
  { code: 49, label: "\\ (Backslash)", shortLabel: "\\", domCode: "Backslash", category: "punctuation" },
  { code: 51, label: "; (Semicolon)", shortLabel: ";", domCode: "Semicolon", category: "punctuation" },
  { code: 52, label: "' (Quote)", shortLabel: "'", domCode: "Quote", category: "punctuation" },
  { code: 53, label: "` (Grave)", shortLabel: "`", domCode: "Backquote", category: "punctuation" },
  { code: 54, label: ", (Comma)", shortLabel: ",", domCode: "Comma", category: "punctuation" },
  { code: 55, label: ". (Period)", shortLabel: ".", domCode: "Period", category: "punctuation" },
  { code: 56, label: "/ (Slash)", shortLabel: "/", domCode: "Slash", category: "punctuation" },
  { code: 57, label: "Caps Lock", shortLabel: "Caps", domCode: "CapsLock", category: "control" },
  // F1 - F12 (58..69)
  ...Array.from({ length: 12 }, (_, i): HidKeyInfo => ({
    code: 58 + i,
    label: `F${i + 1}`,
    shortLabel: `F${i + 1}`,
    domCode: `F${i + 1}`,
    category: "function",
  })),
  // Navigation (74, 75, 77..82)
  { code: 74, label: "Home", shortLabel: "Home", domCode: "Home", category: "navigation" },
  { code: 75, label: "Page Up", shortLabel: "PgUp", domCode: "PageUp", category: "navigation" },
  { code: 77, label: "End", shortLabel: "End", domCode: "End", category: "navigation" },
  { code: 78, label: "Page Down", shortLabel: "PgDn", domCode: "PageDown", category: "navigation" },
  { code: 79, label: "Right Arrow", shortLabel: "→", domCode: "ArrowRight", category: "navigation" },
  { code: 80, label: "Left Arrow", shortLabel: "←", domCode: "ArrowLeft", category: "navigation" },
  { code: 81, label: "Down Arrow", shortLabel: "↓", domCode: "ArrowDown", category: "navigation" },
  { code: 82, label: "Up Arrow", shortLabel: "↑", domCode: "ArrowUp", category: "navigation" },
  // Numpad (83..99)
  { code: 83, label: "Num Lock", shortLabel: "Num", domCode: "NumLock", category: "numpad" },
  { code: 84, label: "Numpad /", shortLabel: "NP/", domCode: "NumpadDivide", category: "numpad" },
  { code: 85, label: "Numpad *", shortLabel: "NP*", domCode: "NumpadMultiply", category: "numpad" },
  { code: 86, label: "Numpad -", shortLabel: "NP-", domCode: "NumpadSubtract", category: "numpad" },
  { code: 87, label: "Numpad +", shortLabel: "NP+", domCode: "NumpadAdd", category: "numpad" },
  { code: 88, label: "Numpad Enter", shortLabel: "NPEnt", domCode: "NumpadEnter", category: "numpad" },
  ...["1", "2", "3", "4", "5", "6", "7", "8", "9", "0"].map(
    (digit, i): HidKeyInfo => ({
      code: 89 + i,
      label: `Numpad ${digit}`,
      shortLabel: `NP${digit}`,
      domCode: `Numpad${digit}`,
      category: "numpad",
    }),
  ),
  { code: 99, label: "Numpad .", shortLabel: "NP.", domCode: "NumpadDecimal", category: "numpad" },
  // Modifiers (224..231)
  { code: 224, label: "Left Control", shortLabel: "LCtrl", domCode: "ControlLeft", isModifier: true, category: "modifier" },
  { code: 225, label: "Left Shift", shortLabel: "LShift", domCode: "ShiftLeft", isModifier: true, category: "modifier" },
  { code: 226, label: "Left Alt / Option", shortLabel: "LAlt", domCode: "AltLeft", isModifier: true, category: "modifier" },
  { code: 227, label: "Left Meta / Cmd / Win", shortLabel: "LMeta", domCode: "MetaLeft", isModifier: true, category: "modifier" },
  { code: 228, label: "Right Control", shortLabel: "RCtrl", domCode: "ControlRight", isModifier: true, category: "modifier" },
  { code: 229, label: "Right Shift", shortLabel: "RShift", domCode: "ShiftRight", isModifier: true, category: "modifier" },
  { code: 230, label: "Right Alt / Option", shortLabel: "RAlt", domCode: "AltRight", isModifier: true, category: "modifier" },
  { code: 231, label: "Right Meta / Cmd / Win", shortLabel: "RMeta", domCode: "MetaRight", isModifier: true, category: "modifier" },
];

export const HID_BY_CODE = new Map<number, HidKeyInfo>(
  HID_KEYS.map((key) => [key.code, key]),
);

export const HID_BY_DOM_CODE = new Map<string, HidKeyInfo>(
  HID_KEYS.filter((k) => k.domCode).map((key) => [key.domCode as string, key]),
);

export function formatKey(code: number): string {
  const info = HID_BY_CODE.get(code);
  return info ? `${info.shortLabel} (${code})` : `HID ${code}`;
}

export function shortKeyName(code: number): string {
  return HID_BY_CODE.get(code)?.shortLabel ?? `#${code}`;
}

export function domCodeToHid(domCode: string): number | null {
  return HID_BY_DOM_CODE.get(domCode)?.code ?? null;
}

export function formatModifierForPlatform(name: string, platform: string): string {
  if (name === "Primary") {
    return platform === "macos" ? "Primary (Cmd)" : platform === "windows" ? "Primary (Ctrl)" : "Primary";
  }
  if (name === "Meta") {
    return platform === "macos" ? "Meta (Cmd)" : platform === "windows" ? "Meta (Win)" : "Meta";
  }
  if (name === "Alt") {
    return platform === "macos" ? "Alt (Opt)" : "Alt";
  }
  return name;
}

export function summarizeRuleInput(rule: RuleDocument): string {
  const mods = rule.modifiers.length > 0 ? `${rule.modifiers.join("+")}+` : "";
  if (rule.from !== null) {
    return `${mods}${shortKeyName(rule.from)}`;
  }
  if (rule.chord && rule.chord.length > 0) {
    const keys = rule.chord.map(shortKeyName).join(" + ");
    return `${mods}Chord(${keys})`;
  }
  if (rule.sequence && rule.sequence.length > 0) {
    const keys = rule.sequence.map(shortKeyName).join(" → ");
    return `${mods}Seq(${keys})`;
  }
  return "未设置输入";
}

export function summarizeAction(action: ActionDocument): string {
  switch (action.type) {
    case "key":
      return `键位 ${shortKeyName(action.to)}`;
    case "shortcut":
      return `${action.modifiers.join("+")}+${shortKeyName(action.to)}`;
    case "tap_hold":
      return `短按 ${shortKeyName(action.tap)} / 长按 ${shortKeyName(action.hold)} (${action.timeout_ms}ms)`;
    case "tap_layer":
      return `短按 ${shortKeyName(action.tap)} / 长按切层 L${action.target} (${action.timeout_ms}ms)`;
    case "momentary":
      return `按住切层 L${action.target}`;
    case "toggle":
      return `切换锁层 L${action.target}`;
    case "one_shot":
      return `单次切层 L${action.target}`;
    case "on_release":
      return `松开输出 ${shortKeyName(action.to)}`;
    case "text":
      return `文本片段 (${action.text.length} 字符)`;
    case "command":
      return `命令 ${action.name}`;
  }
}

export interface KeyboardKeySlot {
  code: number;
  label?: string;
  width?: number; // unit width, default 1
  spacer?: number; // right gap in units
}

/**
 * 标准 ANSI TKL 虚拟键盘布局（全部键码均受 v1 后端支持）。
 */
export const ANSI_KEYBOARD_ROWS: KeyboardKeySlot[][] = [
  [
    { code: 41, label: "Esc", spacer: 0.5 },
    { code: 58, label: "F1" },
    { code: 59, label: "F2" },
    { code: 60, label: "F3" },
    { code: 61, label: "F4", spacer: 0.35 },
    { code: 62, label: "F5" },
    { code: 63, label: "F6" },
    { code: 64, label: "F7" },
    { code: 65, label: "F8", spacer: 0.35 },
    { code: 66, label: "F9" },
    { code: 67, label: "F10" },
    { code: 68, label: "F11" },
    { code: 69, label: "F12", spacer: 0.4 },
    { code: 74, label: "Home" },
    { code: 77, label: "End" },
  ],
  [
    { code: 53, label: "`" },
    { code: 30, label: "1" },
    { code: 31, label: "2" },
    { code: 32, label: "3" },
    { code: 33, label: "4" },
    { code: 34, label: "5" },
    { code: 35, label: "6" },
    { code: 36, label: "7" },
    { code: 37, label: "8" },
    { code: 38, label: "9" },
    { code: 39, label: "0" },
    { code: 45, label: "-" },
    { code: 46, label: "=" },
    { code: 42, label: "Backspace", width: 2, spacer: 0.4 },
    { code: 75, label: "PgUp" },
    { code: 78, label: "PgDn" },
  ],
  [
    { code: 43, label: "Tab", width: 1.5 },
    { code: 20, label: "Q" },
    { code: 26, label: "W" },
    { code: 8, label: "E" },
    { code: 21, label: "R" },
    { code: 23, label: "T" },
    { code: 28, label: "Y" },
    { code: 24, label: "U" },
    { code: 12, label: "I" },
    { code: 18, label: "O" },
    { code: 19, label: "P" },
    { code: 47, label: "[" },
    { code: 48, label: "]" },
    { code: 49, label: "\\", width: 1.5 },
  ],
  [
    { code: 57, label: "Caps Lock", width: 1.75 },
    { code: 4, label: "A" },
    { code: 22, label: "S" },
    { code: 7, label: "D" },
    { code: 9, label: "F" },
    { code: 10, label: "G" },
    { code: 11, label: "H" },
    { code: 13, label: "J" },
    { code: 14, label: "K" },
    { code: 15, label: "L" },
    { code: 51, label: ";" },
    { code: 52, label: "'" },
    { code: 40, label: "Enter", width: 2.25 },
  ],
  [
    { code: 225, label: "LShift", width: 2.25 },
    { code: 29, label: "Z" },
    { code: 27, label: "X" },
    { code: 6, label: "C" },
    { code: 25, label: "V" },
    { code: 5, label: "B" },
    { code: 17, label: "N" },
    { code: 16, label: "M" },
    { code: 54, label: "," },
    { code: 55, label: "." },
    { code: 56, label: "/" },
    { code: 229, label: "RShift", width: 1.75, spacer: 0.4 },
    { code: 82, label: "↑" },
  ],
  [
    { code: 224, label: "LCtrl", width: 1.25 },
    { code: 226, label: "LAlt", width: 1.25 },
    { code: 227, label: "LMeta", width: 1.25 },
    { code: 44, label: "Space", width: 6.25 },
    { code: 231, label: "RMeta", width: 1.25 },
    { code: 230, label: "RAlt", width: 1.25 },
    { code: 228, label: "RCtrl", width: 1.25, spacer: 0.4 },
    { code: 80, label: "←" },
    { code: 81, label: "↓" },
    { code: 79, label: "→" },
  ],
];
