#requires -Version 5.1
# Isolated installer regression. This test never registers clients, starts services or sets a remote.
[CmdletBinding()]
param([Parameter(Mandatory=$true)][string]$Binary)
$ErrorActionPreference='Stop'
$PSNativeCommandUseErrorActionPreference=$false
$inputExe=(Resolve-Path -LiteralPath $Binary).Path
$source=Join-Path (Split-Path -Parent $PSScriptRoot) 'setup.ps1'
$originalPath=$env:PATH
$encoding=[Console]::OutputEncoding
$utf8=[Text.UTF8Encoding]::new($false)
$parent=(Resolve-Path -LiteralPath ([IO.Path]::GetTempPath())).Path.TrimEnd('\')
$leaf='acs-'+[Guid]::NewGuid().ToString('N')
$temp=Join-Path $parent $leaf
$package=Join-Path $temp 'Setup package'
$scriptPath=Join-Path $package 'setup.ps1'
$manifest=Join-Path $package 'SHA256.txt'
$bin=Join-Path $temp 'Program files'
$root=Join-Path $temp "Café chats O'Brien"
$exe=Join-Path $bin 'ai-chat-sync.exe'
$common=@{InstallDir=$bin;DataRoot=$root}
$hash=(Get-FileHash -LiteralPath $inputExe -Algorithm SHA256).Hash

function Assert-InstallRejected([hashtable]$Options,[string]$Expected) {
    if (-not $Options.ContainsKey('Lang')) { $Options.Lang='zh' }
    try {
        & $scriptPath @common @Options | Out-Null
    } catch {
        if ($_.Exception.Message -notmatch $Expected) { throw }
        return
    }
    throw "未拒绝不合法的安装请求，预期错误包含 $Expected"
}

New-Item -ItemType Directory -Path $temp | Out-Null
try {
    [Console]::OutputEncoding=$utf8
    New-Item -ItemType Directory -Path $package | Out-Null
    Copy-Item -LiteralPath $source -Destination $scriptPath
    Copy-Item -LiteralPath $inputExe -Destination (Join-Path $package 'ai-chat-sync.exe')
    $autoHelp=& $scriptPath -Help -Lang auto
    $zhHelp=& $scriptPath -Help -Lang zh
    $enHelp=& $scriptPath -Help -Lang en
    if ($zhHelp -notmatch '用法' -or $enHelp -notmatch 'Usage') { throw 'Missing localized setup help.' }
    $expectedHelp=if ([Globalization.CultureInfo]::CurrentUICulture.TwoLetterISOLanguageName -eq 'zh') { $zhHelp } else { $enHelp }
    if ($autoHelp -cne $expectedHelp -or (& $scriptPath -Help) -cne $expectedHelp) { throw 'Incorrect automatic setup language.' }
    Assert-InstallRejected @{InstallOnly=$true;Lang='en'} 'missing SHA256'
    Assert-InstallRejected @{InstallOnly=$true;Lang='other'} 'auto'
    Assert-InstallRejected @{InstallOnly=$true} '缺少 SHA256'
    [IO.File]::WriteAllText($manifest,('0' * 64),$utf8)
    Assert-InstallRejected @{InstallOnly=$true} '校验不通过'
    if (Test-Path -LiteralPath $exe) { throw '校验失败时写入程序。' }
    [IO.File]::WriteAllText($manifest,($hash.ToLowerInvariant()+'  ai-chat-sync.exe'),$utf8)
    Assert-InstallRejected @{InstallOnly=$true;Source='inbox'} '不能初始化'
    Assert-InstallRejected @{InstallOnly=$true;ConfigureGit=$true} '会话仓库向导'
    Assert-InstallRejected @{AllProjects=$true;PreviewOnly=$true;ConfigureGit=$true} '会话仓库向导'
    & $scriptPath @common -InstallOnly | Out-Null
    if ((Test-Path -LiteralPath $root) -or (Get-FileHash -LiteralPath $exe).Hash -ne $hash) {
        throw '仅安装命令行模式未生效。'
    }

    [IO.File]::WriteAllText($manifest,$hash,$utf8)
    $help=& {
        function Write-Host([string]$Line) { $Line }
        & $scriptPath @common -AllProjects -Source inbox -PreviewOnly
    }
    $prefix="& '$($exe.Replace("'","''"))' --root '$($root.Replace("'","''"))'"
    if ($help -notcontains "  $prefix ui" -or $help -notcontains "  $prefix repo show") {
        throw '缺少可复制的仓库页面或地址命令。'
    }
    $config=Join-Path $root 'config.json'
    $key=Join-Path $root 'vault.key'
    $configHash=(Get-FileHash -LiteralPath $config).Hash
    $keyHash=(Get-FileHash -LiteralPath $key).Hash
    $cfg=Get-Content -LiteralPath $config -Raw -Encoding UTF8 | ConvertFrom-Json
    if ($cfg.remote -or @($cfg.sources).Count -ne 0) { throw '未隔离本地测试资料。' }
    $inbox=Join-Path $root 'inbox\manual\Photo backup'
    New-Item -ItemType Directory -Path $inbox | Out-Null
    [IO.File]::WriteAllText((Join-Path $inbox 'Imported notes.txt'),'用户：跨端检索测试'+[Environment]::NewLine+'助手：照片已保存',$utf8)
    Assert-InstallRejected @{AllProjects=$true} '不会覆盖配置'
    & $scriptPath @common -PreviewOnly | Out-Null
    $before=& $exe --root $root search '跨端检索' | ConvertFrom-Json
    if ($LASTEXITCODE -or $before) { throw '预览时不应导入会话。' }

    # Windows can retain the just-exited test process's image briefly.
    for ($retry=0; ; $retry++) {
        try {
            [IO.File]::WriteAllText($exe,'old local executable',$utf8)
            break
        } catch {
            $code=$_.Exception.GetBaseException().HResult -band 0xffff
            if ($code -notin @(32,33,1224) -or $retry -ge 40) { throw }
            Start-Sleep -Milliseconds 125
        }
    }
    & $scriptPath @common | Out-Null
    & $scriptPath @common | Out-Null
    if ((Get-FileHash -LiteralPath $exe).Hash -ne $hash -or
        (Get-FileHash -LiteralPath $config).Hash -ne $configHash -or
        (Get-FileHash -LiteralPath $key).Hash -ne $keyHash) { throw '升级未恢复程序或变更了已有资料。' }
    $hits=& $exe --root $root search '跨端检索' | ConvertFrom-Json
    if ($LASTEXITCODE -or @($hits).Count -ne 1 -or $hits.project -ne 'Photo backup') { throw '升级后中文内容检索失败。' }

    $another=Join-Path $temp 'Second device'
    & $scriptPath -InstallDir $bin -DataRoot $another -Source inbox -Project 'Alpha','Project Beta' | Out-Null
    $other=Get-Content -LiteralPath (Join-Path $another 'config.json') -Raw -Encoding UTF8 | ConvertFrom-Json
    if (($other.projects -join '|') -ne 'Alpha|Project Beta' -or $other.device -eq $cfg.device) { throw '多项目首次安装失败。' }
    # Intercept the installed command in this scope only. Never launch a browser.
    & {
        function Invoke-ChatSyncFixture {
            if ($args[0] -ne '--root' -or $args[1] -cne $root) { throw '向导使用了错误的资料库。' }
            if ($args[2] -eq '--lang') { "$($args[3])/$($args[4])" } else { $args[2] }
        }
        Set-Alias -Scope Local -Name $exe -Value Invoke-ChatSyncFixture
        $normal=& $scriptPath @common 6>$null
        $guided=& $scriptPath @common -ConfigureGit 6>$null
        $localized=& $scriptPath @common -ConfigureGit -Lang en 6>$null
        if (($localized -join ',') -cne 'en/mcp-config,en/sync,en/ui') { throw 'Installer did not pass --lang to the CLI.' }
        if (($normal -join ',') -ne 'mcp-config,sync' -or ($guided -join ',') -ne 'mcp-config,sync,ui') {
            throw '会话仓库向导只能在明确选择后启动。'
        }
    }
    if ($env:PATH -cne $originalPath) { throw '不应变更 PATH。' }
    Write-Output "PowerShell $($PSVersionTable.PSVersion) 安装、校验、预览、升级、中文导入和检索均通过。"
} finally {
    [Console]::OutputEncoding=$encoding
    $resolved=(Resolve-Path -LiteralPath $temp).Path
    if ($resolved -ne (Join-Path $parent $leaf) -or $leaf -notmatch '^acs-[0-9a-f]{32}$' -or
        (Get-Item -LiteralPath $resolved).LinkType) { throw '临时目录校验失败，已停止清理。' }
    Remove-Item -LiteralPath $resolved -Recurse -Force
}
