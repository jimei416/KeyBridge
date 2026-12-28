<script lang="ts">
  import { onDestroy, onMount } from "svelte";
  import AppsCommandsView from "./components/AppsCommandsView.svelte";
  import OverviewView from "./components/OverviewView.svelte";
  import PreviewView from "./components/PreviewView.svelte";
  import RulesView from "./components/RulesView.svelte";
  import SourceView from "./components/SourceView.svelte";
  import {
    describeCapture,
    shortRevision,
    shouldUseResumeAction,
  } from "./lib/format";
  import { store, type NavTab } from "./lib/store.svelte";

  const navItems: { id: NavTab; label: string; hint: string }[] = [
    { id: "overview", label: "概览与控制", hint: "状态 / 权限 / 能力" },
    { id: "rules", label: "规则配置", hint: "可视化卡片与键位" },
    { id: "apps", label: "应用与命令", hint: "App Alias / 外部程序" },
    { id: "source", label: "TOML 源码", hint: "双向编辑与冲突对比" },
    { id: "preview", label: "规则预览", hint: "基础层命中测试" },
  ];

  const captureBadge = $derived(
    store.status ? describeCapture(store.status.capture) : null,
  );
  const useResumeBtn = $derived(
    store.status
      ? shouldUseResumeAction(store.status.paused, store.status.capture)
      : false,
  );

  async function selectTab(tab: NavTab) {
    if (tab === store.activeTab) return;
    if (store.activeTab === "source" && (tab === "rules" || tab === "apps")) {
      const ok = await store.syncDocumentFromSource();
      if (!ok) {
        store.applyNotice = {
          tone: "danger",
          text: "当前 TOML 源码存在语法或结构错误，无法切换至可视化视图。请先修复源码错误。",
        };
        return;
      }
    }
    store.activeTab = tab;
  }

  onMount(() => {
    void store.start();
  });

  onDestroy(() => {
    store.stop();
  });
</script>

<div class="shell">
  <aside class="sidebar">
    <div class="brand">
      <div class="brand-mark">KB</div>
      <div>
        <div class="brand-name">KeyBridge</div>
        <div class="brand-ver">Schema v1 · 键盘配置端</div>
      </div>
    </div>

    <nav class="nav">
      {#each navItems as item}
        <button
          class={["nav-item", { active: store.activeTab === item.id }]}
          onclick={() => selectTab(item.id)}
        >
          <span class="nav-label">{item.label}</span>
          <span class="nav-hint">{item.hint}</span>
          {#if item.id === "source" && (store.conflictDetected || store.diskDiverged)}
            <span class="nav-dot dot-warn" title="存在冲突或磁盘差异"></span>
          {:else if item.id === "rules" && store.draftDocument}
            <span class="nav-count">{store.draftDocument.rules.length}</span>
          {/if}
        </button>
      {/each}
    </nav>

    <div class="sidebar-foot">
      <div class="conn-indicator">
        <span class={["dot", store.connected ? "dot-ok" : "dot-danger"]}></span>
        <span>{store.connected ? `已连接 (${store.endpoint})` : "未连接后台服务"}</span>
      </div>
      {#if store.status}
        <div class="foot-meta mono">
          rev {shortRevision(store.activeRevision)}
        </div>
      {/if}
    </div>
  </aside>

  <div class="workspace">
    <header class="topbar">
      <div class="topbar-left">
        {#if store.status && captureBadge}
          <span class="pill pill-{captureBadge.tone}">{captureBadge.label}</span>
          <span class="topbar-profile">
            Profile: <strong>{store.status.profile}</strong>
          </span>
        {:else}
          <span class="pill pill-muted">离线模式</span>
        {/if}

        {#if store.dirty}
          <span class="pill pill-warn">草稿未保存</span>
        {/if}
        {#if store.conflictDetected}
          <span class="pill pill-danger">版本冲突</span>
        {/if}
      </div>

      <div class="topbar-right">
        {#if store.status}
          <button
            class="btn btn-sm {useResumeBtn ? 'btn-success' : 'btn-warn'}"
            onclick={() => store.togglePause()}
            disabled={!store.canPauseOrResume}
          >
            {store.status.paused
              ? "恢复映射"
              : useResumeBtn
                ? "重试启动"
                : "暂停映射"}
          </button>
        {/if}

        {#if store.dirty}
          <button
            class="btn btn-sm btn-ghost"
            onclick={() => store.discardDraftAndReload()}
            disabled={store.applying}
          >
            放弃草稿
          </button>
          <button
            class="btn btn-sm btn-primary"
            onclick={() => store.saveAndApply()}
            disabled={store.applying || !store.connected}
          >
            {store.applying ? "保存中..." : "保存并应用"}
          </button>
        {/if}
      </div>
    </header>

    {#if store.applyNotice}
      <div class="toast-bar toast-{store.applyNotice.tone}">
        <span>{store.applyNotice.text}</span>
        <button class="toast-close" onclick={() => (store.applyNotice = null)}>
          ×
        </button>
      </div>
    {/if}

    <main class="content">
      {#if store.activeTab === "overview"}
        <OverviewView />
      {:else if store.activeTab === "rules"}
        <RulesView />
      {:else if store.activeTab === "apps"}
        <AppsCommandsView />
      {:else if store.activeTab === "source"}
        <SourceView />
      {:else}
        <PreviewView />
      {/if}
    </main>
  </div>
</div>
