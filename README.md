# Copilot 本地代理 · GPUI

桌面界面和代理后台都用 Rust 实现，运行在同一个进程内。GPUI 管理窗口与菜单栏，Tokio / Axum 处理本机 HTTP，reqwest 连接上游，rusqlite 保存统计和日志。构建、测试和运行均不需要 Node.js、npm、Electron 或 WebView。

## 安装

在 GitHub Releases 选择对应系统和架构：

| 平台 | 安装方式 | 卸载方式 |
| --- | --- | --- |
| macOS Apple 芯片 | 打开 `.dmg`，将 Copilot Proxy 拖入 Applications | 退出后将应用移至废纸篓 |
| Windows x64 / ARM64 | 双击相应 `.msi`，安装完成后可勾选「Create a desktop shortcut」并点击「Finish」，也可从开始菜单启动 | 系统设置 → 应用 → 已安装的应用 |
| Linux x64 / ARM64 | 在下载目录执行 `sudo apt install ./copilot-proxy-v<版本号>-linux-x64.deb`（替换为实际下载的文件名），从应用菜单启动 | `sudo apt remove copilot-proxy-rs` |

Linux 包以 Ubuntu 24.04 为构建基线；较旧发行版可能无法满足运行库版本。Windows 安装包未做 Authenticode 签名；macOS 应用使用 ad-hoc 签名，未公证。安装包不负责删除用户保存的配置、凭据或历史数据。

## 启动与打包

macOS 安装 Rust（本机验证为 1.100）和 Command Line Tools，然后运行 `cargo run --locked`。界面的操作按钮使用图标，鼠标悬停时会显示中文说明。首次使用点「连接 GitHub」，在浏览器中输入设备码授权。复制 Base URL 与本地 API Key 到客户端。

运行 `./scripts/package-macos.sh` 生成 `target/release/Copilot Proxy.app`；`PROFILE=debug ./scripts/package-macos.sh` 生成调试包。包内只有一个应用可执行文件，本机使用 ad-hoc 签名；未做 Developer ID 签名和公证。

原生打包入口：macOS `./scripts/package-dmg.sh`；Ubuntu `./scripts/package-deb.sh`（需要 `dpkg-dev` 和 `desktop-file-utils`）；Windows `./scripts/package-msi.ps1 -Arch x64` 或 `arm64`（在对应架构构建机运行，需要 .NET SDK）。产物保存在 `dist/`。

Windows 点击关闭按钮（×）会收起到系统托盘，点击最小化按钮（－）则最小化到任务栏；两者都不会停止代理。单击托盘图标可恢复窗口，右键选择「退出代理」才会退出。如果托盘图标创建失败，关闭按钮仍按正常方式退出，避免留下无法恢复的隐藏窗口。

## 一键配置本机 Codex

启动代理并连接 GitHub，在「连接 → Codex 配置」点编辑图标，选择从 `/codex/models` 加载的模型。核对配置文件、端口和原默认提供方，点对勾写入。重新打开 Codex，新建聊天发送一条消息，可在代理请求日志中验证实际流量。

仅合并 `$CODEX_HOME/config.toml`（默认 `~/.codex/config.toml`）：设置顶层 `model`、`model_provider = "copilot_proxy"`，在 **同名** provider 内设置 `name`、本机 `base_url`（`/v1`）、`model_catalog_url`（`/codex/models`）、`wire_api = "responses"`，以及顶层 `[features]` 的 `api_key_model_discovery = true`。其他 provider 即使地址相同也不会复用或改写，不操作 `auth.json` 或项目配置。

同名 provider 已有 `env_key` 时，需确保代理和 Codex 进程都能读到正确的本地 Key，否则先修复环境变量。不配置环境变量时使用当前程序绝对路径与 `--print-codex-token` 通过系统凭据库认证；不会在 TOML 写入密钥。无可用凭据时拒绝写入。CLI 凭据模式仅供 Codex 捕获标准输出，勿粘贴到日志。使用支持上述配置的本机 Codex 客户端，WSL/远程环境不在范围内。

有改动才写入：原配置会备份到同目录，随后原子替换。当前运行期间可撤销上次写入；如果之后手动修改过配置，会拒绝覆盖，请对照备份合并。配置仅决定用户级默认值，项目或启动参数可能覆盖它。

## 设置

侧边栏「设置」集中管理默认监听端口、上游请求超时（1–3600 秒，默认 240 秒）、开机自动启动、打开应用时是否启动代理、默认统计周期和默认日志过滤条件。开机自动启动按当前用户写入系统登录项（macOS `~/Library/LaunchAgents/io.dianhsu.copilot-proxy-gpui.plist`、Windows `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`、Linux `~/.config/autostart/copilot-proxy.desktop`），带 `--autostart` 参数启动；macOS 和 Windows 有托盘图标时会静默启动到菜单栏／托盘区。其余设置保存在数据目录的 `settings.json`，兼容旧版仅含 `port` 的配置。超时对新请求生效；「打开应用时启动代理」在下次启动应用时生效。统计周期、日志范围和开关直接点选，高亮项为当前值。模型不超过三个时直接列出，更多时展开模型列表选择。统计页和日志页的临时筛选不会覆盖默认值。

「设置 → 软件更新」显示当前版本。点击「检查更新」时，已连接 GitHub 就使用当前账号查询正式发布版本，未连接则匿名查询。下载公开安装包不携带账号令牌；如有新版，点击「立即更新」，应用会选择当前系统和架构的安装包并下载到应用数据目录的 `updates` 子目录。SHA-256 校验通过后自动打开安装包，按系统提示完成安装，无需浏览器。不会静默安装或在下载时中断代理。Windows 会在启动 MSI 安装器后退出当前代理，由支持自动重开的版本发起应用内更新时，MSI 安装成功后会自动打开新版主窗口；取消、安装失败或静默安装不会打开应用。旧版发起的首次升级仍需从开始菜单手动打开一次。如果旧版升级后提示「已有实例在运行」，先关闭提示窗口，再右键托盘图标选择「退出代理」后重新启动；不要删除数据目录或锁文件。

设置页同时显示当前数据目录和凭据存储状态。数据目录和临时凭据模式属于启动参数，不在运行中迁移或切换。若设置了 `COPILOT_PROXY_PORT`，本次运行优先使用环境变量，仍可在页面保存另一个默认端口。

## 接口与数据

- 仅监听 IPv4 回环，默认 `127.0.0.1:4141`。启停、修改和保存端口可在窗口操作；端口占用或保存失败时保留旧监听。`COPILOT_PROXY_PORT` 临时覆盖启动端口。
- 本地 Bearer 认证：`GET /v1/models`、`GET /codex/models`、`POST /v1/chat/completions`、`POST /v1/responses`。原生协议支持流式透传；Chat-only 模型可转换为 Responses JSON / SSE，包含文本、工具参数增量及命名空间还原。实际模型权限取决于登录账号。
- 默认沿用上一个 GPUI 版本的凭据库、端口配置、SQLite 用量及请求日志，无须手动导入。不会读取旧 Electron 应用的数据。系统凭据库不可用时仅在内存中保存本次凭据。
- 可用 `COPILOT_PROXY_DATA_DIR` 指定独立数据目录，`COPILOT_PROXY_EPHEMERAL=1` 禁用凭据库，便于隔离测试。macOS 关闭主窗口后，菜单栏中的代理保持运行。

## 验证

```sh
cargo fmt --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked
```

测试使用临时 SQLite 数据库和本机模拟上游，不需要真实账号。覆盖凭据刷新、接口鉴权、端口切换回退、Chat / Responses 流式传输和工具调用转换等行为。Windows 与 Linux 的开机自启仍待实机验证。

## GitHub Actions

`Desktop CI` 在推送到 `main`、打开或更新 PR、推送 `v*` 标签时运行，也可手动触发。macOS ARM64、Windows x64 / ARM64、Linux x64 / ARM64 分别执行格式检查、Clippy、测试和打包。成功后可在该次运行的 **Artifacts** 下载对应的 DMG、MSI 或 DEB。普通构建使用 debug；推送与 Cargo 版本一致的新 `v*` 标签后，五个原生 release 构建及测试必须全部成功，工作流才会发布正式 GitHub Release，并附上五个原生安装包及 SHA-256 校验文件。新发布的附件名包含标签版本：`copilot-proxy-v<版本号>-<平台>-<架构>.<扩展名>` 和 `SHA256SUMS-v<版本号>.txt`；历史版本保留原文件名。

Linux 包基于 Ubuntu 24.04，需要 X11 或 Wayland 桌面、Vulkan 驱动及系统字体、xkbcommon、OpenSSL 等动态库。Linux 版本关闭窗口即退出，不创建托盘图标，登录凭据只保存在本次进程内。macOS 仅提供 Apple 芯片版本。
