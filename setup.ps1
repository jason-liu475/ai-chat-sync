#requires -Version 5.1
<#
.SYNOPSIS
为当前用户安装 AI Chat Sync，保留已有 MCP 设置，不修改 PATH。
Install AI Chat Sync for the current user and preserve existing MCP settings and PATH.
.PARAMETER Lang
安装语言，可选 auto、zh、en。Language for this installation (auto, zh, en).
.PARAMETER Help
查看安装用法。Display installation help.
.EXAMPLE
.\setup.ps1 -InstallOnly
.EXAMPLE
.\setup.ps1 -AllProjects -Client Codex
.EXAMPLE
.\setup.ps1 -AllProjects -ConfigureGit
.EXAMPLE
.\setup.ps1 -Project 'album','photo backup' -Source inbox -PreviewOnly
.EXAMPLE
.\setup.ps1
#>
[CmdletBinding(DefaultParameterSetName='Existing')]
param(
    [Parameter(Mandatory=$true,ParameterSetName='Binary')][switch]$InstallOnly,
    [Parameter(Mandatory=$true,ParameterSetName='All')][switch]$AllProjects,
    [Parameter(Mandatory=$true,ParameterSetName='Selected')][ValidateNotNullOrEmpty()][string[]]$Project,
    [string]$Remote,
    [string]$KeyFile,
    [ValidateSet('codex','claude','cursor','gemini','opencode','inbox')][string[]]$Source,
    [ValidateRange(30,86400)][int]$Interval=300,
    [ValidateSet('Codex','Claude','Both','Manual')][string]$Client='Manual',
    [switch]$AutoStart,
    [switch]$PreviewOnly,
    [switch]$ConfigureGit,
    [string]$DataRoot=(Join-Path $HOME '.ai-chat-sync'),
    [string]$InstallDir=(Join-Path $env:LOCALAPPDATA 'AIChatSync\bin'),
    [string]$Lang='auto',
    [switch]$Help
)
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$false

$useChinese=[Globalization.CultureInfo]::CurrentUICulture.TwoLetterISOLanguageName -eq 'zh'
function Get-ChatSyncText([string]$Zh,[string]$En) {
    if ($useChinese) { return $Zh }
    return $En
}

$Lang=$Lang.ToLowerInvariant()
switch ($Lang) {
    'zh'   { $useChinese=$true }
    'en'   { $useChinese=$false }
    'auto' { }
    default { throw (Get-ChatSyncText '-Lang 可选 auto、zh 或 en。' 'Use -Lang auto, zh or en.') }
}
if ($Help) {
    if ($useChinese) {
        Write-Output @"
用法
  .\setup.ps1 -InstallOnly
  .\setup.ps1 -AllProjects -Client Codex
  .\setup.ps1 -AllProjects -ConfigureGit
  .\setup.ps1 -Project 'album','photo backup' -Source inbox -PreviewOnly
  .\setup.ps1                        # 保留已有配置升级

  -Lang auto|zh|en    本次安装使用的语言，默认跟随系统
  -InstallDir DIR     安装目录，默认 %LOCALAPPDATA%\AIChatSync\bin
  -DataRoot DIR       资料库，默认 %USERPROFILE%\.ai-chat-sync
  -InstallOnly        仅安装命令行，不初始化或扫描
  -PreviewOnly        生成配置后退出，不扫描、不注册、不设自启
  -ConfigureGit       安装后打开会话仓库设置页面
  -Client NAME        Manual（默认）、Codex、Claude、Both
  -AutoStart          当前用户登录后自动同步

以下选项仅用于首次初始化
  -AllProjects        允许所有已授权项目，与 -Project 二选一
  -Project NAME       限定一个或多个项目
  -Source NAME        codex、claude、cursor、gemini、opencode 或 inbox，可指定多个
  -Remote URL         专用私有 Git 仓库，地址中不要包含令牌
  -KeyFile FILE       其他设备导出的恢复密钥
  -Interval SECONDS   自动同步间隔，默认 300 秒
"@
    } else {
        Write-Output @"
Usage
  .\setup.ps1 -InstallOnly
  .\setup.ps1 -AllProjects -Client Codex
  .\setup.ps1 -AllProjects -ConfigureGit
  .\setup.ps1 -Project 'album','photo backup' -Source inbox -PreviewOnly
  .\setup.ps1                        # Upgrade and keep existing settings

  -Lang auto|zh|en    Language for this installation. Defaults to the system language
  -InstallDir DIR     Executable directory, default %LOCALAPPDATA%\AIChatSync\bin
  -DataRoot DIR       Archive directory, default %USERPROFILE%\.ai-chat-sync
  -InstallOnly        Install the CLI without initialization or scanning
  -PreviewOnly        Generate configuration without scanning, registration or startup
  -ConfigureGit       Open the repository wizard after installation
  -Client NAME        Manual (default), Codex, Claude or Both
  -AutoStart          Start syncing when the current user signs in

First-time setup only
  -AllProjects        Allow all authorized projects. Mutually exclusive with -Project
  -Project NAME       Limit access to one or more projects
  -Source NAME        One or more of codex, claude, cursor, gemini, opencode or inbox
  -Remote URL         Dedicated private Git repository address without credentials
  -KeyFile FILE       Recovery key exported from another device
  -Interval SECONDS   Sync interval, default 300 seconds
"@
    }
    return
}
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { throw (Get-ChatSyncText '该安装包用于 Windows。' 'This installer is for Windows.') }

function Resolve-ChatSyncPath([string]$Path) {
    if ([string]::IsNullOrWhiteSpace($Path)) { throw (Get-ChatSyncText '目录不能为空。' 'Specify a nonempty directory.') }
    $provider=$null
    $drive=$null
    $full=$ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path,[ref]$provider,[ref]$drive)
    if ($provider.Name -ne 'FileSystem') { throw (Get-ChatSyncText '请选择文件系统目录。' 'Choose a directory on the file system.') }
    return $full
}

function Assert-ChatSyncDestination([string]$Path,[bool]$Directory) {
    if (Test-Path -LiteralPath $Path) {
        $item=Get-Item -Force -LiteralPath $Path
        if (($item.PSIsContainer -ne $Directory) -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item.LinkType) {
            throw (Get-ChatSyncText "目标路径类型错误或为链接，安装已停止。$Path" "Installation stopped. The destination is a link or has the wrong type. $Path")
        }
    }
}

function Register-ChatSyncClient([string]$Name) {
    # Windows PowerShell 5.1 can turn redirected native stderr into terminating errors.
    $found=& {
        $ErrorActionPreference='Continue'
        & $Name mcp get ai-chat-sync *> $null
        return ($LASTEXITCODE -eq 0)
    }
    if ($found) {
        Write-Host (Get-ChatSyncText "已保留 $Name 中的同名 MCP 设置，请与上方程序和资料路径核对。" "Kept the existing MCP entry in $Name. Check its executable and archive paths against those shown above.")
        return
    }
    if ($Name -eq 'codex') {
        & $Name mcp add ai-chat-sync -- $exe --root $DataRoot mcp
    } else {
        & $Name mcp add --scope user --transport stdio ai-chat-sync -- $exe --root $DataRoot mcp
    }
    if ($LASTEXITCODE) { throw (Get-ChatSyncText "$Name MCP 注册失败。" "Failed to register MCP in $Name.") }
}

$initializing=$AllProjects -or $Project -or $Remote -or $KeyFile -or $Source -or $PSBoundParameters.ContainsKey('Interval')
if ($InstallOnly -and ($initializing -or $PreviewOnly)) { throw (Get-ChatSyncText '仅安装命令行时不能初始化或预览。' '-InstallOnly cannot be combined with initialization or preview options.') }
if ($ConfigureGit -and ($InstallOnly -or $PreviewOnly)) { throw (Get-ChatSyncText '仅安装或预览模式不能打开会话仓库向导。' '-InstallOnly and -PreviewOnly cannot open the repository wizard.') }
if (($InstallOnly -or $PreviewOnly) -and ($AutoStart -or $Client -ne 'Manual')) {
    throw (Get-ChatSyncText '仅安装或预览模式不注册 MCP 或自启。' '-InstallOnly and -PreviewOnly cannot register MCP or enable automatic startup.')
}
if ($Project -contains '*') { throw (Get-ChatSyncText '允许所有项目请使用 -AllProjects。' 'Use -AllProjects to allow all projects.') }
$InstallDir=Resolve-ChatSyncPath $InstallDir
$DataRoot=Resolve-ChatSyncPath $DataRoot
$exe=Join-Path $InstallDir 'ai-chat-sync.exe'
Assert-ChatSyncDestination $InstallDir $true
Assert-ChatSyncDestination $exe $false
$existing=$false
if (-not $InstallOnly) {
    $config=Join-Path $DataRoot 'config.json'
    Assert-ChatSyncDestination $DataRoot $true
    Assert-ChatSyncDestination $config $false
    $existing=Test-Path -LiteralPath $config -PathType Leaf
    if ($existing -and $initializing) { throw (Get-ChatSyncText '已初始化过，不会覆盖配置。升级请不传初始化选项。' 'This archive is already initialized. Its settings were preserved. Omit initialization options when upgrading.') }
    if (-not $existing -and -not ($AllProjects -or $Project)) { throw (Get-ChatSyncText '首次使用请选择 -Project 项目名、-AllProjects 或 -InstallOnly。' 'On first use choose -Project NAME, -AllProjects or -InstallOnly.') }
}
if ($Remote -and $Remote -notmatch '^(https://(github|gitlab|gitee)\.com/|git@(github|gitlab|gitee)\.com:)[a-zA-Z0-9._/-]+$') {
    throw (Get-ChatSyncText '应填写无口令的 HTTPS 或 SSH 仓库地址。' 'Use an HTTPS or SSH repository address without embedded credentials.')
}
function Assert-ChatSyncDependency([string]$Name) {
    if (-not (Get-Command $Name -ErrorAction SilentlyContinue)) {
        throw (Get-ChatSyncText "请先安装 $Name。" "Install $Name first.")
    }
}
if ($Remote) { Assert-ChatSyncDependency 'git.exe' }
if ($KeyFile) { $KeyFile=(Resolve-Path -LiteralPath $KeyFile).Path }
if ($Client -in @('Codex','Both')) { Assert-ChatSyncDependency 'codex' }
if ($Client -in @('Claude','Both')) { Assert-ChatSyncDependency 'claude' }

$from=Join-Path $PSScriptRoot 'ai-chat-sync.exe'
if (Test-Path -LiteralPath $from -PathType Leaf) {
    $manifest=Join-Path $PSScriptRoot 'SHA256.txt'
    if (-not (Test-Path -LiteralPath $manifest -PathType Leaf)) { throw (Get-ChatSyncText '安装包缺少 SHA256.txt。' 'The installation package is missing SHA256.txt.') }
    $line=([string](Get-Content -LiteralPath $manifest -Encoding UTF8 -Raw)).Trim()
    if ($line -notmatch '^([0-9a-f]{64})(?:[ \t]+\*?ai-chat-sync\.exe)?$') { throw (Get-ChatSyncText 'SHA256.txt 格式错误。' 'Invalid SHA256.txt format.') }
    $checksum=$Matches[1]
    if ((Get-FileHash -LiteralPath $from -Algorithm SHA256).Hash -ne $checksum) { throw (Get-ChatSyncText '可执行文件 SHA-256 校验不通过。' 'SHA-256 verification failed for the executable.') }
} else {
    $from=Join-Path $PSScriptRoot 'target\release\ai-chat-sync.exe'
    if (-not (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'Cargo.toml') -PathType Leaf) -or
        -not (Test-Path -LiteralPath $from -PathType Leaf)) { throw (Get-ChatSyncText '请解压完整安装包，或先执行 cargo build --locked --release。' 'Extract the entire package or run cargo build --locked --release first.') }
    $checksum=(Get-FileHash -LiteralPath $from -Algorithm SHA256).Hash
}

[IO.Directory]::CreateDirectory($InstallDir) | Out-Null
$installed=Test-Path -LiteralPath $exe -PathType Leaf
if (-not $installed -or ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $checksum)) {
    if ($installed -and -not $existing) { throw (Get-ChatSyncText '已存在同名程序，请选用独立安装目录。' 'An executable with the same name already exists. Choose a separate installation directory.') }
    $staged=Join-Path $InstallDir ('.ai-chat-sync-'+[Guid]::NewGuid().ToString('N')+'.exe')
    [IO.File]::Copy($from,$staged,$false)
    try {
        if ((Get-FileHash -LiteralPath $staged -Algorithm SHA256).Hash -ne $checksum) { throw (Get-ChatSyncText '复制后 SHA-256 校验失败。' 'SHA-256 verification failed after copying.') }
        try {
            $version=& $staged --version
            if ($LASTEXITCODE -or $version -notmatch '^ai-chat-sync [0-9]+\.') { throw (Get-ChatSyncText '无效程序。' 'Invalid executable.') }
        } catch {
            throw (Get-ChatSyncText '无法启动安装包中的程序，请检查 Windows 版本、CPU 架构和执行权限。' 'Cannot start the packaged executable. Check your Windows version, CPU architecture and permissions.')
        }
        # After --version exits Windows may briefly keep the image open.
        # Retry sharing, locking and mapped-image errors for at most 10 seconds.
        # Never terminate a running MCP server or retry unrelated errors.
        for ($attempt=0; ; $attempt++) {
            try {
                if ($installed) {
                    [IO.File]::Replace($staged,$exe,[System.Management.Automation.Language.NullString]::Value)
                } else {
                    [IO.File]::Move($staged,$exe)
                }
                break
            } catch {
                $code=$_.Exception.GetBaseException().HResult -band 0xffff
                if ($code -notin @(32,33,1224) -or -not [IO.File]::Exists($staged)) { throw }
                if ($attempt -ge 40) { throw (Get-ChatSyncText '程序仍被占用，请关闭使用本程序的客户端或 watch 后再升级。' 'The executable is still in use. Close the clients or watch process before upgrading.') }
                Start-Sleep -Milliseconds 250
            }
        }
    } finally {
        if (Test-Path -LiteralPath $staged) { Remove-Item -LiteralPath $staged -Force }
    }
}
if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $checksum) { throw (Get-ChatSyncText '安装校验失败。' 'Installation verification failed.') }
Write-Host (Get-ChatSyncText "已安装 $exe" "Installed $exe")
$cli="& '$($exe.Replace("'","''"))' --root '$($DataRoot.Replace("'","''"))'"
if ($PSBoundParameters.ContainsKey('Lang')) { $cli+=" --lang $Lang" }
Write-Host (Get-ChatSyncText "打开会话仓库页面，新建或连接私有仓库" "Open the setup page to create or connect a private repository")
Write-Host "  $cli ui"
Write-Host (Get-ChatSyncText '查看会话仓库地址' 'Show the repository address')
Write-Host "  $cli repo show"
if ($InstallOnly) { return }

$base=@('--root',$DataRoot)
if ($PSBoundParameters.ContainsKey('Lang')) { $base+=@('--lang',$Lang) }
if (-not $existing) {
    $opts=@('init','--interval',"$Interval")
    if ($AllProjects) { $opts+='--all-projects' }
    foreach ($p in $Project) { $opts+="--project=$p" }
    foreach ($s in $Source) { $opts+="--source=$($s.ToLowerInvariant())" }
    if ($Remote) { $opts+=@('--remote',$Remote) }
    if ($KeyFile) { $opts+=@('--key-file',$KeyFile) }
    & $exe @base @opts
    if ($LASTEXITCODE) { throw (Get-ChatSyncText '初始化失败。' 'Initialization failed.') }
}
& $exe @base mcp-config
if ($LASTEXITCODE) { throw (Get-ChatSyncText '生成 MCP 配置失败。' 'Cannot generate the MCP configuration.') }
if ($PreviewOnly) { Write-Host (Get-ChatSyncText '预览完成，未执行扫描或上传。' 'Preview complete. No chats were scanned or uploaded.'); return }
& $exe @base sync --local-only
if ($LASTEXITCODE) { throw (Get-ChatSyncText '本机扫描未完成。请检查提示，不要重复初始化。' 'The local scan did not finish. Check the error before retrying. Do not initialize again.') }
if ($AutoStart) {
    & $exe @base startup enable
    if ($LASTEXITCODE) { throw (Get-ChatSyncText '设置自启失败。' 'Could not enable automatic startup.') }
}
if ($Client -in @('Codex','Both')) { Register-ChatSyncClient 'codex' }
if ($Client -in @('Claude','Both')) { Register-ChatSyncClient 'claude' }
Write-Host (Get-ChatSyncText '安装期间只执行本地扫描。若已配置仓库，运行 sync、启动 MCP 或登录自启后会连接远端。' 'Installation scans local files only. If a repository is configured, sync, MCP or automatic startup will connect to it.')
if ($ConfigureGit) {
    & $exe @base ui
    if ($LASTEXITCODE) { throw (Get-ChatSyncText '安装已完成，未能打开会话仓库向导。可用上方命令重试。' 'Installed, but the repository wizard could not open. Retry with the ui command above.') }
}
