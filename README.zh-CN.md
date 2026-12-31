[English](README.md)  ·  **简体中文**  ·  [v0.7.0](https://github.com/jason-liu475/ai-chat-sync/releases/tag/v0.7.0)  ·  [MIT 许可证](LICENSE)

![AI Chat Sync • Rust / CLI / MCP](docs/cover.svg)

# 换台电脑，换个 AI，接着上次的进度做。

白天在公司用 Cursor 排查超时，晚上回家打开 Codex。还记得项目名，却想不起当时改了哪一行？**直接问它“上次怎么定的，还有什么没做？”** AI Chat Sync 能按项目找到不同工具里的对话原文，再通过 MCP 交给你正在用的 AI。

**[Windows x64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-windows-x64.zip)  ·  [macOS Universal](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-macos-universal.tar.gz)  ·  [Linux x64 CLI](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-linux-x64-musl.tar.gz)  ·  [全部版本](https://github.com/jason-liu475/ai-chat-sync/releases/tag/v0.7.0)**

- **本地使用 0 成本。** 断网也能归档和搜索，无需注册、订阅、购买模型 API 或租服务器。你使用的 AI 客户端和可选的 Git 托管服务各有自己的费用与额度。
- **解压即用。** 桌面版提供原生窗口和命令行，服务器版提供轻量命令行。运行时都无需安装 Python、Node.js 或 Rust。
- **占用小，找得快。** Windows 实测，关闭后台扫描后 MCP 空闲占用约 9.8 MiB，在 1,000 条短会话中搜索一次约 261 毫秒。[查看测试方法](#性能实测)
- **数据放在哪，由你决定。** 只在本机使用，或把加密会话同步到自己专用的 GitHub、Gitee、GitLab.com 私有仓库。

## 先在一台电脑上试试

| 系统 | 下载 | 解压后运行 |
|---|---|---|
| Windows | [x64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-windows-x64.zip) · [ARM64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-windows-arm64.zip) · [x86](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-windows-x86.zip) | 双击 `ai-chat-sync.exe` |
| macOS | [Universal](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-macos-universal.tar.gz) · [Apple silicon](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-macos-arm64.tar.gz) · [Intel](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-macos-x64.tar.gz) | 双击 `ai-chat-sync-ui.command` |
| Linux 桌面版 | [x64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-linux-x64-gnu.tar.gz) · [ARM64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-linux-arm64-gnu.tar.gz) | `./ai-chat-sync ui` |
| Linux 命令行版 | [x64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-linux-x64-musl.tar.gz) · [ARM64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-linux-arm64-musl.tar.gz) · [ARMv7](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-linux-armv7-musl.tar.gz) · [x86](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-linux-x86-musl.tar.gz) | `./ai-chat-sync --help` |

大多数 Windows 电脑选 x64。Mac 不确定芯片型号，直接选 Universal 通用版。桌面客户端和命令行默认跟随系统语言。中文系统显示简体中文，其他系统显示英文。

桌面版使用原生窗口。Linux **GNU** 桌面版需要图形环境、GTK 3 和 Ayatana AppIndicator。服务器、容器和 NAS 可选择静态 **musl** 包，内含 CLI 和 MCP 服务。

### 切换语言

在桌面窗口右上角选择 **跟随系统**、**简体中文** 或 **English**，同一台电脑上的命令行也会采用该选择。

| 需要的操作 | 命令 |
|---|---|
| 查看当前选择和识别到的系统语言 | `ai-chat-sync language` |
| 保存中文或英文偏好 | `ai-chat-sync language zh` 或 `ai-chat-sync language en` |
| 恢复跟随系统 | `ai-chat-sync language auto` |
| 仅本次命令使用中文 | `ai-chat-sync --lang zh repo --help` |

在解压目录中，Windows 请将命令名换成 `.\ai-chat-sync.exe`，macOS 和 Linux 使用 `./ai-chat-sync`。在终端切换后，点击“本机归档”旁的“刷新”即可。语言偏好按本机资料库单独保存，不随 Git 同步，不改动会话原文、项目名和 JSON 字段名。安装脚本也可以指定语言，例如 `.\setup.ps1 -Lang zh -Help` 或 `sh ./setup.sh --lang zh --help`。

### 搜索第一条会话

**想先搜一句以前说过的话？** 在解压目录打开终端。确认可以归档全部本地项目后，首次使用运行以下命令。只想收录一个项目时，把 `--all-projects` 换成 `--project 项目名`。已有资料库可跳过 `init`。

**Windows · PowerShell**

```powershell
.\ai-chat-sync.exe init --all-projects
.\ai-chat-sync.exe sync --local-only
.\ai-chat-sync.exe projects
.\ai-chat-sync.exe search "超时" --limit 5
```

**macOS · Linux**

```sh
./ai-chat-sync init --all-projects
./ai-chat-sync sync --local-only
./ai-chat-sync projects
./ai-chat-sync search "超时" --limit 5
```

把“超时”换成你还记得的词。结果太多，加上 `--project api` 限定项目。用 `read 会话ID` 阅读原文，或用 `handoff api --query "超时"` 提取带来源的片段。找不到历史时，先用 `doctor` 检查程序识别到了哪些来源。

## 让本机的 AI 接着做

资料库建好后，在解压目录运行一条命令接入 Codex。

| 系统 | 接入 Codex | 接入 Claude Code |
|---|---|---|
| Windows | `.\setup.ps1 -Client Codex` | `.\setup.ps1 -Client Claude` |
| macOS / Linux | `sh ./setup.sh --client codex` | `sh ./setup.sh --client claude` |

其他 MCP 客户端可复制 `mcp-config` 输出的 JSON。重启客户端，试着问一句。

> 用 AI Chat Sync 查一下 api 项目上次关于超时的讨论。引用当时定下来的方案，列出没做完的部分，再核对当前 Git 分支和本地改动，告诉我下一步从哪开始。

MCP 提供状态、项目、搜索、阅读和交接五个只读工具。默认在客户端运行期间，每 5 分钟由后台进程检查一次更新。只想手动同步可用 `mcp-config --no-watch`。限定某个客户端能读取的项目可用 `mcp-config --project api`。检索出的原文会进入调用方的上下文，请只接入获准处理这些内容的客户端。

## 换台电脑，怎么恢复和合并？

1. **在第一台电脑上**运行 `ai-chat-sync ui`，首次使用先初始化资料库，再选择“新建私有仓库”或“连接已有仓库”。核对地址、授权范围，勾选授权并启用同步。可同时勾选立即扫描并同步。跨端同步需要 Git 和仓库访问权限。
2. **选一种换机方式。** 首次同步后可设置恢复密码，将加密后的密钥备份到私有仓库。也可以点“暂不设置，继续使用”，换机前再补设，或用 `export-key` 导出密钥并离线保管。
3. **在新电脑上**授权 Git，选择“换了电脑？从仓库恢复”或“从仓库恢复”，输入仓库地址和恢复密码。默认仅下载。勾选“合并本机会话并启用双向同步”即可把新电脑已有的授权会话也合进来。使用离线密钥时，通过 `init --key-file` 导入。

相同记录只显示一次，内容有分歧时两份都保留。恢复的会话可在本工具或 MCP 中检索。原客户端的聊天侧栏不会自动新增记录，项目代码和未提交改动需要另外同步。

**Linux musl 和无图形界面的服务器**可通过 `repo --help` 查看建仓、连接和启用命令。先在原设备用 `export-key` 导出离线密钥，再在新设备用 `init --key-file` 结合原私有仓库地址初始化。`pull` 只下载，`sync` 双向合并，`watch` 定时同步。设置和使用恢复密码需要桌面版。

## 支持哪些 AI 软件？

| 方式 | 来源 |
|---|---|
| 自动扫描本机 | Codex、Claude Code、Gemini CLI、支持的 Cursor 会话文件和数据库、OpenCode |
| 导入官方导出文件 | 支持的 ChatGPT、Claude.ai、DeepSeek ZIP / JSON 及 Gemini Takeout 活动记录 |
| 手动导入 | UTF-8 文本、Markdown、通用 JSON，包括从豆包等客户端保存的对话 |

把导出文件放到 `~/.ai-chat-sync/inbox/<source>/<project>/`，例如 `inbox/doubao/photos/photo-selection.txt`，再运行 `sync --local-only`。Windows 的资料库在 `%USERPROFILE%\.ai-chat-sync`。原始导出文件可能含明文，请单独保管。桌面程序不会登录网页或读取手机上的其他应用，能否识别取决于来源版本和文件格式。

## 性能实测

| Windows x64 · v0.5.1 实测 | 5 轮中位数 |
|---|---:|
| 首次导入 1,000 条会话 | 1.02 秒 |
| 无变化时重新扫描 | 695 毫秒 |
| 全库搜索，命中一条正文 | 261 毫秒 |
| MCP 空闲工作集，关闭后台扫描 | 9.83 MiB |

测试设备为 Intel Core i5-10400、32 GiB 内存。使用 10 个项目、1,000 份各 2 KiB 的模拟文本。计时含命令行启动，排除测试文件生成和网络传输。会话长度、磁盘速度和系统负载都会影响结果。可使用 [PowerShell 7.3+ 测试脚本](tools/benchmark.ps1) 复测，命令为 `pwsh -File tools/benchmark.ps1 -Binary .\ai-chat-sync.exe`。

## 同步前，记住这几件事

- **会话请存到独立的私有仓库。** 当前公开仓库只发布软件。会话使用 SQLite、zstd 和 AES-256-GCM 归档，文件大小、数量和更新时间等元数据仍可能可见。只上传获准存放在目标平台的内容。
- 日常使用可跳过密码。新电脑解密历史需要原恢复密码或离线密钥，仅登录 Git 账号无法解锁。Unix 用户请保护本机 `vault.key` 并配合磁盘加密。
- 下载后可核对 [SHA-256 校验值](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.7.0/ai-chat-sync-0.7.0-SHA256SUMS.txt)。Windows 安装包没有商业签名，Mac 安装包未经 Apple Developer ID 签名和公证。

[完整使用指南](docs/guide.zh-CN.md) · [反馈问题，请勿粘贴私人会话](https://github.com/jason-liu475/ai-chat-sync/issues)

自行编译需要 Rust 1.96 或更高版本及 C 编译工具链。运行 `cargo test --locked` 和 `cargo build --release --locked`，成品位于 `target/release/`。Linux 桌面版所需系统依赖见[构建说明](docs/guide.zh-CN.md)。仅需命令行时，在测试和构建命令后加 `--no-default-features`。

## 开源协议

AI Chat Sync 采用 [MIT 许可证](LICENSE)。个人和企业都可以免费使用、修改、分发，也可以集成到商业产品中。分发软件副本或其实质性部分时，请保留版权和许可声明。第三方依赖适用[各自的许可证](THIRD-PARTY-NOTICES.txt)。
