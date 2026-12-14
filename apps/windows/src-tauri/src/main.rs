//! Thin desktop entry point: all application code lives in the library so the
//! same crate can be linked by the Tauri mobile targets (`clash_edge::run`).

fn main() {
    clash_edge::cli_main();
}
