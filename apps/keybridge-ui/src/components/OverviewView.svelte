<script lang="ts">
  import {
    describeCapture,
    describePermission,
    describeReloadError,
    describeService,
    formatPlatformName,
    hasMissingPermission,
    shortRevision,
    shouldUseResumeAction,
  } from "../lib/format";
  import { store } from "../lib/store.svelte";
  import Icon from "./Icon.svelte";

  const captureInfo = $derived(
    store.status ? describeCapture(store.status.capture) : null,
  );
  const serviceInfo = $derived(
    store.status ? describeService(store.status.service) : null,
  );
  const reloadErrorText = $derived(
    describeReloadError(store.status?.reload_error ?? null),
  );
  const missingPerm = $derived(hasMissingPermission(store.permissions));
  const useResumeBtn = $derived(
    store.status
      ? shouldUseResumeAction(store.status.paused, store.status.capture)
      : false,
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
</script>

<div class="page">
  <header class="page-head">
    <div>
      <h2>服务概览与控制</h2>
      <p class="subtitle">
        实时查看后台输入服务状态、权限预检、平台能力边界与离散事件通知。关闭本窗口后后台服务继续轻量运行。
      </p>
    </div>
    <div class="head-actions">
      <button
        class="btn btn-ghost"
        onclick={() => store.refreshSnapshot()}
        disabled={store.loading || !store.tauriAvailable}
      >
        {store.loading ? "刷新中..." : "刷新状态"}
      </button>
      <button
        class="btn btn-ghost"
        onclick={() => store.reconnect()}
        disabled={!store.tauriAvailable}
      >
        重新连接
      </button>
    </div>
  </header>

  {#if !store.tauriAvailable}
    <div class="banner banner-warn">
      <strong>非 Tauri 桌面运行环境</strong>
      <span>当前仅在普通浏览器中渲染界面，无法访问本机 Unix socket / 命名管道。请使用 <code>pnpm tauri dev</code> 启动配置窗口。</span>
    </div>
  {:else if !store.connected}
    <div class="banner banner-danger">
      <div>
        <strong>未连接到 keybridge-daemon（端点：{store.endpoint}）</strong>
        <p class="banner-desc">
          {store.connectionReason ?? "后台服务尚未启动或本机 IPC 不可达。"}
          请先在终端启动服务，例如：
        </p>
        <pre class="cmd-snippet">cargo run -p keybridge-daemon -- --config examples/minimal-config.toml --start-paused</pre>
      </div>
      <button class="btn btn-primary" onclick={() => store.reconnect()}>
        重试连接
      </button>
    </div>
  {/if}

  {#if store.status?.capture === "ReleaseFailed"}
    <div class="banner banner-danger">
      <div>
        <strong>按键释放未确认（ReleaseFailed）</strong>
        <p class="banner-desc">
          停止后端时无法确认所有已按下的合成按键已安全释放。服务已锁定恢复与配置切换。请检查系统是否有卡键，并正常退出后重新启动服务。
        </p>
      </div>
    </div>
  {/if}

  {#if reloadErrorText}
    <div class="banner banner-warn">
      <div>
        <strong>热重载或后端切换异常</strong>
        <p class="banner-desc">{reloadErrorText}</p>
      </div>
      <button class="btn btn-ghost" onclick={() => (store.activeTab = "source")}>
        前往源码排查
      </button>
    </div>
  {/if}

  {#if store.diskDiverged}
    <div class="banner banner-warn">
      <div>
        <strong>磁盘文件与运行中快照不一致</strong>
        <p class="banner-desc">
          当前生效版本 <code>{shortRevision(store.activeRevision)}</code>，磁盘版本
          <code>{shortRevision(store.diskRevision)}</code>。可在「TOML 源码」视图对比并决定保留哪一版。
        </p>
      </div>
      <button class="btn btn-ghost" onclick={() => (store.activeTab = "source")}>
        查看差异
      </button>
    </div>
  {/if}

  {#if store.status}
    <section class="stat-grid">
      <div class="card stat-card">
        <div class="stat-label">输入捕获状态</div>
        <div class="stat-value-row">
          <span class="pill pill-{captureInfo?.tone ?? 'muted'}">
            {captureInfo?.label}
          </span>
          <code class="raw-tag">{store.status.capture}</code>
        </div>
        <p class="stat-desc">{captureInfo?.detail}</p>
      </div>

      <div class="card stat-card">
        <div class="stat-label">后台服务与配置</div>
        <div class="stat-value-row">
          <span class="pill pill-{serviceInfo?.tone ?? 'muted'}">
            {serviceInfo?.label}
          </span>
          <span class="stat-strong">{store.status.profile}</span>
        </div>
        <p class="stat-desc">
          Schema v{store.status.schema_version} · 生效版本
          <code>{shortRevision(store.status.active_revision)}</code>
        </p>
      </div>

      <div class="card stat-card">
        <div class="stat-label">电源与设备</div>
        <div class="stat-value-row">
          <span class="stat-strong">{store.status.power}</span>
          <span class="muted">·</span>
          <span class="stat-strong">设备：{store.status.devices}</span>
        </div>
        <p class="stat-desc">
          文件监听：
          <span class={store.status.watcher_healthy ? "text-ok" : "text-danger"}>
            {store.status.watcher_healthy ? "正常" : "异常"}
          </span>
        </p>
      </div>

      <div class="card stat-card">
        <div class="stat-label">映射控制</div>
        <div class="stat-control-row">
          <button
            class="btn {useResumeBtn ? 'btn-success' : 'btn-warn'}"
            onclick={() => store.togglePause()}
            disabled={!store.canPauseOrResume}
          >
            {#if store.togglingPause}
              处理中...
            {:else if store.status.paused}
              恢复映射
            {:else if useResumeBtn}
              重试启动后端
            {:else}
              暂停映射
            {/if}
          </button>
        </div>
        <p class="stat-desc">
          紧急逃生组合键：<kbd>Ctrl</kbd>+<kbd>Alt</kbd>+<kbd>Shift</kbd>+<kbd>Esc</kbd>（不可被规则覆盖）
        </p>
      </div>
    </section>

    <section class="two-col">
      <div class="card">
        <div class="card-head">
          <h3>系统权限预检</h3>
          <button
            class="btn btn-sm btn-ghost"
            onclick={() => store.refreshPermissions()}
          >
            重新检测
          </button>
        </div>

        {#if listenPerm && postPerm && accPerm}
          <dl class="kv-list">
            <div class="kv-row">
              <dt>输入监听（Listen / Input Monitoring）</dt>
              <dd><span class="pill pill-{listenPerm.tone}">{listenPerm.label}</span></dd>
            </div>
            <div class="kv-row">
              <dt>事件输出（Post / CGEventPost）</dt>
              <dd><span class="pill pill-{postPerm.tone}">{postPerm.label}</span></dd>
            </div>
            <div class="kv-row">
              <dt>辅助功能（Accessibility）</dt>
              <dd><span class="pill pill-{accPerm.tone}">{accPerm.label}</span></dd>
            </div>
          </dl>
        {:else}
          <p class="muted">暂无权限预检结果。</p>
        {/if}

        {#if missingPerm && store.capabilities?.platform === "macos"}
          <div class="hint-box hint-warn">
            <strong>macOS 授权说明</strong>
            <p>
              请打开「系统设置 → 隐私与安全性」，为实际启动 <code>keybridge-daemon</code> 的应用或终端身份开启「输入监控」及「辅助功能」（部分系统版本显示为「设备控制和数据访问」），完成后点击上方「重新检测」并恢复映射。
            </p>
            <div class="banner-actions" style="margin-top: 10px;">
              <button
                class="btn btn-sm btn-primary"
                onclick={() => store.requestPermissionSettings("listen")}
              >
                <Icon name="external" size={13} />
                <span>打开输入监控设置</span>
              </button>
              <button
                class="btn btn-sm btn-ghost"
                onclick={() => store.requestPermissionSettings("accessibility")}
              >
                <Icon name="external" size={13} />
                <span>打开辅助功能设置</span>
              </button>
            </div>
          </div>
        {:else if store.capabilities?.platform === "windows"}
          <div class="hint-box hint-warn">
            <strong>Windows 权限与 UIPI 说明</strong>
            <p>
              普通桌面应用无需额外隐私开关；管理员权限窗口受 UIPI 限制。
            </p>
            <div class="banner-actions" style="margin-top: 8px;">
              <button
                class="btn btn-sm btn-primary"
                onclick={() => store.openPermissionGuide()}
              >
                <Icon name="shield" size={13} />
                <span>查看权限引导</span>
              </button>
            </div>
          </div>
        {:else}
          <p class="footnote">
            字段为「未知 / 不适用」表示当前操作系统未提供无弹窗预检接口，不代表已获授权。
          </p>
        {/if}
      </div>

      <div class="card">
        <div class="card-head">
          <h3>平台能力矩阵</h3>
          {#if store.capabilities}
            <span class="pill pill-info">
              {formatPlatformName(store.capabilities.platform)}
            </span>
          {/if}
        </div>

        {#if store.capabilities}
          <dl class="kv-list">
            <div class="kv-row">
              <dt>键盘重映射后端</dt>
              <dd>
                <span class="pill pill-{store.capabilities.keyboard ? 'ok' : 'muted'}">
                  {store.capabilities.keyboard ? "已支持" : "未启用"}
                </span>
              </dd>
            </div>
            <div class="kv-row">
              <dt>鼠标按键 / 滚轮 / Drag-to-Scroll</dt>
              <dd>
                <span class="pill pill-{store.capabilities.mouse ? 'ok' : 'muted'}">
                  {store.capabilities.mouse ? "已支持" : "待实现（阶段 3）"}
                </span>
              </dd>
            </div>
            <div class="kv-row">
              <dt>按物理设备过滤规则</dt>
              <dd>
                <span class="pill pill-{store.capabilities.device_rules ? 'ok' : 'muted'}">
                  {store.capabilities.device_rules ? "已支持" : "暂未支持"}
                </span>
              </dd>
            </div>
            <div class="kv-row">
              <dt>捕获链路状态可验证</dt>
              <dd>
                <span
                  class="pill pill-{store.capabilities.capture_verifiable ? 'ok' : 'warn'}"
                >
                  {store.capabilities.capture_verifiable ? "可验证" : "不可直接验证"}
                </span>
              </dd>
            </div>
            <div class="kv-row">
              <dt>Caps Lock → F18 桥接（启动参数）</dt>
              <dd>
                <span
                  class="pill pill-{store.capabilities.caps_lock_via_f18 ? 'info' : 'muted'}"
                >
                  {store.capabilities.caps_lock_via_f18 ? "已启用" : "未启用"}
                </span>
              </dd>
            </div>
          </dl>
        {/if}

        <p class="footnote">
          能力矩阵实时读取自 <code>GetCapabilities</code>，未实现能力保持如实标注。
        </p>
      </div>
    </section>
  {/if}

  <section class="card">
    <div class="card-head">
      <div>
        <h3>服务离散事件流</h3>
        <p class="card-sub">
          通过 <code>SubscribeEvents</code> 接收健康变化、配置应用/拒绝与丢弃计数；不传输逐键文本、命令参数或配置正文。逐键事件监视器待后端扩展。
        </p>
      </div>
      {#if store.lastSyncedAt}
        <span class="muted mono">最近同步 {store.lastSyncedAt}</span>
      {/if}
    </div>

    {#if store.activities.length === 0}
      <p class="empty-hint">暂无事件记录。</p>
    {:else}
      <ul class="event-list">
        {#each store.activities as item (item.id)}
          <li class="event-item event-{item.level}">
            <span class="event-time mono">{item.time}</span>
            <span class="event-dot"></span>
            <span class="event-text">{item.text}</span>
          </li>
        {/each}
      </ul>
    {/if}
  </section>
</div>
