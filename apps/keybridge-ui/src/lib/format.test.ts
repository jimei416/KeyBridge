import { describe, expect, it } from "vitest";
import {
  describeCapture,
  describePermission,
  describeReloadError,
  hasMissingPermission,
  shortRevision,
} from "./format";

describe("status and capability formatters", () => {
  it("maps known capture states accurately without overstating guarantees", () => {
    expect(describeCapture("Active").tone).toBe("ok");
    expect(describeCapture("HookInstalledUnverified").tone).toBe("info");
    expect(describeCapture("HookInstalledUnverified").detail).toContain("低级 Hook");
    expect(describeCapture("ReleaseFailed").tone).toBe("danger");
    expect(describeCapture("NotRequested").tone).toBe("muted");
  });

  it("handles tri-state permission values", () => {
    expect(describePermission(true).tone).toBe("ok");
    expect(describePermission(false).tone).toBe("danger");
    expect(describePermission(null).tone).toBe("muted");
    expect(
      hasMissingPermission({ listen: true, post: null, accessibility: false }),
    ).toBe(true);
    expect(
      hasMissingPermission({ listen: null, post: null, accessibility: null }),
    ).toBe(false);
  });

  it("shortens SHA-256 revision and explains backend_switch_failed", () => {
    expect(shortRevision("abcdef1234567890")).toBe("abcdef123456");
    expect(shortRevision(null)).toBe("—");
    expect(describeReloadError("backend_switch_failed")).toContain("旧规则");
  });
});
