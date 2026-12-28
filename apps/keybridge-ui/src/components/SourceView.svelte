<script lang="ts">
  import { shortRevision } from "../lib/format";
  import { store } from "../lib/store.svelte";

  let textareaEl = $state<HTMLTextAreaElement | null>(null);
  let gutterEl = $state<HTMLDivElement | null>(null);

  const lineCount = $derived(Math.max(1, store.draftSource.split("\n").length));
  const lineNumbers = $derived(
    Array.from({ length: lineCount }, (_, index) => index + 1),
  );
  const errorLine = $derived(store.draftDiagnostic?.line ?? null);

  function syncScroll() {
    if (textareaEl && gutterEl) {
      gutterEl.scrollTop = textareaEl.scrollTop;
    }
  }

  function jumpToDiagnostic() {
    if (!textareaEl || !store.draftDiagnostic?.line) return;
    const targetLine = store.draftDiagnostic.line;
    const targetCol = store.draftDiagnostic.column ?? 1;
    const lines = store.draftSource.split("\n");
    let offset = 0;
    for (let i = 0; i < Math.min(targetLine - 1, lines.length); i++) {
      offset += lines[i].length + 1;
    }
    const lineLen = lines[targetLine - 1]?.length ?? 0;
    const start = offset + Math.min(Math.max(0, targetCol - 1), lineLen);
    const end = offset + lineLen;
    textareaEl.focus();
    textareaEl.setSelectionRange(start, Math.max(start, end));
  }

  async function handleValidate() {
    const valid = await store.validateDraft();
    if (valid) {
      store.applyNotice = {
        tone: "ok",
        text: "服务端双平台编译校验通过，可以保存并应用。",
      };
    }
  }

  async function forceSaveOverDisk() {
    await store.refreshStatusAndConfig(true);
    const latestDisk = store.diskRevision ?? store.activeRevision;
    await store.saveAndApply(latestDisk);
  }
</script>

<div class="page">
  <header class="page-head">
    <div>
      <h2>TOML 配置源码</h2>
      <p class="subtitle">
        与卡片视图共享同一份源码。保存时提交基准版本校验，服务端校验通过后原子写入并热切换；失败时保持旧规则继续运行。
      </p>
    </div>
    <div class="head-actions">
      <button
        class="btn btn-ghost"
        onclick={handleValidate}
        disabled={store.validating || !store.connected}
      >
        {store.validating ? "校验中..." : "校验配置"}
      </button>
      <button
        class="btn btn-ghost"
        onclick={() => store.discardDraftAndReload()}
        disabled={!store.dirty || store.applying}
      >
        放弃草稿
      </button>
      <button
        class="btn btn-primary"
        onclick={() => store.saveAndApply()}
        disabled={!store.connected || store.applying}
      >
        {store.applying ? "应用中..." : "保存并应用"}
      </button>
    </div>
  </header>

  {#if store.conflictDetected || store.diskDiverged}
    <section class="conflict-panel">
      <div class="conflict-head">
        <div>
          <strong>
            {store.conflictDetected
              ? "检测到外部配置版本冲突（已保留你的草稿）"
              : "磁盘配置与当前生效快照分离"}
          </strong>
          <p class="banner-desc">
            当前生效版本 <code>{shortRevision(store.activeRevision)}</code>
            · 磁盘版本 <code>{shortRevision(store.diskRevision)}</code>。
            请对比两侧内容后明确选择处理方式，系统不会静默覆盖你的改动。
          </p>
        </div>
        <div class="conflict-actions">
          {#if store.diskSource !== null}
            <button
              class="btn btn-sm btn-ghost"
              onclick={() => store.adoptDiskSource()}
            >
              采用磁盘版本到草稿
            </button>
          {/if}
          <button
            class="btn btn-sm btn-ghost"
            onclick={() => store.discardDraftAndReload()}
          >
            放弃草稿并重载生效版
          </button>
          <button
            class="btn btn-sm btn-warn"
            onclick={forceSaveOverDisk}
            disabled={store.applying}
          >
            以最新磁盘版本为基准保存我的草稿
          </button>
        </div>
      </div>

      <div class="diff-grid">
        <div class="diff-pane">
          <div class="diff-title">我的草稿</div>
          <pre class="diff-pre mono">{store.draftSource}</pre>
        </div>
        <div class="diff-pane">
          <div class="diff-title">
            {store.diskSource !== null ? "磁盘当前内容" : "服务已生效内容"}
          </div>
          <pre class="diff-pre mono">{store.diskSource ?? store.savedSource}</pre>
        </div>
      </div>
    </section>
  {/if}

  {#if store.draftDiagnostic}
    <div class="banner banner-danger">
      <div>
        <strong>
          诊断错误 [{store.draftDiagnostic.code}]
          {#if store.draftDiagnostic.line}
            · 第 {store.draftDiagnostic.line} 行
            {#if store.draftDiagnostic.column}
              第 {store.draftDiagnostic.column} 列
            {/if}
          {/if}
          {#if store.draftDiagnostic.rule_number}
            · 规则 #{store.draftDiagnostic.rule_number}
          {/if}
        </strong>
        <p class="banner-desc">
          {#if store.draftDiagnostic.path}
            <code>{store.draftDiagnostic.path}</code> —
          {/if}
          {store.draftDiagnostic.message}
        </p>
      </div>
      {#if store.draftDiagnostic.line}
        <button class="btn btn-sm btn-ghost" onclick={jumpToDiagnostic}>
          定位错误行
        </button>
      {/if}
    </div>
  {/if}

  <section class="editor-shell card">
    <div class="editor-meta">
      <span class="mono">
        active: {shortRevision(store.activeRevision)} · disk: {shortRevision(store.diskRevision)}
      </span>
      <span>
        {lineCount} 行 · {store.dirty ? "已修改（未保存）" : "与服务生效版本一致"}
      </span>
    </div>

    <div class="code-container">
      <div class="line-gutter mono" bind:this={gutterEl} aria-hidden="true">
        {#each lineNumbers as num}
          <div class={["gutter-num", { "gutter-err": errorLine === num }]}>
            {num}
          </div>
        {/each}
      </div>
      <textarea
        bind:this={textareaEl}
        class="code-editor mono"
        spellcheck="false"
        value={store.draftSource}
        oninput={(e) =>
          store.setDraftSource((e.currentTarget as HTMLTextAreaElement).value)}
        onscroll={syncScroll}
      ></textarea>
    </div>
  </section>
</div>

<style>
  .conflict-panel {
    background: var(--warn-bg);
    border: 1px solid var(--warn-border);
    border-radius: var(--radius-md);
    padding: 14px 16px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .conflict-head {
    display: flex;
    flex-wrap: wrap;
    align-items: center;
    justify-content: space-between;
    gap: 12px;
  }

  .conflict-actions {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
  }

  .diff-grid {
    display: grid;
    grid-template-columns: repeat(2, minmax(0, 1fr));
    gap: 12px;
  }

  .diff-pane {
    background: var(--bg-input);
    border: 1px solid var(--border-subtle);
    border-radius: var(--radius-sm);
    overflow: hidden;
  }

  .diff-title {
    padding: 6px 10px;
    font-size: 12px;
    font-weight: 600;
    color: var(--text-secondary);
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-surface);
  }

  .diff-pre {
    margin: 0;
    padding: 10px;
    font-size: 12px;
    line-height: 1.5;
    max-height: 220px;
    overflow: auto;
    white-space: pre;
  }

  .editor-shell {
    padding: 0;
    overflow: hidden;
  }

  .editor-meta {
    display: flex;
    align-items: center;
    justify-content: space-between;
    padding: 9px 14px;
    border-bottom: 1px solid var(--border-subtle);
    background: var(--bg-elevated);
    font-size: 12px;
    color: var(--text-secondary);
  }

  .code-container {
    display: grid;
    grid-template-columns: 52px minmax(0, 1fr);
    height: 520px;
    background: var(--bg-input);
  }

  .line-gutter {
    overflow: hidden;
    padding: 12px 0;
    border-right: 1px solid var(--border-subtle);
    background: var(--bg-sidebar);
    color: var(--text-muted);
    font-size: 12.5px;
    line-height: 1.6;
    text-align: right;
    user-select: none;
  }

  .gutter-num {
    padding-right: 10px;
  }

  .gutter-err {
    background: var(--danger-bg);
    color: var(--danger);
    font-weight: 700;
  }

  .code-editor {
    width: 100%;
    height: 100%;
    border: none;
    outline: none;
    resize: none;
    padding: 12px 14px;
    background: transparent;
    color: var(--text-primary);
    font-size: 12.5px;
    line-height: 1.6;
    white-space: pre;
    overflow: auto;
    tab-size: 2;
  }
</style>
