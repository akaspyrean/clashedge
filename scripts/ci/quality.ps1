# quality.ps1 - Single source of truth for ClashEdge quality gate.
#
# Both CI (ci.yml) and Release (release.yml) call this script to ensure
# "any commit that reaches a release tag passes the same fmt/clippy/test/
# audit/build checks." There is exactly one quality gate, not two.
#
# Usage (from repo root):
#   pwsh scripts/ci/quality.ps1
#   pwsh scripts/ci/quality.ps1 -SkipCargoAudit    # if cargo-audit is unavailable
#   pwsh scripts/ci/quality.ps1 -SkipLauncher      # no .NET Framework csc.exe on this machine
#
# Exit code 0 = all checks passed; non-zero = at least one failed.
# ASCII-only; Windows PowerShell 5.1 compatible.

[CmdletBinding()]
param(
  [switch]$SkipCargoAudit,
  [switch]$SkipLauncher,
  [switch]$Fast
)

$ErrorActionPreference = 'Stop'

$repoRoot   = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$scaff      = Join-Path $repoRoot 'apps\windows'
$srcTauri  = Join-Path $scaff 'src-tauri'

$script:passCount = 0
$script:failCount = 0

function Invoke-Step {
  param([string]$Name, [scriptblock]$Action)
  Write-Host ""
  Write-Host "==> $Name" -ForegroundColor Cyan
  $global:LASTEXITCODE = 0
  & $Action
  if ($LASTEXITCODE -ne 0) {
    Write-Host "FAIL  $Name (exit $LASTEXITCODE)" -ForegroundColor Red
    $script:failCount++
    return
  }
  Write-Host "PASS  $Name" -ForegroundColor Green
  $script:passCount++
}

Invoke-Step 'npm ci' {
  Set-Location $scaff
  npm ci
  Set-Location $repoRoot
}

Invoke-Step 'npm run typecheck (Vue/TS type check)' {
  Set-Location $scaff
  npm run typecheck
  Set-Location $repoRoot
}

Invoke-Step 'cargo fmt --check' {
  Set-Location $srcTauri
  cargo fmt --check
  Set-Location $repoRoot
}

Invoke-Step 'cargo clippy (-D warnings)' {
  Set-Location $srcTauri
  cargo clippy --all-targets -- -D warnings
  Set-Location $repoRoot
}

Invoke-Step 'cargo test' {
  Set-Location $srcTauri
  cargo test --all-targets
  Set-Location $repoRoot
}

if (-not $SkipCargoAudit -and -not $Fast) {
  Invoke-Step 'cargo audit (known vulnerabilities)' {
    Set-Location $srcTauri
    # Install only when missing (a fresh `cargo install` on every run costs minutes).
    if (-not (Get-Command cargo-audit -ErrorAction SilentlyContinue)) {
      cargo install cargo-audit --locked
    }
    if ($LASTEXITCODE -eq 0) { cargo audit }
    Set-Location $repoRoot
  }
}

if (-not $SkipCargoAudit -and -not $Fast) {
  Invoke-Step 'cargo deny (licenses / bans / sources)' {
    Set-Location $srcTauri
    if (-not (Get-Command cargo-deny -ErrorAction SilentlyContinue)) {
      cargo install cargo-deny --locked
    }
    if ($LASTEXITCODE -eq 0) { cargo deny check licenses bans sources }
    Set-Location $repoRoot
  }
}

Invoke-Step 'npm audit (critical only — temporary until picomatch 4.0.8)' {
  Set-Location $scaff
  npm audit --audit-level=critical
  Set-Location $repoRoot
}

# Design tokens: design/tokens.json is the single source. Regenerating must not change the
# generated files, otherwise someone edited a generated file by hand or forgot to run the generator.
Invoke-Step 'design tokens are up to date (npm run tokens)' {
  $generated = @(
    (Join-Path $scaff 'src\styles\tokens.css'),
    (Join-Path $repoRoot 'apps\android\app\src\main\java\com\clashedge\android\ui\theme\Tokens.kt')
  )
  Set-Location $scaff
  npm run tokens
  Set-Location $repoRoot
  if ($LASTEXITCODE -ne 0) { return }
  # T10 卡规格：git diff --exit-code。不要用文件哈希前后比对——CI 的 Windows runner
  # 以 autocrlf 检出（CRLF），生成器写 LF，哈希必然不等而误报；git diff 按归一化
  # 内容比较，只抓真实改动。
  git diff --exit-code -- $generated
  if ($LASTEXITCODE -ne 0) {
    Write-Host "Generated token files changed after npm run tokens. Commit the regenerated output (do not edit tokens.css / Tokens.kt by hand)." -ForegroundColor Red
    $global:LASTEXITCODE = 1
  }
}

# Android strings share the same single-source contract: resources/i18n/*.yaml
# (android: section) is the only editable source; values{,-zh}/strings.xml are
# generated output and hand edits must be rejected by this drift check.
Invoke-Step 'android strings are up to date (npm run i18n)' {
  $generated = @(
    (Join-Path $repoRoot 'apps\android\app\src\main\res\values\strings.xml'),
    (Join-Path $repoRoot 'apps\android\app\src\main\res\values-zh\strings.xml')
  )
  Set-Location $scaff
  npm run i18n
  Set-Location $repoRoot
  if ($LASTEXITCODE -ne 0) { return }
  git diff --exit-code -- $generated
  if ($LASTEXITCODE -ne 0) {
    Write-Host "Generated strings.xml changed after npm run i18n. Commit the regenerated output (do not edit values*/strings.xml by hand)." -ForegroundColor Red
    $global:LASTEXITCODE = 1
  }
}

# Views and components may only reference --ce-* tokens: no hex or rgb()/rgba() literals.
Invoke-Step 'no colour literals in views / components' {
  $src = Join-Path $scaff 'src'
  $files = @(Get-ChildItem (Join-Path $src 'views'), (Join-Path $src 'components') -Recurse -Include *.vue,*.ts -File |
             Where-Object { $_.Name -notlike '*.spec.ts' })
  $files += Get-Item (Join-Path $src 'App.vue')
  $hits = $files | Select-String -Pattern '#[0-9a-fA-F]{3}([0-9a-fA-F]{3}([0-9a-fA-F]{2})?)?\b|\brgba?\('
  if ($hits) {
    foreach ($h in $hits) { Write-Host ("{0}:{1}: {2}" -f $h.Path, $h.LineNumber, $h.Line.Trim()) -ForegroundColor Red }
    $global:LASTEXITCODE = 1
  }
}

Invoke-Step 'npm test (Vitest unit + component tests)' {
  Set-Location $scaff
  npm test
  Set-Location $repoRoot
}

if (-not $Fast) {
  Invoke-Step 'npm run build' {
    Set-Location $scaff
  npm run build
  Set-Location $repoRoot
  }
}

# The C# launcher used to be compiled only at release time, so a compile error or
# a recovery regression was discovered while cutting a release. Build it and run
# its fault-injection tests in the same gate as everything else.
if (-not $SkipLauncher -and -not $Fast) {
  Invoke-Step 'launcher compile + recovery tests' {
    $csc = Get-ChildItem "C:\Windows\Microsoft.NET\Framework64" -Filter "csc.exe" -Recurse -ErrorAction SilentlyContinue |
           Sort-Object FullName -Descending | Select-Object -First 1
    if (-not $csc) { throw "csc.exe not found (use -SkipLauncher to skip on machines without .NET Framework)" }
    $outDir = Join-Path $repoRoot 'build\launcher-test'
    New-Item -ItemType Directory -Force $outDir | Out-Null
    $exe = Join-Path $outDir 'ClashEdge.exe'
    $src = Join-Path $repoRoot 'packaging\windows\launcher\ClashEdge.Launcher.cs'
    & $csc.FullName /nologo /target:winexe "/out:$exe" `
      /r:System.dll /r:System.Drawing.dll /r:System.Windows.Forms.dll `
      /r:System.IO.Compression.dll /r:System.IO.Compression.FileSystem.dll $src
    if ($LASTEXITCODE -ne 0) { return }
    # winexe: Start-Process -Wait -PassThru is the only reliable way to get the exit code.
    $p = Start-Process -FilePath $exe -ArgumentList '--test-recovery' -Wait -PassThru -NoNewWindow
    $global:LASTEXITCODE = $p.ExitCode
  }
}

# Android release-chain guard: since PR #31 we intentionally integrate Android
  # into the release flow. The guard now verifies the jobs are present and wired
  # with the shared PKCS12 keystore secrets (no loose ends).
  Invoke-Step 'android release-chain guard' {
    $releaseYml = Join-Path $repoRoot '.github\workflows\release.yml'
    $yaml = Get-Content $releaseYml -Raw
    # 1. android-build-unsigned job must exist (unsigned build)
    if ($yaml -notmatch '(?m)^\s+android-build-unsigned:') {
      Write-Host "android-build-unsigned job missing from release.yml" -ForegroundColor Red
      $global:LASTEXITCODE = 1
      return
    }
    # 2. android-sign job must exist (signing in protected environment)
    if ($yaml -notmatch '(?m)^\s+android-sign:') {
      Write-Host "android-sign job missing from release.yml" -ForegroundColor Red
      $global:LASTEXITCODE = 1
      return
    }
    # 3. Must reference the 4 Android keystore secrets (only in android-sign)
    $requiredSecrets = @(
      'ANDROID_KEYSTORE_BASE64',
      'ANDROID_KEY_ALIAS',
      'ANDROID_KEY_PASSWORD',
      'ANDROID_STORE_PASSWORD'
    )
    foreach ($s in $requiredSecrets) {
      if ($yaml -notmatch ('secrets\.' + $s)) {
        Write-Host "android-sign missing secret reference: $s" -ForegroundColor Red
        $global:LASTEXITCODE = 1
        return
      }
    }
    # 4. Must also reference Windows PFX secrets (shared keystore)
    $sharedSecrets = @('WINDOWS_CODESIGN_PFX_BASE64', 'WINDOWS_CODESIGN_PFX_PASSWORD')
    foreach ($s in $sharedSecrets) {
      if ($yaml -notmatch ('secrets\.' + $s)) {
        Write-Host "shared keystore secret missing in release.yml: $s" -ForegroundColor Red
        $global:LASTEXITCODE = 1
        return
      }
    }
    # 4. publish must depend on android-sign (not android-build)
    if ($yaml -notmatch 'publish:') {
      Write-Host "publish job not found" -ForegroundColor Red
      $global:LASTEXITCODE = 1
      return
    }
    $pubIdx = $yaml.IndexOf('publish:')
    $afterPub = $yaml.Substring($pubIdx)
    if ($afterPub -notmatch 'android-sign') {
      Write-Host "publish job does not depend on android-sign" -ForegroundColor Red
      $global:LASTEXITCODE = 1
      return
    }
    Write-Host "android release-chain guard: OK (jobs present, secrets wired, publish depends on android-sign)" -ForegroundColor Green
  }

Write-Host ""
Write-Host ("Results: {0} passed, {1} failed." -f $script:passCount, $script:failCount)
if ($script:failCount -gt 0) { exit 1 }
exit 0
