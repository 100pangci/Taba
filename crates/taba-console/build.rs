#[path = "../../build/windows.rs"]
mod windows;
fn main() {
    windows::embed(
        "taba",
        if cfg!(feature = "gui") {
            "经典压缩管理器"
        } else if cfg!(feature = "tui") {
            "终端与命令行"
        } else {
            "命令行"
        },
    );
}
