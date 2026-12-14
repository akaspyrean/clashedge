//! Reproducible baseline measurement for one checkout.
//!
//! Replaces `scripts/bench/run-baseline.ps1` with the parts that still carry
//! value: commit/environment metadata, source metrics (files/lines/bytes and
//! duplicate-line ratio), an in-process subscription→config pipeline benchmark
//! with percentiles, and release artifact sizes. The old script's detached
//! worktrees and toolchain timings duplicated CI and are gone.
//!
//! Usage: `bench-baseline [--runs N] [--warmup N] [--quick] [--label L]
//!         [--out-dir DIR] [--skip-artifacts]`
//! Output: `<out-dir>/baseline-<shortcommit>[-<label>].json`

use base64::Engine as _;
use clashedge_bench::run_pipeline_once;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

type Fallible<T> = Result<T, Box<dyn std::error::Error>>;

fn main() {
    if let Err(error) = run() {
        eprintln!("bench-baseline: {error}");
        std::process::exit(1);
    }
}

fn run() -> Fallible<()> {
    let mut runs: usize = 200;
    let mut warmup: usize = 20;
    let mut label = String::new();
    let mut out_dir = PathBuf::from("tests/baseline/results");
    let mut skip_artifacts = false;
    let mut quick = false;

    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--runs" => runs = args.next().unwrap_or_default().parse()?,
            "--warmup" => warmup = args.next().unwrap_or_default().parse()?,
            "--label" => label = args.next().unwrap_or_default(),
            "--out-dir" => out_dir = PathBuf::from(args.next().unwrap_or_default()),
            "--skip-artifacts" => skip_artifacts = true,
            "--quick" => quick = true,
            other => return Err(format!("unknown argument: {other}").into()),
        }
    }
    if quick {
        runs = 20;
        warmup = 2;
    }

    let root = std::env::current_dir()?;
    let commit = git(&root, &["rev-parse", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let short = git(&root, &["rev-parse", "--short=7", "HEAD"]).unwrap_or_else(|| "unknown".into());
    let subject = git(&root, &["log", "-1", "--format=%s"]).unwrap_or_default();
    let branch = git(&root, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default();
    let dirty = git(&root, &["status", "--porcelain"])
        .map(|s| !s.is_empty())
        .unwrap_or(false);

    let environment = serde_json::json!({
        "measured_at_utc": timestamp(),
        "commit": commit,
        "commit_short": short,
        "commit_subject": subject,
        "branch": branch,
        "dirty": dirty,
        "run_mode": if quick { "quick" } else { "full" },
        "os": std::env::var("OS").unwrap_or_else(|_| std::env::consts::OS.to_string()),
        "os_arch": std::env::consts::ARCH,
        "cpu": std::env::var("PROCESSOR_IDENTIFIER").unwrap_or_else(|_| "unknown".into()),
        "cpu_cores": std::env::var("NUMBER_OF_PROCESSORS").ok().and_then(|v| v.parse::<u32>().ok()),
        "toolchain": {
            "rustc": command_version("rustc", &["--version"]),
            "cargo": command_version("cargo", &["--version"]),
            "node": command_version("node", &["--version"]),
        },
    });

    let code = code_metrics(&root)?;

    // Deterministic synthetic subscription: 300 ss nodes plus one garbage line.
    let mut subscription = String::new();
    for index in 1..=300u32 {
        let credential = format!(
            "aes-256-gcm:bench-pass-{index:04}@10.{}.{}.{}:8388",
            (index - 1) / 250,
            (index - 1) % 250 + 1,
            (index - 1) % 250 + 1
        );
        let encoded = base64::engine::general_purpose::STANDARD.encode(credential.as_bytes());
        subscription.push_str(&format!(
            "ss://{}#bench-node-{index:04}\n",
            encoded.trim_end_matches('=')
        ));
    }
    subscription.push_str("garbage line that should be warned and skipped\n");

    let single_start = Instant::now();
    let report = run_pipeline_once(&subscription, &[]);
    let single_ms = single_start.elapsed().as_secs_f64() * 1000.0;
    for _ in 0..warmup {
        let _ = run_pipeline_once(&subscription, &[]);
    }
    let mut samples: Vec<f64> = Vec::with_capacity(runs);
    for _ in 0..runs {
        let start = Instant::now();
        let _ = run_pipeline_once(&subscription, &[]);
        samples.push(start.elapsed().as_secs_f64() * 1000.0);
    }
    samples.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let pipeline = serde_json::json!({
        "single_run": report,
        "single_run_wall_ms": round(single_ms, 3),
        "runs": runs,
        "warmup": warmup,
        "stats": stats(&samples),
        "samples_ms": samples.iter().map(|v| round(*v, 3)).collect::<Vec<_>>(),
        "binary_release_bytes": std::env::current_exe().ok().and_then(|p| std::fs::metadata(p).ok()).map(|m| m.len()),
    });

    let artifacts = if skip_artifacts {
        serde_json::json!({ "available": false })
    } else {
        artifact_metrics(&root)?
    };

    let report = serde_json::json!({
        "schema_version": 2,
        "environment": environment,
        "code": code,
        "subscription_pipeline": pipeline,
        "artifacts": artifacts,
    });

    std::fs::create_dir_all(&out_dir)?;
    let suffix = if label.is_empty() {
        String::new()
    } else {
        format!("-{label}")
    };
    let path = out_dir.join(format!("baseline-{short}{suffix}.json"));
    std::fs::write(&path, serde_json::to_string_pretty(&report)? + "\n")?;
    println!("RESULT WRITTEN: {}", path.display());
    println!(
        "Code {} files / {} lines | pipeline P50={:.3} ms P95={:.3} ms",
        code["tracked_files"],
        code["total_lines"],
        percentile(&samples, 50.0),
        percentile(&samples, 95.0)
    );
    Ok(())
}

fn git(root: &Path, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(root)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn command_version(program: &str, args: &[&str]) -> Option<String> {
    let output = std::process::Command::new(program)
        .args(args)
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn timestamp() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = secs / 86_400;
    let rem = secs % 86_400;
    let z = days as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = if m <= 2 { y + 1 } else { y };
    format!(
        "{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn round(value: f64, places: u32) -> f64 {
    let factor = 10f64.powi(places as i32);
    (value * factor).round() / factor
}

fn percentile(sorted: &[f64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (p / 100.0) * (sorted.len() - 1) as f64;
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    if lo == hi {
        return sorted[lo];
    }
    let fraction = rank - lo as f64;
    sorted[lo] * (1.0 - fraction) + sorted[hi] * fraction
}

fn stats(sorted: &[f64]) -> serde_json::Value {
    if sorted.is_empty() {
        return serde_json::json!({ "count": 0, "min": 0, "max": 0, "mean": 0, "p50": 0, "p95": 0, "p99": 0 });
    }
    let sum: f64 = sorted.iter().sum();
    serde_json::json!({
        "count": sorted.len(),
        "min": round(sorted[0], 3),
        "max": round(sorted[sorted.len() - 1], 3),
        "mean": round(sum / sorted.len() as f64, 3),
        "p50": round(percentile(sorted, 50.0), 3),
        "p95": round(percentile(sorted, 95.0), 3),
        "p99": round(percentile(sorted, 99.0), 3),
    })
}

fn language(extension: &str) -> &'static str {
    match extension {
        "rs" => "rust",
        "ts" | "tsx" | "mts" => "typescript",
        "js" | "mjs" | "cjs" => "javascript",
        "vue" => "vue",
        "css" => "css",
        "kt" | "kts" => "kotlin",
        "swift" => "swift",
        "ps1" => "powershell",
        "py" => "python",
        "go" => "go",
        "cs" => "csharp",
        "yaml" | "yml" => "yaml",
        "json" => "json",
        "toml" => "toml",
        "xml" => "xml",
        "md" => "markdown",
        "txt" => "text",
        "png" | "ico" | "icns" => "image",
        "dll" | "exe" | "zip" | "aab" | "apk" | "so" | "aar" => "binary",
        _ => "other",
    }
}

fn code_metrics(root: &Path) -> Fallible<serde_json::Value> {
    let listed = git(root, &["ls-files"]).unwrap_or_default();
    let code_extensions = [
        "rs", "ts", "tsx", "vue", "kt", "kts", "ps1", "py", "mjs", "go", "swift", "cs",
    ];
    let mut by_language: BTreeMap<&str, serde_json::Value> = BTreeMap::new();
    let mut counts: BTreeMap<&str, (u64, u64, u64, u64)> = BTreeMap::new();
    let mut total_bytes = 0u64;
    let mut total_files = 0u64;
    let mut total_lines = 0u64;
    let mut total_code_lines = 0u64;
    let mut normalized: Vec<String> = Vec::new();

    for relative in listed.lines().filter(|line| !line.is_empty()) {
        let path = root.join(relative);
        let Ok(metadata) = std::fs::metadata(&path) else {
            continue;
        };
        if !metadata.is_file() {
            continue;
        }
        let extension = Path::new(relative)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();
        let language = language(&extension);
        let entry = counts.entry(language).or_default();
        entry.0 += 1;
        entry.1 += metadata.len();
        total_files += 1;
        total_bytes += metadata.len();
        if language == "image" || language == "binary" {
            continue;
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            continue;
        };
        let normalized_content = content.replace('\r', "");
        let lines: Vec<&str> = normalized_content.split('\n').collect();
        entry.2 += lines.len() as u64;
        total_lines += lines.len() as u64;
        let mut code_lines = 0u64;
        for line in &lines {
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            code_lines += 1;
            if code_extensions.contains(&extension.as_str()) && trimmed.len() >= 12 {
                normalized.push(trimmed.to_string());
            }
        }
        entry.3 += code_lines;
        total_code_lines += code_lines;
    }
    for (language, (files, bytes, lines, code_lines)) in counts {
        by_language.insert(
            language,
            serde_json::json!({ "files": files, "bytes": bytes, "lines": lines, "code_lines": code_lines }),
        );
    }
    let unique: HashSet<&String> = normalized.iter().collect();
    let duplicated = normalized.len() - unique.len();
    let duplicated_ratio = if normalized.is_empty() {
        0.0
    } else {
        round(duplicated as f64 / normalized.len() as f64, 6)
    };
    Ok(serde_json::json!({
        "tracked_files": total_files,
        "total_bytes": total_bytes,
        "total_lines": total_lines,
        "total_code_lines": total_code_lines,
        "duplicated_lines": duplicated,
        "duplicated_ratio": duplicated_ratio,
        "by_language": by_language,
    }))
}

fn artifact_metrics(root: &Path) -> Fallible<serde_json::Value> {
    let mut artifacts = serde_json::json!({ "available": false });
    let portable = root.join("release").join("portable-out");
    if portable.is_dir() {
        let mut bytes = 0u64;
        let mut files = 0u64;
        let mut stack = vec![portable.clone()];
        while let Some(directory) = stack.pop() {
            for entry in std::fs::read_dir(directory)?.flatten() {
                let path = entry.path();
                if entry.file_type()?.is_dir() {
                    stack.push(path);
                } else {
                    files += 1;
                    bytes += entry.metadata()?.len();
                }
            }
        }
        let sidecar = portable.join("App").join("ClashEdge").join("sidecar");
        let mut sidecar_sizes = serde_json::Map::new();
        if let Ok(entries) = std::fs::read_dir(sidecar) {
            for entry in entries.flatten() {
                sidecar_sizes.insert(
                    entry.file_name().to_string_lossy().into_owned(),
                    serde_json::json!(entry.metadata()?.len()),
                );
            }
        }
        artifacts = serde_json::json!({
            "available": true,
            "portable_out_bytes": bytes,
            "portable_out_files": files,
            "sidecar": sidecar_sizes,
        });
    }
    if let Ok(entries) = std::fs::read_dir(root.join("release")) {
        let zips: Vec<_> = entries
            .flatten()
            .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("zip"))
            .collect();
        if !zips.is_empty() {
            artifacts["release_zips"] = serde_json::json!({
                "count": zips.len(),
                "bytes": zips.iter().filter_map(|e| e.metadata().ok()).map(|m| m.len()).sum::<u64>(),
            });
        }
    }
    Ok(artifacts)
}
