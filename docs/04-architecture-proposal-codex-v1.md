# KeyBridge 架构方案（独立稿 v1）

> 本方案只依据 `docs/01-requirements.md` 制定，并参考操作系统与项目官方文档。未读取同目录的其他架构方案。文中把“设计目标”“平台 API 能力”和“待原型验证项”分开陈述，避免将需求目标写成已验证能力。

## 1. 结论摘要

建议采用 **Rust 常驻输入服务 + 按需启动的 Tauri 配置端 + 分平台输入适配器**。规则编译、按键状态机、上下文匹配、热重载与安全状态机放在共享 Rust 核心中，键鼠捕获和输出由平台原生适配器承担。配置窗口关闭后不保留 WebView。

**首版目标平台限定为 macOS 和 Windows。Linux 不纳入首版实现与验收**，待两端核心规则和恢复机制稳定后另行排期。首个可运行闭环从 macOS 开始，随后以相同 HID 键语义接入 Windows。Tauri 前端安排在至少一个平台后端和跨平台规则测试稳定后实施。

建议先做三个短期技术验证，再承诺跨平台 v1 的功能边界。

1. **Windows 物理鼠标级拦截与识别**。低级鼠标钩子可拦截或放行事件，但回调结构没有物理设备句柄。Raw Input 能提供设备句柄，但需要把它和钩子事件关联，公开 API 没有直接给出两条事件流的一一对应关系。精确的设备级规则需要实机验证。
2. **macOS 鼠标和触控板独立滚轮策略**。公开的 Quartz 滚轮字段表明数据是连续像素滚动还是行式滚动，并不直接等同于设备身份。因此，仅凭该字段不能承诺所有鼠标与触控板组合都可精确区分。需要在目标 macOS 版本和常见设备上验证可用的公开事件关联方式。
3. **Windows 反作弊“零风险”验收口径**。方案不安装第三方键鼠内核过滤驱动、不向游戏进程注入代码，且支持应用排除和前台游戏退避。这能降低介入程度，但操作系统 API 或游戏反作弊厂商没有提供通用的“安全认证”，因此不能诚实承诺所有游戏、所有版本下绝对零风险。

如果以上验证未通过，应把受影响平台的能力标为“有限支持”或“待支持”，而不是在 UI 中伪装成完整支持。产品目标里的“零风险”和“精确设备隔离”属于验收前置条件，不能靠架构文字替代验证。

## 2. 架构原则与边界

### 2.1 原则

- **服务进程与配置 UI 分离**。输入服务及托盘控制不依赖 WebView。用户打开设置时才启动 Tauri，关闭窗口后由服务继续运行。
- **每个平台一条本地输入路径**。共享规则引擎不假设各系统具有同一种全局输入 API，也不把平台差异塞进前端。
- **先验证再拦截**。配置在内存中完成解析、语义检查和编译后才原子切换。初始化失败、权限失效、设备状态不明时，优先放行原始输入。
- **事件驱动待机**。空闲时等待系统事件、设备通知或 IPC，不使用高频轮询。平滑滚动的定时输出仅在有滚动任务时运行。
- **限制回调工作量**。捕获回调只做状态机推进和必要的输出决策，不做文件 I/O、复杂序列化或同步 GUI 通信。调试事件写入有界队列，队列满时丢弃调试记录并计数，不阻塞输入路径。
- **把安全能力写成可测条件**。卡键恢复、唤醒、热插拔、低延迟、内存目标和游戏退避均有故障注入与实机测试。

### 2.2 进程布局

```text
┌────────────────────────────┐
│ Tauri 配置端（按需启动）   │
│ 表单 / 虚拟设备图 / 调试器 │
└────────────┬───────────────┘
             │ 本机 IPC，带版本与权限校验
┌────────────▼───────────────┐
│ Rust 常驻服务               │
│ 配置编译、规则引擎、状态机  │
│ 托盘控制、会话和设备生命周期│
└───────┬──────────────┬─────┘
        │              │
┌───────▼──────┐ ┌─────▼──────────┐
│ 平台输入适配器│ │ 配置与事件服务 │
│ 捕获 / 输出   │ │ 热重载 / 诊断  │
└───────┬──────┘ └────────────────┘
        │
 Windows hooks / Raw Input
 macOS CGEventTap / IOHID
 Linux（后续版本）
```

推荐工作区拆分如下。

| crate | 职责 |
|---|---|
| `keybridge-model` | 稳定的配置模型、键码和动作类型、schema 版本 |
| `keybridge-engine` | 规则编译、匹配、层、Tap-Hold、Chords、状态和输出意图 |
| `keybridge-platform` | 平台能力接口及 feature flags，不暴露 OS 句柄给规则引擎 |
| `keybridge-windows` | Windows 事件钩子、Raw Input 设备清单、进程上下文、输出 |
| `keybridge-macos` | Quartz 事件 tap、IOHID 设备发现、系统权限和输出 |
| `keybridge-linux` | 后续版本的 X11 与 evdev/uinput 适配，不属于首版 |
| `keybridge-daemon` | 服务生命周期、托盘、IPC、配置文件监听和日志 |
| `keybridge-ui` | Tauri 配置端，负责编辑和可视化，不直接持有输入设备 |

IPC 采用 Windows Named Pipe、macOS/Linux Unix Domain Socket。服务端校验调用者为当前用户，命令采用显式 allowlist。配置变更走一次性完整快照，不允许 UI 通过 IPC 逐条注入任意键盘事件。GUI 重连时先读取服务端已生效配置及版本，再处理冲突。

## 3. 运行时数据流

1. 平台适配器产生规范化事件，包括设备标识、物理键码、按下/抬起、时间戳、注入标记和当前会话状态。
2. 上下文解析器更新前台应用与设备集合。应用名通过 App Alias 映射到逻辑应用名，无法识别时回落到全局规则。
3. 规则引擎在不可变配置快照上执行优先级匹配，推进层、Tap-Hold、Chord、按键序列及鼠标拖动状态机。
4. 平台输出器发送按键、鼠标按钮、滚轮或文本动作。带有 KeyBridge 自身标记的注入事件不再进入规则匹配，避免递归触发。
5. 诊断事件异步进入有界环形缓冲区。UI 打开后通过 IPC 订阅，不会在每个输入事件上写磁盘。

### 3.1 状态机与输出约束

- 规则在编译阶段检查键码、层引用、Tap-Hold 阈值、重复映射、循环输出和不可能组合。运行时不执行任意脚本。
- 虚拟按键采用按键引用计数和“已输出按下键集合”。不同规则同时持有同一修饰键时，只在总引用数从 0 变为 1 时发 key-down，在从 1 变为 0 时发 key-up。
- 暂停、退出、切 Profile、切换到退避态以及正常配置替换时，先释放服务发出的所有按下键，再解除捕获或切换配置。
- 对崩溃和强制结束采用平台级清理策略，并设置独立 watchdog/guardian 作为实现选项。Linux 关闭 evdev 文件描述符后撤销 grab，销毁 uinput 虚拟设备。Windows 由恢复进程保存待释放键集合并发送补偿 key-up。macOS 在 tap 移除或服务恢复时补发已知 key-up。三端的异常杀进程行为必须通过故障注入验证，未验证前不能宣称绝对不会卡键。
- 最低层紧急逃生组合键固定在平台适配器内，例如 `Ctrl+Alt+Shift+Esc`。该组合不经过用户规则，触发后立即进入纯透传、释放服务输出，并暂停映射。安装页展示组合键和托盘入口，允许用户提前测试。
- Tap-Hold 在按下时暂存原始输入，短按在松开时输出 tap，超过阈值后转为 hold。超时判定使用单次系统计时器或事件循环定时源，释放事件始终释放对应的 hold 输出。设备掉线、锁屏或休眠时取消 pending 状态并清理输出。
- Drag-to-Scroll 在鼠标键按下后暂缓点击，死区内释放则补发原点击，越过死区后吞掉点击并以相对位移驱动滚动。拖动期间抑制原始指针移动事件，抬键时终止滚动并恢复。首版需要明确点击补发在各平台的双击和焦点激活语义。

## 4. 配置模型与热重载

### 4.1 配置文件

建议使用 TOML，根节点带 `schema_version` 和 `profile`。物理键码与逻辑动作分开保存，配置中使用 `Primary`、`Secondary` 这类语义修饰键。Windows 和 Linux 将 `Primary` 编译为 Ctrl，macOS 编译为 Command。设备规则优先使用稳定设备标识，路径或临时句柄只用于当前会话。

当前 Rust 配置 crate 已冻结 schema v1 的最小键盘规则格式。按键值为 USB HID Keyboard/Keypad Usage ID，使用十进制整数。v1 只实现单键映射和 Tap-Hold，应用、设备、layer、chord、文本与命令动作尚未进入解析器。

```toml
schema_version = 1
profile = "default"

[[rules]]
from = 57
action = { type = "tap_hold", tap = 41, hold = 224, timeout_ms = 180, hold_on_other_key = true }
```

`type = "key"` 要求 `to`；`type = "tap_hold"` 要求 `tap`、`hold` 和大于零的 `timeout_ms`。`hold_on_other_key` 默认为 `true`。空规则列表表示不启用任何映射。键码必须属于当前 macOS 与 Windows 键盘适配器共同支持的 USB HID usage 范围（`0x04..=0x31`、`0x33..=0x45`、`0x4a..=0x4b`、`0x4d..=0x63`、`0xe0..=0xe7`）。未识别字段、重复来源、无效映射和不支持的 schema 版本都会拒绝整份配置。

建议规则优先级从高到低为：设备 + 应用、应用、设备、全局。若同级规则冲突，校验直接报错，不用不透明的“最后一条覆盖前一条”。逻辑应用 alias 的平台匹配列表可以包含多个标识，并能在 GUI 中从正在运行的应用列表选择。

### 4.2 安全热重载

```text
文件变化通知
    ↓ 注册父目录原生 watcher
显式读取初始文件并校验 schema
    ↓
语法检查 + 语义检查 + 规则预编译
    ↓ 成功                       ↓ 失败
原子替换 ArcSwap 快照         保留旧快照并报告错误
    ↓
释放旧快照关联的未完成状态并按迁移策略切换
```

现有配置 crate 已实现初始读取、父目录原生通知、原子 rename 保存、80 ms 静默合并、有限重试和 `ArcSwap` 快照替换。文件监听注册失败会使 watcher 启动失败，不会伪报配置健康。前台 daemon 收到有效快照后会停止旧键盘后端，再以新规则启动后端。后端停止路径会尝试释放服务发出的按键；新后端启动失败时会尝试恢复旧配置。系统拒绝合成 key-up 等异常仍需实机故障注入验证。

使用操作系统文件变化通知作为主路径，启动和唤醒后重新读取一次。外部同步工具可能先写临时文件再 rename，监听器应对短暂不完整写入做有限重试。配置错误不会清空现有规则，也不会关闭键鼠设备。

### 4.3 外部命令和文本

启动应用或执行系统命令时使用程序路径与参数数组，不经过 shell 拼接。由配置显式授权目标程序，界面显示完整命令。

文本片段输出按平台单独实现。Windows 可测试 Unicode 输入路径，macOS 和 Linux 需按目标应用及输入法环境验证。若实现必须借用剪贴板，应作为显式动作类型，说明会暂时改变剪贴板，不能把它伪装成无副作用的键盘输入。

## 5. 三端适配方案

### 5.1 Windows

**输入捕获与拦截**

- 用 `WH_KEYBOARD_LL` / `WH_MOUSE_LL` 做用户态系统输入过滤。仅在需要映射时吞掉事件，其余事件继续 hook chain。低级钩子回调运行在安装线程上下文，不会把 DLL 注入目标进程；但必须配合消息循环，钩子超时可能被静默移除，因此钩子线程必须专用且回调尽量短。
- Raw Input 作为设备清单、到达/移除通知和设备事件观察接口。它能区分输入源并带设备句柄，但不是系统级拦截替代品。Windows Raw Input 文档说明可以识别同类设备来源，并通过设备句柄获取设备信息。
- 低级钩子结构本身没有鼠标设备句柄。物理设备级映射需要将 Raw Input 流与可拦截钩子事件关联，设备级别的键鼠规则列为 Windows 原型门槛。

**输出**

- 使用 `SendInput` 输出键盘、鼠标和滚轮事件，设置 `dwExtraInfo` 作为递归识别标记。
- `SendInput` 受 UIPI 限制，较低完整性级别进程不能向较高完整性级别注入。针对管理员运行的应用、登录/UAC 安全桌面及部分游戏输入路径，界面应报告“输出不受支持/受限”，不自动请求全局管理员权限。

**上下文与游戏退避**

- 用前台窗口所属进程标识建立应用上下文，并订阅前台切换通知。进入用户排除名单或已知受保护游戏时，切入 `Disarmed` 状态并卸载键鼠低级钩子，由独立前台窗口观察器等待离开该应用后再恢复。提供手动“游戏模式”开关，便于启动游戏前先卸载钩子。检测不确定或进程无法识别时，对高风险 Profile 默认纯透传。
- 全屏状态只作为附加信号，不作为游戏/反作弊识别的充分条件。不要扫描或读写游戏进程内存，不做 DLL 注入，不使用内核过滤驱动。
- 应用排除配置能明确承诺“KeyBridge 不主动重映射此应用的事件”。它不能保证第三方反作弊忽略钩子注册或系统输入注入。需要每个目标游戏实测和发布支持清单。

**重要限制**

- `MSLLHOOKSTRUCT` 字段包含坐标、滚轮/按钮数据、注入标记、时间戳和扩展信息，但没有设备句柄。Raw Input 的设备信息通过 `RAWINPUTHEADER.hDevice` 获取，两者如何稳定关联需原型测试。Microsoft 还注明 Precision Touchpad 的 Raw Input 事件可能带 `hDevice = 0`，因此触控板来源在部分路径中无法靠该句柄辨认。
- 设备数量、无线接收器的聚合方式、Precision Touchpad 事件和鼠标滚轮事件是否均能关联，要用多设备组合测试。设备级“只反转外接鼠标”在此验证通过前属于条件能力。

### 5.2 macOS

**输入捕获与拦截**

- 使用 Core Graphics `CGEventTap` 在会话级监视与过滤键盘、鼠标和滚轮事件。事件 tap 放入 CFRunLoop，回调中同步完成最小状态转换；当 tap 被系统禁用时处理 disabled 通知并尝试恢复，且在权限撤销时进入纯透传状态。Apple 文档说明事件 tap 可处于事件流中的不同位置，tap 不响应或被禁用时会收到 disabled 事件。
- 使用 `IOHIDManager` 做物理设备枚举、匹配和设备输入/插拔通知。公开 API 可注册设备匹配、设备移除和输入值回调，但这不等价于拥有全局事件过滤能力。
- 需要按实际调用路径引导用户授予 Input Monitoring 和/或 Accessibility 权限。Apple 将 Input Monitoring 定义为允许应用在其他应用前台时监视键盘、鼠标或触控板输入，`CGEventTapCreate` 对键盘事件还要求 root 或启用辅助设备访问。具体授权组合需按目标 macOS 版本和签名分发方式验证。会话级 event tap 不采用仅 root 可创建的 HID 入口。权限不可用时只展示引导，不以 root 常驻服务作为默认补救方式。
- 应用上下文优先读取 X11/EWMH 前台窗口、进程和窗口标题。不同桌面环境的窗口属性差异用能力探测处理。

**Wayland**

- Wayland 核心模型由 compositor 接收设备输入并分发到有焦点的 client。没有可供普通 client 通用使用的全局输入拦截接口，且各桌面环境有各自 compositor。
- 需要系统级映射时，建议由 Rust 服务打开 `/dev/input/event*` 读取 evdev 事件，以 `EVIOCGRAB` 暂时独占实际设备，并创建 `/dev/uinput` 虚拟设备输出映射后的输入。Linux kernel 文档确认 uinput 可从用户态创建虚拟输入设备；libevdev 文档说明 grab 会阻止其他 client 收到该设备事件，同时特别提醒独占 grab 应谨慎使用。
- 默认不安装自定义内核模块。提供按当前 seat 授权的 udev 规则或发行版集成说明，服务以当前桌面用户运行，不以 root 常驻。若设备权限不可用，则显示只读/不可拦截状态并回退到桌面允许的能力。
- uinput 虚拟设备必须从物理设备选择中排除，防止自触发循环。hotplug 监听设备增删，断开时释放该设备关联的 hold/drag 状态。
- Wayland 的前台进程、窗口标题获取和 app context 依 compositor 而异。未适配环境落到全局规则，符合 PRD 的优雅降级方向。

## 6. 上下文、鼠标与滚轮行为

### 6.1 上下文模型

输入事件的匹配上下文包括逻辑应用、平台应用标识、窗口标题条件、物理设备 selector、Profile 和 layer。匹配顺序明确且可在事件监视器中展示。无法读取前台应用、窗口标题或设备 ID 时，规则引擎记录“上下文未知”，不猜测命中。

应用别名按平台存储 Bundle ID、可执行文件名/路径、Linux desktop ID 或进程名。导入其他平台配置时，缺少别名映射不会使全配置失效，相关 app 规则显示未匹配并回落全局规则。

### 6.2 滚轮和平滑滚动

- 输入保留原始纵向/横向 delta 与设备分类置信度。反转、行数、速度与修饰键映射应用在标准化之后。
- 平滑滚动器把离散滚轮脉冲转换成可配置的衰减曲线。只在待输出动画期间启动高分辨率定时器，队列清空后立即停止。
- `Shift + 滚轮` 横向滚动与 `Primary + 滚轮` 缩放属于映射规则。若目标应用本身消费原生高精度滚轮，应用级规则允许禁用插值，避免过度平滑。
- 触控板惯性阶段应避免重复插值。macOS 可使用事件的 phase/momentum 等字段辅助识别，Windows/Linux 由各自设备适配器判断连续事件能力。无法识别时提供“关闭惯性滚轮再次平滑”的开关。

### 6.3 Drag-to-Scroll

状态机包括 `Idle`、`PressedPending`、`Dragging`、`Released`。按键按下时开始采样相对位移和时间，不立刻向应用发送鼠标点击。超过死区后进入 `Dragging`，消费指定键和指针移动，转换为平滑滚轮 delta。死区内松开则补发原点击。设备被移除、目标应用改变、锁屏或服务暂停时取消操作并清理状态。

v1 配置包含按钮选择、死区像素、方向反转、灵敏度、启动延迟、是否保留水平拖动。每个平台必须测试窗口激活、双击、拖放、浏览器文本选择、桌面拖图标和游戏鼠标捕获等交互。

## 7. GUI 与诊断

### 7.1 Tauri 前端

建议 TypeScript + Svelte，使用 Rust command/IPC 作为唯一数据接口。前端只负责展示、编辑和事件订阅。虚拟键盘、鼠标按键图、组合录制器、应用选择器、配置源码视图基于同一份带来源信息的配置 AST。

卡片模式编辑模型对象，源码视图编辑 TOML。每次保存通过服务端 validator 后生成新快照。两种视图切换前检测未保存变更，不静默覆盖。字段错误定位到 TOML 行列和 UI 控件。无法由卡片模式表示的合法高级表达式在卡片模式中显示只读摘要，不删改源码。

### 7.2 事件监视器

诊断链路最少显示：物理输入（物理键码和设备）→ 当前 app/profile/layer → 命中的规则 ID → 输出动作 → 平台结果。每条事件记录包含匹配理由、是否拦截、注入标记、时间戳和警告。需要遮蔽文本输入、密码字段等敏感内容，不记录用户输入文本。

设置页提供服务状态、权限状态、捕获后端、活动设备、配置版本、最近错误和一键暂停。HUD 默认关闭，只在用户选择时显示。

## 8. 资源、延迟与电源管理

### 8.1 内存目标

- 关闭设置窗口后，常驻服务、托盘组件和相关 helper 的**进程树总 RSS**按 PRD 目标测量，目标不超过 10 MB。不能通过只报告 Rust 核心进程而排除托盘或 guardian 来宣称达标。
- Tauri/WebView 在设置窗口关闭后退出。若托盘或系统 API 导致特定平台进程无法达到目标，报告实际值并定位到平台依赖，不能把 UI 进程藏在测量口径之外。
- 以发布构建、无调试器、相同配置下进行 30 分钟稳态测试。记录进程树峰值、常驻值和事件缓冲区容量。此指标属于待实测目标，不是目前可证明的保证。

### 8.2 CPU 与延迟

- 输入线程以系统消息、文件描述符和 run loop 事件阻塞等待。空闲阶段无定时刷新或 busy loop。文件监听、设备通知、前台切换通知和 IPC 都使用平台事件源。
- 输入热路径禁止分配、日志落盘、锁等待和跨进程同步。规则编译及 app alias 解析在热路径之外完成。
- 建议将 NFR-3 验收拆为可重复指标：输入到规则判定的额外处理时间 p50/p95/p99，以及系统输出调用耗时分布。目标为处理路径 p99 < 1 ms。OS 调度、权限、目标应用自己排队与屏幕刷新不应冒充为可控的核心耗时，但也要单独记录端到端感知延迟。
- 测试 125/500/1000/4000/8000 Hz 鼠标（设备支持的速率）、高速滚轮、连续键盘输入及混合负载。溢出、事件丢失、重入和丢失 key-up 均要有计数。

### 8.3 生命周期恢复

| 平台 | 事件驱动接口 | 收到通知后的动作 |
|---|---|---|
| Windows | `WM_POWERBROADCAST`（`PBT_APMSUSPEND`、`PBT_APMRESUMEAUTOMATIC`）、Raw Input 的 `WM_INPUT_DEVICE_CHANGE`、`SetWinEventHook(EVENT_SYSTEM_FOREGROUND)` | suspend 前清理 pending 状态。resume 后重建失效对象并重枚举设备。设备到达/移除时更新设备集合。前台窗口变更时更新应用上下文或卸载游戏排除规则下的输入钩子。 |
| macOS | IOKit `IORegisterForSystemPower`（`kIOMessageCanSystemSleep` / `kIOMessageSystemWillSleep` / `kIOMessageSystemWillPowerOn` / `kIOMessageSystemHasPoweredOn` / `kIOMessageSystemWillNotSleep`）、`IOHIDManager` 设备匹配/移除 callback | 无头常驻服务直接在后端 `CFRunLoop` 上注册 IOKit 电源通知，避免引入 AppKit 依赖以控制常驻内存。睡眠前释放虚拟按键、停用并移除 event tap，随后立即调用 `IOAllowPowerChange`；唤醒后刷新 HID 键盘集合、重新检查权限并按有界退避恢复 event tap。 |
| Linux | systemd-logind `PrepareForSleep` D-Bus 信号、udev/libudev 设备事件 | 睡眠前释放虚拟按键。resume 后重新打开设备节点并重建 uinput 设备。设备增删时更新 grab 和规则映射。logind 信号不覆盖所有低层内核状态变化，设备文件失效时仍需触发重新枚举。 |

- 监听用户会话锁定/解锁。进入锁屏或安全桌面时暂停上下文专用映射，回到活动会话后重新确定前台应用和设备状态。
- 设备枚举只在启动、设备变更、句柄错误和唤醒事件后执行，不使用常驻轮询。
- 按用户 session 自启动。macOS 使用 LaunchAgent，Windows 使用当前用户登录启动项，Linux 使用 systemd --user 或桌面会话集成。服务异常退出后由 OS session manager 重启，重启前先恢复透传状态。
- 日志采用轮转和脱敏。默认只记启动、权限、配置错误和状态转换，不写逐键内容。

## 9. 反作弊与风险管理

安全边界如下。

- 不安装 `interception.sys` 或类似第三方内核输入过滤驱动。
- 不向游戏进程注入 DLL，不 patch 进程，不读写游戏内存，不做反作弊绕过或伪装输入设备。
- 支持按可执行文件显式排除，进程识别不确定时默认退避。退避时纯透传并清理虚拟按键状态。
- 进程排除、全屏检测和用户手动 Profile 是可解释的退避控制，不意味着能识别所有反作弊进程或使任意游戏兼容。
- 发布页按游戏记录测试日期、版本、反作弊类型、测试环境和已知限制。没有验证的游戏标记为“未测试”，不使用“安全”“零风险”宣传语。

## 10. 迭代计划与退出条件

建议按技术门槛分阶段交付，不先做完整 UI 再发现拦截路径不可行。

| 阶段 | 工作内容 | 完成条件 |
|---|---|---|
| 0. 风险验证 | macOS EventTap 权限和重建；Windows Hook 同步拦截与超时风险；两端 keycode 映射、输出自识别和睡眠恢复 | 形成 macOS/Windows 支持矩阵、测量数据和不可行项。未通过项不得进入完整能力承诺 |
| 1. 输入闭环 | 规范 HID 键语义、单键映射、暂停/恢复、紧急逃生、设备和服务生命周期清理 | macOS 与 Windows 分别完成真实输入到输出闭环。Windows Hook 被静默移除无法直接查询，健康状态必须如实表达此限制 |
| 2. 核心规则 | Tap-Hold、layers、chords、序列、按键释放动作、app alias、配置校验和回滚 | 单元测试覆盖状态机边界，错误配置不改变现有快照 |
| 3. 鼠标能力 | 侧键、滚轮反转/插值、横向滚动、drag-to-scroll | 每平台完成短按保留、死区、拖动抑制和中断恢复测试 |
| 4. Tauri 配置端 | 虚拟设备图、组合录制、App 选择、源码双向编辑、托盘、调试器 | UI 重启不影响服务，配置同步冲突可见，调试信息不泄露文本 |
| 5. 稳定性与发布 | 睡眠唤醒、崩溃、权限撤销、设备断连、性能、安装与升级 | NFR 测试报告、已知平台限制、签名和权限文档、可回滚安装包 |

按 PRD 的“几周内跑通闭环”目标，建议第一个可用闭环只包括一套已验证平台路径、单键/修饰键映射、暂停/逃生和配置热重载。三端、Wayland、鼠标设备隔离和游戏退避可分别推进。把所有功能同时列入第一个里程碑，会掩盖平台 API 的高风险点。

## 11. 验收矩阵

| 类别 | 关键测试 |
|---|---|
| 功能 | 单键、组合、chord、序列、key-up、Tap-Hold 边界、Momentary/Toggle/One-shot、Primary 语义、app alias、设备 selector |
| 鼠标 | 侧键映射、普通/高精度滚轮、水平滚动、修饰键滚轮、死区边界点击、拖动中切窗口、拖动中断连 |
| 安全 | 紧急逃生、配置语法错误、IPC 断开、daemon 强杀、托盘退出、权限被撤销、key-down 后崩溃、唤醒时设备状态变化 |
| 生命周期 | 冷启动、自启、锁屏解锁、睡眠唤醒、USB/Bluetooth/2.4G 重连、多个 Profile 切换 |
| Windows | 普通进程、管理员进程、UAC/安全桌面行为说明、不同完整性级别、Raw Input 游戏、全屏、多个 HID 设备及已知受保护游戏测试 |
| macOS | Intel/Apple Silicon、内置触控板与多种外置鼠标、连续滚轮/刻度滚轮、辅助功能权限撤销、tap 自动禁用恢复 |
| Linux（后续版本） | X11、GNOME Wayland、KDE Wayland、至少一个 wlroots compositor、设备 ACL、不支持 compositor 的降级、uinput 防回环 |
| 性能 | 进程树 RSS、空闲 CPU、输入路径 p50/p95/p99、高回报率鼠标、事件队列溢出和滚轮插值期间 CPU |

## 12. 方案评审结论

| 评审维度 | 方案判断 |
|---|---|
| 常驻资源 | 独立服务和按需 Tauri UI 是必要结构。10 MB 进程树 RSS 仍需分平台实测，尤其要包含托盘和恢复 helper |
| 底层交互 | 首版 Windows 采用低级用户态 hook，Raw Input 只作设备观察；macOS 采用 Quartz event tap 与 IOHID 设备发现。Linux 后端延期。两端能力并不等价 |
| Windows 反作弊 | 无第三方内核过滤驱动、无目标进程注入、支持排除和退避。可降低风险，不能给出所有游戏零风险保证 |
| 生命周期 | 事件驱动设备与电源通知、显式输出键集合、退出释放、配置校验与回滚。强杀进程恢复必须故障注入验证 |
| 配置模型 | TOML + schema version + typed AST + `ArcSwap` 快照 + alias 映射。GUI 卡片和源码都操作相同模型 |
| 迭代 | 先验证 Windows 设备级关联、macOS 滚轮来源、Wayland 权限，再做 UI。首个完整闭环可快速交付，PRD 全量范围需分阶段 |

总体上，这一架构满足 Rust/Tauri 约束，并保留跨平台共用的规则模型。最主要的实现风险是系统公开 API 的设备身份粒度和输入拦截权限，而不是规则 DSL 或 GUI。首版只评审 macOS 与 Windows 的验证结果，Linux 另行立项。

## 13. 开源实现经验与首版验证项

> 调研记录更新于 2026-12-24。GitHub issue 是特定版本和环境下的报告，需区分复现状态、维护者确认和已合并修复。它们适合用于构造测试，不替代平台 API 规范。

| 项目与 issue | 已核实内容 | 对 KeyBridge 的实现与测试要求 |
|---|---|---|
| Karabiner-Elements [#4498](https://github.com/pqrs-org/Karabiner-Elements/issues/4498)、[#4524](https://github.com/pqrs-org/Karabiner-Elements/issues/4524) | 用户在特定 macOS 版本报告睡眠/IPC 超时后禁用 CGEventTap 累积和 WindowServer 输入延迟。维护者在 #4498 提到 shutdown 阻塞修复，后续确认修复合并到 16.1.9。#4524 已作为重复问题关闭。 | Tap 创建、停用、重建和销毁必须幂等。反复睡眠/唤醒与 IPC 断连后检查 Tap 生命周期和输入延迟，不允许重新连接时泄漏旧资源。 |
| Karabiner-Elements [#4567](https://github.com/pqrs-org/Karabiner-Elements/issues/4567) | 某环境唤醒后设备没有被抓取。报告后来定位到系统 `fseventsd` 客户端额度耗尽，配置文件监视启动失败，导致配置没有载入和 grab 流程未启动。维护者认为与 #4591 同因，并在 2026-11-21 表示最新 beta 应已修复。 | 配置文件监视失败不能静默阻断初始配置加载。启动时先显式读取配置，watcher 单独启动并报告错误，注册失败时限次退避重试。服务健康状态需暴露配置已加载、设备已枚举和捕获后端可用三种状态。 |
| Handy [#1758](https://github.com/cjpais/Handy/issues/1758) | 用户报告键盘专用绑定仍令 EventTap 捕获鼠标侧键，侧键事件被吞。报告还提到回调锁等待可能令鼠标抬起事件延迟。该问题已转交 Handy Keys 输入库，不应泛化成所有 EventTap 的必然行为。 | 根据实际配置收窄事件 mask。未配置的鼠标事件原样返回。Tap 回调不等待跨线程锁，测试侧键、拖放、鼠标抬起延迟和键盘专用配置的透传。 |
| keymapper [#298](https://github.com/houmain/keymapper/issues/298) | macOS Tahoe 26.0 环境中用户无法给 `keymapperd` 授予 Input Monitoring。后续评论报告通过 LaunchDaemon 安装流程，在 Tahoe 26.3 可成功授予。此经历说明安装身份与启动方式会影响权限流程，不证明所有 macOS 版本都存在同一问题。 | 用预期的签名、安装和登录启动方式验证权限授予、撤销和重启。终端开发运行成功不能代替发布包权限测试。 |
| keymapper [#344](https://github.com/houmain/keymapper/issues/344) | 用户报告 8 kHz 鼠标测试速率降低。维护者说明 5.4.1 起只在存在鼠标映射时抓鼠标；报告者后来发现自己的配置仍包含游戏上下文鼠标映射，注释掉映射后速率恢复。 | 只有存在鼠标输入规则时启用鼠标捕获。性能测试覆盖可用的 1/4/8 kHz 设备，并记录实际生效的鼠标规则，避免把配置误判成无鼠标规则。 |
| Kanata [#1307](https://github.com/jtroo/kanata/issues/1307) | Windows US-International 布局下，报告者在提权 GUI 版本按 RightAlt+R 后普通字符输入异常。维护者确认看到过按下/抬起丢失，并要求精确复现，不能归结为所有 Windows Hook 的普遍缺陷。 | 回归测试覆盖 AltGr/RightAlt、非英语键盘布局、提权与普通窗口切换、按下/抬起配对和配置重载。平台后端应跟踪按下来源，避免依赖单一全局修饰键快照。 |
| Kanata [#667](https://github.com/jtroo/kanata/issues/667) | 该 issue 报告 Windows LL Hook 下带修饰键的方向键输出重复行为异常。维护者指出与 Windows 在特定 NumLock 状态下注入 Shift 的行为相关，记录了切换 NumLock 或更换后端的 workaround。 | 测试输出组合键的长按重复，并覆盖 NumLock 两种状态。不要假设一次 chord 注入天然支持系统按键重复。 |

### 首版后端健康与安全准则

- macOS EventTap 启用、关闭、重建和权限变化采用显式状态机。重连使用有界退避。每次停止都验证 run loop source 与 tap 资源完整清理。
- macOS tap 的事件 mask 随配置收窄。没有鼠标规则时不订阅鼠标和滚轮事件。回调只做必要的同步拦截决策，不获取全局慢锁，不等待 GUI。
- Windows 键盘和鼠标后端分开启停。没有鼠标规则时不安装鼠标 Hook。`SendInput` 输出带可识别标记，回调首先识别并放行 KeyBridge 自身事件。
- 两端都区分进程状态、Hook/Tap 状态、配置加载状态、设备枚举状态和最近一次有效事件时间。进程存活不代表捕获链路健康。
- 故障恢复先释放已输出的虚拟按键，再切到透传。无法证明释放成功时进入安全暂停，诊断记录说明原因，不伪报正常运行。

#### macOS 生命周期与健康状态实测记录（2026-12-25）

- 已实现：`keybridge-macos` 显式生命周期状态机（`BackoffPolicy` 有界退避、释放失败安全暂停、权限不足透传停靠）、RAII EventTap/RunLoopSource/Timer 清理与计数平衡、IOKit 电源通知与睡眠确认、`IOHIDManager` 键盘/小键盘枚举与拔出释放、`CGPreflight*`/`AXIsProcessTrusted` 无弹窗权限预检，以及 `keybridge-daemon --diagnose` 与离散状态变更健康输出。
- 本机实测（macOS 27.2.1，arm64，`cargo run -p keybridge-daemon -- --config examples/minimal-config.toml --diagnose`）：`config=valid schema=1 profile=default`、`devices=enumerated(4)`、`power_notifier=ok`、`tap_teardown_balanced=true`；当进程仅具备 `listen_event_access=true` 而缺少 `post_event_access=false` / `accessibility_trusted=false` 时，主动拦截型 `CGEventTap` 创建失败（`event_tap=unavailable`，`overall=degraded`）。因此 `CGEventTapCreate` 仍作为最终权限真相源，且后续可收紧主动拦截态的 preflight 提示口径。
- 仍待实机验收：带按住键状态的物理睡眠/唤醒循环、按住键期间热插拔外接 USB/蓝牙键盘、正式签名身份与 LaunchAgent 启动/权限撤销验证，以及 30 分钟稳态 RSS/空闲 CPU 测量。

#### macOS Caps Lock 输入验证（2026-12-25）

macOS 27.2.1 arm64 上，测试应用的主动 Session Tap 已正常创建，J → K 通过。按 Caps Lock 时前台窗口收到状态变更，用户观察到输入法切换，未观察到预期的 Esc 或 Ctrl。当前只接收 KeyDown/KeyUp 的路径不能兑现示例。锁定状态不代表物理按住状态，不能把 AlphaShift 的开关直接当作按下和松开。

显式指定 `--caps-lock-via-f18` 且配置使用 Caps Lock 输入时，后端通过 `/usr/bin/hidutil` 按设备临时写入 Caps Lock → F18，校验 `UserKeyMapping` 后将 F18 的按下和松开转回 HID Caps Lock，交给 Tap-Hold 引擎。方案依据 Apple TN2450 和本机 SDK 的 kVK_F18，保留输入法偏好。后端用 FlagsChanged 输出 Ctrl，并将 Ctrl 标志附加到透传键。

初测长按 1967 ms 时，源键连发导致 Ctrl 重复按下 20 次。引擎已抑制修饰键的重复按下，保留普通字符连发。临时签名的 KeyBridge Hold.app 获权后诊断为 `overall=ready`、`event_tap=ok`。实体复测中，5 次 Ctrl 持续 1563、1616、1137、698、2012 ms，按下与松开全部配对，无重复或残留。窗口还收到 1 次 Esc、4 次 Ctrl+B 和 1 次普通 B。普通 B 的按键意图未确认，无法据此计算组合键成功率。

启动时遇到已有非空映射或设备匹配歧义会拒绝启用。运行期间实体 F18 也会触发规则，新接入键盘需重启服务。正常退出时仅清理设备及映射仍匹配本次写入的条目，本次退出后三个键盘接口的映射表均为空。强制终止可能遗留映射。异常退出恢复、正式签名、LaunchAgent 启动、睡眠唤醒、热插拔与长期运行仍待验证。

## 参考资料

- Microsoft Learn：Windows 低级键盘/鼠标钩子、Raw Input、SendInput、UIPI、`MSLLHOOKSTRUCT` 和 `RAWINPUTHEADER`。
- Apple Developer Documentation：Quartz event tap、tap 禁用恢复、IOHID 输入/设备通知、滚轮连续性字段。
- Apple Support：macOS Input Monitoring 与 Accessibility 权限说明。
- X.Org：XInput2 设备 grab 与 XTest 输入模拟接口。
- Wayland 官方协议文档：compositor 与客户端的输入模型。
- Linux kernel 与 libevdev 文档：uinput 虚拟设备和 evdev grab。
- systemd 文档：logind 睡眠通知和 udev 设备事件。
