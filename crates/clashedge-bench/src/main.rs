use std::io::Read;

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
    let report = clashedge_bench::run_pipeline_once(&input);
    match serde_json::to_string_pretty(&report) {
        Ok(json) => println!("{json}"),
        Err(e) => {
            eprintln!("serialize report: {e}");
            std::process::exit(1);
        }
    }
}
