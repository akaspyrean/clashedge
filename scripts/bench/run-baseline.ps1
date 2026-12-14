# scripts/bench/run-baseline.ps1
# T07: ClashEdge reproducible quantitative baseline single measurement entry.
# Measures one Git commit (working tree or detached worktree) under identical
# test conditions and emits machine-readable JSON for T07/T18 comparison.
#
# Usage:
#   pwsh scripts/bench/run-baseline.ps1                          # measure current main (HEAD)
#   pwsh scripts/bench/run-baseline.ps1 -Commit fab99dae         # detached worktree of original baseline
#   pwsh scripts/bench/run-baseline.ps1 -Commit <rev> -KeepWorkTree
#   pwsh scripts/bench/run-baseline.ps1 -Quick -Label smoke      # smoke: fewer samples, skip frontend/artifacts
#   pwsh scripts/bench/run-baseline.ps1 -OutDir tests/baseline/results -Runs 300
#
# Output: tests/baseline/results/baseline-<shortcommit>[-<label>].json
[CmdletBinding()]
param(
  [string]$Commit = 'HEAD',
  [string]$Label = '',
  [string]$WorkTree = '',      # existing external worktree path (no auto create/cleanup)
  [string]$OutDir = 'tests/baseline/results',
  [int]$Runs = 200,            # process-level micro-benchmark samples
  [int]$Warmup = 20,
  [switch]$Quick,              # smoke: Runs=20 Warmup=2, skip frontend/artifacts
  [switch]$SkipFrontend,
  [switch]$InstallFrontendDeps,# pnpm install inside measured worktree when node_modules missing
  [switch]$KeepWorkTree,       # keep detached worktree created for -Commit
  [switch]$SkipBuildArtifacts
)
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'

function Write-Log([string]$m) { Write-Host (('[{0}] {1}') -f (Get-Date -Format 'HH:mm:ss'), $m) }

function Get-Percentile($sorted, [double]$p) {
  $n = $sorted.Count
  if ($n -eq 0) { return 0 }
  $rank = ($p / 100) * ($n - 1)
  $lo = [math]::Floor($rank); $hi = [math]::Ceiling($rank)
  if ($lo -eq $hi) { return [double]$sorted[$lo] }
  $f = $rank - $lo
  return [double]$sorted[$lo] * (1 - $f) + [double]$sorted[$hi] * $f
}

function Get-Stats([double[]]$values) {
  $sorted = $values | Sort-Object
  $count = $sorted.Count
  if ($count -eq 0) { return [pscustomobject]@{ count=0; min=0; max=0; mean=0; p50=0; p95=0; p99=0 } }
  [pscustomobject]@{
    count = $count;
    min = [double]$sorted[0];
    max = [double]$sorted[$count - 1];
    mean = [double]($sorted | Measure-Object -Sum).Sum / $count;
    p50 = (Get-Percentile $sorted 50);
    p95 = (Get-Percentile $sorted 95);
    p99 = (Get-Percentile $sorted 99);
  }
}

function Invoke-Timed([string]$name, [scriptblock]$action) {
  $sw = [System.Diagnostics.Stopwatch]::StartNew()
  try {
    $null = & $action
    $exitCode = $LASTEXITCODE
    $sw.Stop()
    if ($exitCode -ne 0) { throw ($name + ' exited with code ' + $exitCode) }
    [pscustomobject]@{ Name = $name; Status = 'ok'; ElapsedMs = [math]::Round($sw.Elapsed.TotalMilliseconds, 3); Error = $null }
  } catch {
    $sw.Stop()
    [pscustomobject]@{ Name = $name; Status = 'failed'; ElapsedMs = [math]::Round($sw.Elapsed.TotalMilliseconds, 3); Error = $_.Exception.Message }
  }
}

$repoRoot = (Get-Item $PSScriptRoot).Parent.Parent.FullName
Set-Location $repoRoot | Out-Null
if (-not $Quick) { $Runs = 200; $Warmup = 20 } else { $Runs = 20; $Warmup = 2 }

Write-Log 'T07 baseline measurement starting'

# ---------- 1. Resolve measured worktree ----------
$autoWorkTree = $null
if ($WorkTree) {
  $measureRoot = (Resolve-Path $WorkTree -ErrorAction Stop).Path
  Write-Log ('Measure existing worktree: ' + $measureRoot)
} elseif ($Commit -eq 'HEAD') {
  $measureRoot = $repoRoot
  Write-Log 'Measure current working tree (HEAD)'
} else {
  # Keep detached trees beside the repository, not below it: Cargo workspace discovery
  # must not accidentally pick up the current repository's root Cargo.toml.
  $autoWorkTree = Join-Path (Split-Path $repoRoot -Parent) ('clashedge-baseline-' + $Commit.Substring(0, 7))
  if (-not (Test-Path $autoWorkTree)) {
    Write-Log ('Create detached worktree ' + $autoWorkTree + ' @ ' + $Commit)
    git worktree add --detach $autoWorkTree $Commit | Out-Null
  }
  $measureRoot = $autoWorkTree
  Write-Log ('Measure worktree ' + $measureRoot + ' @ ' + $Commit)
}

Push-Location $measureRoot | Out-Null
try {
  $commitSha = git rev-parse HEAD
  $commitShort = git rev-parse --short=7 HEAD
  $commitSubject = (git log -1 --format='%s')
  $branch = git rev-parse --abbrev-ref HEAD
  $dirty = (@(git status --porcelain).Count -gt 0)
  $labelSuffix = if ($Label) { '-' + $Label } else { '' }
  $outName = ('baseline-{0}{1}.json' -f $commitShort, $labelSuffix)

  # ---------- 2. Environment ----------
  # Avoid WMI/CIM here: on some Windows hosts Win32_OperatingSystem/Win32_Processor can block
  # indefinitely and would make the baseline entry non-reproducible. Use process environment facts.
  $osName = if ($env:OS) { $env:OS } else { [System.Environment]::OSVersion.VersionString }
  $arch = if ($env:PROCESSOR_ARCHITECTURE) { $env:PROCESSOR_ARCHITECTURE } else { '' }
  $cpuName = if ($env:PROCESSOR_IDENTIFIER) { $env:PROCESSOR_IDENTIFIER } else { 'unknown' }
  $envInfo = [ordered]@{
    measured_at_utc = (Get-Date).ToUniversalTime().ToString('o');
    commit = $commitSha;
    commit_short = $commitShort;
    commit_subject = $commitSubject;
    branch = $branch;
    dirty = ($dirty -ne $null);
    run_mode = if ($Quick) { 'quick' } else { 'full' };
    os = $osName;
    os_arch = $arch;
    cpu = $cpuName;
    cpu_cores = [int]$env:NUMBER_OF_PROCESSORS;
    ram_gb = $null;
    toolchain = @{
      rustc = (& rustc --version 2>$null);
      cargo = (& cargo --version 2>$null);
      node = (& node --version 2>$null);
      pwsh = $PSVersionTable.PSVersion.ToString();
    };
  }

  Write-Log 'Environment captured'

  # ---------- 3. Repository / code metrics ----------
  $tracked = @(git ls-files | Where-Object { $_ -ne '' })
  $extMap = @{
    '.rs' = 'rust'; '.ts' = 'typescript'; '.tsx' = 'typescript'; '.vue' = 'vue';
    '.kt' = 'kotlin'; '.kts' = 'kotlin'; '.ps1' = 'powershell'; '.py' = 'python';
    '.yaml' = 'yaml'; '.yml' = 'yaml'; '.json' = 'json'; '.toml' = 'toml';
    '.xml' = 'xml'; '.md' = 'markdown'; '.txt' = 'text'; '.png' = 'image';
    '.ico' = 'image'; '.icns' = 'image'; '.dll' = 'binary'; '.exe' = 'binary';
    '.zip' = 'binary'; '.aab' = 'binary'; '.apk' = 'binary';
  }
  $langStats = [ordered]@{}
  $totalBytes = 0; $totalFiles = 0; $totalLines = 0; $totalCodeLines = 0
  $normLines = New-Object System.Collections.Generic.List[string]
  # Duplicate detection applies to authored code only; large generated rule YAML/data files are
  # counted for size/lines but excluded to keep the baseline entry fast and semantically correct.
  $codeExts = @('.rs', '.ts', '.tsx', '.vue', '.kt', '.kts', '.ps1', '.py', '.mjs')
  $minDupLen = 12
  Write-Log ('Tracked files: ' + $tracked.Count)
  $fileIndex = 0
  foreach ($rel in $tracked) {
    $fileIndex++
    if (($fileIndex % 50) -eq 0) { Write-Log ('Scanned ' + $fileIndex + ' files') }
    $full = Join-Path $measureRoot $rel
    if (-not (Test-Path $full -PathType Leaf)) { continue }
    $fi = Get-Item $full
    $bytes = $fi.Length
    $ext = [IO.Path]::GetExtension($rel).ToLower()
    $lang = if ($extMap.ContainsKey($ext)) { $extMap[$ext] } else { 'other' }
    if (-not $langStats.Contains($lang)) { $langStats[$lang] = [ordered]@{ files=0; bytes=0; lines=0; code_lines=0 } }
    $s = $langStats[$lang]; $s.files++; $s.bytes += $bytes; $totalBytes += $bytes; $totalFiles++
    $isText = ($lang -ne 'image') -and ($lang -ne 'binary')
    if ($isText) {
      try {
        $content = [System.IO.File]::ReadAllText($full);
        $lines = ($content -replace '', '') -split '
';
        $s.lines += $lines.Count; $totalLines += $lines.Count;
        $code = 0;
        foreach ($l in $lines) {
          $t = $l.Trim();
          if ($t -ne '') { $code++ }
          if ($codeExts -contains $ext -and $t.Length -ge $minDupLen) { [void]$normLines.Add($t) }
        }
        $s.code_lines += $code; $totalCodeLines += $code;
      } catch { }
    }
  }
  $uniqueNorm = ($normLines | Select-Object -Unique).Count
  $dupLines = $normLines.Count - $uniqueNorm
  $dupRatio = 0
  if ($normLines.Count -gt 0) { $dupRatio = [math]::Round($dupLines / $normLines.Count, 6) }
  $codeMetrics = [ordered]@{
    tracked_files = $totalFiles;
    total_bytes = $totalBytes;
    total_lines = $totalLines;
    total_code_lines = $totalCodeLines;
    duplicated_lines = $dupLines;
    duplicated_ratio = $dupRatio;
    by_language = $langStats;
  }
  Write-Log ('Code: ' + $totalFiles + ' files ' + $totalLines + ' lines (code ' + $totalCodeLines + '), duplicate lines ' + $dupLines + ' (' + $dupRatio + ')')

  $gitCommon = (git rev-parse --git-common-dir 2>$null)
  if (-not $gitCommon) { $gitCommon = Join-Path $measureRoot '.git' }
  if (-not [System.IO.Path]::IsPathRooted($gitCommon)) { $gitCommon = Join-Path $measureRoot $gitCommon }
  $gitBytes = 0
  if (Test-Path $gitCommon -PathType Container) {
    $gitBytes = ((Get-ChildItem $gitCommon -Recurse -File -ErrorAction SilentlyContinue | Measure-Object Length -Sum -ErrorAction SilentlyContinue).Sum)
  }
  # count-objects is intentionally not called in a detached worktree: some Git versions
  # emit a non-fatal worktree refs warning on stderr, which PowerShell 5.1 turns into an error.
  $repoMetrics = [ordered]@{
    git_dir_bytes = $gitBytes;
    git_common_dir = $gitCommon;
    pack_size_kb = $null;
    pack_count = $null;
    loose_objects = $null;
  }
  Write-Log ('Repo: git common dir ' + $gitBytes + ' bytes')

  # ---------- 4. Toolchain build/test timings (same commands as quality gate) ----------
  $toolchain = [ordered]@{}
  $srcTauri = Join-Path $measureRoot 'apps\windows\src-tauri'
  $scaff = Join-Path $measureRoot 'apps\windows'

  $r = Invoke-Timed 'cargo fmt --check (workspace)' { Set-Location $srcTauri; cargo fmt --check; Set-Location $repoRoot }
  $toolchain['cargo_fmt_check_ms'] = $r
  if (-not $Quick) {
    $r = Invoke-Timed 'cargo clippy --all-targets -D warnings' { Set-Location $srcTauri; cargo clippy --all-targets -- -D warnings; Set-Location $repoRoot };
    $toolchain['cargo_clippy_ms'] = $r;
    $r = Invoke-Timed 'cargo test --all-targets' { Set-Location $srcTauri; cargo test --all-targets; Set-Location $repoRoot };
    $toolchain['cargo_test_ms'] = $r;
    $coreManifest = Join-Path $repoRoot 'crates\clashedge-core\Cargo.toml'
    $r = Invoke-Timed 'clashedge-core fmt/clippy/test' { Set-Location $srcTauri; cargo fmt --manifest-path $coreManifest --check; cargo clippy --manifest-path $coreManifest --all-targets -- -D warnings; cargo test --manifest-path $coreManifest --all-targets; Set-Location $repoRoot };
    $toolchain['clashedge_core_ms'] = $r;
  }
  if (-not $SkipFrontend) {
    if ($InstallFrontendDeps) {
      Write-Log 'pnpm install in frontend shell'
      Set-Location $scaff; pnpm install --frozen-lockfile | Out-Null; Set-Location $repoRoot;
    } elseif (-not (Test-Path (Join-Path $scaff 'node_modules'))) {
      Write-Log 'frontend node_modules missing, skip frontend timings (use -InstallFrontendDeps)'
      $toolchain['frontend'] = [ordered]@{ status='skipped'; reason='node_modules_missing' };
    } else {
      $r = Invoke-Timed 'pnpm run typecheck' { Set-Location $scaff; pnpm run typecheck | Out-Null; Set-Location $repoRoot };
      $toolchain['npm_typecheck_ms'] = $r;
      $r = Invoke-Timed 'pnpm test (vitest)' { Set-Location $scaff; pnpm test | Out-Null; Set-Location $repoRoot };
      $toolchain['npm_test_ms'] = $r;
      $r = Invoke-Timed 'pnpm run build (vite)' { Set-Location $scaff; pnpm run build | Out-Null; Set-Location $repoRoot };
      $toolchain['npm_build_ms'] = $r;
    }
  }
  Write-Log 'Toolchain timings done'

  # ---------- 5. Subscription -> config pipeline micro-benchmark ----------
  $benchManifest = Join-Path $measureRoot 'crates\clashedge-bench\Cargo.toml'
  $pipeline = [ordered]@{ harness_available = (Test-Path $benchManifest) }
  if ($pipeline['harness_available']) {
    $r = Invoke-Timed 'cargo build -p clashedge-bench --release' { Set-Location $repoRoot; cargo build -p clashedge-bench --release | Out-Null; Set-Location $measureRoot }
    $toolchain['bench_build_ms'] = $r;
    $binPath = Join-Path $measureRoot 'apps\windows\src-tauri\target\release\clashedge-bench.exe'
    $subPath = Join-Path $measureRoot 'tests\baseline\fixtures\bench-subscription-300.txt'
    Write-Log 'Regenerate deterministic synthetic subscription fixture (300 ss nodes)'
      New-Item (Join-Path $measureRoot 'tests\baseline\fixtures') -ItemType Directory -Force | Out-Null
      $sb = New-Object System.Text.StringBuilder
      for ($i = 1; $i -le 300; $i++) {
        $cred = ('aes-256-gcm:bench-pass-{0:D4}@10.{1}.{2}.{3}:8388' -f $i, ([math]::Floor(($i - 1) / 250)), (($i - 1) % 250 + 1), (($i - 1) % 250 + 1));
        $b64 = [Convert]::ToBase64String([System.Text.Encoding]::UTF8.GetBytes($cred)).TrimEnd('=');
        [void]$sb.Append(('ss://{0}#bench-node-{1:D4}' -f $b64, $i));
        [void]$sb.Append("`n");
      }
      [void]$sb.Append('garbage line that should be warned and skipped');
      [void]$sb.Append("`n");
      [System.IO.File]::WriteAllText($subPath, $sb.ToString());
    # Single in-process stage report (machine readable, exact stage timings)
    $pipeJsonPath = Join-Path $measureRoot 'tests\baseline\fixtures\bench-pipeline-single.json'
    $subContent = Get-Content $subPath -Raw
    $subContent | & $binPath report > $pipeJsonPath 2>$null
    if ($LASTEXITCODE -eq 0) {
      $pipeline['single_run'] = Get-Content $pipeJsonPath -Raw | ConvertFrom-Json;
    } else {
      $pipeline['single_run_error'] = 'bench report exited ' + $LASTEXITCODE;
    }
    # Process-level cold-start sampling: new process per round, end-to-end wall clock
    Write-Log ('Process-level pipeline sampling Runs=' + $Runs + ' Warmup=' + $Warmup);
    $samples = New-Object System.Collections.Generic.List[double]
    $outPath = Join-Path $measureRoot 'tests\baseline\fixtures\bench-pipeline-run.out'
    for ($w = 1; $w -le $Warmup; $w++) { $subContent | & $binPath report > $outPath 2>$null }
    for ($i = 1; $i -le $Runs; $i++) {
      $sw = [System.Diagnostics.Stopwatch]::StartNew();
      $subContent | & $binPath report > $outPath 2>$null;
      if ($LASTEXITCODE -ne 0) { throw 'bench report failed at run ' + $i };
      $sw.Stop();
      [void]$samples.Add($sw.Elapsed.TotalMilliseconds);
    }
    $sampleArr = $samples.ToArray(); [Array]::Sort($sampleArr);
    $pipeline['process_level_ms'] = [ordered]@{
      runs = $Runs; warmup = $Warmup;
      stats = (Get-Stats $sampleArr);
      samples_ms = $sampleArr;
    };
    $binSize = (Get-Item $binPath).Length;
    $pipeline['binary_release_bytes'] = $binSize;
    Write-Log ('Pipeline: single stage report written; process-level ' + $Runs + ' rounds, P50=' + $pipeline['process_level_ms']['stats'].p50 + ' ms P95=' + $pipeline['process_level_ms']['stats'].p95 + ' ms');
  }

  # ---------- 6. Release artifact sizes ----------
  $artifacts = [ordered]@{ available = $false };
  if (-not $SkipBuildArtifacts) {
    $portableOut = Join-Path $measureRoot 'release\portable-out'
    if (Test-Path $portableOut) {
      $files = Get-ChildItem $portableOut -Recurse -File -ErrorAction SilentlyContinue;
      $artifacts['available'] = $true;
      $artifacts['portable_out_bytes'] = (($files | Measure-Object Length -Sum).Sum);
      $artifacts['portable_out_files'] = $files.Count;
      $sidecar = Join-Path $portableOut 'App\ClashEdge\sidecar';
      if (Test-Path $sidecar) {
        $artifacts['sidecar'] = [ordered]@{};
        Get-ChildItem $sidecar -File | ForEach-Object { $artifacts['sidecar'][$_.Name] = $_.Length };
      }
    }
    $zips = @(Get-ChildItem (Join-Path $measureRoot 'release') -Filter '*.zip' -File -ErrorAction SilentlyContinue);
    if ($zips.Count -gt 0) { $artifacts['release_zips'] = @{ count = $zips.Count; bytes = (($zips | Measure-Object Length -Sum).Sum) } };
    Write-Log 'Artifact sizing done'
  }

  # ---------- 7. Assemble and write ----------
  $report = [ordered]@{
    schema_version = 1;
    environment = $envInfo;
    repo = $repoMetrics;
    code = $codeMetrics;
    toolchain = $toolchain;
    subscription_pipeline = $pipeline;
    artifacts = $artifacts;
    notes = (New-Object System.Collections.Generic.List[string]);
  }
  if (-not $pipeline['harness_available']) { [void]$report.notes.Add('subscription_pipeline_unavailable: crates/clashedge-bench not present in this tree') }
  if ($toolchain.Contains('frontend') -and $toolchain['frontend'].status -eq 'skipped') { [void]$report.notes.Add('frontend_timings_skipped: node_modules missing') }
  $outDirAbs = Join-Path $repoRoot $OutDir;
  New-Item -ItemType Directory -Force $outDirAbs | Out-Null;
  $outPath = Join-Path $outDirAbs $outName;
  $json = $report | ConvertTo-Json -Depth 10;
  [System.IO.File]::WriteAllText($outPath, $json + "`n");
  Write-Log ('RESULT WRITTEN: ' + $outPath);
  if ($pipeline.Contains('process_level_ms')) {
    Write-Log ('Code ' + $totalFiles + ' files / ' + $totalLines + ' lines | pipeline process P50=' + $pipeline['process_level_ms']['stats'].p50 + ' ms P95=' + $pipeline['process_level_ms']['stats'].p95 + ' ms');
  } else {
    Write-Log ('Code ' + $totalFiles + ' files / ' + $totalLines + ' lines | pipeline harness unavailable in this tree');
  }
} finally {
  Pop-Location | Out-Null;
  if ($autoWorkTree -and -not $KeepWorkTree) {
    Write-Log ('Remove temporary worktree ' + $autoWorkTree);
    git worktree remove --force $autoWorkTree | Out-Null;
  }
}
exit 0
