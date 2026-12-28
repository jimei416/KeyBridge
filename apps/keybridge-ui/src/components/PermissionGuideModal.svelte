<script lang="ts">
  import { store } from "../lib/store.svelte";
  import Icon from "./Icon.svelte";

  const platform = $derived(store.capabilities?.platform ?? "macos");
  const isWindows = $derived(platform === "windows");

  function handleKeydown(event: KeyboardEvent) {
    if (event.key === "Escape" && store.permissionGuideOpen) {
      store.closePermissionGuide();
    }
  }

  async function retryAndRefresh() {
    await store.refreshPermissions();
    if (store.status && (store.status.paused || store.status.capture === "Unavailable" || store.status.capture === "PermissionDenied")) {
      await store.togglePause();
    } else {
      await store.refreshSnapshot();
    }
  }
</script>

<svelte:window onkeydown={handleKeydown} />

{#if store.permissionGuideOpen}
  <div
    class="modal-backdrop"
    role="dialog"
    aria-modal="true"
    aria-labelledby="perm-modal-title"
    tabindex="-1"
    onclick={(e) => {
      if (e.target === e.currentTarget) store.closePermissionGuide();
    }}
    onkeydown={(e) => {
      if (e.key === "Escape") store.closePermissionGuide();
    }}
  >
    <div class="modal-card">
      <div class="modal-head">
        <div class="modal-title-row">
          <span class="modal-icon">
            <Icon name="shield" size={18} />
          </span>
          <div>
            <h3 id="perm-modal-title">
              {isWindows ? "Windows 权限与 UIPI 引导" : "macOS 输入权限授权引导"}
            </h3>
            <p class="modal-sub">
              {isWindows
                ? "了解用户态键盘钩子的权限边界与管理员窗口提权方式"
                : "为实际启动 keybridge-daemon 的身份开启输入监控与辅助功能"}
            </p>
          </div>
        </div>
        <button
          type="button"
          class="btn btn-sm btn-ghost"
          aria-label="关闭弹窗"
          onclick={() => store.closePermissionGuide()}
        >
          <Icon name="x" size={15} />
        </button>
      </div>

      {#if store.permissionGuideReason}
        <div class="banner banner-warn">
          <span class="banner-desc" style="margin: 0;">{store.permissionGuideReason}</span>
        </div>
      {/if}

      {#if isWindows}
        <ol class="guide-steps">
          <li>
            <strong>普通桌面应用无需额外开关</strong>
            <p>
              KeyBridge 在 Windows 上使用用户态 <code>WH_KEYBOARD_LL</code> 与
              <code>SendInput</code>（不安装内核过滤驱动，不向游戏进程注入代码）。在普通用户权限下即可映射绝大多数常规桌面应用。
            </p>
          </li>
          <li>
            <strong>管理员窗口与 UAC 安全桌面限制（UIPI）</strong>
            <p>
              由于 Windows 用户界面特权隔离（UIPI），普通权限进程无法向“以管理员身份运行”的程序（如提权终端、任务管理器）或 UAC 弹窗注入按键。
            </p>
            <p>
              如需在这些窗口生效，请右键以<strong>管理员身份</strong>启动 <code>keybridge-daemon</code>（不建议为日常使用默认开启全局管理员权限）。
            </p>
          </li>
          <li>
            <strong>安全软件拦截排查</strong>
            <p>
              若当前状态显示为 <code>Unavailable</code>，请检查 Windows 安全中心或其他安全软件是否阻止了低级键盘钩子，将其加入可信列表后点击下方「重新检测并重试」。
            </p>
          </li>
        </ol>
      {:else}
        <ol class="guide-steps">
          <li>
            <strong>打开「系统设置 → 隐私与安全性」</strong>
            <p>
              依次进入<strong>「输入监控（Input Monitoring）」</strong>与<strong>「辅助功能（Accessibility）」</strong>（在 macOS 27.x 中可能显示为<strong>「设备控制和数据访问」</strong>）。
            </p>
          </li>
          <li>
            <strong>勾选实际启动后台服务的身份</strong>
            <p>
              开发调试阶段通过终端运行 <code>cargo run</code> 时，请勾选对应的终端应用（如 终端 / iTerm2 / Warp / IDE）；正式发布验收需授权给签名后的应用或 LaunchAgent 身份。
            </p>
          </li>
          <li>
            <strong>重启进程并验证</strong>
            <p>
              修改权限开关后，需完全退出并重启对应终端 / <code>keybridge-daemon</code> 使 TCC 授权生效，随后点击下方「重新检测权限」。
            </p>
          </li>
        </ol>

        <div class="mac-quick-links">
          <button
            type="button"
            class="btn btn-sm btn-ghost"
            onclick={() => store.requestPermissionSettings("listen")}
          >
            <Icon name="external" size={14} />
            <span>打开输入监控设置</span>
          </button>
          <button
            type="button"
            class="btn btn-sm btn-ghost"
            onclick={() => store.requestPermissionSettings("accessibility")}
          >
            <Icon name="external" size={14} />
            <span>打开辅助功能设置</span>
          </button>
        </div>
      {/if}

      <div class="modal-foot">
        <button
          type="button"
          class="btn btn-ghost"
          onclick={() => store.closePermissionGuide()}
        >
          关闭
        </button>
        <button
          type="button"
          class="btn btn-primary"
          onclick={retryAndRefresh}
          disabled={!store.connected}
        >
          <Icon name="refresh" size={14} />
          <span>{isWindows ? "重新检测并重试" : "重新检测权限"}</span>
        </button>
      </div>
    </div>
  </div>
{/if}

<style>
  .modal-head {
    display: flex;
    align-items: flex-start;
    justify-content: space-between;
    gap: 12px;
  }

  .modal-title-row {
    display: flex;
    align-items: center;
    gap: 12px;
  }

  .modal-icon {
    width: 38px;
    height: 38px;
    border-radius: 10px;
    background: var(--accent-bg);
    border: 1px solid var(--accent-border);
    color: var(--accent);
    display: grid;
    place-items: center;
    flex-shrink: 0;
  }

  .modal-head h3 {
    margin: 0;
    font-size: 16px;
    font-weight: 700;
  }

  .modal-sub {
    margin: 2px 0 0;
    font-size: 12.5px;
    color: var(--text-muted);
  }

  .guide-steps {
    margin: 0;
    padding-left: 20px;
    display: flex;
    flex-direction: column;
    gap: 12px;
  }

  .guide-steps li strong {
    display: block;
    margin-bottom: 3px;
    font-size: 13.5px;
  }

  .guide-steps li p {
    margin: 2px 0 0;
    color: var(--text-secondary);
    font-size: 13px;
  }

  .mac-quick-links {
    display: flex;
    flex-wrap: wrap;
    gap: 8px;
    padding-top: 4px;
  }

  .modal-foot {
    display: flex;
    justify-content: flex-end;
    gap: 8px;
    padding-top: 12px;
    border-top: 1px solid var(--border-subtle);
  }
</style>
