# KeyBridge

KeyBridge 是一个面向 macOS 和 Windows 的开源键盘与鼠标重映射项目，核心与常驻服务使用 Rust，桌面配置界面计划使用 Tauri。首版暂不覆盖 Linux。

## 实现状态

### 已实现内容

- 平台无关键盘规则引擎，包含单键映射、Tap-Hold、按键释放清理、暂停/恢复和 `Ctrl+Alt+Shift+Escape` 紧急透传组合键。
- macOS 会话级 `CGEventTap` 键盘后端（含显式生命周期状态机、有界退避恢复、RAII Tap/RunLoop/定时器清理、IOKit 睡眠/唤醒通知、`IOHIDManager` 键盘枚举与拔出安全释放、无弹窗权限预检），以及 Windows `WH_KEYBOARD_LL` 与 `SendInput` 键盘后端。
- TOML schema v1 校验、原生文件变化监听、原子快照替换和配置错误回滚。
- 前台运行的 `keybridge-daemon` 命令行服务，支持 `--diagnose` 环境诊断、结构化健康状态输出（仅在离散状态变更时打印）；配置变化后会重启后端并在启动失败时尝试恢复旧配置。

### 当前限制

- 只有键盘路径，鼠标按键、滚轮和拖拽映射尚未实现。
- 没有 Tauri 配置界面、托盘、登录自启、权限引导、游戏退避或上下文规则。
- Windows 代码已做 GNU 目标交叉编译检查，但未在 Windows 实机验证。macOS 正式签名身份、LaunchAgent 登录启动、运行时权限撤销、带按住键的物理睡眠/唤醒与热插拔以及长时间稳态 RSS/CPU 仍尚未实机验收。
- Windows 低级 Hook 不提供物理键盘设备句柄，当前不能按多把物理键盘区分规则。

架构方案包含更大的后续目标。上面列出的限制应视为当前实现边界。

## 快速试用

需要 Rust stable。先检查示例配置或运行环境诊断：

```sh
cargo run -p keybridge-daemon -- --config examples/minimal-config.toml --check-config
cargo run -p keybridge-daemon -- --config examples/minimal-config.toml --diagnose
```

在 macOS 或 Windows 前台启动键盘服务：

```sh
cargo run -p keybridge-daemon -- --config examples/minimal-config.toml
```

当前配置会把 Caps Lock 短按映射为 Escape，长按映射为 Left Control。按 `Ctrl+Alt+Shift+Escape` 会暂停映射并透传键盘输入。重新启动服务或保存有效配置可以恢复映射。按 `Ctrl+C` 退出服务。macOS 需要授予系统要求的输入监控/辅助功能权限。服务目前以前台进程运行，尚未安装为后台登录服务。

## 文档

- [产品需求](docs/01-requirements.md)
- [当前架构方案](docs/04-architecture-proposal-codex-v1.md)

## 开发

在 macOS 开发机运行完整本地检查：

```sh
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

交叉检查 Windows GNU 目标：

```sh
cargo check --workspace --target x86_64-pc-windows-gnu
cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
```

更详细的仓库开发和提交要求见 [AGENTS.md](AGENTS.md)。

## 许可

当前初始许可选择为 MIT，见 [LICENSE](LICENSE)。
