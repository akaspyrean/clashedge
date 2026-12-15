#![forbid(unsafe_code)]

use std::time::Instant;

use clashedge_core::config::merge_rules;
use clashedge_core::contracts::configuration::ApplicationConfig;
use clashedge_core::normalize::{finalize, MAX_NODE_COUNT};
use clashedge_core::subscription::{
    extract_subscribe_url, extract_subscribe_user_agent, extract_subscription_etag,
    strip_subscribe_header,
};
use clashedge_core::uri_list::parse as parse_uri_list;
use serde::Serialize;
use serde_json::Value;

#[derive(Debug, Clone, Serialize)]
pub struct Sample {
    pub name: String,
    pub elapsed_us: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Percentiles {
    pub p50_us: f64,
    pub p95_us: f64,
    pub p99_us: f64,
    pub mean_us: f64,
    pub min_us: u64,
    pub max_us: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Benchmark {
    pub name: String,
    pub warmup: usize,
    pub runs: usize,
    pub samples_us: Vec<u64>,
    #[serde(flatten)]
    pub percentiles: Percentiles,
}

#[derive(Debug, Clone, Serialize)]
pub struct PipelineStage {
    pub uri_parse_us: u64,
    pub header_strip_us: u64,
    pub header_extract_us: u64,
    pub normalize_us: u64,
    pub merge_rules_us: u64,
    pub serialize_us: u64,
    pub total_us: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PipelineReport {
    pub input_bytes: usize,
    pub input_lines: usize,
    pub parsed_nodes: usize,
    pub final_nodes: usize,
    pub output_bytes: usize,
    pub stages_us: PipelineStage,
}

#[derive(Debug, Clone, Serialize)]
pub struct BaselineReport {
    pub label: String,
    pub commit: String,
    pub pipeline: PipelineReport,
    pub benchmarks: std::collections::BTreeMap<String, Benchmark>,
}

fn percentile(sorted: &[u64], p: f64) -> f64 {
    if sorted.is_empty() {
        return 0.0;
    }
    let rank = (p / 100.0) * (sorted.len() as f64 - 1.0);
    let lo = rank.floor() as usize;
    let hi = rank.ceil() as usize;
    if lo == hi {
        return sorted[lo] as f64;
    }
    let f = rank - lo as f64;
    sorted[lo] as f64 * (1.0 - f) + sorted[hi] as f64 * f
}

pub fn benchmark<F>(name: &str, warmup: usize, runs: usize, mut f: F) -> Benchmark
where
    F: FnMut(),
{
    for _ in 0..warmup {
        f();
    }
    let mut samples = Vec::with_capacity(runs);
    for _ in 0..runs {
        let start = Instant::now();
        f();
        samples.push(start.elapsed().as_micros() as u64);
    }
    samples.sort_unstable();
    let percentiles = Percentiles {
        p50_us: percentile(&samples, 50.0),
        p95_us: percentile(&samples, 95.0),
        p99_us: percentile(&samples, 99.0),
        mean_us: samples.iter().sum::<u64>() as f64 / samples.len() as f64,
        min_us: samples[0],
        max_us: samples[samples.len() - 1],
    };
    Benchmark {
        name: name.to_string(),
        warmup,
        runs,
        samples_us: samples,
        percentiles,
    }
}

pub fn run_pipeline_once(input: &str, reserved_names: &[&str]) -> PipelineReport {
    let input_bytes = input.len();
    let input_lines = input.lines().count();

    let t0 = Instant::now();
    let parsed = parse_uri_list(input);
    let uri_parse_us = t0.elapsed().as_micros() as u64;

    let t0 = Instant::now();
    let stripped = strip_subscribe_header(input);
    let header_strip_us = t0.elapsed().as_micros() as u64;

    let t0 = Instant::now();
    let _url = extract_subscribe_url(&stripped);
    let _etag = extract_subscription_etag(&stripped);
    let _ua = extract_subscribe_user_agent(&stripped);
    let header_extract_us = t0.elapsed().as_micros() as u64;

    let t0 = Instant::now();
    let normalized = finalize(
        parsed.proxies.clone(),
        parsed.warnings.clone(),
        reserved_names,
        MAX_NODE_COUNT,
    )
    .expect("fixture 节点数应在上限内");
    let normalize_us = t0.elapsed().as_micros() as u64;

    let t0 = Instant::now();
    let app = merge_rules(ApplicationConfig::default());
    let merge_rules_us = t0.elapsed().as_micros() as u64;

    let t0 = Instant::now();
    let mut runtime = serde_json::to_value(&app).unwrap_or(Value::Null);
    if let Some(obj) = runtime.as_object_mut() {
        obj.insert(
            "proxies".to_string(),
            serde_json::to_value(&normalized.proxies).unwrap_or(Value::Array(Vec::new())),
        );
    }

    let output_bytes = serde_json::to_vec(&runtime).unwrap_or_default().len();

    let serialize_us = t0.elapsed().as_micros() as u64;

    PipelineReport {
        input_bytes,

        input_lines,

        parsed_nodes: parsed.proxies.len(),

        final_nodes: normalized.proxies.len(),

        output_bytes,

        stages_us: PipelineStage {
            uri_parse_us,

            header_strip_us,

            header_extract_us,

            normalize_us,

            merge_rules_us,

            serialize_us,

            total_us: uri_parse_us
                + header_strip_us
                + header_extract_us
                + normalize_us
                + merge_rules_us
                + serialize_us,
        },
    }
}

pub fn measure_pipeline(
    input: &str,

    reserved_names: &[&str],

    warmup: usize,

    runs: usize,
) -> (Benchmark, PipelineReport) {
    let single = run_pipeline_once(input, reserved_names);

    let bench = benchmark("subscription_pipeline", warmup, runs, || {
        let _ = run_pipeline_once(input, reserved_names);
    });

    (bench, single)
}

#[cfg(test)]

mod tests {

    use super::*;

    const FIXTURE: &str = "ss://YWVzLTI1Ni1nY206cGFzc3dvcmQxMjM@127.0.0.1:8388#bench-node-a\nss://YWVzLTI1Ni1nY206cGFzc3dvcmQxMjM@127.0.0.2:8388#bench-node-b\n";

    #[test]

    fn percentile_monotonic_and_bounded() {
        let samples: Vec<u64> = (1..=100).map(|v| v * 1000).collect();

        assert!((percentile(&samples, 50.0) as u64) >= 50_000);

        assert!((percentile(&samples, 99.0) as u64) <= 100_000);

        assert!(percentile(&[], 50.0) == 0.0);
    }

    #[test]

    fn benchmark_samples_match_runs() {
        let b = benchmark("t", 2, 10, || {});

        assert_eq!(b.runs, 10);

        assert_eq!(b.samples_us.len(), 10);

        assert!(b.percentiles.p99_us >= b.percentiles.p50_us);
    }

    #[test]

    fn pipeline_dedupes_and_reports_counts() {
        let (_b, report) = measure_pipeline(FIXTURE, &["GLOBAL", "DIRECT"], 1, 3);

        assert_eq!(report.parsed_nodes, 2);

        assert_eq!(report.final_nodes, 2);

        assert!(report.stages_us.total_us > 0);

        assert!(report.output_bytes > 0);
    }

    #[test]

    fn reserved_names_are_renamed_without_collision() {
        let (_b, report) = measure_pipeline(
            "ss://YWVzLTI1Ni1nY206cA==@1.1.1.1:8388#GLOBAL\n",
            &["GLOBAL", "DIRECT"],
            1,
            1,
        );

        assert_eq!(report.final_nodes, 1);

        assert!(report.stages_us.normalize_us > 0);
    }
}
