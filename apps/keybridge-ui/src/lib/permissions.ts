import type { Permissions, PermissionTarget } from "./types";

export interface MissingPermissionItem {
  key: "listen" | "post" | "accessibility" | "windows_hook";
  title: string;
  reason: string;
  target: PermissionTarget;
}

export interface PermissionAssessment {
  platform: string;
  isMac: boolean;
  isWindows: boolean;
  needsAttention: boolean;
  missingItems: MissingPermissionItem[];
  summary: string;
  primaryTarget: PermissionTarget;
}

export function assessPermissions(
  platform: string | null | undefined,
  permissions: Permissions | null,
  capture: string | null | undefined,
): PermissionAssessment {
  const normalized = (platform ?? "macos").toLowerCase();
  const isMac = normalized === "macos";
  const isWindows = normalized === "windows";
  const missingItems: MissingPermissionItem[] = [];

  if (isMac) {
    if (permissions?.listen === false) {
      missingItems.push({
        key: "listen",
        title: "输入监控（Input Monitoring）",
        reason: "用于监听全局键盘事件流（CGPreflightListenEventAccess = false）",
        target: "listen",
      });
    }
    if (permissions?.accessibility === false) {
      missingItems.push({
        key: "accessibility",
        title: "辅助功能 / 设备控制和数据访问",
        reason: "用于创建可拦截并改写事件的 CGEventTap（AXIsProcessTrusted = false）",
        target: "accessibility",
      });
    }
    if (permissions?.post === false) {
      missingItems.push({
        key: "post",
        title: "事件发送（Post Event）",
        reason: "用于发送映射后的按键和文本事件（CGPreflightPostEventAccess = false）",
        target: "accessibility",
      });
    }

    const deniedByCapture = capture === "PermissionDenied";
    if (missingItems.length === 0 && deniedByCapture) {
      missingItems.push({
        key: "accessibility",
        title: "macOS 系统输入权限",
        reason: "系统拒绝创建事件捕获（capture = PermissionDenied）",
        target: "accessibility",
      });
    }

    const needsAttention = missingItems.length > 0;
    const primaryTarget: PermissionTarget =
      missingItems[0]?.target ?? "listen";
    const summary = needsAttention
      ? `检测到缺少 ${missingItems.map((i) => i.title).join("、")}，键盘规则在授权前无法接管物理输入。`
      : "macOS 输入权限预检正常。";

    return {
      platform: normalized,
      isMac,
      isWindows,
      needsAttention,
      missingItems,
      summary,
      primaryTarget,
    };
  }

  if (isWindows) {
    const unavailable = capture === "Unavailable";
    if (unavailable) {
      missingItems.push({
        key: "windows_hook",
        title: "Windows 低级键盘钩子不可用",
        reason:
          "后端启动失败，可能受到安全软件拦截或权限环境限制；普通应用无需提权，管理员窗口受 UIPI 限制。",
        target: "accessibility",
      });
    }
    return {
      platform: normalized,
      isMac,
      isWindows,
      needsAttention: unavailable,
      missingItems,
      summary: unavailable
        ? "Windows 输入后端当前不可用，请点击权限引导排查安全软件或提权说明。"
        : "Windows 普通权限应用无需额外开关；若需作用于管理员窗口，请查看 UIPI 权限引导。",
      primaryTarget: "accessibility",
    };
  }

  return {
    platform: normalized,
    isMac: false,
    isWindows: false,
    needsAttention: false,
    missingItems: [],
    summary: "当前平台未提供自动权限预检。",
    primaryTarget: "accessibility",
  };
}
