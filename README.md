# Port Sentinel

基于 Rust、Tauri 2、Vue 3 和 TypeScript 的 macOS 服务与端口监控工具。

本项目采用 [MIT License](LICENSE) 开源。主要数据流、安全边界和发布流程见
[MAINTAINING.md](MAINTAINING.md)。

## 下载与安装

可从 [GitHub Releases](https://github.com/zhaobinrui/port-sentinel/releases)
下载最新的 DMG 安装包。

当前预编译版本仅支持 Apple Silicon。由于尚未使用 Apple Developer ID
完成签名和公证，首次运行时可能需要在 Finder 中右键应用并选择“打开”。

## 第一版功能

- 扫描当前用户可见的 TCP 监听端口和 UDP 端口
- 区分系统应用和当前用户的本地服务
- PostgreSQL、MySQL、Redis、Elasticsearch 等常用服务优先显示
- 支持手动添加服务名称与端口，并将匹配记录前置显示
- 手动常用服务以列表展示，并显示当前端口匹配状态
- 显示服务名称、进程路径、本地地址、端口、协议和 PID
- 支持按端口或 PID 升序、降序排列
- 按服务分类或 TCP/UDP 协议筛选
- 提供设置界面，支持跟随系统或固定明亮/暗夜外观
- 支持森林、深海和暗夜三套应用皮肤
- 设置中可调整自动刷新频率、紧凑行高和系统应用显示
- 手动刷新或每 5 秒自动刷新
- 右键可复制端口、PID、地址、进程路径，筛选进程或管理常用服务
- 右键本地服务并在二次确认后发送 `SIGTERM`

后端只执行固定路径的系统命令，不会执行来自前端的命令字符串。终止进程前会重新核对 PID、完整可执行路径、所属用户和服务分类，系统应用、PID 0、PID 1 以及其他用户的进程会被拒绝。

## 本地开发

环境要求：

- Rust 1.96 或更新版本
- Node.js 20 或更新版本
- Xcode Command Line Tools

安装依赖并启动：

```bash
npm install
npm run tauri dev
```

运行检查：

```bash
npm run build
cargo test --manifest-path src-tauri/Cargo.toml
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
```

构建 macOS 应用：

```bash
./scripts/package-macos.sh
```

生成的 `.app` 和 `.dmg` 安装包位于 `release/`。

## 当前限制

- 第一版仅支持 macOS。
- `lsof` 默认只能展示当前用户有权限查看的进程信息。
- 暂不支持强制终止、历史记录和端口变化通知。
