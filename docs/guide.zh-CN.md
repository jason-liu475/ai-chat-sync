# AI Chat Sync 0.6.0 · 会话仓库、Rust CLI 与 MCP

把各个 AI 客户端的本地会话按项目归档。可在终端搜索、分页阅读或生成交接摘录，也能通过标准输入输出接入 Codex 等 MCP 客户端。桌面版内置原生客户端界面与系统托盘（无浏览器或本机网页服务），运行期间后台自动定时同步。不同设备可以使用同一个专用私有 Git 仓库同步密文。离线模式不需要 Git，远端同步需要 Git 和托管平台凭据。

## 语言设置

首次启动默认跟随系统语言。Windows 读取用户界面语言，macOS 优先读取系统首选语言，Linux 依次检查 LC_ALL、LC_MESSAGES、LANGUAGE 和 LANG。中文环境使用简体中文，其他语言回退到英文。系统语言有变动时，重新启动应用以重新识别。

在桌面窗口右上角选“简体中文”“English”或“跟随系统”，也可在命令行运行 `ai-chat-sync language zh`、`ai-chat-sync language en`、`ai-chat-sync language auto`。运行 `ai-chat-sync language` 可以看到当前选择 `mode`、生效语言 `effective` 和检测结果 `system`。

`--lang` 只对本次执行生效，例如 `ai-chat-sync --lang en repo --help`。不带临时覆盖时，在命令行修改语言后，点击桌面窗口“本机归档”旁的“刷新”。MCP 客户端需要重启对应的服务进程才能更新工具说明。

语言偏好保存在资料库旁边的独立文件中，默认是 `~/.ai-chat-sync.language`。使用 `--root` 指定资料库时，文件名为资料库目录名加 `.language`，不放入同步仓库。首次初始化前也能选择语言。

## 打开会话仓库

桌面版可运行 `ai-chat-sync ui`。Windows 也可双击 `ai-chat-sync.exe` 或 `ai-chat-sync-ui.cmd`，Mac 双击 `ai-chat-sync-ui.command`，Linux GNU 桌面版运行 `sh ./ai-chat-sync-ui.sh`。安装后打开桌面客户端，可给 Windows 安装命令追加 `-ConfigureGit`，给 macOS 或 Linux GNU 桌面版追加 `--configure-git`。Linux musl 包只提供命令行和 MCP，使用 `./ai-chat-sync repo --help` 查看仓库命令。已安装的默认资料库可在 Windows 使用以下命令。

```powershell
$cli = Join-Path $env:LOCALAPPDATA 'AIChatSync\bin\ai-chat-sync.exe'
& $cli ui
& $cli repo show
```

1. 在**第一台设备**确认项目范围、初始化本机资料库，选择“新建私有仓库”，再选 Gitee、GitHub 或 GitLab.com，填写名称。默认名称为 `ai-chat-history`。点击“核对创建账号”并检查当前账号与预计地址，再按“确认创建私有仓库”。需要读取账号和创建私有仓库的权限。程序只读取本机已有 Git 凭据或对应平台的环境变量，桌面窗口不接收令牌。
2. 如需手动建仓，请在平台上创建空的私有仓库。在桌面客户端选择“连接已有仓库”，粘贴仓库网页地址、HTTPS 或 SSH 克隆地址，点击“验证并连接仓库”。检测到另一台设备的加密资料库时，按提示从仓库恢复。网络超时后请先在平台检查创建结果，避免重复提交。
3. 验证通过后，窗口分别显示**仓库网页地址**和 **Git 克隆地址**。可以复制、直接打开，也可随时打开客户端或执行 `ai-chat-sync repo show` 离线查看。地址保存在本机 `config.json`，仅待启用时使用 `pending_remote` 字段。未启用前可移除本机待启用地址，远端仓库保持不变。
4. 核对授权项目范围，勾选允许发送加密会话。选中“启用后立即扫描并同步一次”时，点击“验证并启用同步”并通过仓库检查后，会立即同步已授权范围内的会话。取消立即同步选项后，手动 `sync` 或后续定时同步仍可上传。已启用的地址不会被向导覆盖。
5. **恢复密码可选**。归档、搜索和同步均可直接使用。如果打开了密码设置，留空后点击“暂不设置，继续使用”即可。跳过会清空输入，不会创建或更改仓库中的密钥备份。换机前可在原设备补设密码，也可导出离线密钥。

桌面客户端不启动本机 HTTP 服务。系统托盘可用时，关闭窗口会隐藏到托盘并继续定时同步，托盘菜单可选“打开窗口”“立即同步”“退出”。使用 `ui --minimized` 可启动后直接隐藏到托盘。托盘不可用时请保留窗口，或运行 `watch` 定时同步。Linux musl 服务器版请先运行 `ai-chat-sync init --project photos`，将 `photos` 换为获授权的项目名。已有资料库跳过初始化。下列命令在桌面版和服务器版均可执行。自定义资料库需在命令中加上 `--root <archive-path>`。

```text
ai-chat-sync repo account --provider gitee
ai-chat-sync repo create --provider gitee --account your-name --name ai-chat-history --confirm
ai-chat-sync repo show
ai-chat-sync repo enable https://gitee.com/your-name/ai-chat-history.git --confirm
```

将 `your-name` 替换为查询到的真实账号。`repo enable` 可选加 `--sync` 立即同步。已有空仓库可用 `ai-chat-sync repo connect <remote-url>` 代替前两条建仓命令。启用前可用 `ai-chat-sync repo discard <remote-url>` 移除待启用地址。已有历史的仓库请使用下方换机恢复步骤。通过 `init --remote` 或安装参数直接指定远端仍沿用原有行为，配置后下次同步即会使用它，不经过待启用步骤。

## 选择版本

| 系统 | 包名中的平台标记 | 选择方式 |
|---|---|---|
| Windows | `windows-x64`、`windows-x86`、`windows-arm64` | 常见 Intel/AMD 电脑选 x64。32 位系统选 x86。Arm 电脑选 arm64 |
| macOS | `macos-universal`、`macos-x64`、`macos-arm64` | 优先通用包。单架构版本分别适合 Intel 和 Apple 芯片 |
| Linux GNU 桌面版 | `linux-x64-gnu`、`linux-arm64-gnu` | 需要图形环境和桌面运行库，支持原生窗口 |
| Linux 命令行版、WSL、容器、NAS | `linux-x64-musl`、`linux-arm64-musl`、`linux-x86-musl`、`linux-armv7-musl` | 运行 `uname -m`。x86_64 对应 x64，aarch64 对应 arm64，i686 对应 x86，armv7l 需硬浮点 ABI |
| 其他 Unix | 源码 | 需要目标系统支持 Rust、C 编译器和依赖库。BSD 可尝试原生构建，未列为已验证平台 |

以实际生成的文件为准。macOS 编译目标为 Intel 10.12 和 Apple 芯片 11.0 起，最低系统版本字段不代表已逐版实测。安装包没有 Apple Developer ID 签名、公证或 Windows 商业签名。请核对来源和校验和，受管设备遵循组织的软件安装要求。可在目标机器从源码构建。Linux 的 musl 包为静态链接，不要求目标系统安装 musl。容器应把资料目录放在持久化存储，使用固定的非特权用户。

手机端可把可导出的会话放到桌面端收件箱。没有 Android APK 或 iOS 客户端，也不会绕过移动系统沙箱读取其他应用的数据。

## Windows 安装

解压 ZIP，在目录内用 Windows PowerShell 5.1 或 PowerShell 7 执行。直接运行 `.\ai-chat-sync.exe doctor` 即可诊断。只装程序用 `.\setup.ps1 -InstallOnly`。以下是首次初始化的不同选择，每个资料库只需初始化一次。

- 只在本地索引已授权的全部项目并接入 Codex

```powershell
.\setup.ps1 -AllProjects -Client Codex
```

- 先建配置，核对项目名、别名和排除项后再开始

```powershell
.\setup.ps1 -AllProjects -PreviewOnly
```

- 有专用 Gitee 私有仓库时，可在第一台电脑初始化并同时接入 Codex 和 Claude Code

```powershell
.\setup.ps1 -AllProjects -Client Both -Remote 'https://gitee.com/your-name/ai-chats.git'
```

仅采集部分来源用 `-Source codex,claude`。只处理导出文件用 `-Source inbox`。项目白名单用 `-Project photos,album` 代替 `-AllProjects`。选择用户级客户端时支持 `Codex`、`Claude`、`Both`、`Manual`，默认 Manual。未指定客户端时，安装后将打印可复制的 JSON。若需要关闭客户端后仍自动同步，可额外选择 `-AutoStart`，下次登录生效。

## macOS 和 Linux 安装

将对应 tar.gz 解压到新的空目录。以下使用 Mac 通用包名，Linux 换成对应文件名。普通用户即可安装。

```sh
mkdir ai-chat-sync-0.6.0
tar -xzf ai-chat-sync-0.6.0-macos-universal.tar.gz -C ai-chat-sync-0.6.0
cd ai-chat-sync-0.6.0
./ai-chat-sync doctor
sh ./setup.sh --all-projects --client codex
```

只装程序可改用 `sh ./setup.sh --install-only`。不注册客户端时省略 `--client codex`。可用 `--preview-only` 仅初始化，或用 `--project 'photos' --project 'pictures'` 指定项目。已初始化的设备在新版解压目录内执行 `sh ./setup.sh` 即可升级。两个系统的安装脚本都只执行本机扫描。启动 MCP、启用后台同步或主动执行 `sync` 后，已配置的远端才会参与。

默认程序为 `~/.local/bin/ai-chat-sync`，资料在 `~/.ai-chat-sync`。安装脚本不修改终端配置。可直接通过完整路径调用，也可在当前终端运行 `export PATH="$HOME/.local/bin:$PATH"`。资料目录须支持 Unix 私有权限。Windows 挂载盘或共享文件系统不支持这些权限时，请把 WSL 资料库放到 Linux 主目录。**Unix 的 vault.key 为原始密钥**，资料目录权限为 0700，密钥为 0600，请配合磁盘加密使用。

## 命令行

下列示例适用于已加入 PATH 的各平台。Windows 也可在解压目录将命令名换成 `.\ai-chat-sync.exe`。

```text
ai-chat-sync --help
ai-chat-sync doctor
ai-chat-sync init --all-projects
ai-chat-sync sync --local-only
ai-chat-sync pull
ai-chat-sync sync
ai-chat-sync status
ai-chat-sync projects
ai-chat-sync search "缓存" --project "photos" --offset 0 --limit 5
ai-chat-sync read "搜索结果的完整ID" --offset 0 --char-offset 0 --limit 20
ai-chat-sync handoff "photos" --query "缓存" --limit 3
ai-chat-sync --compact status
ai-chat-sync mcp-config
```

已有资料库跳过 `init`。使用 `--root 完整路径` 选择独立资料库，区分公司项目与个人项目。诊断命令不会读取正文或联系平台，`git_in_path` 仅表示在 PATH 中找到 Git。`--compact` 提供单行 JSON。读取长会话时，将返回的 `next.offset` 和 `next.char_offset` 一并传给下一次 read。

## 日常使用

Windows 默认路径

- 程序位于 `%LOCALAPPDATA%\AIChatSync\bin\ai-chat-sync.exe`
- 本机归档位于 `%USERPROFILE%\.ai-chat-sync`
- 可编辑的配置在归档目录下的 `config.json`
- 导出文件收件箱为归档目录下的 `inbox`

```powershell
$cli = Join-Path $env:LOCALAPPDATA 'AIChatSync\bin\ai-chat-sync.exe'
& $cli status
& $cli sync --local-only
& $cli projects
& $cli search '缓存' --project '项目名'
& $cli mcp-config
```

重启已注册的客户端后，可以直接问 AI “在 ai-chat-sync 里查这个项目之前关于缓存的讨论，区分已确认的决定和待办，先核实本机 Git 分支与未提交改动。” MCP 只提供以下工具。

| 工具 | 用途 |
|---|---|
| sync_status | 使用 `--project` 时仅返回该项目的会话数和待发数量。未限定项目时还显示全库扫描结果、同步时间、错误和远端状态。 |
| list_projects | 可见项目和会话数 |
| search_sessions | 中文或英文子串搜索，支持按项目和来源过滤 |
| read_session | 读取单个会话，可用 next 的 offset 和 char_offset 继续 |
| prepare_handoff | 汇总当前项目的相关原文摘录和来源 |

MCP 随客户端启动，默认每 300 秒检查更新。增量扫描和 Git 操作由短生命周期的子进程运行，结束后释放解压和解析缓冲区。短时间内多个客户端启动时会检查最近扫描时间并使用同一把本机锁。单独运行 `watch` 可前台常驻，`startup enable` 设置登录自启，`startup disable` 移除自启。移除自启后需手工关闭已运行的 watch。选择 `mcp-config --no-watch` 可生成不启动定时任务的配置。选择 `mcp-config --project photos` 可限制单个客户端的对话读取范围。

macOS 自启使用当前用户的 LaunchAgent。Linux 优先使用用户级 systemd，在无 systemd 的 XDG 桌面使用登录项。无桌面、无用户级 systemd 的服务器请前台运行 `ai-chat-sync watch`，或由已有的进程管理器启动。无需为只读检索开放 TCP 端口。

## 使用恢复密码换电脑

**首台设备**完成一次同步后，在桌面客户端点击“设置恢复密码”，输入并确认独立密码，再点“加密并保存到仓库”。出现“仓库中已有加密密钥备份”后，点击“检查恢复备份”可以再次访问仓库核对。密码须至少 15 个字符，最多 256 个 UTF-8 字节，不能用相同字符重复或在开头、结尾留空格。建议用密码管理器生成并保存长随机密码。请勿使用 Gitee 的登录密码或令牌。

**新电脑**需要 Git 及能访问仓库的本机凭据。浏览器中登录了 Gitee 并不保证 Git 能使用该账号。可使用 Git 凭据管理器中的 HTTPS API 凭据，或在启动进程的环境中配置 GITEE_TOKEN、GITHUB_TOKEN 或 GITLAB_TOKEN。桌面客户端不接收 Git 令牌。

1. 解压桌面版安装包，运行 `ai-chat-sync ui`。首次恢复之前无需生成新密钥。无图形界面的 Linux musl 版请使用下方离线密钥方式。
2. 点击“换了电脑？从仓库恢复”或“从仓库恢复”。Gitee 用户可用“用 Gitee 账号填入默认地址”，核实仓库地址。其他平台或自定义名称直接粘贴 Git 地址。输入恢复密码。
3. 默认“仅恢复到本机”只下载，不上传。完成后仓库处于待启用状态，可以立即查阅历史。要上传本机数据，核对授权范围后启用同步。
4. 勾选“合并本机会话并启用双向同步”则会恢复历史、扫描已授权项目并立即进行一次双向同步。原有本机库的范围与来源沿用，空白设备默认全部授权项目。已有不同密钥的本地历史时必须选择合并，未发布且仍获授权的旧归档会在本机重新加密，原目录保存在同级的 `.before-restore-*` 备份目录中。请妥善保管，确认恢复前不要删除。已经绑定远端或已配置好同步的设备请直接使用现有资料库。
5. 保持桌面客户端运行即可定时同步。也可以通过 MCP 或 `watch` 同步。已恢复的电脑可在安装包目录执行 `.\setup.ps1 -Client Codex -AutoStart` 或 `sh ./setup.sh --client codex --autostart`，然后重启客户端。安装完成后有登录项的用户下次登录会启动后台同步。

### 密码与密钥的保护

恢复密码只在原生客户端内输入和处理。不通过命令行参数、URL 或 Git 提交密码。程序用 Argon2id v1.3 和随机盐在本机派生包装密钥，再用 AES-256-GCM 加密原资料库的 32 字节主密钥，并验证与仓库标记的绑定。Argon2id 参数按 [RFC 9106 第 7.4 节](https://www.rfc-editor.org/rfc/rfc9106.html#section-7.4) 的第二组配置选取，64 MiB、3 次迭代、4 条通道。只在设置密码和恢复时执行，日常同步复用本机密钥。

专用分支 `ai-chat-recovery-v1` 仅保存一个 `recovery.bin`，与会话默认分支分开。旧版仍能同步默认分支。请勿合并或删除恢复分支，迁移仓库时也要迁移此分支。设置密码不会重新上传全部历史。当前版本只支持首次设置，拒绝覆盖已有密码备份，不提供在线密码重置。仓库副本可能被离线试猜，必须使用高强度、独立密码。如果忘记恢复密码，只要仍有可用的已解锁设备，仍可在该设备导出离线密钥。如果所有设备、密钥备份和恢复密码同时丢失，无法恢复。

## 可选方式：离线恢复密钥文件

准备好首台电脑、已登录同一个 Git 平台的另一台电脑、受保护的离线介质。运行 `ai-chat-sync repo show`，复制首台电脑的 Git 克隆地址。仓库登录负责访问，离线恢复密钥负责解密，两者缺一不可。请保留至少一份可靠的离线备份。

### 首台电脑

先运行 `sync`，确认 `status` 中 `pending` 为 0、`error` 为空且 `last_remote` 已更新，再导出密钥。示例中的 E 盘指已连接的离线介质。目标目录必须存在，目标文件不能已存在。请勿把密钥写入聊天、仓库、云盘或收件箱。

```powershell
$cli = Join-Path $env:LOCALAPPDATA 'AIChatSync\bin\ai-chat-sync.exe'
& $cli sync
& $cli status
& $cli export-key 'E:\ai-chat-history.key'
```

macOS 或 Linux 可执行 `"$HOME/.local/bin/ai-chat-sync" export-key '/Volumes/Offline/ai-chat-history.key'`，请按实际挂载位置修改。

### 新电脑初次恢复

解压对应系统的安装包。将命令中的地址换成已复制的克隆地址，密钥路径换成本机离线介质上的文件。第一次操作先用预览模式，只初始化新资料库。请逐条执行，出现报错时先停止。

```powershell
.\setup.ps1 -AllProjects -PreviewOnly -Remote 'https://gitee.com/your-name/ai-chat-history.git' -KeyFile 'E:\ai-chat-history.key'
$cli = Join-Path $env:LOCALAPPDATA 'AIChatSync\bin\ai-chat-sync.exe'
& $cli pull
& $cli projects
& $cli status
```

```sh
sh ./setup.sh --all-projects --preview-only --remote 'https://gitee.com/your-name/ai-chat-history.git' --key-file '/Volumes/Offline/ai-chat-history.key'
cli="$HOME/.local/bin/ai-chat-sync"
"$cli" pull
"$cli" projects
"$cli" status
```

`pull` 本次只下载和验证远端记录，重建本机加密索引，保留本机已有的待发记录。它不会扫描本机来源或推送数据。首次完成后再执行一次，远端没有新变化时应看到 `received=0` 和 `sent=0`。如果仓库为空，请在首台电脑先执行 `sync`。如果密钥不符，先检查是否取错了密钥或仓库，不能靠重新生成密钥恢复。

### 合并本机历史与自动同步

1. 只想查看或检索已恢复内容时，使用 `projects`、`search`、`handoff` 或 `mcp-config --no-watch`。请勿启动自动同步。单次 `pull` 不会关闭已经运行的定时任务。
2. 确认新电脑上允许同步的项目和来源，必要时先修改配置。执行 `sync --local-only` 合并本机来源，检查 `projects` 和 `status`。随后 `sync` 会先拉取远端变化，再发送本机授权范围内的变更。首台电脑再运行 `sync` 或等待下一轮自动同步。Windows 可在安装包目录运行 `.\setup.ps1 -Client Codex`，Unix 使用 `sh ./setup.sh --client codex`。注册后重启客户端。
3. 每台设备都有独立 ID。在同一项目下，新会话合并显示。相同会话 ID 且内容完全相同的跨设备副本只显示一次。同一 ID 在两端出现不同内容时保留两个版本，供单独阅读和交接。程序不会把分歧消息拼成一段，也不会改写原 AI 客户端的聊天记录或同步源码。
4. 如果这台电脑之前已用同一密钥配置过该仓库，跳过初始化，直接 `pull` 或 `sync`。若已独立初始化过另一把密钥，保留原目录，改用新目录恢复。Windows 安装时追加 `-DataRoot "$HOME\.ai-chat-sync-restored"`，Unix 追加 `--root "$HOME/.ai-chat-sync-restored"`，之后各命令在子命令前加 `--root` 和新目录路径。重新扫描仍存在的本地来源，将仍保留的导出文件重新放入新收件箱。仅存在于旧资料库中的记录不会自动跨密钥合并。

## 手动配置 Git 与离线密钥

1. 创建一个专用的空私有仓库。支持 `https://gitee.com/owner/repo.git`、`git@github.com:owner/repo.git`、`https://gitlab.com/group/subgroup/repo.git` 等 HTTPS 和 SSH 地址。允许初始化 README.md、.gitignore、LICENSE。不可与业务代码混用。
2. 根据实际平台设置 `GITEE_TOKEN`、`GITHUB_TOKEN` 或 `GITLAB_TOKEN`，也可使用 Git 凭据管理器中的对应 HTTPS 凭据。要求能读取平台仓库元数据，且 Git 能向默认分支推送。按需指定 `GITEE_USERNAME`、`GITHUB_USERNAME` 或 `GITLAB_USERNAME`。SSH 仍需平台 API 凭据以验证私有状态，并需要本机已经信任该主机的 SSH 指纹。不要把令牌写进仓库 URL、聊天、配置文件或启动脚本。仅在终端设置的变量通常不被桌面客户端继承。
3. 用下面的命令将原始主密钥备份到**受保护的离线介质**。目标目录须存在。不要把恢复密钥放入任何 Git 仓库、云盘或收件箱。Windows 使用 DPAPI 保护当前用户的本地密钥。换设备可通过上文的恢复密码解锁，也可使用导出的离线密钥。
4. 已在本机安装时，先检查 `projects`、`aliases`、`exclude` 和 `sources`，确认允许上传后在桌面客户端或用 `repo enable` 启用同步。执行 `sync` 或等待下次同步。配置远端后会发送已有的允许范围内的待发记录。查询 `status` 的 last_remote 检查远端是否成功。
5. 若选择使用离线文件，其他电脑安装时用同一仓库和该离线密钥。不要跨机器复制 config.json、vault.key、数据库或整个缓存目录。每台设备需要自己的设备 ID。

```powershell
# 首台设备，E 盘仅为示例
& $cli export-key 'E:\offline\ai-chats.key'
# 其他电脑
.\setup.ps1 -AllProjects -Client Codex -Remote 'https://gitee.com/your-name/ai-chats.git' -KeyFile 'E:\offline\ai-chats.key'
```

如第二台设备是 macOS 或 Linux，在对应解压目录执行。路径替换为实际离线介质路径，仓库与首台设备保持一致。

```sh
sh ./setup.sh --all-projects --client codex --remote 'https://gitee.com/your-name/ai-chats.git' --key-file '/Volumes/Offline/ai-chats.key'
"$HOME/.local/bin/ai-chat-sync" sync
"$HOME/.local/bin/ai-chat-sync" projects
```

没有密钥或已设置的恢复密码时无法仅凭仓库恢复。需要更换已绑定的远端时，建议先迁移完整加密仓库，再用新的数据目录和同一恢复密钥连接。程序不会向未验证私有状态的仓库推送。Git 历史会保留旧密文，删除原始会话不会撤回副本。离线时 pending 仅代表尚未发送的本机记录。

## 数据来源和边界

- 自动识别本机默认目录中 Codex JSONL、分段及压缩归档，Claude Code 顶层 JSONL、Gemini CLI JSON/JSONL、Cursor agent-transcripts 及兼容的 IDE 和 CLI SQLite、OpenCode SQLite。仅导入能识别的用户与助手正文。工具输出、子代理、隐藏消息和附件不属于归档目标。未识别的客户端版本、加密格式、非默认用户目录可能需要手动导出。
- ChatGPT、Claude.ai、DeepSeek 的受支持导出 ZIP/JSON，Gemini Takeout 的 MyActivity.json 或 HTML，以及豆包等软件手工保存的 UTF-8 TXT/Markdown/通用 JSON，可放入 `inbox/<source>/<project>/`。例如 `inbox/doubao/photos/photo-selection.txt`。程序不会自行登录手机或网页，也不采集 Cookie。程序不删除原导出文件，请妥善保管这些明文。
- 项目默认使用工作目录的末级名称。相同名称可能合并，部分客户端提供的名称为编码后的路径或 ID。可通过 `aliases` 按最长路径前缀映射到统一项目名。例子为 `{"D:/code/album":"photos","/Users/me/album":"photos"}`。修改配置时保留主配置的其他字段。默认全项目 `["*"]` 包含“未归类”，可将其放入 exclude。不同权限的公司和个人资料建议使用独立数据目录、密钥和仓库。项目名筛选不能替代访问控制。
- 本机使用 SQLite、zstd 和 AES-256-GCM。加密的候选过滤器用于跳过不可能命中的会话，再核对正文。正文和标题不以明文建立索引。远端仅写密钥验证标记和加密数据块。文件数量、更新时间、大小等元数据仍可能可见。常见凭据格式会被遮盖，无法保证识别所有机密。读取 MCP 返回的原文将使其进入调用客户端的上下文。只接入获准处理相关数据的客户端。
- 支持历史检索和交接，不迁移运行中的代理、代码或未提交改动。没有外部摘要服务。单会话 JSON 上限 128 MiB，密文上限 64 MiB。大型导出请拆分，异常记录数见 status。

## 开发和升级

开发使用 Rust 1.96+、Git、C 编译器和目标平台开发工具。Windows 使用 MSVC Build Tools 与 Windows SDK，macOS 使用 Xcode Command Line Tools，Linux 需 C 工具链及开发头文件。运行 `cargo test --locked --all-targets` 测试，`cargo build --locked --release` 构建。可执行文件位于 target/release。原生构建后可执行 `sh tests/unix-install.sh target/release/ai-chat-sync` 或 `.\tests\windows-install.ps1 -Binary .\target\release\ai-chat-sync.exe` 测试安装流程。

源码包中的 `.github/workflows/platforms.yml` 是可选的手动构建工作流。执行时必须以本项目为仓库根目录。它只构建源码和测试合成数据，不需要提供资料库、密钥或远端令牌。本地打包与第三方许可收集均已改为纯 Rust 工具（`tools/Cargo.toml`），无需 Python。示例为 `cargo run --release --locked --manifest-path tools/Cargo.toml --bin package -- --target x86_64-pc-windows-msvc --binary target/release/ai-chat-sync.exe --out dist`。从 Windows 交叉编译 Unix 时可选用 `tools/cross.ps1`，先运行 `rustup target add 目标三元组` 和 `cargo fetch --locked --target 目标三元组`，再用独立 PowerShell 7 进程执行 `pwsh -File tools/cross.ps1 -Target 目标三元组 -Zig 完整的zig.exe路径`。测试工具链为 Zig 0.15.2。

Linux GNU 桌面版在 Ubuntu 上需安装 `pkg-config libgtk-3-dev libayatana-appindicator3-dev libxdo-dev libxcb-shape0-dev libxcb-xfixes0-dev libxkbcommon-dev`。无界面的 Linux `musl` 静态版请在测试、构建时追加 `--no-default-features`。`tools/cross.ps1` 对所有 Linux musl 目标自动使用该选项。静态包中的 `CLI-ONLY.txt` 标明该版本提供命令行和 MCP。

升级依赖后运行 `cargo fetch --locked` 及 `cargo fetch --locked --manifest-path tools/Cargo.toml`。使用 `cargo run --locked --offline --manifest-path tools/Cargo.toml --bin notices` 生成第三方清单，追加 `-- --check` 只校验。打包前会逐项核对主项目锁文件中的依赖名和版本。未附带独立许可文本的依赖，清单列出其 `Cargo.toml` 许可声明和上游来源。运行 `cargo test --locked --manifest-path tools/Cargo.toml` 验证工具。在对应架构的 Linux 系统上运行 `sh tools/test-musl-package.sh dist/ai-chat-sync-*-musl.tar.gz` 检查单个静态包。

升级前停止旧版定时进程，关闭占用旧程序的客户端并备份。已有 Rust 资料库可不带初始化选项运行 `.\setup.ps1`。Rust 沿用 v1 数据格式和密钥。不要同时运行新旧版同步程序。
