#requires -Version 5.1
<#
.SYNOPSIS
为当前用户安装 AI Chat Sync，保留已有 MCP 设置，不修改 PATH。
.EXAMPLE
.\setup.ps1 -InstallOnly
.EXAMPLE
.\setup.ps1 -AllProjects -Client Codex
.EXAMPLE
.\setup.ps1 -AllProjects -ConfigureGit
.EXAMPLE
.\setup.ps1 -Project '相册','照片 备份' -Source inbox -PreviewOnly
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
    [string]$InstallDir=(Join-Path $env:LOCALAPPDATA 'AIChatSync\bin')
)
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$false
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { throw '该安装包用于 Windows。' }

function Resolve-ChatSyncPath([string]$Path) {
    if ([string]::IsNullOrWhiteSpace($Path)) { throw '目录不能为空。' }
    $provider=$null
    $drive=$null
    $full=$ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($Path,[ref]$provider,[ref]$drive)
    if ($provider.Name -ne 'FileSystem') { throw '请选择文件系统目录。' }
    return $full
}

function Assert-ChatSyncDestination([string]$Path,[bool]$Directory) {
    if (Test-Path -LiteralPath $Path) {
        $item=Get-Item -Force -LiteralPath $Path
        if (($item.PSIsContainer -ne $Directory) -or ($item.Attributes -band [IO.FileAttributes]::ReparsePoint) -or $item.LinkType) {
            throw "目标路径类型错误或为链接，安装已停止。$Path"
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
        Write-Host "已保留 $Name 中的同名 MCP 设置，请与上方程序和资料路径核对。"
        return
    }
    if ($Name -eq 'codex') {
        & $Name mcp add ai-chat-sync -- $exe --root $DataRoot mcp
    } else {
        & $Name mcp add --scope user --transport stdio ai-chat-sync -- $exe --root $DataRoot mcp
    }
    if ($LASTEXITCODE) { throw "$Name MCP 注册失败。" }
}

$initializing=$AllProjects -or $Project -or $Remote -or $KeyFile -or $Source -or $PSBoundParameters.ContainsKey('Interval')
if ($InstallOnly -and ($initializing -or $PreviewOnly)) { throw '仅安装命令行时不能初始化或预览。' }
if ($ConfigureGit -and ($InstallOnly -or $PreviewOnly)) { throw '仅安装或预览模式不能打开会话仓库向导。' }
if (($InstallOnly -or $PreviewOnly) -and ($AutoStart -or $Client -ne 'Manual')) {
    throw '仅安装或预览模式不注册 MCP 或自启。'
}
if ($Project -contains '*') { throw '允许所有项目请使用 -AllProjects。' }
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
    if ($existing -and $initializing) { throw '已初始化过，不会覆盖配置。升级请不传初始化选项。' }
    if (-not $existing -and -not ($AllProjects -or $Project)) { throw '首次使用请选择 -Project 项目名、-AllProjects 或 -InstallOnly。' }
}
if ($Remote -and $Remote -notmatch '^(https://(github|gitlab|gitee)\.com/|git@(github|gitlab|gitee)\.com:)[a-zA-Z0-9._/-]+$') {
    throw '应填写无口令的 HTTPS 或 SSH 仓库地址。'
}
if ($Remote) { Get-Command git.exe -ErrorAction Stop | Out-Null }
if ($KeyFile) { $KeyFile=(Resolve-Path -LiteralPath $KeyFile).Path }
if ($Client -in @('Codex','Both')) { Get-Command codex -ErrorAction Stop | Out-Null }
if ($Client -in @('Claude','Both')) { Get-Command claude -ErrorAction Stop | Out-Null }

$from=Join-Path $PSScriptRoot 'ai-chat-sync.exe'
if (Test-Path -LiteralPath $from -PathType Leaf) {
    $manifest=Join-Path $PSScriptRoot 'SHA256.txt'
    if (-not (Test-Path -LiteralPath $manifest -PathType Leaf)) { throw '安装包缺少 SHA256.txt。' }
    $line=([string](Get-Content -LiteralPath $manifest -Encoding UTF8 -Raw)).Trim()
    if ($line -notmatch '^([0-9a-f]{64})(?:[ \t]+\*?ai-chat-sync\.exe)?$') { throw 'SHA256.txt 格式错误。' }
    $checksum=$Matches[1]
    if ((Get-FileHash -LiteralPath $from -Algorithm SHA256).Hash -ne $checksum) { throw '可执行文件 SHA-256 校验不通过。' }
} else {
    $from=Join-Path $PSScriptRoot 'target\release\ai-chat-sync.exe'
    if (-not (Test-Path -LiteralPath (Join-Path $PSScriptRoot 'Cargo.toml') -PathType Leaf) -or
        -not (Test-Path -LiteralPath $from -PathType Leaf)) { throw '请解压完整安装包，或先执行 cargo build --locked --release。' }
    $checksum=(Get-FileHash -LiteralPath $from -Algorithm SHA256).Hash
}

[IO.Directory]::CreateDirectory($InstallDir) | Out-Null
$installed=Test-Path -LiteralPath $exe -PathType Leaf
if (-not $installed -or ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $checksum)) {
    if ($installed -and -not $existing) { throw '已存在同名程序，请选用独立安装目录。' }
    $staged=Join-Path $InstallDir ('.ai-chat-sync-'+[Guid]::NewGuid().ToString('N')+'.exe')
    [IO.File]::Copy($from,$staged,$false)
    try {
        if ((Get-FileHash -LiteralPath $staged -Algorithm SHA256).Hash -ne $checksum) { throw '复制后 SHA-256 校验失败。' }
        try {
            $version=& $staged --version
            if ($LASTEXITCODE -or $version -notmatch '^ai-chat-sync [0-9]+\.') { throw '无效程序。' }
        } catch {
            throw '无法启动安装包中的程序，请检查 Windows 版本、CPU 架构和执行权限。'
        }
        # After --version exits Windows may briefly keep the image open.
        # Only retry sharing/lock violations; never terminate a user's running MCP.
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
                if ($code -notin @(32,33) -or -not [IO.File]::Exists($staged)) { throw }
                if ($attempt -ge 16) { throw '程序仍被占用，请关闭使用本程序的客户端或 watch 后再升级。' }
                Start-Sleep -Milliseconds 250
            }
        }
    } finally {
        if (Test-Path -LiteralPath $staged) { Remove-Item -LiteralPath $staged -Force }
    }
}
if ((Get-FileHash -LiteralPath $exe -Algorithm SHA256).Hash -ne $checksum) { throw '安装校验失败。' }
Write-Host "已安装 $exe"
$cli="& '$($exe.Replace("'","''"))' --root '$($DataRoot.Replace("'","''"))'"
Write-Host "打开会话仓库页面，新建或连接私有仓库"
Write-Host "  $cli ui"
Write-Host '查看会话仓库地址'
Write-Host "  $cli repo show"
if ($InstallOnly) { return }

$base=@('--root',$DataRoot)
if (-not $existing) {
    $opts=@('init','--interval',"$Interval")
    if ($AllProjects) { $opts+='--all-projects' }
    foreach ($p in $Project) { $opts+="--project=$p" }
    foreach ($s in $Source) { $opts+="--source=$($s.ToLowerInvariant())" }
    if ($Remote) { $opts+=@('--remote',$Remote) }
    if ($KeyFile) { $opts+=@('--key-file',$KeyFile) }
    & $exe @base @opts
    if ($LASTEXITCODE) { throw '初始化失败。' }
}
& $exe @base mcp-config
if ($LASTEXITCODE) { throw '生成 MCP 配置失败。' }
if ($PreviewOnly) { Write-Host '预览完成，未执行扫描或上传。'; return }
& $exe @base sync --local-only
if ($LASTEXITCODE) { throw '本机扫描未完成。请检查提示，不要重复初始化。' }
if ($AutoStart) {
    & $exe @base startup enable
    if ($LASTEXITCODE) { throw '设置自启失败。' }
}
if ($Client -in @('Codex','Both')) { Register-ChatSyncClient 'codex' }
if ($Client -in @('Claude','Both')) { Register-ChatSyncClient 'claude' }
Write-Host '安装期间只执行本地扫描。若已配置仓库，运行 sync、启动 MCP 或登录自启后会连接远端。'
if ($ConfigureGit) {
    & $exe @base ui
    if ($LASTEXITCODE) { throw '安装已完成，未能打开会话仓库向导。可用上方命令重试。' }
}
