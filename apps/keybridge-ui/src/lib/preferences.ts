export type ThemeMode = "light" | "dark" | "system";
export type KeyboardLayoutId = "compact60" | "tkl" | "full";

export interface UiPreferences {
  theme: ThemeMode;
  keyboardLayout: KeyboardLayoutId;
  showVirtualKeyboard: boolean;
  preferPrimaryOnRecord: boolean;
}

export const PREFS_STORAGE_KEY = "keybridge.ui.prefs";

export const DEFAULT_PREFERENCES: UiPreferences = {
  theme: "system",
  keyboardLayout: "tkl",
  showVirtualKeyboard: true,
  preferPrimaryOnRecord: true,
};

export function parsePreferences(raw: string | null): UiPreferences {
  if (!raw) return { ...DEFAULT_PREFERENCES };
  try {
    const data = JSON.parse(raw) as Partial<UiPreferences>;
    const theme: ThemeMode =
      data.theme === "light" || data.theme === "dark" || data.theme === "system"
        ? data.theme
        : DEFAULT_PREFERENCES.theme;
    const keyboardLayout: KeyboardLayoutId =
      data.keyboardLayout === "compact60" ||
      data.keyboardLayout === "tkl" ||
      data.keyboardLayout === "full"
        ? data.keyboardLayout
        : DEFAULT_PREFERENCES.keyboardLayout;
    return {
      theme,
      keyboardLayout,
      showVirtualKeyboard:
        typeof data.showVirtualKeyboard === "boolean"
          ? data.showVirtualKeyboard
          : DEFAULT_PREFERENCES.showVirtualKeyboard,
      preferPrimaryOnRecord:
        typeof data.preferPrimaryOnRecord === "boolean"
          ? data.preferPrimaryOnRecord
          : DEFAULT_PREFERENCES.preferPrimaryOnRecord,
    };
  } catch {
    return { ...DEFAULT_PREFERENCES };
  }
}

export function resolveEffectiveTheme(
  theme: ThemeMode,
  systemPrefersDark: boolean,
): "light" | "dark" {
  if (theme === "light" || theme === "dark") return theme;
  return systemPrefersDark ? "dark" : "light";
}
