import {
  DEFAULT_PREFERENCES,
  PREFS_STORAGE_KEY,
  parsePreferences,
  resolveEffectiveTheme,
  type KeyboardLayoutId,
  type ThemeMode,
  type UiPreferences,
} from "./preferences";

class PreferencesStore {
  theme = $state<ThemeMode>(DEFAULT_PREFERENCES.theme);
  keyboardLayout = $state<KeyboardLayoutId>(DEFAULT_PREFERENCES.keyboardLayout);
  showVirtualKeyboard = $state<boolean>(DEFAULT_PREFERENCES.showVirtualKeyboard);
  preferPrimaryOnRecord = $state<boolean>(DEFAULT_PREFERENCES.preferPrimaryOnRecord);
  systemDark = $state<boolean>(false);

  effectiveTheme = $derived(resolveEffectiveTheme(this.theme, this.systemDark));

  private mediaQuery: MediaQueryList | null = null;
  private listener: ((event: MediaQueryListEvent) => void) | null = null;

  init() {
    if (typeof window === "undefined") return;
    const loaded = parsePreferences(window.localStorage.getItem(PREFS_STORAGE_KEY));
    this.theme = loaded.theme;
    this.keyboardLayout = loaded.keyboardLayout;
    this.showVirtualKeyboard = loaded.showVirtualKeyboard;
    this.preferPrimaryOnRecord = loaded.preferPrimaryOnRecord;

    if (window.matchMedia) {
      this.mediaQuery = window.matchMedia("(prefers-color-scheme: dark)");
      this.systemDark = this.mediaQuery.matches;
      this.listener = (event: MediaQueryListEvent) => {
        this.systemDark = event.matches;
        this.applyThemeToDom();
      };
      this.mediaQuery.addEventListener("change", this.listener);
    }
    this.applyThemeToDom();
  }

  destroy() {
    if (this.mediaQuery && this.listener) {
      this.mediaQuery.removeEventListener("change", this.listener);
    }
    this.mediaQuery = null;
    this.listener = null;
  }

  private persist() {
    if (typeof window === "undefined") return;
    const payload: UiPreferences = {
      theme: this.theme,
      keyboardLayout: this.keyboardLayout,
      showVirtualKeyboard: this.showVirtualKeyboard,
      preferPrimaryOnRecord: this.preferPrimaryOnRecord,
    };
    try {
      window.localStorage.setItem(PREFS_STORAGE_KEY, JSON.stringify(payload));
    } catch {
      // ignore quota / storage errors
    }
  }

  private applyThemeToDom() {
    if (typeof document === "undefined") return;
    const isDark = resolveEffectiveTheme(this.theme, this.systemDark) === "dark";
    document.documentElement.classList.toggle("dark", isDark);
  }

  setTheme(theme: ThemeMode) {
    this.theme = theme;
    this.persist();
    this.applyThemeToDom();
  }

  setKeyboardLayout(layout: KeyboardLayoutId) {
    this.keyboardLayout = layout;
    this.persist();
  }

  setShowVirtualKeyboard(show: boolean) {
    this.showVirtualKeyboard = show;
    this.persist();
  }

  setPreferPrimaryOnRecord(prefer: boolean) {
    this.preferPrimaryOnRecord = prefer;
    this.persist();
  }
}

export const prefs = new PreferencesStore();
