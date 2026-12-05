<#
.SYNOPSIS
  ClashEdge 文档/代码引用一致性校验（CI 门禁）。

.DESCRIPTION
  仅两条高精度规则，刻意保持少而准，避免误报阻塞 CI：
    1. 独立的 edge-core / edge_core（共享 crate 已更名为 clashedge-core，PR #178）
       —— 使用负向环视，不会误伤 clashedge-core / clashedge_core / clash-edge-core.exe。
    2. apps/android/README.md 中的 360MB（Android universal APK 已拆分，PR #180）。

  历史说明性文字（更名记录、修复注释）通过 AllowList 显式豁免。
#>

[CmdletBinding()]
param(
    [string]$RepoRoot = (Get-Location).Path
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path $RepoRoot).Path

# ── 规则表（逐行匹配） ────────────────────────────────────────────────────
$Rules = @(
    @{
        Name    = "standalone-edge-core"
        # 单词边界：不被 word-char 或 -/_ 包围
        Pattern = '(?<![\w-])edge[-_]core(?![\w-])'
        Include = @('.md', '.toml', '.rs', '.kt', '.kts', '.ts', '.tsx', '.yml', '.yaml', '.ps1')
        Message = "共享 crate 已更名为 clashedge-core / clashedge_core（PR #178）；历史说明请加入 AllowList"
    },
    @{
        Name    = "android-360mb-baseline"
        Pattern = '360\s*MB'
        # 仅限 Android README，避免误伤历史注释
        Include = @('.md')
        FileFilter = '^apps/android/README\.md$'
        Message = "Android 已按 ABI 拆分（PR #180），现行基线为每 ABI 约 90MB，不是 360MB"
    }
)

# ── 豁免表（文件路径正则 + 行内容正则） ───────────────────────────────────
$AllowList = @(
    @{ FilePattern = '^docs/ARCHITECTURE\.md$';        LinePattern = 'edge-core' },  # 历史更名记录
    @{ FilePattern = '^apps/android/README\.md$';      LinePattern = 'renamed from|duplicated with.*edge-core' },
    @{ FilePattern = '^scripts/ci/doc-consistency\.ps1$'; LinePattern = '.*' },  # 扫描器自身
    @{ FilePattern = '^CHANGELOG\.md$';                LinePattern = '.*' },
    @{ FilePattern = '^docs/releases/';                LinePattern = '.*' }
)

function Test-Allowed([string]$RelPath, [string]$Line) {
    foreach ($allow in $AllowList) {
        if ($RelPath -match $allow.FilePattern -and $Line -match $allow.LinePattern) {
            return $true
        }
    }
    return $false
}

# ── 收集受控文件（git ls-files，天然跳过 .gitignore 与生成物） ────────────
$extensions = $Rules.Include | Sort-Object -Unique
$allFiles = & git -C $RepoRoot ls-files
if ($LASTEXITCODE -ne 0) { throw "git ls-files failed in $RepoRoot" }

$targets = $allFiles | Where-Object {
    $ext = [System.IO.Path]::GetExtension($_)
    $extensions -contains $ext
}

$violations = @()
$scannedLines = 0

foreach ($rel in $targets) {
    $relNorm = $rel -replace '\\', '/'
    $abs = Join-Path $RepoRoot $rel
    if (-not (Test-Path $abs)) { continue }

    $applicable = $Rules | Where-Object {
        $_.Include -contains [System.IO.Path]::GetExtension($rel) -and
        (-not $_.FileFilter -or $relNorm -match $_.FileFilter)
    }
    if (-not $applicable) { continue }

    $lineNo = 0
    foreach ($line in [System.IO.File]::ReadLines($abs)) {
        $lineNo++
        $scannedLines++
        foreach ($rule in $applicable) {
            if ($line -match $rule.Pattern) {
                if (Test-Allowed $relNorm $line) { continue }
                $violations += [pscustomobject]@{
                    Rule    = $rule.Name
                    File    = $relNorm
                    Line    = $lineNo
                    Context = $line.Trim()
                    Fix     = $rule.Message
                }
            }
        }
    }
}

Write-Verbose "Scanned $($targets.Count) files / $scannedLines lines."

if ($violations.Count -gt 0) {
    Write-Host ""
    Write-Host "DOC CONSISTENCY: $($violations.Count) violation(s) found" -ForegroundColor Red
    $violations | ForEach-Object {
        Write-Host ""
        Write-Host "  [$($_.Rule)] $($_.File):$($_.Line)" -ForegroundColor Yellow
        Write-Host "    > $($_.Context)"
        Write-Host "    fix: $($_.Fix)" -ForegroundColor DarkGray
    }
    Write-Host ""
    exit 1
}

Write-Host "doc-consistency: OK ($($targets.Count) files, $scannedLines lines, 0 violations)"
exit 0