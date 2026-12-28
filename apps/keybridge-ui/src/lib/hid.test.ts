import { describe, expect, it } from "vitest";
import {
  ANSI_KEYBOARD_ROWS,
  HID_KEYS,
  domCodeToHid,
  formatKey,
  isSupportedV1KeyCode,
  summarizeAction,
  summarizeRuleInput,
} from "./hid";

describe("HID key table matches keybridge-config v1 bounds", () => {
  it("contains only backend-supported HID codes without duplicates", () => {
    const seen = new Set<number>();
    for (const key of HID_KEYS) {
      expect(isSupportedV1KeyCode(key.code)).toBe(true);
      expect(seen.has(key.code)).toBe(false);
      seen.add(key.code);
    }
    expect(isSupportedV1KeyCode(0x32)).toBe(false);
    expect(isSupportedV1KeyCode(0x4c)).toBe(false);
  });

  it("ensures every virtual keyboard key is supported by v1 backend", () => {
    for (const row of ANSI_KEYBOARD_ROWS) {
      for (const slot of row) {
        expect(isSupportedV1KeyCode(slot.code)).toBe(true);
      }
    }
  });

  it("maps DOM KeyboardEvent.code to expected HID usages", () => {
    expect(domCodeToHid("CapsLock")).toBe(57);
    expect(domCodeToHid("Escape")).toBe(41);
    expect(domCodeToHid("KeyA")).toBe(4);
    expect(domCodeToHid("F6")).toBe(63);
    expect(domCodeToHid("ControlLeft")).toBe(224);
    expect(domCodeToHid("MetaRight")).toBe(231);
    expect(domCodeToHid("NonExistent")).toBeNull();
  });

  it("formats key and rule summaries clearly", () => {
    expect(formatKey(57)).toBe("Caps (57)");
    expect(
      summarizeRuleInput({
        app: null,
        priority: 0,
        layer: null,
        from: 64,
        chord: null,
        sequence: null,
        timeout_ms: null,
        modifiers: ["Primary"],
        action: { type: "shortcut", to: 19, modifiers: ["Primary", "Shift"] },
      }),
    ).toBe("Primary+F7");
    expect(
      summarizeAction({
        type: "tap_layer",
        tap: 41,
        target: 1,
        timeout_ms: 180,
        hold_on_other_key: true,
      }),
    ).toBe("短按 Esc / 长按切层 L1 (180ms)");
  });
});
