#[path = "../../build/windows.rs"]
mod windows;
fn main() {
    windows::embed("taba-desktop", "经典压缩管理器");
}
