# Port Sentinel 维护说明

本文档描述项目的主要流程和修改边界。调整扫描、进程终止、偏好设置或打包逻辑前，请先阅读对应章节。

## 架构与数据流

```text
macOS lsof / ps
      |
      v
Rust scanner.rs -> Tauri list_ports command -> Vue App.vue
                                              |
                                              +-> 筛选、排序、主题、常用服务

Vue 终止确认 -> Tauri terminate_process command -> Rust process.rs
                                                -> 重新校验 PID/路径/UID
                                                -> /bin/kill -TERM
```

- `src-tauri/src/scanner.rs` 负责读取端口和进程信息，并生成安全相关字段。
- `src-tauri/src/process.rs` 是终止进程的最终安全边界。
- `src-tauri/src/lib.rs` 只注册允许 WebView 调用的 Tauri 命令。
- `src/App.vue` 负责展示、筛选、用户偏好和交互，不应承担系统权限判断。

## 端口扫描流程

1. 使用固定路径 `/usr/sbin/lsof` 分别读取 TCP 监听端口和 UDP 端口。
2. 收集 PID 后使用一次 `/bin/ps` 查询 UID 和完整可执行路径。
3. 根据 UID 和系统路径识别系统应用与本地服务。
4. 根据内置端口表识别常用服务并生成默认排序。
5. 去重后通过 `list_ports` 返回前端。

不要将前端输入拼接到 shell 命令。新增扫描能力时，应继续使用固定可执行文件和结构化参数。

## 终止进程安全边界

前端的 `canTerminate` 仅用于控制按钮状态，不能作为授权依据。真正发送 `SIGTERM` 前，后端必须：

1. 拒绝 PID 0 和 PID 1。
2. 重新读取 PID 当前对应的完整路径，防止 PID 被复用。
3. 确认进程属于当前用户。
4. 拒绝 root 进程和系统路径中的应用。
5. 只调用固定路径 `/bin/kill` 并固定使用 `-TERM`。

任何放宽上述校验的修改都属于安全变更，需要补充测试和单独审查。

## 前端状态与偏好

偏好保存在 WebView 的 `localStorage`：

- `port-sentinel.favorite-services`
- `port-sentinel.theme`
- `port-sentinel.appearance`
- `port-sentinel.sort`
- `port-sentinel.settings`

存储键应保持稳定。需要重命名或改变数据结构时，应在 `loadPreferences` 中增加兼容迁移，而不是直接替换。

常用服务只覆盖前端展示名称和排序，不修改后端的进程分类或终止权限。

## 布局约束

应用默认窗口为 `1100 x 720`。`html`、`body`、`#app` 和 `.app-shell` 固定在窗口高度内，页面本身不滚动；只有 `.table-wrap`、常用服务列表和设置弹窗可以内部滚动。

新增顶部区域时必须检查 `1100 x 720` 下：

- `document.documentElement.scrollHeight === document.documentElement.clientHeight`
- 端口表格仍有可用高度
- 设置弹窗不超出窗口

## 构建与发布

统一使用：

```bash
npm run package:mac
```

脚本会执行：

1. Vue/TypeScript 构建检查。
2. Rust Clippy 检查。
3. Tauri release 构建。
4. App 签名和 DMG 完整性校验。
5. 将 App、DMG 和 SHA-256 输出到 `release/`。

不要手动复制 `target` 中的旧产物作为发布包。

## 修改后的最低验证

```bash
npm run build
cargo clippy --manifest-path src-tauri/Cargo.toml --all-targets -- -D warnings
cargo test --manifest-path src-tauri/Cargo.toml
```

涉及发布时额外运行：

```bash
npm run package:mac
```
