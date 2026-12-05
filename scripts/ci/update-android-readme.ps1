<#
.SYNOPSIS
  Update apps/android/README.md AUTO-GENERATED-ARTIFACT-BASELINE block.
  Called by doc-check job: fails if README has drift (blocks merge).
#>

[CmdletBinding()]
param(
    [string]$RepoRoot = (Get-Location).Path
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path $RepoRoot).Path

$ReadmePath = Join-Path $RepoRoot "apps/android/README.md"
$TemplatePath = Join-Path $RepoRoot "scripts/ci/android-readme-template.md"
if (-not (Test-Path $ReadmePath)) { throw "README not found: $ReadmePath" }
if (-not (Test-Path $TemplatePath)) { throw "Template not found: $TemplatePath" }

# Read current content, find AUTO-GENERATED block
$content = Get-Content $ReadmePath -Raw -Encoding UTF8
Write-Verbose "Read $($content.Length) chars from README"

$beginTag = "<!-- AUTO-GENERATED-ARTIFACT-BASELINE:BEGIN -->"
$endTag = "<!-- AUTO-GENERATED-ARTIFACT-BASELINE:END -->"

$beginIdx = $content.IndexOf($beginTag)
$endIdx = $content.IndexOf($endTag)
Write-Verbose "beginIdx=$beginIdx, endIdx=$endIdx"

# Extract key parameters from workflow files
$aarYml = Join-Path $RepoRoot ".github/workflows/android-mihomo-aar.yml"
$releaseYml = Join-Path $RepoRoot ".github/workflows/release.yml"

$mihomoVersion = "v1.19.33"
if (Test-Path $aarYml) {
    $m = Select-String -Path $aarYml -Pattern 'MIHOMO_VERSION:\s*"([^"]+)"' | Select-Object -First 1
    if ($m -and $m.Matches.Count -gt 0) { $mihomoVersion = $m.Matches[0].Groups[1].Value }
}

$targets = "android/arm,android/arm64"
if (Test-Path $aarYml) {
    $m = Select-String -Path $aarYml -Pattern 'target=([^\s]+)' | Select-Object -First 1
    if ($m -and $m.Matches.Count -gt 0) { $targets = $m.Matches[0].Groups[1].Value }
}

$today = (Get-Date).ToString('yyyy-MM-dd')

# Read template and substitute placeholders
$template = Get-Content $TemplatePath -Raw -Encoding UTF8
$body = $template -replace '__TODAY__', $today
$body = $body -replace '__TARGETS__', $targets
$body = $body -replace '__MIHOMO_VERSION__', $mihomoVersion

$newBlock = $beginTag + "`r`n" + $body + "`r`n" + $endTag
Write-Verbose "NewBlock length: $($newBlock.Length)"

# Replace existing block or append
if ($beginIdx -ge 0 -and $endIdx -gt $beginIdx) {
    $before = $content.Substring(0, $beginIdx)
    $after = $content.Substring($endIdx + $endTag.Length)
    $newContent = $before + $newBlock + $after
    Write-Verbose "Replaced existing block"
} else {
    $newContent = $content.TrimEnd() + "`r`n`r`n" + $newBlock
    Write-Verbose "Appended new block"
}

# UTF-8 no BOM write
$encoding = New-Object System.Text.UTF8Encoding($false)
[System.IO.File]::WriteAllText($ReadmePath, $newContent, $encoding)
Write-Host "Updated AUTO-GENERATED artifact baseline in $ReadmePath"