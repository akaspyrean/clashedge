// lib.rs 上的同名属性不会影响 bin 产物，必须在 main.rs 再声明一次，
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    clash_edge::cli_main();
}
