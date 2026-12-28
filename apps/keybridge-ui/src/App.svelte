<script lang="ts">
  import { onMount } from "svelte";
  import { getSnapshot, isTauriRuntime, normalizeUiError } from "./lib/api";
  import type { DaemonSnapshot, UiError } from "./lib/types";

  let snapshot = $state<DaemonSnapshot | null>(null);
  let error = $state<UiError | null>(null);
  let loading = $state(false);

  async function refresh() {
    if (!isTauriRuntime()) return;
    loading = true;
    error = null;
    try {
      snapshot = await getSnapshot();
    } catch (err) {
      error = normalizeUiError(err);
    } finally {
      loading = false;
    }
  }

  onMount(() => {
    void refresh();
  });
</script>

<main style="padding: 24px;">
  <h1>KeyBridge</h1>
  {#if loading}
    <p>正在连接本地服务...</p>
  {:else if error}
    <p>{error.message}</p>
  {:else if snapshot}
    <p>已连接到 {snapshot.endpoint}，当前配置：{snapshot.status.profile}</p>
  {:else}
    <p>请在 Tauri 桌面环境中运行 KeyBridge 配置端。</p>
  {/if}
</main>
