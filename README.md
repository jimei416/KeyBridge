# KeyBridge

KeyBridge 是一个面向 macOS 和 Windows 的开源键盘与鼠标重映射项目，核心与常驻服务使用 Rust，桌面配置界面计划使用 Tauri。首版暂不覆盖 Linux。

## 实现状态

### 已实现内容

- 平台无关键盘规则引擎，包含单键映射、组合键输入与输出、跨平台 `Primary`、Tap-Hold、虚拟层、松开触发、按键释放清理、暂停/恢复和 `Ctrl+Alt+Shift+Escape` 紧急透传组合键。
- macOS 会话级 `CGEventTap` 键盘后端（含显式生命周期状态机、有界退避恢复、RAII Tap/RunLoop/定时器清理、IOKit 睡眠/唤醒通知、`IOHIDManager` 键盘枚举与拔出安全释放、无弹窗权限预检），以及 Windows `WH_KEYBOARD_LL` 与 `SendInput` 键盘后端。
- App Alias、应用专属规则、显式优先级和基础层离线查询。前台观察器按需启用，macOS 和 Windows 的实际切换效果仍待验收。
- TOML schema v1 校验、原生文件变化监听、原子快照替换和配置错误回滚。
- 前台运行的 `keybridge-daemon` 命令行服务，支持 `--diagnose` 环境诊断、结构化健康状态输出（仅在离散状态变更时打印）；配置变化后会重启后端并在启动失败时尝试恢复旧配置。

### 当前限制

- 只有键盘路径，鼠标按键、滚轮和拖拽映射尚未实现。
- 没有 Tauri 配置界面、托盘、登录自启、权限引导、游戏退避、窗口标题或窗口类名匹配。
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

## 跨平台组合键

[组合键示例](examples/shortcuts.toml) 可在两端使用。先离线检查配置和规则命中，无需开启键盘监听。

```sh
cargo run -p keybridge-daemon -- --config examples/shortcuts.toml --check-config
cargo run -p keybridge-daemon -- --config examples/shortcuts.toml --explain-key 64 --modifiers Primary
```

| 输入 | macOS 预期输出 | Windows 预期输出 |
|---|---|---|
| F6 | Command+C | Ctrl+C |
| Primary+F7 | Command+Shift+P | Ctrl+Shift+P |
| Alt+F8 | Esc | Esc |

第二条规则用 HID 64 表示 F7，用 HID 19 表示 P。规则上的 `modifiers` 指定输入，动作内的 `modifiers` 指定输出。

```toml
[[rules]]
from = 64
modifiers = ["Primary"]
action = { type = "shortcut", to = 19, modifiers = ["Primary", "Shift"] }
```

- 支持 `Primary`、`Ctrl`、`Shift`、`Alt`、`Meta`，区分大小写。`Meta` 对应 Command 或 Windows 键，`Alt` 在 Mac 上对应 Option。`Primary` 在 macOS 展开为 `Meta`，在 Windows 展开为 `Ctrl`。重复项、展开后重复和空的组合输出都会拒绝整份配置。
- 先按住修饰键，再按主键。左右侧按同一类匹配，顺序不限，输入集合必须完全相同。示例中 `--modifiers Primary,Shift` 查询 F7 返回 `action=forward`。省略输入修饰键的规则可作为同作用域的回退，保留额外按住的修饰键。
- 组合输入配 `key` 或 `shortcut` 时，暂时释放仅属于输入的物理修饰键。松开主键后，只恢复仍按住的修饰键。长按连发仅重复目标主键。其他同时按住的映射也可能影响系统的修饰状态。
- 组合键包含一个普通主键。多个普通键同时按下触发的 Chords、按键序列和左右侧限定条件尚未实现。Tap-Hold 生成的虚拟修饰键会影响输出，不参与物理输入匹配。
- `--modifiers` 可与 `--app-id` 一起使用。查询 `--explain-key 41 --modifiers Ctrl,Alt,Shift` 会显示 `action=emergency_pause`。离线结果只反映规则判定，不能证明操作系统接收了输出。

通过环境诊断后可运行 `cargo run -p keybridge-daemon -- --config examples/shortcuts.toml`。新组合键路径仍待 macOS 正式签名及 LaunchAgent、Windows 实机验收。建议在测试窗口检查长按、先松修饰键、切换应用、暂停和退出后是否仍有按键被按住。

## 按应用映射同一个键

[应用示例](examples/apps.toml) 将 F6（HID 63）映射到不同的键。可以先离线查询，不启动键盘后端，也不需要输入权限。

```sh
cargo run -p keybridge-daemon -- --config examples/apps.toml --check-config
cargo run -p keybridge-daemon -- --config examples/apps.toml --explain-key 63 --app-id com.google.Chrome
```

Windows 上把最后一个参数换成 `chrome.exe`。省略 `--app-id` 只查询全局规则。查询使用当前平台的标识，模拟基础层首次按下，不读取当前窗口或运行中服务的按住状态。

| 应用 | 示例规则序号 | 预期输出 |
|---|---|---|
| Safari（macOS）或 Edge（Windows） | 2 | Home |
| VS Code | 3 | End |
| Chrome | 4 | Page Down |
| 其他或无法识别的应用 | 1 | Esc |

Chrome 同时属于 `browser` 和 `chrome`，第 4 条规则的 `priority = 10` 高于第 2 条的默认值 0。查询结果中的 `rule=4` 表示第 4 个 `[[rules]]`，`KeyCode(78)` 表示 Page Down。若没有匹配项，结果为 `action=forward`。

- 在 `[apps.别名]` 中填写 `macos` 的 Bundle ID 列表和 `windows` 的可执行文件名列表。至少填写一端。标识忽略大小写，按完整值匹配，不支持路径和通配符。规则的 `app` 填写已定义的别名，省略表示全局。
- 从最近激活的虚拟层向基础层回退。每层内先选应用专属规则，再选全局规则。同一作用域内先匹配完整修饰键集合，再回退到未指定修饰键的规则。相同输入下优先级数值较大者生效。若任一平台存在同层、同键、同修饰键集合、同作用域且同优先级的重叠，整份配置会被拒绝。
- 按住期间切换应用，连发和松开沿用首次按下时的决定。由应用专属规则激活的层只对当时的应用标识可见。全局切层规则仍跨应用生效。
- macOS 的 `--caps-lock-via-f18` 会修改键盘级映射。即使只有某个应用使用 Caps Lock，其他应用收到的未命中事件也可能是 F18。应用示例不需要该选项。

确认环境权限后可运行 `cargo run -p keybridge-daemon -- --config examples/apps.toml`。使用 `--diagnose` 时，`foreground_initial=identified` 仅表示读到了初始前台标识，`not_requested` 表示此平台没有应用规则。识别失败时只匹配全局规则。系统前台通知存在延迟，快速切换窗口时的首键仍待实测。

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
