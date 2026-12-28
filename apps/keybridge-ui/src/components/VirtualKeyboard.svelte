<script lang="ts">
  import {
    formatKey,
    getKeyboardLayoutRows,
    summarizeAction,
    summarizeRuleInput,
  } from "../lib/hid";
  import type { KeyboardLayoutId } from "../lib/preferences";
  import { prefs } from "../lib/prefs.svelte";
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

  const layoutOptions: { id: KeyboardLayoutId; label: string }[] = [
    { id: "compact60", label: "60% 紧凑" },
    { id: "tkl", label: "TKL 标准" },
    { id: "full", label: "全尺寸含小键盘" },
  ];

  const rows = $derived(getKeyboardLayoutRows(prefs.keyboardLayout, platform));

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

  function tooltipFor(code: number): string {
    const info = rulesByKey.get(code);
    if (!info) return `${formatKey(code)} · 未映射`;
    return `${formatKey(code)} · ${info.count} 条规则\n${info.summaries.join("\n")}`;
  }
</script>

<div class="kbd-panel card">
  <div class="kbd-head">
    <div class="kbd-legend">
      <span class="kbd-title">虚拟键盘视图</span>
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

    <div class="kbd-controls">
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
        <span class="pill pill-info">按 {formatKey(selectedKey)} 筛选</span>
      {/if}

      <div class="layout-switch" role="group" aria-label="键盘配列切换">
        {#each layoutOptions as opt}
          <button
            type="button"
            class={[
              "layout-btn",
              { "layout-btn-active": prefs.keyboardLayout === opt.id },
            ]}
            onclick={() => prefs.setKeyboardLayout(opt.id)}
          >
            {opt.label}
          </button>
        {/each}
      </div>
    </div>
  </div>

  <div class="kbd-grid">
    {#each rows as row}
      <div
        class={[
          "kbd-row",
          {
            "kbd-row-compact": prefs.keyboardLayout === "compact60",
            "kbd-row-full": prefs.keyboardLayout === "full",
          },
        ]}
      >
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
            style="flex: {slot.width ?? 1} 1 0; margin-right: {(slot.spacer ?? 0) * 24}px;"
            title={tooltipFor(slot.code)}
            onclick={() => onkeyclick(slot.code)}
          >
            <span class="key-label">{slot.label ?? ""}</span>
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
    padding: 16px 18px;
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
    font-weight: 600;
    color: var(--text-primary);
  }

  .kbd-controls {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 8px;
  }

  .layout-switch {
    display: inline-flex;
    padding: 3px;
    border-radius: 8px;
    background: var(--bg-elevated);
    border: 1px solid var(--border-subtle);
    gap: 2px;
  }

  .layout-btn {
    border: none;
    background: transparent;
    color: var(--text-secondary);
    padding: 3px 9px;
    border-radius: 6px;
    font-size: 11.5px;
    font-weight: 500;
    transition: all 0.14s ease;
  }

  .layout-btn:hover {
    color: var(--text-primary);
  }

  .layout-btn-active {
    background: var(--bg-surface);
    color: var(--text-primary);
    font-weight: 600;
    box-shadow: var(--shadow-xs);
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
    gap: 6px;
    overflow-x: auto;
    padding: 10px;
    border-radius: var(--radius-md);
    background: var(--kbd-tray-bg);
    border: 1px solid var(--border-subtle);
  }

  .kbd-row {
    display: flex;
    gap: 5px;
    min-width: 760px;
  }

  .kbd-row-compact {
    min-width: 620px;
  }

  .kbd-row-full {
    min-width: 920px;
  }

  .keycap {
    position: relative;
    height: 38px;
    min-width: 0;
    border-radius: 7px;
    border: 1px solid var(--keycap-border);
    background: var(--keycap-bg);
    box-shadow: var(--keycap-shadow);
    color: var(--text-secondary);
    display: flex;
    align-items: center;
    justify-content: center;
    padding: 0 4px;
    font-size: 11.5px;
    font-weight: 600;
    transition: transform 0.08s ease, border-color 0.14s ease, background 0.14s ease;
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
    background: var(--accent-bg);
    color: var(--accent);
  }

  .keycap-selected {
    box-shadow: 0 0 0 2px var(--accent);
  }

  .keycap-input {
    border-color: var(--warn);
    box-shadow: 0 0 0 1.5px var(--warn);
    color: var(--warn);
  }

  .keycap-output {
    border-color: var(--success);
    box-shadow: 0 0 0 1.5px var(--success);
    color: var(--success);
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
    color: #ffffff;
    font-size: 9.5px;
    font-weight: 700;
    display: grid;
    place-items: center;
    line-height: 1;
  }
</style>
