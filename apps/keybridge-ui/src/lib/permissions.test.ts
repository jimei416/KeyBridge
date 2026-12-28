import { describe, expect, it } from "vitest";
import { assessPermissions } from "./permissions";

describe("assessPermissions", () => {
  it("reports missing macOS permissions with targeted settings actions", () => {
    const res = assessPermissions(
      "macos",
      { listen: false, post: false, accessibility: false },
      "Paused",
    );
    expect(res.needsAttention).toBe(true);
    expect(res.missingItems).toHaveLength(3);
    expect(res.primaryTarget).toBe("listen");
  });

  it("reports healthy macOS permissions when all granted", () => {
    const res = assessPermissions(
      "macos",
      { listen: true, post: true, accessibility: true },
      "Active",
    );
    expect(res.needsAttention).toBe(false);
    expect(res.missingItems).toHaveLength(0);
  });

  it("flags Windows Unavailable capture for manual UIPI/security guide", () => {
    const ok = assessPermissions(
      "windows",
      { listen: null, post: null, accessibility: null },
      "HookInstalledUnverified",
    );
    expect(ok.needsAttention).toBe(false);

    const bad = assessPermissions(
      "windows",
      { listen: null, post: null, accessibility: null },
      "Unavailable",
    );
    expect(bad.needsAttention).toBe(true);
    expect(bad.missingItems[0]?.key).toBe("windows_hook");
  });
});
