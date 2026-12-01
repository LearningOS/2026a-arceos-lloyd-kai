#![cfg_attr(feature = "axstd", no_std)]
#![cfg_attr(feature = "axstd", no_main)]

#[cfg(feature = "axstd")]
use axstd::println;

#[cfg_attr(feature = "axstd", no_mangle)]
fn main() {
    // 将 ANSI SGR 序列和问候语一起写到串口。终端收到 ESC [ 32 m 后会把前景色切换为绿色。
    // 问候语之后立即发送 ESC [ 0 m 复位，让之后的内核日志采用终端原有的样式。
    println!("\x1b[32m[WithColor]: Hello, Arceos!\x1b[0m");
}
