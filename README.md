# KeyBridge

KeyBridge 是一个面向 macOS 和 Windows 的开源键盘与鼠标重映射项目，核心与常驻服务使用 Rust，桌面配置界面计划使用 Tauri。首版暂不覆盖 Linux。

## 实现状态

### 已实现内容

- 平台无关键盘规则引擎，包含单键映射、Tap-Hold、虚拟层、松开触发、按键释放清理、暂停/恢复和 `Ctrl+Alt+Shift+Escape` 紧急透传组合键。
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

在 macOS 上，请用实际启动服务的身份运行诊断，确认 `overall=ready` 且 `event_tap=ok`。若权限不足，在「系统设置」的「隐私与安全性」中检查「输入监控」和「设备控制和数据访问」（macOS 27.2.1 实测名称，其他版本可能显示为「辅助功能」）。测试应用获权不代表终端启动的服务也已获权。

要让 Caps Lock 产生可区分的按下和松开事件，启动时显式启用 F18 转换。

```sh
cargo run -p keybridge-daemon -- --config examples/minimal-config.toml --caps-lock-via-f18
```

该选项仅在配置将 Caps Lock 作为输入时生效。它通过系统 hidutil 临时修改启动时已连接的键盘，期间实体 F18 也会触发该规则，Caps Lock 暂时不能用于切换输入法。程序不修改输入法偏好。已有非空 UserKeyMapping、设备匹配有歧义或写入校验失败时，后端拒绝启动。新接入的键盘需重启服务。请避免与其他改键工具同时写入映射。

用 Ctrl+C 正常退出，程序会检查并清理自己写入的映射。强制终止或崩溃可能留下映射。可用 `hidutil property --matching keyboard --get UserKeyMapping` 检查。若仍有 Caps Lock → F18，重新连接对应外接键盘或重启 Mac，避免直接清空其他工具的映射。

Windows 或 macOS 普通键配置使用以下启动方式。在 macOS 上省略上述选项时，系统可能继续用 Caps Lock 切换输入法。

```sh
cargo run -p keybridge-daemon -- --config examples/minimal-config.toml
```

示例规则将 Caps Lock 短按映射为 Escape，长按映射为 Left Control。按 `Ctrl+Alt+Shift+Escape` 会暂停映射并透传键盘输入。重新启动服务或保存有效配置可以恢复映射。按 `Ctrl+C` 退出服务。服务目前以前台进程运行，尚未安装为后台登录服务。

## 进阶键盘示例

[方向键层](examples/navigation.toml) 和原来的 [Ctrl 示例](examples/minimal-config.toml) 可分别使用。方向键层中，Caps Lock 短按输出 Esc，按住 180 ms 或期间按下其他键即可进入方向键层。按住 Caps Lock 时，H、J、K、L 依次对应左、下、上、右。松开 Caps Lock 后恢复基础层。

在已获权的 macOS 启动环境中运行以下命令。Windows 使用同一份配置，省略 `--caps-lock-via-f18`。

```sh
cargo run -p keybridge-daemon -- --config examples/navigation.toml --caps-lock-via-f18
```

也可以替换方向键示例第一条规则的 `action`，保留后面的 `layer = 1` 规则。

| 动作 | 效果 |
| --- | --- |
| `{ type = "momentary", target = 1 }` | 按下立即进入，松开退出 |
| `{ type = "toggle", target = 1 }` | 按一次锁定，再按一次解除 |
| `{ type = "one_shot", target = 1 }` | 对下一次普通键按下生效，未映射的普通键也会消耗这次机会 |

例如，要在松开 F6 时发送一次 Esc，可追加以下独立规则。原来的 F6 会被拦截。

```toml
[[rules]]
from = 63
action = { type = "on_release", to = 41 }
```

虚拟层和松开触发已通过配置与引擎测试，仍待实体键盘验收。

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
