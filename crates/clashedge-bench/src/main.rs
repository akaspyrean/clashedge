use std::io::Read;

use clashedge_core::contracts::configuration::product_data::{
    GROUP_AI, GROUP_AUTO, GROUP_GLOBAL, GROUP_LADDER, GROUP_MANUAL, GROUP_MEDIA,
};
pub const RESERVED_NODE_NAMES: &[&str] = &[
    "DIRECT",
    "REJECT",
    "REJECT-DROP",
    "PASS",
    "COMPATIBLE",
    GROUP_GLOBAL,
    GROUP_LADDER,
    GROUP_AI,
    GROUP_MEDIA,
    GROUP_MANUAL,
    GROUP_AUTO,
    "美国优选",
];

fn main() {
    let mut input = String::new();
    std::io::stdin()
        .read_to_string(&mut input)
        .unwrap_or_else(|e| {
            eprintln!("read stdin: {e}");
            std::process::exit(2);
        });
    if input.trim().is_empty() {
        eprintln!("stdin is empty; expected subscription payload");
        std::process::exit(2);
    }
    let report = clashedge_bench::run_pipeline_once(&input, RESERVED_NODE_NAMES);
    match serde_json::to_string_pretty(&report) {
        Ok(json) => println!("{json}"),
        Err(e) => {
            eprintln!("serialize report: {e}");
            std::process::exit(1);
        }
    }
}
