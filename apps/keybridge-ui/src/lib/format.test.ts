import { describe, expect, it } from "vitest";
import {
  describeCapture,
  describePermission,
  describeReloadError,
  describeService,
  hasMissingPermission,
  shortRevision,
  shouldUseResumeAction,
} from "./format";

describe("status and capability formatters", () => {
  it("maps known capture and service states accurately without overstating guarantees", () => {
    expect(describeCapture("Active").tone).toBe("ok");
    expect(describeCapture("HookInstalledUnverified").tone).toBe("info");
    expect(describeCapture("HookInstalledUnverified").detail).toContain("低级 Hook");
    expect(describeCapture("ReleaseFailed").tone).toBe("danger");
    expect(describeCapture("PermissionDenied").tone).toBe("danger");
    expect(describeCapture("SafePaused { reason: EmergencyEscape }").tone).toBe("warn");
    expect(describeCapture("NotRequested").tone).toBe("muted");

    expect(describeService("running").tone).toBe("ok");
    expect(describeService("paused").tone).toBe("warn");
    expect(describeService("degraded").tone).toBe("danger");

    expect(shouldUseResumeAction(true, "Paused")).toBe(true);
    expect(shouldUseResumeAction(false, "Unavailable")).toBe(true);
    expect(shouldUseResumeAction(false, "PermissionDenied")).toBe(true);
    expect(shouldUseResumeAction(false, "Active")).toBe(false);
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
