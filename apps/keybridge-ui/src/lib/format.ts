import type { Permissions } from "./types";

export type Tone = "ok" | "warn" | "danger" | "muted" | "info";

export interface BadgeInfo {
  label: string;
  tone: Tone;
  detail: string;
}

export function describeCapture(capture: string): BadgeInfo {
  if (capture === "Active") {
    return {
      label: "捕获运行中",
      tone: "ok",
      detail: "键盘规则已激活并正在处理匹配的输入事件。",
    };
  }
  if (capture === "HookInstalledUnverified") {
    return {
      label: "Hook 已安装（无法自证）",
      tone: "info",
      detail:
        "Windows 低级 Hook 已安装，但系统不提供接口验证 Hook 是否仍被持续调用。",
    };
  }
  if (capture === "Paused") {
    return {
      label: "已暂停",
      tone: "warn",
      detail: "输入捕获已停止，所有物理按键原样透传；保存配置不会自动解除暂停。",
    };
  }
  if (capture.startsWith("SafePaused")) {
    return {
      label: "安全暂停（紧急透传）",
      tone: "warn",
      detail: "已触发紧急暂停或安全保护，当前输入原样透传；请排查后再恢复映射。",
    };
  }
  if (capture === "NotRequested") {
    return {
      label: "按需未启用",
      tone: "muted",
      detail: "当前配置在当前平台没有需要拦截的规则，未注册输入捕获。",
    };
  }
  if (capture === "PermissionDenied") {
    return {
      label: "缺少输入权限",
      tone: "danger",
      detail: "系统拒绝创建事件捕获（PermissionDenied），请在隐私设置授权后点击重试恢复。",
    };
  }
  if (capture === "Unavailable" || capture.startsWith("Failed")) {
    return {
      label: "后端不可用",
      tone: "danger",
      detail: "输入后端启动失败或已停止，控制服务仍在线，可检查权限或配置后重试恢复。",
    };
  }
  if (capture === "ReleaseFailed") {
    return {
      label: "按键释放未确认",
      tone: "danger",
      detail:
        "停止捕获时无法确认所有合成按键已释放，服务已阻止恢复和配置切换。请检查按键状态并正常退出重启服务。",
    };
  }
  if (capture === "Starting" || capture.startsWith("Recovering")) {
    return {
      label: "启动 / 恢复中",
      tone: "info",
      detail: "输入后端正在初始化或执行有界退避恢复。",
    };
  }
  if (capture === "Sleeping") {
    return {
      label: "系统睡眠中",
      tone: "muted",
      detail: "系统进入睡眠前已安全暂停捕获，唤醒后将自动恢复。",
    };
  }
  return {
    label: capture || "未知",
    tone: "muted",
    detail: "当前捕获状态由后台服务上报。",
  };
}

export function describeService(service: string): BadgeInfo {
  switch (service.toLowerCase()) {
    case "running":
      return { label: "运行中", tone: "ok", detail: "后台服务进程正常工作。" };
    case "paused":
      return { label: "已暂停", tone: "warn", detail: "控制服务在线，输入映射已暂停。" };
    case "degraded":
      return { label: "降级运行", tone: "danger", detail: "控制服务在线，但后端或文件监听处于异常状态。" };
    default:
      return { label: service || "未知", tone: "muted", detail: "服务生命周期状态。" };
  }
}

export function shouldUseResumeAction(paused: boolean, capture: string): boolean {
  return paused || capture === "Unavailable" || capture === "PermissionDenied";
}

export function describePermission(value: boolean | null): BadgeInfo {
  if (value === true) {
    return { label: "已授权", tone: "ok", detail: "当前进程身份具备此权限。" };
  }
  if (value === false) {
    return { label: "缺少权限", tone: "danger", detail: "需在系统隐私设置中授权后恢复。" };
  }
  return { label: "未知 / 不适用", tone: "muted", detail: "当前平台未返回该项权限预检。" };
}

export function hasMissingPermission(permissions: Permissions | null): boolean {
  if (!permissions) return false;
  return (
    permissions.listen === false ||
    permissions.post === false ||
    permissions.accessibility === false
  );
}

export function shortRevision(rev: string | null | undefined): string {
  if (!rev) return "—";
  return rev.length > 12 ? rev.slice(0, 12) : rev;
}

export function describeReloadError(code: string | null): string | null {
  if (!code) return null;
  if (code === "backend_switch_failed") {
    return "新配置已写入磁盘，但新后端启动失败，已回滚保留旧规则运行。磁盘保留了新文件，请排查权限或配置后重启或重试。";
  }
  return `最近重载错误：${code}`;
}

export function formatPlatformName(platform: string): string {
  switch (platform) {
    case "macos":
      return "macOS";
    case "windows":
      return "Windows";
    default:
      return platform;
  }
}
