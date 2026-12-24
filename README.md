# KeyBridge

KeyBridge 是一个使用 Rust 与 Tauri 构建的跨平台键盘和鼠标重映射项目，当前首版目标平台为 macOS 和 Windows。Linux 计划在后续版本评估。

## 项目状态

项目正处于早期开发阶段。当前已有共享输入模型和平台无关的单键映射核心，并为单键映射状态边界提供了单元测试。平台输入拦截、配置编辑器、设备级滚轮区分、睡眠唤醒恢复和游戏退避能力尚未实现或完成实机验证。请勿将架构目标视为已实现或已保证的功能。

## 文档

- [产品需求](docs/01-requirements.md)
- [当前架构方案](docs/04-architecture-proposal-codex-v1.md)

## 开发

安装 Rust stable 后，在仓库根目录运行。若当前 shell 找不到 Cargo，先加载 rustup 环境：

```sh
source "$HOME/.cargo/env"
cargo test --workspace
```

更详细的仓库开发和提交要求见 [AGENTS.md](AGENTS.md)。

## 许可

当前初始许可选择为 MIT，见 [LICENSE](LICENSE)。
