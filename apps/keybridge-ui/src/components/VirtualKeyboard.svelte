<script lang="ts">
  import {
    ANSI_KEYBOARD_ROWS,
    formatKey,
    summarizeAction,
    summarizeRuleInput,
  } from "../lib/hid";
  import type { RuleDocument } from "../lib/types";

  interface Props {
    rules: RuleDocument[];
    platform?: string;
    selectedKey?: number | null;
    activeInputKeys?: number[];
    activeOutputKeys?: number[];
    pickPrompt?: string | null;
    onkeyclick: (code: number) => void;
    oncancelpick?: () => void;
  }

  let {
    rules,
    platform = "macos",
    selectedKey = null,
    activeInputKeys = [],
    activeOutputKeys = [],
    pickPrompt = null,
    onkeyclick,
    oncancelpick,
  }: Props = $props();

  const rulesByKey = $derived.by(() => {
    const map = new Map<number, { count: number; summaries: string[] }>();
    const add = (code: number, text: string) => {
      const existing = map.get(code) ?? { count: 0, summaries: [] };
      existing.count += 1;
      if (existing.summaries.length < 3) {
        existing.summaries.push(text);
      }
      map.set(code, existing);
    };
    for (const rule of rules) {
      const summary = `${summarizeRuleInput(rule)} → ${summarizeAction(rule.action)}`;
      if (rule.from !== null) {
        add(rule.from, summary);
      }
      if (rule.chord) {
        for (const k of rule.chord) add(k, summary);
      }
      if (rule.sequence && rule.sequence.length > 0) {
        add(rule.sequence[0], summary);
      }
    }
    return map;
  });

  function displayLabel(code: number, fallback: string): string {
    if (platform === "macos") {
      if (code === 227) return "LCmd";
      if (code === 231) return "RCmd";
      if (code === 226) return "LOpt";
      if (code === 230) return "ROpt";
    } else if (platform === "windows") {
      if (code === 227) return "LWin";
      if (code === 231) return "RWin";
    }
    return fallback;
  }

  function tooltipFor(code: number): string {
    const info = rulesByKey.get(code);
    if (!info) return `${formatKey(code)} · 未映射`;
    return `${formatKey(code)} · ${info.count} 条规则\n${info.summaries.join("\n")}`;
  }
</script>

<div class="kbd-panel card">
  <div class="kbd-head">
    <div class="kbd-legend">
      <span class="kbd-title">虚拟键盘视图 (ANSI · HID v1)</span>
      <span class="legend-item">
        <span class="swatch swatch-mapped"></span>已配置规则
      </span>
      <span class="legend-item">
        <span class="swatch swatch-input"></span>当前触发键
      </span>
      <span class="legend-item">
        <span class="swatch swatch-output"></span>当前目标键
      </span>
    </div>

    {#if pickPrompt}
      <div class="pick-banner">
        <span>{pickPrompt}</span>
        {#if oncancelpick}
          <button type="button" class="btn btn-sm btn-ghost" onclick={oncancelpick}>
            取消点选
          </button>
        {/if}
      </div>
    {:else if selectedKey !== null}
      <span class="pill pill-info">已按 {formatKey(selectedKey)} 筛选</span>
    {/if}
  </div>

  <div class="kbd-grid">
    {#each ANSI_KEYBOARD_ROWS as row}
      <div class="kbd-row">
        {#each row as slot}
          <button
            type="button"
            class={[
              "keycap",
              {
                "keycap-mapped": rulesByKey.has(slot.code),
                "keycap-selected": selectedKey === slot.code,
                "keycap-input": activeInputKeys.includes(slot.code),
                "keycap-output": activeOutputKeys.includes(slot.code),
                "keycap-pickable": Boolean(pickPrompt),
              },
            ]}
            style="flex: {slot.width ?? 1} 1 0; margin-right: {(slot.spacer ?? 0) * 28}px;"
            title={tooltipFor(slot.code)}
            onclick={() => onkeyclick(slot.code)}
          >
            <span class="key-label">{displayLabel(slot.code, slot.label ?? "")}</span>
            {#if rulesByKey.has(slot.code)}
              <span class="key-badge">{rulesByKey.get(slot.code)?.count}</span>
            {/if}
          </button>
        {/each}
      </div>
    {/each}
  </div>
</div>

<style>
  .kbd-panel {
    display: flex;
    flex-direction: column;
    gap: 12px;
    padding: 14px 16px;
  }

  .kbd-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 10px;
  }

  .kbd-legend {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 12px;
    font-size: 12px;
    color: var(--text-secondary);
  }

  .kbd-title {
    font-weight: 700;
    color: var(--text-primary);
  }

  .legend-item {
    display: inline-flex;
    align-items: center;
    gap: 5px;
  }

  .swatch {
    width: 10px;
    height: 10px;
    border-radius: 3px;
    display: inline-block;
  }

  .swatch-mapped {
    background: var(--accent-bg);
    border: 1px solid var(--accent-border);
  }

  .swatch-input {
    background: var(--warn-bg);
    border: 1px solid var(--warn);
  }

  .swatch-output {
    background: var(--success-bg);
    border: 1px solid var(--success);
  }

  .pick-banner {
    display: flex;
    align-items: center;
    gap: 8px;
    padding: 4px 10px;
    border-radius: var(--radius-sm);
    background: var(--warn-bg);
    border: 1px solid var(--warn-border);
    color: var(--warn);
    font-size: 12px;
    font-weight: 600;
  }

  .kbd-grid {
    display: flex;
    flex-direction: column;
    gap: 5px;
    overflow-x: auto;
    padding-bottom: 2px;
  }

  .kbd-row {
    display: flex;
    gap: 5px;
    min-width: 780px;
  }

  .keycap {
    position: relative;
    height: 40px;
    min-width: 0;
    border-radius: 7px;
    border: 1px solid var(--border-strong);
    background: linear-gradient(180deg, #1f2737 0%, #151b26 100%);
    box-shadow: inset 0 -2px 0 rgba(0, 0, 0, 0.35);
    color: var(--text-secondary);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0 4px;
    font-size: 11.5px;
    font-weight: 600;
    transition: transform 0.08s ease, border-color 0.12s ease, background 0.12s ease;
  }

  .keycap:hover {
    border-color: var(--accent);
    color: var(--text-primary);
    transform: translateY(-1px);
  }

  .keycap-pickable:hover {
    border-color: var(--warn);
    background: var(--warn-bg);
  }

  .keycap-mapped {
    border-color: var(--accent-border);
    background: linear-gradient(180deg, rgba(56, 189, 248, 0.2) 0%, rgba(14, 165, 233, 0.1) 100%);
    color: var(--text-primary);
  }

  .keycap-selected {
    box-shadow: 0 0 0 2px var(--accent);
  }

  .keycap-input {
    border-color: var(--warn);
    box-shadow: 0 0 0 1px var(--warn);
    color: #fde68a;
  }

  .keycap-output {
    border-color: var(--success);
    box-shadow: 0 0 0 1px var(--success);
    color: #a7f3d0;
  }

  .key-label {
    white-space: nowrap;
    overflow: hidden;
    text-overflow: ellipsis;
  }

  .key-badge {
    position: absolute;
    top: 2px;
    right: 3px;
    min-width: 14px;
    height: 14px;
    padding: 0 3px;
    border-radius: 999px;
    background: var(--accent);
    color: #06131f;
    font-size: 9.5px;
    font-weight: 800;
    display: grid;
    place-items: center;
    line-height: 1;
  }
</style>
