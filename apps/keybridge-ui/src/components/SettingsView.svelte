<script lang="ts">
  import {
    describePermission,
    formatPlatformName,
    shortRevision,
  } from "../lib/format";
  import { assessPermissions } from "../lib/permissions";
  import type { KeyboardLayoutId, ThemeMode } from "../lib/preferences";
  import { prefs } from "../lib/prefs.svelte";
  import { cloneDocument } from "../lib/ruleHelpers";
  import { store } from "../lib/store.svelte";
  import Icon, { type IconName } from "./Icon.svelte";

  type SettingsSection = "appearance" | "application" | "permissions";

  let activeSection = $state<SettingsSection>("appearance");

  const themeOptions: {
    id: ThemeMode;
    title: string;
    desc: string;
    icon: IconName;
  }[] = [
    {
      id: "light",
      title: "正常模式（亮色）",
      desc: "纯白卡片与柔和中性灰底，日间清晰通透",
      icon: "sun",
    },
    {
      id: "dark",
      title: "暗色模式",
      desc: "克制的深炭灰基底，低眩光护眼",
      icon: "moon",
    },
    {
      id: "system",
      title: "跟随系统",
      desc: "自动同步操作系统明暗外观切换",
      icon: "monitor",
    },
  ];

  const layoutOptions: { id: KeyboardLayoutId; title: string; desc: string }[] = [
    { id: "compact60", title: "60% 紧凑", desc: "主字母与数字区，适合笔记本与紧凑键盘" },
    { id: "tkl", title: "TKL 标准", desc: "含 F1–F12 功能区、方向键与翻页键" },
    { id: "full", title: "全尺寸含小键盘", desc: "含右侧数字小键盘（Numpad 0–9、NPEnt 等）" },
  ];

  const permAssessment = $derived(
    assessPermissions(
      store.capabilities?.platform,
      store.permissions,
      store.status?.capture,
    ),
  );

  const listenPerm = $derived(
    store.permissions ? describePermission(store.permissions.listen) : null,
  );
  const postPerm = $derived(
    store.permissions ? describePermission(store.permissions.post) : null,
  );
  const accPerm = $derived(
    store.permissions
      ? describePermission(store.permissions.accessibility)
      : null,
  );

  async function updateProfileName(nextName: string) {
    if (!store.draftDocument) return;
    const trimmed = nextName.trim();
    if (!trimmed) return;
    const next = cloneDocument(store.draftDocument);
    next.profile = trimmed;
    await store.updateDocument(next);
  }
</script>

<div class="page">
  <header class="page-head">
    <div>
      <h2>设置</h2>
      <p class="subtitle">
        管理外观主题、虚拟键盘默认配列、应用配置与系统权限诊断。
      </p>
    </div>
  </header>

  <div class="settings-tabs" role="tablist">
    <button
      type="button"
      role="tab"
      aria-selected={activeSection === "appearance"}
      class={["tab-btn", { "tab-btn-active": activeSection === "appearance" }]}
      onclick={() => (activeSection = "appearance")}
    >
      <Icon name="sun" size={14} />
      <span>外观与交互</span>
    </button>
    <button
      type="button"
      role="tab"
      aria-selected={activeSection === "application"}
      class={["tab-btn", { "tab-btn-active": activeSection === "application" }]}
      onclick={() => (activeSection = "application")}
    >
      <Icon name="settings" size={14} />
      <span>应用配置</span>
    </button>
    <button
      type="button"
      role="tab"
      aria-selected={activeSection === "permissions"}
      class={["tab-btn", { "tab-btn-active": activeSection === "permissions" }]}
      onclick={() => (activeSection = "permissions")}
    >
      <Icon name="shield" size={14} />
      <span>权限与诊断</span>
      {#if permAssessment.needsAttention}
        <span class="dot dot-danger"></span>
      {/if}
    </button>
  </div>

  {#if activeSection === "appearance"}
    <section class="card section-card">
      <div class="card-head">
        <div>
          <h3>主题模式</h3>
          <p class="card-sub">
            当前实际生效：{prefs.effectiveTheme === "dark" ? "暗色模式" : "正常模式（亮色）"}
          </p>
        </div>
      </div>

      <div class="theme-grid">
        {#each themeOptions as opt}
          <button
            type="button"
            class={["theme-card", { "theme-card-active": prefs.theme === opt.id }]}
            onclick={() => prefs.setTheme(opt.id)}
          >
            <div class={["theme-preview", `preview-${opt.id}`]}>
              <div class="preview-bar"></div>
              <div class="preview-body">
                <div class="preview-side"></div>
                <div class="preview-main">
                  <div class="preview-line"></div>
                  <div class="preview-line short"></div>
                </div>
              </div>
            </div>
            <div class="theme-meta">
              <div class="theme-title">
                <Icon name={opt.icon} size={15} />
                <span>{opt.title}</span>
              </div>
              <p class="theme-desc">{opt.desc}</p>
            </div>
          </button>
        {/each}
      </div>
    </section>

    <section class="card section-card">
      <div class="card-head">
        <div>
          <h3>虚拟键盘与录制偏好</h3>
          <p class="card-sub">
            偏好仅保存在本机浏览器存储中，不会修改您的 TOML 配置文件。
          </p>
        </div>
      </div>

      <div class="layout-grid">
        {#each layoutOptions as opt}
          <button
            type="button"
            class={[
              "option-card",
              { "option-card-active": prefs.keyboardLayout === opt.id },
            ]}
            onclick={() => prefs.setKeyboardLayout(opt.id)}
          >
            <strong>{opt.title}</strong>
            <span>{opt.desc}</span>
          </button>
        {/each}
      </div>

      <div class="toggle-list">
        <label class="toggle-row">
          <div>
            <strong>进入规则配置时默认展开虚拟键盘</strong>
            <p class="card-sub">关闭后仍可随时在规则配置页右上角展开。</p>
          </div>
          <input
            type="checkbox"
            checked={prefs.showVirtualKeyboard}
            onchange={(e) =>
              prefs.setShowVirtualKeyboard(
                (e.currentTarget as HTMLInputElement).checked,
              )}
          />
        </label>

        <label class="toggle-row">
          <div>
            <strong>录制组合键时自动将主修饰键转为跨平台 Primary</strong>
            <p class="card-sub">
              macOS 下将 Command 录为 <code>Primary</code>，Windows 下将 Ctrl 录为 <code>Primary</code>，便于单份配置跨平台通用。
            </p>
          </div>
          <input
            type="checkbox"
            checked={prefs.preferPrimaryOnRecord}
            onchange={(e) =>
              prefs.setPreferPrimaryOnRecord(
                (e.currentTarget as HTMLInputElement).checked,
              )}
          />
        </label>
      </div>
    </section>
  {:else if activeSection === "application"}
    <section class="card section-card">
      <div class="card-head">
        <div>
          <h3>配置文件与连接</h3>
          <p class="card-sub">
            本配置窗口按需启动，关闭后立即退出 WebView；后台由 <code>keybridge-daemon</code> 持续运行。
          </p>
        </div>
        <div class="head-actions">
          <button
            class="btn btn-sm btn-ghost"
            onclick={() => store.refreshSnapshot()}
            disabled={!store.tauriAvailable || store.loading}
          >
            <Icon name="refresh" size={14} />
            <span>刷新快照</span>
          </button>
          <button
            class="btn btn-sm btn-ghost"
            onclick={() => store.reconnect()}
            disabled={!store.tauriAvailable}
          >
            重新连接 IPC
          </button>
        </div>
      </div>

      <dl class="kv-list">
        <div class="kv-row">
          <dt>本机 IPC 端点</dt>
          <dd class="mono">{store.endpoint}</dd>
        </div>
        <div class="kv-row">
          <dt>连接状态</dt>
          <dd>
            <span class="pill pill-{store.connected ? 'ok' : 'danger'}">
              {store.connected ? "已连接" : "未连接"}
            </span>
          </dd>
        </div>
        <div class="kv-row">
          <dt>当前配置 Profile</dt>
          <dd style="width: 240px;">
            {#if store.draftDocument}
              <input
                class="input"
                value={store.draftDocument.profile}
                onchange={(e) =>
                  updateProfileName((e.currentTarget as HTMLInputElement).value)}
              />
            {:else}
              <span class="muted">{store.status?.profile ?? "—"}</span>
            {/if}
          </dd>
        </div>
        <div class="kv-row">
          <dt>生效配置版本 / 磁盘版本</dt>
          <dd class="mono">
            {shortRevision(store.activeRevision)} / {shortRevision(store.diskRevision)}
          </dd>
        </div>
        <div class="kv-row">
          <dt>文件监听健康状态</dt>
          <dd>
            <span
              class="pill pill-{store.status?.watcher_healthy ? 'ok' : 'warn'}"
            >
              {store.status?.watcher_healthy ? "正常" : "未知 / 异常"}
            </span>
          </dd>
        </div>
      </dl>
    </section>

    <section class="card section-card">
      <div class="card-head">
        <h3>安全与隐私边界</h3>
      </div>
      <dl class="kv-list">
        <div class="kv-row">
          <dt>底层紧急逃生快捷键</dt>
          <dd>
            <kbd>Ctrl</kbd> + <kbd>Alt</kbd> + <kbd>Shift</kbd> + <kbd>Esc</kbd>
          </dd>
        </div>
        <div class="kv-row">
          <dt>事件流脱敏策略</dt>
          <dd class="muted">仅传输离散健康状态与版本号，不记录逐键文本或密码</dd>
        </div>
        <div class="kv-row">
          <dt>暂停状态保护</dt>
          <dd class="muted">保存并应用配置不会自动解除暂停，避免误触发</dd>
        </div>
      </dl>
    </section>
  {:else}
    <section class="card section-card">
      <div class="card-head">
        <div>
          <h3>当前系统权限状态</h3>
          <p class="card-sub">{permAssessment.summary}</p>
        </div>
        <div class="head-actions">
          <button
            class="btn btn-sm btn-ghost"
            onclick={() => store.refreshPermissions()}
            disabled={!store.connected}
          >
            <Icon name="refresh" size={14} />
            <span>重新检测</span>
          </button>
          {#if permAssessment.isWindows}
            <button
              class="btn btn-sm btn-primary"
              onclick={() => store.openPermissionGuide()}
            >
              <Icon name="shield" size={14} />
              <span>打开 Windows 权限引导</span>
            </button>
          {:else}
            <button
              class="btn btn-sm btn-primary"
              onclick={() =>
                store.requestPermissionSettings(permAssessment.primaryTarget)}
            >
              <Icon name="external" size={14} />
              <span>前往系统设置授权</span>
            </button>
          {/if}
        </div>
      </div>

      {#if listenPerm && postPerm && accPerm}
        <dl class="kv-list">
          <div class="kv-row">
            <dt>输入监控（Listen / Input Monitoring）</dt>
            <dd class="perm-cell">
              <span class="pill pill-{listenPerm.tone}">{listenPerm.label}</span>
              {#if permAssessment.isMac}
                <button
                  class="btn btn-sm btn-ghost"
                  onclick={() => store.requestPermissionSettings("listen")}
                >
                  <Icon name="external" size={13} />
                  <span>打开设置</span>
                </button>
              {/if}
            </dd>
          </div>
          <div class="kv-row">
            <dt>辅助功能 / 设备控制和数据访问（Accessibility）</dt>
            <dd class="perm-cell">
              <span class="pill pill-{accPerm.tone}">{accPerm.label}</span>
              {#if permAssessment.isMac}
                <button
                  class="btn btn-sm btn-ghost"
                  onclick={() =>
                    store.requestPermissionSettings("accessibility")}
                >
                  <Icon name="external" size={13} />
                  <span>打开设置</span>
                </button>
              {/if}
            </dd>
          </div>
          <div class="kv-row">
            <dt>事件输出（Post / CGEventPost）</dt>
            <dd class="perm-cell">
              <span class="pill pill-{postPerm.tone}">{postPerm.label}</span>
            </dd>
          </div>
        </dl>
      {:else}
        <p class="muted">请先连接后台服务以读取实时权限预检。</p>
      {/if}
    </section>

    <section class="card section-card">
      <div class="card-head">
        <div>
          <h3>各平台权限需求分析</h3>
          <p class="card-sub">
            当前平台：{store.capabilities ? formatPlatformName(store.capabilities.platform) : "未知"}
          </p>
        </div>
      </div>

      <div class="two-col">
        <div class="platform-note">
          <h4>macOS（CGEventTap + IOHIDManager）</h4>
          <ul>
            <li><strong>输入监控</strong>：监听键盘物理输入事件流。</li>
            <li><strong>辅助功能（macOS 27.x 可见为「设备控制和数据访问」）</strong>：拦截并改写事件必需。</li>
            <li><strong>事件输出</strong>：合成映射按键与 Unicode 文本输出。</li>
            <li>需授权给实际启动 <code>keybridge-daemon</code> 的应用/终端或 LaunchAgent 身份，改完后重启服务生效。</li>
          </ul>
        </div>
        <div class="platform-note">
          <h4>Windows（用户态 WH_KEYBOARD_LL + SendInput）</h4>
          <ul>
            <li>不安装内核过滤驱动（如 <code>interception.sys</code>），不向游戏进程注入代码。</li>
            <li>普通权限即可在常规桌面应用中生效，无单独隐私开关。</li>
            <li>受 <strong>UIPI</strong> 限制，普通权限进程无法向管理员窗口/UAC 安全桌面注入按键；按需以管理员身份启动服务即可。</li>
          </ul>
          <button
            type="button"
            class="btn btn-sm btn-ghost"
            style="margin-top: 8px;"
            onclick={() => store.openPermissionGuide()}
          >
            查看详细权限引导弹窗
          </button>
        </div>
      </div>
    </section>
  {/if}
</div>

<style>
  .settings-tabs {
    display: inline-flex;
    padding: 4px;
    border-radius: var(--radius-md);
    background: var(--bg-elevated);
    border: 1px solid var(--border-subtle);
    gap: 4px;
    align-self: flex-start;
  }

  .tab-btn {
    display: inline-flex;
    align-items: center;
    gap: 7px;
    border: none;
    background: transparent;
    color: var(--text-secondary);
    padding: 6px 14px;
    border-radius: 7px;
    font-size: 13px;
    font-weight: 500;
    transition: all 0.14s ease;
  }

  .tab-btn:hover {
    color: var(--text-primary);
  }

  .tab-btn-active {
    background: var(--bg-surface);
    color: var(--text-primary);
    font-weight: 600;
    box-shadow: var(--shadow-xs);
  }

  .section-card {
    display: flex;
    flex-direction: column;
    gap: 14px;
  }

  .theme-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(210px, 1fr));
    gap: 12px;
  }

  .theme-card {
    display: flex;
    flex-direction: column;
    gap: 10px;
    text-align: left;
    padding: 12px;
    border-radius: var(--radius-md);
    border: 1.5px solid var(--border-subtle);
    background: var(--bg-surface);
    transition: border-color 0.14s ease, box-shadow 0.14s ease;
  }

  .theme-card:hover {
    border-color: var(--border-strong);
  }

  .theme-card-active {
    border-color: var(--accent);
    box-shadow: 0 0 0 3px var(--accent-bg);
  }

  .theme-preview {
    height: 76px;
    border-radius: 8px;
    border: 1px solid var(--border-subtle);
    overflow: hidden;
    display: flex;
    flex-direction: column;
  }

  .preview-light {
    background: #f5f6f8;
  }

  .preview-light .preview-bar {
    height: 16px;
    background: #ffffff;
    border-bottom: 1px solid #e4e4e7;
  }

  .preview-light .preview-side {
    width: 30%;
    background: #ffffff;
    border-right: 1px solid #e4e4e7;
  }

  .preview-light .preview-line {
    background: #e4e4e7;
  }

  .preview-dark {
    background: #1b1b1e;
  }

  .preview-dark .preview-bar {
    height: 16px;
    background: #27272b;
    border-bottom: 1px solid #35353b;
  }

  .preview-dark .preview-side {
    width: 30%;
    background: #222226;
    border-right: 1px solid #35353b;
  }

  .preview-dark .preview-line {
    background: #383840;
  }

  .preview-system {
    background: linear-gradient(115deg, #f5f6f8 50%, #1b1b1e 50%);
  }

  .preview-system .preview-bar {
    height: 16px;
    background: linear-gradient(115deg, #ffffff 50%, #27272b 50%);
    border-bottom: 1px solid rgba(128, 128, 128, 0.25);
  }

  .preview-system .preview-side {
    width: 30%;
    background: rgba(128, 128, 128, 0.12);
    border-right: 1px solid rgba(128, 128, 128, 0.2);
  }

  .preview-system .preview-line {
    background: rgba(128, 128, 128, 0.35);
  }

  .preview-body {
    flex: 1;
    display: flex;
  }

  .preview-main {
    flex: 1;
    padding: 10px;
    display: flex;
    flex-direction: column;
    gap: 6px;
  }

  .preview-line {
    height: 7px;
    border-radius: 999px;
    width: 78%;
  }

  .preview-line.short {
    width: 48%;
    background: var(--accent);
    opacity: 0.7;
  }

  .theme-title {
    display: flex;
    align-items: center;
    gap: 6px;
    font-weight: 600;
    font-size: 13.5px;
    color: var(--text-primary);
  }

  .theme-desc {
    margin: 3px 0 0;
    font-size: 12px;
    color: var(--text-muted);
  }

  .layout-grid {
    display: grid;
    grid-template-columns: repeat(auto-fit, minmax(200px, 1fr));
    gap: 10px;
  }

  .option-card {
    display: flex;
    flex-direction: column;
    gap: 4px;
    text-align: left;
    padding: 12px 14px;
    border-radius: var(--radius-md);
    border: 1.5px solid var(--border-subtle);
    background: var(--bg-surface);
  }

  .option-card:hover {
    border-color: var(--border-strong);
  }

  .option-card-active {
    border-color: var(--accent);
    background: var(--accent-bg);
  }

  .option-card span {
    font-size: 12px;
    color: var(--text-muted);
  }

  .toggle-list {
    display: flex;
    flex-direction: column;
    border-top: 1px solid var(--border-subtle);
    padding-top: 6px;
  }

  .toggle-row {
    display: flex;
    align-items: center;
    justify-content: space-between;
    gap: 16px;
    padding: 10px 0;
    border-bottom: 1px solid var(--border-subtle);
    cursor: pointer;
  }

  .toggle-row:last-child {
    border-bottom: none;
  }

  .toggle-row input[type="checkbox"] {
    width: 17px;
    height: 17px;
    accent-color: var(--accent);
    flex-shrink: 0;
  }

  .perm-cell {
    display: flex;
    align-items: center;
    gap: 8px;
  }

  .platform-note {
    padding: 14px 16px;
    border-radius: var(--radius-md);
    background: var(--bg-elevated);
    border: 1px solid var(--border-subtle);
  }

  .platform-note h4 {
    margin: 0 0 8px;
    font-size: 13.5px;
    font-weight: 700;
  }

  .platform-note ul {
    margin: 0;
    padding-left: 18px;
    display: flex;
    flex-direction: column;
    gap: 5px;
    color: var(--text-secondary);
    font-size: 12.5px;
  }
</style>
