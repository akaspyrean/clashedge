// Windows GUI 子系统：windows_subsystem 只对声明它的 crate root 生效，
// lib.rs 上的同名属性不会影响 bin 产物，必须在 main.rs 再声明一次，
// 否则双击启动时会弹出带日志输出的黑色控制台窗口。
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

fn main() {
    clash_edge::cli_main();
}
