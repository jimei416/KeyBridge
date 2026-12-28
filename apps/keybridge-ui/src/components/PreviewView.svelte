<script lang="ts">
  import { normalizeUiError, previewRule } from "../lib/api";
  import { formatKey, summarizeAction, summarizeRuleInput } from "../lib/hid";
  import { prefs } from "../lib/prefs.svelte";
  import { store } from "../lib/store.svelte";
  import type { PreviewResult, UiError } from "../lib/types";
  import KeyRecorderButton from "./KeyRecorderButton.svelte";
  import KeySelect from "./KeySelect.svelte";
  import ModifierChips from "./ModifierChips.svelte";

  const platform = $derived(store.capabilities?.platform ?? "macos");
  const doc = $derived(store.draftDocument);

  let selectedKey = $state(63);
  let selectedModifiers = $state<string[]>([]);
  let appId = $state("");
  let useDraft = $state(true);

  let running = $state(false);
  let result = $state<PreviewResult | null>(null);
  let previewError = $state<UiError | null>(null);

  const quickAppOptions = $derived.by(() => {
    if (!doc) return [];
    const options: { label: string; id: string }[] = [];
    for (const [alias, def] of Object.entries(doc.apps)) {
      const ids = platform === "windows" ? def.windows : def.macos;
      for (const id of ids) {
        options.push({ label: `${alias} — ${id}`, id });
      }
    }
    return options;
  });

  const matchedRuleDoc = $derived.by(() => {
    if (!result || typeof result !== "object" || !("rule" in result) || !doc) {
      return null;
    }
    return doc.rules[result.rule.rule_number - 1] ?? null;
  });

  async function runPreview() {
    if (!store.connected) return;
    running = true;
    previewError = null;
    try {
      result = await previewRule({
        key: selectedKey,
        modifiers: selectedModifiers,
        appId: appId.trim() === "" ? null : appId.trim(),
        source: useDraft ? store.draftSource : null,
      });
    } catch (err) {
      previewError = normalizeUiError(err);
      result = null;
    } finally {
      running = false;
    }
  }
</script>

<div class="page">
  <header class="page-head">
    <div>
      <h2>基础层规则命中预览</h2>
      <p class="subtitle">
        调用后台 <code>PreviewRule</code>（与运行时共享编译与只读查找逻辑），在保存前测试任意按键、修饰键与应用标识的命中规则。
      </p>
    </div>
  </header>

  <section class="card preview-form">
    <div class="form-grid-2">
      <div class="field">
        <label for="preview-key">测试主键 (HID)</label>
        <KeySelect
          id="preview-key"
          value={selectedKey}
          onchange={(code) => (selectedKey = code)}
        />
        <div style="display: flex; gap: 6px; margin-top: 4px; flex-wrap: wrap;">
          <KeyRecorderButton
            mode="key"
            {platform}
            label="录制单键"
            onrecord={(combo) => {
              selectedKey = combo.key;
              void runPreview();
            }}
          />
          <KeyRecorderButton
            mode="combo"
            {platform}
            preferPrimary={prefs.preferPrimaryOnRecord}
            label="录制组合键并预览"
            onrecord={(combo) => {
              selectedKey = combo.key;
              selectedModifiers = combo.modifiers;
              void runPreview();
            }}
          />
        </div>
      </div>

      <div class="field">
        <label for="preview-app">
          前台应用标识（可选，{platform === "windows" ? "Windows .exe 文件名" : "macOS Bundle ID"}）
        </label>
        <input
          id="preview-app"
          class="input mono"
          placeholder={platform === "windows" ? "例如 chrome.exe" : "例如 com.google.Chrome"}
          bind:value={appId}
        />
      </div>
    </div>

    {#if quickAppOptions.length > 0}
      <div class="quick-apps">
        <span class="muted">快速填入已配置应用：</span>
        <button type="button" class="quick-chip" onclick={() => (appId = "")}>
          全局 (无应用)
        </button>
        {#each quickAppOptions as opt}
          <button
            type="button"
            class={["quick-chip mono", { "quick-chip-active": appId === opt.id }]}
            onclick={() => (appId = opt.id)}
          >
            {opt.label}
          </button>
        {/each}
      </div>
    {/if}

    <div class="field">
      <span class="field-label">同时按住的物理修饰键</span>
      <ModifierChips
        selected={selectedModifiers}
        {platform}
        onchange={(mods) => (selectedModifiers = mods)}
      />
    </div>

    <div class="preview-actions">
      <label class="checkbox-row">
        <input type="checkbox" bind:checked={useDraft} />
        <span>预览当前编辑器草稿（取消勾选则查询服务已生效快照）</span>
      </label>

      <button
        class="btn btn-primary"
        onclick={runPreview}
        disabled={running || !store.connected}
      >
        {running ? "计算中..." : "执行命中预览"}
      </button>
    </div>
  </section>

  {#if previewError}
    <div class="banner banner-danger">
      <div>
        <strong>预览失败</strong>
        <p class="banner-desc">{previewError.message}</p>
      </div>
    </div>
  {/if}

  {#if result}
    <section class="card result-card">
      <div class="card-head">
        <h3>预览结果</h3>
        <span class="mono muted">
          输入：{selectedModifiers.length > 0 ? `${selectedModifiers.join("+")}+` : ""}{formatKey(selectedKey)}
          {#if appId.trim()}
            @ {appId.trim()}
          {/if}
        </span>
      </div>

      {#if result === "emergency_pause"}
        <div class="banner banner-warn">
          <div>
            <strong>命中紧急逃生（emergency_pause）</strong>
            <p class="banner-desc">
              <code>Ctrl+Alt+Shift+Esc</code> 由引擎最底层硬编码处理，优先级高于所有用户规则，触发后立即透传并释放合成按键。
            </p>
          </div>
        </div>
      {:else if result === "forward"}
        <div class="banner banner-info">
          <div>
            <strong>原样透传（forward）</strong>
            <p class="banner-desc">
              当前基础层与作用域下没有匹配规则，系统将原样放行该输入事件。
            </p>
          </div>
        </div>
      {:else if "pending" in result}
        <div class="banner banner-info">
          <div>
            <strong>进入多键待决状态（pending: {result.pending.kind}）</strong>
            <p class="banner-desc">
              该键为 <code>{result.pending.kind}</code> 规则首键，将等待后续按键最多
              <strong>{result.pending.timeout_ms} ms</strong>（超时或按错时补发原始按键）。
            </p>
          </div>
        </div>
      {:else if "rule" in result}
        <div class="match-box">
          <div class="match-badges">
            <span class="pill pill-ok">命中规则 #{result.rule.rule_number}</span>
            <span class="pill pill-info">
              {result.rule.app_specific ? "应用专属作用域" : "全局作用域"}
            </span>
            <span class="pill pill-muted">优先级 {result.rule.priority}</span>
          </div>
          {#if matchedRuleDoc}
            <div class="match-summary">
              <code class="mono">{summarizeRuleInput(matchedRuleDoc)}</code>
              <span class="muted">→</span>
              <strong>{summarizeAction(matchedRuleDoc.action)}</strong>
            </div>
          {/if}
        </div>
      {/if}
    </section>
  {/if}

  <p class="footnote">
    说明：预览仅模拟当前平台的基础层首次按下，不模拟运行中已激活的虚拟层、待决长按、连发或系统保留快捷键冲突（外部快捷键发现待后续阶段接入）。
  </p>
</div>

<style>
  .preview-form {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .form-grid-2 {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 12px;
  }

  .quick-apps {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    gap: 6px;
    font-size: 12px;
  }

  .quick-chip {
    padding: 3px 9px;
    border-radius: 999px;
    border: 1px solid var(--border-subtle);
    background: var(--bg-input);
    color: var(--text-secondary);
    font-size: 11.5px;
  }

  .quick-chip:hover {
    border-color: var(--accent);
    color: var(--text-primary);
  }

  .quick-chip-active {
    background: var(--accent-bg);
    border-color: var(--accent);
    color: var(--accent);
  }

  .preview-actions {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
    padding-top: 8px;
    border-top: 1px solid var(--border-subtle);
  }

  .checkbox-row {
    display: flex;
    align-items: center;
    gap: 8px;
    color: var(--text-secondary);
    cursor: pointer;
  }

  .match-box {
    padding: 14px;
    border-radius: var(--radius-md);
    background: var(--success-bg);
    border: 1px solid var(--success-border);
    display: flex;
    flex-direction: column;
    gap: 10px;
  }

  .match-badges {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  .match-summary {
    display: flex;
    align-items: center;
    gap: 10px;
    font-size: 14px;
  }
</style>
