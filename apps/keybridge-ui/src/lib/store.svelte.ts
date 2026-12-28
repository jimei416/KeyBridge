import type { UnlistenFn } from "@tauri-apps/api/event";
import {
  applyConfig,
  applyDocumentEdit,
  getConfig,
  getPermissions,
  getSnapshot,
  getStatus,
  isTauriRuntime,
  normalizeUiError,
  onConnectionEvent,
  onDaemonEvent,
  openPermissionSettings,
  parseConfigDocument,
  pauseDaemon,
  reconnectEvents,
  resumeDaemon,
  validateConfig,
} from "./api";
import { shortRevision, shouldUseResumeAction } from "./format";
import type {
  ActivityEntry,
  Capabilities,
  ConfigDocument,
  ConfigPayload,
  DaemonEvent,
  Diagnostic,
  Permissions,
  PermissionTarget,
  Status,
  UiError,
} from "./types";

export type NavTab = "overview" | "rules" | "apps" | "source" | "preview" | "settings";

function nowTime(): string {
  return new Date().toLocaleTimeString("zh-CN", { hour12: false });
}

class KeyBridgeStore {
  tauriAvailable = $state(isTauriRuntime());
  activeTab = $state<NavTab>("overview");

  // 连接态
  connected = $state(false);
  loading = $state(false);
  endpoint = $state("daemon");
  connectionReason = $state<string | null>(null);
  lastError = $state<UiError | null>(null);
  lastSyncedAt = $state<string | null>(null);

  // 服务实时快照
  status = $state<Status | null>(null);
  capabilities = $state<Capabilities | null>(null);
  permissions = $state<Permissions | null>(null);

  // 配置快照与草稿
  savedSource = $state("");
  activeRevision = $state("");
  diskRevision = $state<string | null>(null);
  diskSource = $state<string | null>(null);

  draftSource = $state("");
  draftDocument = $state<ConfigDocument | null>(null);
  draftDiagnostic = $state<Diagnostic | null>(null);
  validating = $state(false);
  applying = $state(false);
  togglingPause = $state(false);
  conflictDetected = $state(false);
  applyNotice = $state<{ tone: "ok" | "warn" | "danger"; text: string } | null>(null);
  permissionGuideOpen = $state(false);
  permissionGuideReason = $state<string | null>(null);

  // 离散状态事件流（不含逐键或配置正文）
  activities = $state<ActivityEntry[]>([]);
  private nextActivityId = 1;
  private unlisteners: UnlistenFn[] = [];
  private started = false;

  dirty = $derived(this.draftSource !== this.savedSource);

  /** 提交 ApplyConfig 时使用的基准磁盘版本（优先 diskRevision，其次 activeRevision） */
  baseRevision = $derived(this.diskRevision ?? this.activeRevision);

  /** 磁盘内容与已生效快照发生分离（例如热重载被拒或后端切换失败） */
  diskDiverged = $derived(this.diskSource !== null);

  canPauseOrResume = $derived(
    this.connected &&
      this.status !== null &&
      this.status.capture !== "ReleaseFailed" &&
      !this.togglingPause,
  );

  private pushActivity(level: ActivityEntry["level"], text: string) {
    this.activities = [
      { id: this.nextActivityId++, time: nowTime(), level, text },
      ...this.activities.slice(0, 49),
    ];
  }

  async start() {
    if (this.started) return;
    this.started = true;
    this.tauriAvailable = isTauriRuntime();
    if (!this.tauriAvailable) {
      this.connectionReason = "当前运行在浏览器预览模式，需通过 Tauri 桌面窗口连接本机服务。";
      return;
    }

    // 按架构要求：先订阅事件，再拉取全量快照，避免遗漏窗口期内的状态变化
    const unlistenConn = await onConnectionEvent((payload) => {
      const wasConnected = this.connected;
      this.endpoint = payload.endpoint;
      this.connected = payload.connected;
      this.connectionReason = payload.reason;
      if (payload.connected) {
        if (!wasConnected) {
          this.pushActivity("success", `已连接到本机 IPC 端点 ${payload.endpoint}`);
        }
        void this.refreshSnapshot();
      } else if (wasConnected) {
        this.pushActivity("warn", payload.reason ?? "与后台服务断开连接");
      }
    });

    const unlistenEvent = await onDaemonEvent((event) => {
      void this.handleDaemonEvent(event);
    });

    this.unlisteners = [unlistenConn, unlistenEvent];
    await this.refreshSnapshot();
  }

  stop() {
    for (const unlisten of this.unlisteners) {
      unlisten();
    }
    this.unlisteners = [];
    this.started = false;
  }

  private async handleDaemonEvent(event: DaemonEvent) {
    if (event === "reload_rejected") {
      this.pushActivity("error", "外部配置热重载被拒绝，服务继续保留旧配置运行");
      await this.refreshStatusAndConfig(true);
      return;
    }
    if ("health" in event) {
      const { service, capture, watcher_healthy, reload_failed } = event.health;
      this.pushActivity(
        reload_failed || !watcher_healthy ? "warn" : "info",
        `服务健康变更：service=${service}，capture=${capture}${watcher_healthy ? "" : "，文件监听异常"}`,
      );
      await this.refreshStatusOnly();
      return;
    }
    if ("applied" in event) {
      this.pushActivity(
        "success",
        `服务已切换至配置版本 ${shortRevision(event.applied.revision)}`,
      );
      await this.refreshStatusAndConfig(true);
      return;
    }
    if ("dropped" in event) {
      this.pushActivity(
        "warn",
        `事件订阅滞后，丢弃了 ${event.dropped.count} 条离散状态通知，正在重新同步快照`,
      );
      await this.refreshSnapshot();
    }
  }

  private applyConfigPayload(config: ConfigPayload, preserveDirtyDraft: boolean) {
    const previousSaved = this.savedSource;
    const hadDirty = preserveDirtyDraft && this.draftSource !== previousSaved;

    this.savedSource = config.source;
    this.activeRevision = config.active_revision;
    this.diskRevision = config.disk_revision;
    this.diskSource = config.disk_source;

    if (!hadDirty) {
      this.draftSource = config.source;
      this.draftDocument = config.document;
      this.draftDiagnostic = config.parse_diagnostic;
      this.conflictDetected = false;
    } else if (config.source !== previousSaved || config.disk_source !== null) {
      // 保留用户草稿，提示外部存在变更
      this.conflictDetected = true;
    }
  }

  async refreshSnapshot() {
    if (!this.tauriAvailable) return;
    this.loading = true;
    this.lastError = null;
    try {
      const snap = await getSnapshot();
      this.endpoint = snap.endpoint;
      this.status = snap.status;
      this.capabilities = snap.capabilities;
      this.permissions = snap.permissions;
      this.connected = true;
      this.connectionReason = null;
      this.lastSyncedAt = nowTime();
      this.applyConfigPayload(snap.config, true);
    } catch (err) {
      const uiErr = normalizeUiError(err);
      this.lastError = uiErr;
      if (uiErr.kind === "disconnected") {
        this.connected = false;
        this.connectionReason = uiErr.message;
      }
    } finally {
      this.loading = false;
    }
  }

  async refreshStatusOnly() {
    if (!this.tauriAvailable) return;
    try {
      this.status = await getStatus();
      this.lastSyncedAt = nowTime();
    } catch (err) {
      this.lastError = normalizeUiError(err);
    }
  }

  async refreshPermissions() {
    if (!this.tauriAvailable) return;
    try {
      this.permissions = await getPermissions();
      this.pushActivity("info", "已重新预检系统输入权限");
    } catch (err) {
      this.lastError = normalizeUiError(err);
    }
  }

  async refreshStatusAndConfig(preserveDirtyDraft = true) {
    if (!this.tauriAvailable) return;
    try {
      const [status, config] = await Promise.all([getStatus(), getConfig()]);
      this.status = status;
      this.lastSyncedAt = nowTime();
      this.applyConfigPayload(config, preserveDirtyDraft);
    } catch (err) {
      this.lastError = normalizeUiError(err);
    }
  }

  async reconnect() {
    if (!this.tauriAvailable) return;
    this.pushActivity("info", "正在重新连接本机 IPC...");
    try {
      await reconnectEvents();
    } catch {
      // ignore reconnect signal errors
    }
    await this.refreshSnapshot();
  }

  async togglePause() {
    if (!this.tauriAvailable || !this.status || this.togglingPause) return;
    this.togglingPause = true;
    this.lastError = null;
    try {
      const useResume = shouldUseResumeAction(
        this.status.paused,
        this.status.capture,
      );
      const next = useResume ? await resumeDaemon() : await pauseDaemon();
      this.status = next;
      this.lastSyncedAt = nowTime();
      this.pushActivity(
        next.paused ? "warn" : "success",
        next.paused
          ? "已暂停输入映射（所有按键原样透传）"
          : `已请求恢复映射（当前状态：${next.capture}）`,
      );
    } catch (err) {
      const uiErr = normalizeUiError(err);
      this.lastError = uiErr;
      this.pushActivity("error", `切换暂停状态失败：${uiErr.message}`);
    } finally {
      this.togglingPause = false;
    }
  }

  setDraftSource(nextSource: string) {
    this.draftSource = nextSource;
    this.applyNotice = null;
  }

  async syncDocumentFromSource(): Promise<boolean> {
    if (!this.tauriAvailable) return false;
    const outcome = await parseConfigDocument(this.draftSource);
    this.draftDocument = outcome.document;
    this.draftDiagnostic = outcome.diagnostic;
    return outcome.document !== null;
  }

  async updateDocument(nextDoc: ConfigDocument): Promise<boolean> {
    if (!this.tauriAvailable) return false;
    this.applyNotice = null;
    try {
      const edited = await applyDocumentEdit(this.draftSource, nextDoc);
      this.draftDocument = nextDoc;
      this.draftSource = edited.source;
      this.draftDiagnostic = edited.diagnostic;
      return true;
    } catch (err) {
      const uiErr = normalizeUiError(err);
      this.lastError = uiErr;
      if (uiErr.diagnostic) {
        this.draftDiagnostic = uiErr.diagnostic;
      }
      return false;
    }
  }

  async validateDraft(): Promise<boolean> {
    if (!this.tauriAvailable) return false;
    this.validating = true;
    this.lastError = null;
    try {
      const res = await validateConfig(this.draftSource);
      this.draftDiagnostic = res.diagnostic;
      if (res.document) {
        this.draftDocument = res.document;
      }
      return res.valid;
    } catch (err) {
      this.lastError = normalizeUiError(err);
      return false;
    } finally {
      this.validating = false;
    }
  }

  async saveAndApply(overrideExpectedRevision?: string): Promise<boolean> {
    if (!this.tauriAvailable || this.applying) return false;
    const expected = overrideExpectedRevision ?? this.baseRevision;
    if (!expected) {
      this.applyNotice = { tone: "danger", text: "缺少配置基准版本号，请先刷新配置。" };
      return false;
    }
    this.applying = true;
    this.lastError = null;
    this.applyNotice = null;
    try {
      const result = await applyConfig(expected, this.draftSource);
      if (result.outcome === "applied") {
        this.conflictDetected = false;
        this.draftDiagnostic = null;
        this.savedSource = this.draftSource;
        this.activeRevision = result.revision;
        this.diskRevision = result.revision;
        this.diskSource = null;
        this.applyNotice = {
          tone: "ok",
          text: `配置已保存并原子生效（版本 ${shortRevision(result.revision)}）`,
        };
        this.pushActivity("success", `应用配置成功，版本 ${shortRevision(result.revision)}`);
        await this.refreshStatusAndConfig(false);
        return true;
      }
      if (result.outcome === "invalid") {
        this.draftDiagnostic = result.diagnostic;
        this.applyNotice = {
          tone: "danger",
          text: `配置校验失败，旧规则保持运行：${result.diagnostic.message}`,
        };
        return false;
      }
      // conflict
      this.conflictDetected = true;
      this.applyNotice = {
        tone: "warn",
        text: "磁盘配置已被外部修改（版本冲突），已保留你的草稿。请查看差异后决定覆盖或重新加载。",
      };
      this.pushActivity("warn", "保存配置时检测到外部版本冲突，已保留当前草稿");
      await this.refreshStatusAndConfig(true);
      return false;
    } catch (err) {
      const uiErr = normalizeUiError(err);
      this.lastError = uiErr;
      this.applyNotice = { tone: "danger", text: uiErr.message };
      return false;
    } finally {
      this.applying = false;
    }
  }

  async discardDraftAndReload() {
    this.conflictDetected = false;
    this.applyNotice = null;
    await this.refreshStatusAndConfig(false);
    this.pushActivity("info", "已放弃本地草稿并重新加载服务配置");
  }

  async adoptDiskSource() {
    if (this.diskSource === null) return;
    this.draftSource = this.diskSource;
    this.conflictDetected = false;
    this.applyNotice = {
      tone: "warn",
      text: "已将磁盘版本载入草稿区，请检查并校验后再保存应用。",
    };
    await this.syncDocumentFromSource();
  }

  openPermissionGuide(reason: string | null = null) {
    this.permissionGuideReason = reason;
    this.permissionGuideOpen = true;
  }

  closePermissionGuide() {
    this.permissionGuideOpen = false;
    this.permissionGuideReason = null;
  }

  async requestPermissionSettings(target: PermissionTarget) {
    const platform = this.capabilities?.platform ?? "macos";
    if (platform === "windows" || !this.tauriAvailable) {
      this.openPermissionGuide(
        platform === "windows"
          ? "Windows 无单独系统输入监控开关，请按以下指引检查权限与 UIPI 限制。"
          : "当前未处于 Tauri 桌面环境，无法直接拉起系统设置，请参考以下指引。",
      );
      return;
    }

    try {
      const outcome = await openPermissionSettings(target);
      if (outcome.opened) {
        this.applyNotice = { tone: "ok", text: outcome.message };
        this.pushActivity("info", `已打开系统权限设置（${target}）`);
      } else {
        this.openPermissionGuide(outcome.message);
      }
    } catch (err) {
      const uiErr = normalizeUiError(err);
      this.openPermissionGuide(uiErr.message);
    }
  }
}

export const store = new KeyBridgeStore();
