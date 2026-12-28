import { describe, expect, it } from "vitest";
import {
  DEFAULT_PREFERENCES,
  parsePreferences,
  resolveEffectiveTheme,
} from "./preferences";

describe("UI preferences & theme resolution", () => {
  it("falls back safely on missing or invalid JSON", () => {
    expect(parsePreferences(null)).toEqual(DEFAULT_PREFERENCES);
    expect(parsePreferences("{invalid")).toEqual(DEFAULT_PREFERENCES);
    expect(
      parsePreferences(JSON.stringify({ theme: "neon", keyboardLayout: "huge" })),
    ).toEqual(DEFAULT_PREFERENCES);
  });

  it("parses valid preferences and resolves effective theme", () => {
    const parsed = parsePreferences(
      JSON.stringify({
        theme: "light",
        keyboardLayout: "full",
        showVirtualKeyboard: false,
        preferPrimaryOnRecord: false,
      }),
    );
    expect(parsed).toEqual({
      theme: "light",
      keyboardLayout: "full",
      showVirtualKeyboard: false,
      preferPrimaryOnRecord: false,
    });

    expect(resolveEffectiveTheme("light", true)).toBe("light");
    expect(resolveEffectiveTheme("dark", false)).toBe("dark");
    expect(resolveEffectiveTheme("system", true)).toBe("dark");
    expect(resolveEffectiveTheme("system", false)).toBe("light");
  });
});
