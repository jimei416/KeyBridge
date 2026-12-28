import { describe, expect, it } from "vitest";
import {
  collectDefinedLayers,
  createActionForType,
  createDefaultRule,
  getInputMode,
  parseIdentifierList,
  switchRuleInputMode,
} from "./ruleHelpers";

describe("ruleHelpers", () => {
  it("switches input mode while preserving valid multi-key constraints", () => {
    const base = createDefaultRule(57);
    base.action = { type: "momentary", target: 1 };
    expect(getInputMode(base)).toBe("from");

    const chord = switchRuleInputMode(base, "chord");
    expect(getInputMode(chord)).toBe("chord");
    expect(chord.from).toBeNull();
    expect(chord.chord).toEqual([13, 14]);
    expect(chord.timeout_ms).toBe(60);
    // 多键模式不允许层切换动作，应自动重置为合法终结动作
    expect(chord.action.type).toBe("key");

    const seq = switchRuleInputMode(chord, "sequence");
    expect(getInputMode(seq)).toBe("sequence");
    expect(seq.sequence).toHaveLength(2);

    const back = switchRuleInputMode(seq, "from");
    expect(getInputMode(back)).toBe("from");
    expect(back.timeout_ms).toBeNull();
    expect(back.from).not.toBeNull();
  });

  it("collects layers from both rule scopes and layer-switching actions", () => {
    const r1 = createDefaultRule(57);
    r1.action = createActionForType("tap_layer");
    const r2 = createDefaultRule(11);
    r2.layer = 2;
    expect(collectDefinedLayers([r1, r2])).toEqual([1, 2]);
  });

  it("splits app identifier lists cleanly", () => {
    expect(
      parseIdentifierList("com.apple.Safari, com.google.Chrome\n  com.microsoft.VSCode "),
    ).toEqual([
      "com.apple.Safari",
      "com.google.Chrome",
      "com.microsoft.VSCode",
    ]);
  });
});
