# KeyBridge

KeyBridge 是一个面向 macOS 和 Windows 的开源键盘与鼠标重映射项目，核心与常驻服务使用 Rust，桌面配置界面计划使用 Tauri。首版暂不覆盖 Linux。

## 实现状态

### 已实现内容

- 平台无关键盘规则引擎，包含单键映射、组合键输入与输出、跨平台 `Primary`、多键同时按（Chords）、按键序列、Tap-Hold、虚拟层、松开触发、按键释放清理、暂停/恢复和 `Ctrl+Alt+Shift+Escape` 紧急透传组合键。
- macOS 会话级 `CGEventTap` 键盘后端（含显式生命周期状态机、有界退避恢复、RAII Tap/RunLoop/定时器清理、IOKit 睡眠/唤醒通知、`IOHIDManager` 键盘枚举与拔出安全释放、无弹窗权限预检），以及 Windows `WH_KEYBOARD_LL` 与 `SendInput` 键盘后端。
- App Alias、应用专属规则、显式优先级和基础层离线查询。前台观察器按需启用。macOS 27.2.1 已验证切入和切出测试应用时的规则匹配，Windows 11 已验证两个普通权限进程之间的前台规则切换。
- Unicode 文本片段、按平台配置的外部程序和参数。动作通过有界队列在后台执行，目标应用和输入法兼容性待实测。
- TOML schema v1 双向编辑、字段和行列诊断、版本冲突检查、同目录原子保存及原生文件监听。
- 前台运行的 `keybridge-daemon` 支持环境诊断和本机 IPC。客户端可查询状态、权限和能力，读取、校验和应用配置，预览规则，暂停或恢复映射，订阅健康和配置变更。
- `apps/keybridge-ui`（Tauri v2 + TypeScript + Svelte 5）桌面配置端：支持正常（亮色）/ 暗色 / 跟随系统主题、左下角独立设置中心（主题/虚拟键盘偏好/应用配置/权限诊断）；通过本机 IPC 展示服务状态、权限预检、平台能力矩阵与离散事件流；支持一键暂停/恢复、规则配置页权限缺失横幅与一键跳转（macOS 白名单打开系统隐私设置，Windows 弹出 UIPI 与权限引导弹窗）、多配列虚拟键盘（60% 紧凑 / TKL 标准 / 全尺寸含小键盘，按平台排布底行修饰键）、物理按键组合录制、卡片/应用别名/外部命令编辑（经 `ConfigDocument::edit_toml` 无损写回 TOML 源码并保留注释）、源码视图行列诊断定位、版本冲突对比与保留草稿及基础层规则命中预览。

### 当前限制

- 只有键盘路径，鼠标按键、滚轮和拖拽映射尚未实现；UI 按 `GetCapabilities` 如实标注未支持项。
- 尚未实现系统托盘、登录自启、逐键事件监视器流、外部快捷键冲突扫描、游戏退避、窗口标题或窗口类名匹配。
- `keybridge-ui` 已在 macOS 完成前端单测/类型检查/构建、Rust IPC 桥接单测及桌面二进制编译，实际 GUI 窗口交互、Windows 原生构建及安装包签名分发尚待实机验收。
- Windows 已验证原有服务启停、配置重载和实体键盘映射。新增的命名管道和运行控制仅通过 Windows GNU 交叉检查，仍需原生验收。按住键时强制退出或睡眠后的释放行为仍待验证。macOS 正式签名身份、LaunchAgent 登录启动、运行时权限撤销、带按住键的物理睡眠/唤醒与热插拔以及长时间稳态 RSS/CPU 尚未实机验收。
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

示例规则将 Caps Lock 短按映射为 Escape，长按映射为 Left Control。按 `Ctrl+Alt+Shift+Escape` 可紧急暂停映射并透传键盘输入。**保存配置会保留暂停状态**。在服务终端按 `Ctrl+C` 可正常退出。

### 控制正在运行的服务

每个用户同时运行一个服务。可在启动命令中加 `--start-paused`，先加载配置并开启本机控制，暂不捕获输入。启动时需要可读取、校验通过的配置文件。服务运行后，在另一个终端分别执行以下命令。

```sh
cargo run -p keybridge-daemon -- --status
cargo run -p keybridge-daemon -- --pause
cargo run -p keybridge-daemon -- --resume
```

这些命令返回 JSON，只连接已启动的服务，不接受 `--config`。`--pause` 会停止键盘后端并尝试释放已输出的按键。`--resume` 使用当前生效的配置恢复，也可在补齐权限后重试。暂停仅对当前进程有效。

- `capture=NotRequested` 表示当前平台没有需要捕获的规则。`Unavailable` 表示后端不可用，此时仍可查询状态和编辑配置。
- `ReleaseFailed` 表示停止时无法确认按键已释放。服务会阻止恢复和配置切换。请检查按键状态并正常退出服务，排查后再启动。
- 无效配置不会替换运行中的规则。若保存成功但新后端启动失败，服务会尝试重启旧后端，并报告 `reload_error=backend_switch_failed`。磁盘保留新文件，重启前请检查它。

本机 IPC 信任同一操作系统用户下的客户端，允许读取和修改当前配置，包括文本和命令动作。协议、版本冲突处理和测试范围见[架构文档](docs/04-architecture-proposal-codex-v1.md#23-本机-ipc)。

### 启动桌面配置界面（Tauri UI）

配置界面按需启动，关闭窗口即退出 WebView，不常驻后台。需先在一个终端运行 `keybridge-daemon`（可加 `--start-paused`），然后在 `apps/keybridge-ui` 目录启动配置端：

```sh
cd apps/keybridge-ui
pnpm install
pnpm tauri dev
```

也可运行前端单测与静态检查：

```sh
cd apps/keybridge-ui
pnpm test && pnpm check && pnpm build
```

如需连接非默认本机 IPC 端点，可设置环境变量 `KEYBRIDGE_IPC_ENDPOINT`（仅允许字母、数字与 `-`，最多 48 字节）。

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
- 组合键包含一个普通主键，同时按多个普通键请使用下方的 `chord`。目前不支持限定修饰键左右侧。Tap-Hold 生成的虚拟修饰键会影响输出，不参与物理输入匹配。
- `--modifiers` 可与 `--app-id` 一起使用。查询 `--explain-key 41 --modifiers Ctrl,Alt,Shift` 会显示 `action=emergency_pause`。离线结果只反映规则判定，不能证明操作系统接收了输出。

通过环境诊断后可运行 `cargo run -p keybridge-daemon -- --config examples/shortcuts.toml`。新组合键路径仍待 macOS 正式签名及 LaunchAgent、Windows 实机验收。建议在测试窗口检查长按、先松修饰键、切换应用、暂停和退出后是否仍有按键被按住。

## 多键同时按、按键序列与扩展动作

[完整示例](examples/patterns.toml) 使用 USB HID 键码。先做离线检查，以下操作不会启动键盘监听、输入文字或执行配置里的程序。

```sh
cargo run -p keybridge-daemon -- --config examples/patterns.toml --check-config
cargo run -p keybridge-daemon -- --config examples/patterns.toml --explain-key 13
cargo run -p keybridge-daemon -- --config examples/patterns.toml --explain-key 63
```

| 输入 | 示例预期行为 |
|---|---|
| J 和 K 在 60 ms 内同时按住 | 按下 Esc，松开任一键时释放 Esc |
| 按下并松开 F6，再次按下 F6 | 两次按下间隔小于 400 ms 时输出 `Primary+Shift+P`，松开第二次 F6 时释放 |
| F7 | 输入一次「你好，KeyBridge！」 |
| F8 | 默认透传。取消示例末段注释后启动 TextEdit 或记事本 |

### 配置多键输入

每条 `[[rules]]` 从 `from`、`chord`、`sequence` 中选一项，可继续使用 `app`、`priority`、`layer`、`modifiers`。离线查询多键首键会显示 `rule=pending`、类型和等待时间。

- `chord = [13, 14]` 接受 2–5 个不同的普通键，顺序不限，须在从首键开始的时间窗内全部按住。默认 `timeout_ms = 60`。命中后忽略成员键的连发。
- `sequence = [63, 63]` 接受 2–16 个普通键，可重复。先松开前一键，再按下一键。默认 `timeout_ms = 400`，每次按下重新计时。
- 规则级 `timeout_ms` 范围为 1–5000，到达截止时间即超时。多键列表不含 Caps Lock 或修饰键。配置修饰键时，先按住它们并保持到匹配完成。多键输入和文本、命令动作要求物理修饰键精确匹配，省略代表没有修饰键。
- 多键动作支持 `key`、`shortcut`、`text`、`command`。同层、同应用作用域、同修饰键下，共用首键的规则须采用相同的多键类型和超时。单键与多键首键重合、短序列是长序列的完整前缀、一个 Chord 是另一个的子集时会拒绝配置。相同多键输入可用不同优先级选出胜者。
- **首键会有等待时间。** 超时、按错、过早松开 Chord 或待决键开始连发时，按原顺序补发暂存按键。回放使用合成键盘事件，原时间戳、布局和输入法效果可能不同。日常高频字符建议先用短时间窗试手感。
- 暂停、设备清理、配置替换和已观察到的前台切换会取消待决输入，未完成的按键可能被丢弃。后端合并物理键盘时，不同键盘也可能组成同一输入。

### 输出文本和启动程序

文本和命令动作每次命中只触发一次，长按不重复。它们在后台执行，紧接着按下的实体键可能先到达应用。切换前台应用、暂停或重载配置时，尚未执行的动作可能被取消。

`action = { type = "text", text = "你好" }` 接受 1–1024 个 UTF-16 代码单元，不含 NUL，不改剪贴板。目标应用可能忽略 Unicode 事件，输入法、现有修饰键和焦点变化也可能影响结果。请在空白测试窗口试用，避免把密码、令牌等敏感内容写进配置。

`action = { type = "command", name = "editor" }` 引用 `[commands.editor.macos]` 或 `[commands.editor.windows]` 中的绝对路径 `program` 和可选字符串数组 `args`。Windows 使用盘符绝对路径及 `.exe`。仅配置一端时另一端跳过这条规则。本机缺少所引用的程序时拒绝加载，热重载保留旧配置。

**只加载可信配置。** 配置文件可授权启动程序，热重载时同样生效。KeyBridge 直接传递参数，不拼接 shell 命令。程序按服务用户权限执行，显式配置脚本解释器仍能执行脚本。队列满或输出失败时不会自动重试，已经启动的应用在 KeyBridge 退出后可以继续运行。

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
- 从最近激活的虚拟层向基础层回退。每层内先选应用专属规则，再选全局规则。同一作用域内先匹配完整修饰键集合，再回退到未指定修饰键的单键规则。多键输入和文本、命令动作不参与这种回退。相同完整输入下优先级数值较大者生效。若任一平台存在同层、同输入、同修饰键集合、同作用域且同优先级的重叠，整份配置会被拒绝。
- 按住期间切换应用，连发和松开沿用首次按下时的决定。由应用专属规则激活的层只对当时的应用标识可见。全局切层规则仍跨应用生效。
- macOS 的 `--caps-lock-via-f18` 会修改键盘级映射。即使只有某个应用使用 Caps Lock，其他应用收到的未命中事件也可能是 F18。应用示例不需要该选项。

确认环境权限后可运行 `cargo run -p keybridge-daemon -- --config examples/apps.toml`。使用 `--diagnose` 时，`foreground_initial=identified` 仅表示读到了初始前台标识，`not_requested` 表示当前配置不需要前台通知。应用规则、多键输入、文本及命令动作均可启用前台观察。识别失败时只匹配全局规则。系统前台通知存在延迟，快速切换窗口时的首键仍待实测。

macOS 27.2.1 本机验收使用临时签名的 Release 应用。验收窗口与 Finder 往返三轮，六次前台规则查询均符合预期。另一次实体键盘测试先启动服务再切入验收窗口，未重载配置。窗口通过事件来源标记核验了单键、Shift 组合输出、同时按、连续按和 Unicode 文本事件，未映射的 G 键只核对了键码和缺少 KeyBridge 标记，未验证字符大小写和修饰键是否原样保留。文本检查只覆盖事件内容，输入法和目标编辑器的最终显示仍待验证。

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

在 macOS 或 Windows 开发机运行完整本地检查。使用 Windows GNU 工具链时，确保当前终端的 PATH 能找到 MinGW-w64 的 `dlltool.exe` 和 `as.exe`。

```sh
cargo fmt --all -- --check
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
```

### Windows 实体键盘验收

在项目根目录打开 PowerShell，确认没有其他 KeyBridge 实例。启动[记事本测试配置](examples/windows-notepad.toml)后，所有记事本窗口和标签页都会受影响。请使用空白标签页，切换到英文美式布局，关闭 Caps Lock。笔记本电脑可能需要配合 Fn 使用功能键。

```powershell
cargo run -p keybridge-daemon -- --config examples/windows-notepad.toml
```

等终端显示 `capture=HookInstalledUnverified` 后切到空白页，依次执行以下操作。此状态仅表示 Hook 已安装，仍需用实际按键确认事件送达。

| 实体键盘操作 | 预期结果 |
| --- | --- |
| 点按 F6，再点按 F7 | 输入 `aB` |
| 100 ms 内按下 J 和 K，两个键同时按住后再松开 | 追加一个 `c`，没有多余的 `j` 或 `k` |
| 500 ms 内点按两次 F8 | 追加一个 `d` |
| 短按 F10，200 ms 内松开 | 追加一个 `e` |
| 按 G，再按 Shift+G | 追加 `gG`，检查未映射键和大小写 |
| 按 F9 | 全文为 `aBcdegG你好，KeyBridge！` |
| 按住 F10 半秒后按 A，松开两个键 | Ctrl+A 全选文本 |
| 按右箭头取消选择，再按 G | 末尾追加小写 `g`，没有残留 Ctrl 或 Shift |
| 切到其他应用的空白编辑区按 F6，再切回记事本按 F6 | 其他应用保留原行为，记事本追加 `a` |

按 Ctrl+Alt+Shift+Esc 暂停映射，确认 F6 不再输入 `a`。切回服务终端按 Ctrl+C 退出，确认看到 `KeyBridge stopped`。这些步骤检查编辑器中的实际效果，不核验事件来源标记。

### Windows 验证范围

在 Windows 11（内部版本 26100）上使用 Rust 1.101.0（`x86_64-pc-windows-gnu`）原生运行工作区检查，101 项测试通过，6 份示例配置均通过 `--check-config`。使用 `apps.toml` 诊断时成功识别初始前台进程，使用 `minimal-config.toml` 时未请求前台识别。

使用仅匹配虚构进程名的临时规则启动服务，确认 `WH_KEYBOARD_LL` 安装成功。写入无效 TOML 后，服务报告错误并保留原配置名称。写入有效配置后，服务切换到新配置并清除错误，最后通过 Ctrl+C 正常退出。

在同一台 Windows 11 设备上，用户使用 `examples/windows-notepad.toml` 和实体键盘，确认记事本测试通过。此次确认依据用户对整体结果的反馈，未逐项核验事件来源标记。

另用两个普通权限的独立窗口进行实体键盘测试。A（`pythonw.exe`）将 F6 映射为 F8，B（`python.exe`）将 F6 映射为 F9。窗口按收到的松开事件判断结果。

| 操作 | Windows 11 实测结果 |
| --- | --- |
| 切换 A → B → A，每次点按 F6 | 依次收到 F8、F9、F8 |
| 松键后强制结束服务，再手动重启 | A 在服务退出后收到 F6，重启后收到 F8 |
| 松键后进入 S3，唤醒并解锁 | 系统记录 Kernel-Power 事件 42 和 107。同一服务进程未重启，A → B → A 仍依次收到 F8、F9、F8 |
| 在 A 按 Ctrl+Alt+Shift+Esc，松开后点按 F6 | 服务仍在运行，A 收到 F6。重启后再次收到 F8 |

本次只覆盖一次空闲 S3 循环。Windows 后端尚未实现电源通知。

Windows 服务在注册退出处理器后清除从启动器继承的 Ctrl+C 忽略状态。普通启动与启动器忽略 Ctrl+C 两种情况各实测 5 次，均打印 `KeyBridge stopped` 并以退出码 0 结束。可用 `cargo test -p keybridge-daemon --test windows_ctrl_c` 在独立控制台复测继承场景。

交叉检查 Windows GNU 目标：

```sh
cargo check --workspace --target x86_64-pc-windows-gnu
cargo clippy --workspace --all-targets --target x86_64-pc-windows-gnu -- -D warnings
```

更详细的仓库开发和提交要求见 [AGENTS.md](AGENTS.md)。

## 许可

当前初始许可选择为 MIT，见 [LICENSE](LICENSE)。
