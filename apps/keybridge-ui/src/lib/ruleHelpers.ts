import type {
  ActionDocument,
  ConfigDocument,
  RuleDocument,
} from "./types";

export type InputMode = "from" | "chord" | "sequence";

export function cloneDocument(doc: ConfigDocument): ConfigDocument {
  return JSON.parse(JSON.stringify(doc)) as ConfigDocument;
}

export function getInputMode(rule: RuleDocument): InputMode {
  if (rule.chord !== null) return "chord";
  if (rule.sequence !== null) return "sequence";
  return "from";
}

export function createDefaultRule(from = 63): RuleDocument {
  return {
    app: null,
    priority: 0,
    layer: null,
    from,
    chord: null,
    sequence: null,
    timeout_ms: null,
    modifiers: [],
    action: { type: "key", to: 41 },
  };
}

export function switchRuleInputMode(
  rule: RuleDocument,
  mode: InputMode,
): RuleDocument {
  const next: RuleDocument = { ...rule };
  if (mode === "from") {
    const fallback = rule.from ?? rule.chord?.[0] ?? rule.sequence?.[0] ?? 63;
    next.from = fallback;
    next.chord = null;
    next.sequence = null;
    next.timeout_ms = null;
  } else if (mode === "chord") {
    const first =
      rule.from !== null && rule.from !== 57 && rule.from < 224
        ? rule.from
        : 13;
    const second = first === 14 ? 13 : 14;
    next.from = null;
    next.chord = rule.chord && rule.chord.length >= 2 ? [...rule.chord] : [first, second];
    next.sequence = null;
    next.timeout_ms = rule.timeout_ms ?? 60;
    if (
      next.action.type !== "key" &&
      next.action.type !== "shortcut" &&
      next.action.type !== "text" &&
      next.action.type !== "command"
    ) {
      next.action = { type: "key", to: 41 };
    }
  } else {
    const first =
      rule.from !== null && rule.from !== 57 && rule.from < 224
        ? rule.from
        : 63;
    next.from = null;
    next.chord = null;
    next.sequence =
      rule.sequence && rule.sequence.length >= 2
        ? [...rule.sequence]
        : [first, first];
    next.timeout_ms = rule.timeout_ms ?? 400;
    if (
      next.action.type !== "key" &&
      next.action.type !== "shortcut" &&
      next.action.type !== "text" &&
      next.action.type !== "command"
    ) {
      next.action = { type: "key", to: 41 };
    }
  }
  return next;
}

export function createActionForType(
  type: ActionDocument["type"],
  availableCommands: string[] = [],
): ActionDocument {
  switch (type) {
    case "key":
      return { type: "key", to: 41 };
    case "shortcut":
      return { type: "shortcut", to: 6, modifiers: ["Primary"] };
    case "tap_hold":
      return {
        type: "tap_hold",
        tap: 41,
        hold: 224,
        timeout_ms: 180,
        hold_on_other_key: true,
      };
    case "tap_layer":
      return {
        type: "tap_layer",
        tap: 41,
        target: 1,
        timeout_ms: 180,
        hold_on_other_key: true,
      };
    case "momentary":
      return { type: "momentary", target: 1 };
    case "toggle":
      return { type: "toggle", target: 1 };
    case "one_shot":
      return { type: "one_shot", target: 1 };
    case "on_release":
      return { type: "on_release", to: 41 };
    case "text":
      return { type: "text", text: "Hello" };
    case "command":
      return { type: "command", name: availableCommands[0] ?? "" };
  }
}

export function collectDefinedLayers(rules: RuleDocument[]): number[] {
  const layers = new Set<number>();
  for (const rule of rules) {
    if (rule.layer !== null) layers.add(rule.layer);
    const a = rule.action;
    if (
      a.type === "momentary" ||
      a.type === "toggle" ||
      a.type === "one_shot" ||
      a.type === "tap_layer"
    ) {
      layers.add(a.target);
    }
  }
  return [...layers].sort((a, b) => a - b);
}

export function parseIdentifierList(raw: string): string[] {
  return raw
    .split(/[\n,]+/)
    .map((item) => item.trim())
    .filter((item) => item.length > 0);
}

export function parseArgsLines(raw: string): string[] {
  if (raw.trim() === "") return [];
  return raw.split("\n").map((line) => line.replace(/\r$/, ""));
}
