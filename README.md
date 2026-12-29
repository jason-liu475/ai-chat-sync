**English**  ·  [简体中文](README.zh-CN.md)  ·  [v0.5.1](https://github.com/jason-liu475/ai-chat-sync/releases/tag/v0.5.1)

![AI Chat Sync • Rust / CLI / MCP](docs/cover.svg)

# Pick up yesterday’s AI conversation on a different computer.

You worked out a fix with Cursor at the office. At home, you open Codex. **Ask what you decided, what’s still broken, and where to start.** AI Chat Sync finds the original messages across tools and makes them available to your assistant through MCP.

**[Windows x64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-windows-x64.zip)  ·  [macOS Universal](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-macos-universal.tar.gz)  ·  [Linux x64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-linux-x64-musl.tar.gz)  ·  [All downloads](https://github.com/jason-liu475/ai-chat-sync/releases/tag/v0.5.1)**

- **$0 to run locally.** Search offline without an account, API key, subscription or server. Your AI client and optional Git host have their own terms and limits.
- **Unpack and run.** A native Rust executable, a local setup page and a CLI. No Python, Node.js or Rust installation needed.
- **Light enough to leave running.** In a Windows test, the idle MCP process used 9.8 MiB with background scans off. A search across 1,000 short chats took 261 ms. [See the measurements](#performance).
- **You decide what travels.** Keep everything on one computer, or sync encrypted conversations through a dedicated private GitHub, Gitee or GitLab.com repository.

## Try it on one computer

| System | Download | Open after extraction |
|---|---|---|
| Windows | [x64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-windows-x64.zip) · [ARM64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-windows-arm64.zip) · [x86](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-windows-x86.zip) | Double-click `ai-chat-sync.exe` |
| macOS | [Universal](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-macos-universal.tar.gz) · [Apple silicon](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-macos-arm64.tar.gz) · [Intel](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-macos-x64.tar.gz) | Double-click `会话仓库.command` |
| Linux | [x64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-linux-x64-musl.tar.gz) · [ARM64](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-linux-arm64-musl.tar.gz) · [ARMv7](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-linux-armv7-musl.tar.gz) · [x86](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-linux-x86-musl.tar.gz) | `./ai-chat-sync ui` |

Most Windows PCs use x64. The Universal download works on both Intel and Apple silicon Macs. The setup page and CLI help currently use Chinese. The commands below work with English and Chinese conversations.

**Just want to search?** Open a terminal in the extracted folder. For a new archive, run these commands if you have permission to index all local projects. To limit the scope, replace `--all-projects` with `--project your-project-name`. Skip `init` if you already have an archive.

**Windows · PowerShell**

```powershell
.\ai-chat-sync.exe init --all-projects
.\ai-chat-sync.exe sync --local-only
.\ai-chat-sync.exe projects
.\ai-chat-sync.exe search "timeout" --limit 5
```

**macOS · Linux**

```sh
./ai-chat-sync init --all-projects
./ai-chat-sync sync --local-only
./ai-chat-sync projects
./ai-chat-sync search "timeout" --limit 5
```

Replace `timeout` with a phrase you remember. Add `--project api` to narrow the results. Use `read <session-id>` for the full conversation or `handoff api --query "timeout"` for excerpts with their sources. Run `doctor` to check which local sources were detected.

## Let your assistant pick up the work

From the extracted folder, connect your existing local archive to Codex. Run `.\setup.ps1 -Client Codex` on Windows or `sh ./setup.sh --client codex` on macOS and Linux. For Claude Code use `Claude` or `claude`, respectively. Other MCP clients can use the JSON printed by `mcp-config`.

Restart your assistant and try this request.

> Search AI Chat Sync for the last discussion about timeouts in the api project. Quote the decision, list unfinished work and check the current Git branch before suggesting a change.

Five read-only MCP tools cover status, projects, search, reading and handoff. By default, a separate worker checks for updates every five minutes while MCP is running. Use `mcp-config --no-watch` for manual updates or `mcp-config --project api` to limit a client’s access. An assistant can see the excerpts it requests. Connect only clients you trust with those messages.

## Move to another computer

1. **On the first computer**, open `ui`. The setup page runs on `127.0.0.1`. Choose **新建私有仓库** (create a private repository) or **连接已有仓库** (connect an existing one). Check the address and scope, enable sync and run `sync`. Git and credentials for the private repository are required.
2. **Choose a recovery method.** Set **恢复密码** (recovery password) to back up an encrypted copy of your key after the first sync. You can skip this and use `export-key` later. Store raw keys offline.
3. **On the new computer**, authorize Git, then choose **从仓库恢复** (restore from repository) and enter the repository address and recovery password. The default is download only. Select **合并本机会话并启用双向同步** to merge authorized local chats and enable two-way sync. With an offline key, use `init --key-file` instead.

Matching copies appear once. Diverging conversations keep both versions. Chat history is searchable here and via MCP. Source files, uncommitted edits and the original clients’ sidebars stay where they are.

<details>
<summary>Preview the local setup page</summary>

![Local setup page with the private repository wizard and a restore option](docs/setup.png)

</details>

## Which conversations can I find?

| Input | Supported sources |
|---|---|
| Automatic local discovery | Codex, Claude Code, Gemini CLI, supported Cursor transcripts and databases, OpenCode |
| File exports | Supported ChatGPT, Claude.ai and DeepSeek ZIP/JSON exports, Google Gemini Takeout activity |
| Manual import | UTF-8 text, Markdown and compatible JSON, including saved Doubao conversations |

Put exports under `~/.ai-chat-sync/inbox/<source>/<project>/` and run `sync --local-only`. On Windows the archive is under `%USERPROFILE%\.ai-chat-sync`. Protect the original export files, which may contain plaintext. The desktop app does not sign in to web accounts or read mobile apps. Support varies by source format and version.

## Performance

| Windows x64, v0.5.1 | Median of five runs |
|---|---:|
| First import, 1,000 chats | 1.02 s |
| Rescan with no changes | 695 ms |
| Search for one matching message | 261 ms |
| Idle MCP working set, `--no-watch` | 9.83 MiB |

Intel Core i5-10400, 32 GiB RAM, 10 projects, 1,000 synthetic 2 KiB text files. Timings include CLI startup and exclude file generation and network transfers. Longer chats, disk speed and other workloads affect results. [Reproduce with PowerShell 7.3+](tools/benchmark.ps1) using `pwsh -File tools/benchmark.ps1 -Binary .\ai-chat-sync.exe`.

## Before you share

- **Keep your chat repository private and separate from this software repository.** The archive uses SQLite, zstd and AES-256-GCM. File sizes, counts and update times may still be visible. Only sync data you’re allowed to store with that provider.
- The recovery password is optional for daily use. A new device needs the password for an existing encrypted backup or an offline key. Git access alone cannot unlock your history. On Unix, protect the local `vault.key` and use disk encryption.
- Compare your download with [SHA-256 checksums](https://github.com/jason-liu475/ai-chat-sync/releases/download/v0.5.1/ai-chat-sync-0.5.1-SHA256SUMS.txt). Windows packages have no publisher signature. Mac packages have no Apple Developer ID signature or notarization.

[Full guide in Chinese](docs/guide.zh-CN.md) · [Report an issue without private logs](https://github.com/jason-liu475/ai-chat-sync/issues) · [Third-party notices](THIRD-PARTY-NOTICES.txt)

To build from source, use Rust 1.96 or later and a C toolchain. Run `cargo test --locked` and `cargo build --release --locked`. The executable is in `target/release/`.
