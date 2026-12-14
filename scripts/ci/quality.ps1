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
  [switch]$Fast,
  # CI 的 build job 已经拿到 lint-test 的全部通过结果；它只需要验证
  # 发布构建与安装包，不再重复 fmt/clippy/test/typecheck。
  [switch]$BuildOnly
)

$ErrorActionPreference = 'Stop'

$repoRoot   = Split-Path -Parent (Split-Path -Parent $PSScriptRoot)
$scaff      = Join-Path $repoRoot 'apps\windows'
$srcTauri  = Join-Path $scaff 'src-tauri'
$coreManifest = Join-Path $repoRoot 'crates\clashedge-core\Cargo.toml'
$ffiManifest  = Join-Path $repoRoot 'crates\clashedge-ffi\Cargo.toml'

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

if ($BuildOnly -and $Fast) {
  throw '-BuildOnly and -Fast are mutually exclusive.'
}

# pnpm workspaces live at repo root (apps/windows + shared/ui, see
# pnpm-workspace.yaml). Install from root so shared/ui sources resolve
# vue/pinia/etc from the workspace store; --frozen-lockfile makes CI fail on
# any lockfile drift instead of silently resolving new versions.
Invoke-Step 'pnpm install (frozen lockfile)' {
  Set-Location $repoRoot
  pnpm install --frozen-lockfile
  Set-Location $repoRoot
}

# Everything below is verified once by the lint-test job. The build job only
# repeats the artifact-producing steps (npm build / launcher), so CI no longer
# runs the same fmt/clippy/test/typecheck suite twice on every push.
if (-not $BuildOnly) {

Invoke-Step 'pnpm run typecheck (Vue/TS type check)' {
  Set-Location $scaff
  pnpm run typecheck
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

# The platform-independent core and the Android FFI bridge are workspace
# members, but the Windows commands above only build the shell package. Run the
# same gates from src-tauri's directory so the pinned MSVC toolchain applies.
Invoke-Step 'clashedge-core cargo fmt --check' {
  Set-Location $srcTauri
  cargo fmt --manifest-path $coreManifest --check
  Set-Location $repoRoot
}

Invoke-Step 'clashedge-core cargo clippy (-D warnings)' {
  Set-Location $srcTauri
  cargo clippy --manifest-path $coreManifest --all-targets -- -D warnings
  Set-Location $repoRoot
}

Invoke-Step 'clashedge-core cargo test' {
  Set-Location $srcTauri
  cargo test --manifest-path $coreManifest --all-targets
  Set-Location $repoRoot
}

Invoke-Step 'clashedge-ffi cargo fmt --check' {
  Set-Location $srcTauri
  cargo fmt --manifest-path $ffiManifest --check
  Set-Location $repoRoot
}

Invoke-Step 'clashedge-ffi cargo clippy (-D warnings)' {
  Set-Location $srcTauri
  cargo clippy --manifest-path $ffiManifest --all-targets -- -D warnings
  Set-Location $repoRoot
}

Invoke-Step 'clashedge-ffi cargo test' {
  Set-Location $srcTauri
  cargo test --manifest-path $ffiManifest --all-targets
  Set-Location $repoRoot
}

# Portability guard: the shared core must keep compiling for mobile targets.
# This catches accidental desktop/Windows-only dependencies before the Android
# shell starts consuming the crate.
Invoke-Step 'clashedge-core cross-compiles for Android (aarch64)' {
  Set-Location $srcTauri
  $target = 'aarch64-linux-android'
  if ((rustup target list --installed) -notcontains $target) {
    rustup target add $target
  }
  cargo check --manifest-path $coreManifest --target $target
  Set-Location $repoRoot
}

Invoke-Step 'clashedge-ffi cross-compiles for Android (aarch64)' {
  Set-Location $srcTauri
  $target = 'aarch64-linux-android'
  if ((rustup target list --installed) -notcontains $target) {
    rustup target add $target
  }
  cargo check --manifest-path $ffiManifest --target $target
  Set-Location $repoRoot
}

Invoke-Step 'pnpm audit (critical only — temporary until picomatch 4.0.8)' {
  Set-Location $repoRoot
  pnpm audit --audit-level critical
  Set-Location $repoRoot
}

# Design tokens: design/tokens.json is the single source. Regenerating must not change the
# generated files, otherwise someone edited a generated file by hand or forgot to run the generator.
Invoke-Step 'design tokens are up to date (pnpm run tokens)' {
  $generated = @(
    (Join-Path $repoRoot 'shared\ui\src\styles\tokens.css'),
    (Join-Path $repoRoot 'apps\android\app\src\main\java\com\clashedge\android\ui\theme\Tokens.kt')
  )
  Set-Location $scaff
  pnpm run tokens
  Set-Location $repoRoot
  if ($LASTEXITCODE -ne 0) { return }
  # T10 卡规格：git diff --exit-code。不要用文件哈希前后比对——CI 的 Windows runner
  # 以 autocrlf 检出（CRLF），生成器写 LF，哈希必然不等而误报；git diff 按归一化
  # 内容比较，只抓真实改动。
  git diff --exit-code -- $generated
  if ($LASTEXITCODE -ne 0) {
    Write-Host "Generated token files changed after pnpm run tokens. Commit the regenerated output (do not edit tokens.css / Tokens.kt by hand)." -ForegroundColor Red
    $global:LASTEXITCODE = 1
  }
}

# Android strings share the same single-source contract: resources/i18n/*.yaml
# (android: section) is the only editable source; values{,-zh}/strings.xml are
# generated output and hand edits must be rejected by this drift check.
Invoke-Step 'android strings are up to date (pnpm run i18n)' {
  $generated = @(
    (Join-Path $repoRoot 'apps\android\app\src\main\res\values\strings.xml'),
    (Join-Path $repoRoot 'apps\android\app\src\main\res\values-zh\strings.xml')
  )
  Set-Location $scaff
  pnpm run i18n
  Set-Location $repoRoot
  if ($LASTEXITCODE -ne 0) { return }
  git diff --exit-code -- $generated
  if ($LASTEXITCODE -ne 0) {
    Write-Host "Generated strings.xml changed after pnpm run i18n. Commit the regenerated output (do not edit values*/strings.xml by hand)." -ForegroundColor Red
    $global:LASTEXITCODE = 1
  }
}

# Product groups: shared/product.json is the single source. Regenerating must not change
# the generated file, otherwise someone edited product-groups.ts by hand or forgot to run
# the generator after changing product.json.
Invoke-Step 'product groups are up to date (pnpm run product)' {
  $generated = @(
    (Join-Path $repoRoot 'shared\ui\src\constants\product-groups.ts')
  )
  Set-Location $scaff
  pnpm run product
  Set-Location $repoRoot
  if ($LASTEXITCODE -ne 0) { return }
  git diff --exit-code -- $generated
  if ($LASTEXITCODE -ne 0) {
    Write-Host "Generated product-groups.ts changed after pnpm run product. Commit the regenerated output (do not edit product-groups.ts by hand)." -ForegroundColor Red
    $global:LASTEXITCODE = 1
  }
}
# Views and components may only reference --ce-* tokens: no hex or rgb()/rgba() literals.
Invoke-Step 'no colour literals in views / components' {
  $src = Join-Path $repoRoot 'shared\ui\src'
  $files = @(Get-ChildItem (Join-Path $src 'views'), (Join-Path $src 'components') -Recurse -Include *.vue,*.ts -File |
             Where-Object { $_.Name -notlike '*.spec.ts' })
  $files += Get-Item (Join-Path $src 'App.vue')
  $hits = $files | Select-String -Pattern '#[0-9a-fA-F]{3}([0-9a-fA-F]{3}([0-9a-fA-F]{2})?)?\b|\brgba?\('
  if ($hits) {
    foreach ($h in $hits) { Write-Host ("{0}:{1}: {2}" -f $h.Path, $h.LineNumber, $h.Line.Trim()) -ForegroundColor Red }
    $global:LASTEXITCODE = 1
  }
}

Invoke-Step 'pnpm test (Vitest unit + component tests)' {
  Set-Location $scaff
  pnpm test
  Set-Location $repoRoot
}

} # end of lint-test-only checks

# Dependency advisories are intentionally absent from the fast PR gate (tool
# install cost), but both the full local/release gate and the CI build job must
# still run them. -Fast skips; -BuildOnly runs them.
if (-not $SkipCargoAudit -and -not $Fast) {
  Invoke-Step 'cargo audit (known vulnerabilities)' {
    # Single source of dependency truth: the workspace-root Cargo.lock (T03).
    # Stale per-member locks were removed; scanning here prevents a drifted
    # member lock from shadowing the audited dependency set.
    Set-Location $repoRoot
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
    # deny.toml lives beside the Windows shell manifest; --manifest-path makes
    # cargo-deny resolve the workspace-root Cargo.lock as its dependency set.
    if (-not (Get-Command cargo-deny -ErrorAction SilentlyContinue)) {
      cargo install cargo-deny --locked
    }
    if ($LASTEXITCODE -eq 0) { cargo deny --manifest-path "$srcTauri\Cargo.toml" check licenses bans sources }
    Set-Location $repoRoot
  }
}

if (-not $Fast) {
  Invoke-Step 'pnpm run build' {
    Set-Location $scaff
    pnpm run build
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

Write-Host ""
Write-Host ("Results: {0} passed, {1} failed." -f $script:passCount, $script:failCount)
if ($script:failCount -gt 0) { exit 1 }
exit 0
