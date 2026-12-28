import { describe, expect, it } from "vitest";
import { resolveRecordedKey } from "./recorder";

describe("recorder key and combo resolution", () => {
  it("converts platform primary modifier cleanly on macOS and Windows", () => {
    const mac = resolveRecordedKey(
      {
        code: "KeyP",
        ctrlKey: false,
        shiftKey: true,
        altKey: false,
        metaKey: true,
      },
      { mode: "combo", platform: "macos", preferPrimary: true },
    );
    expect(mac).toEqual({
      ok: true,
      combo: { key: 19, modifiers: ["Primary", "Shift"] },
    });

    const win = resolveRecordedKey(
      {
        code: "KeyP",
        ctrlKey: true,
        shiftKey: true,
        altKey: false,
        metaKey: false,
      },
      { mode: "combo", platform: "windows", preferPrimary: true },
    );
    expect(win).toEqual({
      ok: true,
      combo: { key: 19, modifiers: ["Primary", "Shift"] },
    });
  });

  it("waits for a non-modifier main key in combo mode", () => {
    const res = resolveRecordedKey(
      {
        code: "MetaLeft",
        ctrlKey: false,
        shiftKey: false,
        altKey: false,
        metaKey: true,
      },
      { mode: "combo", platform: "macos", preferPrimary: true },
    );
    expect(res.ok).toBe(false);
  });

  it("records Escape and CapsLock in single-key mode", () => {
    const esc = resolveRecordedKey(
      {
        code: "Escape",
        ctrlKey: false,
        shiftKey: false,
        altKey: false,
        metaKey: false,
      },
      { mode: "key", platform: "macos", preferPrimary: true },
    );
    expect(esc).toEqual({ ok: true, combo: { key: 41, modifiers: [] } });

    const capsBlocked = resolveRecordedKey(
      {
        code: "CapsLock",
        ctrlKey: false,
        shiftKey: false,
        altKey: false,
        metaKey: false,
      },
      {
        mode: "key",
        platform: "macos",
        preferPrimary: true,
        excludeCapsLock: true,
      },
    );
    expect(capsBlocked.ok).toBe(false);
  });
});
