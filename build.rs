//! 构建脚本：把 `tray_icon.ico` 嵌入可执行文件作为应用图标。
//!
//! `winres` 会生成 `.rc` 文件并调用 `rc.exe` / `windres` 编译链接。
use std::env;

fn main() {
    if env::var("CARGO_CFG_TARGET_OS").unwrap_or_default() == "windows" {
        let manifest_dir = env::var("CARGO_MANIFEST_DIR").unwrap_or_default();
        let icon_path = format!("{manifest_dir}/assets/tray_icon.ico");

        let mut resource = winres::WindowsResource::new();
        resource.set_icon(&icon_path);

        if let Err(error) = resource.compile() {
            // 仅警告，不中断构建（环境未安装 rc.exe 时降级处理）
            eprintln!("cargo:warning=winres 编译图标资源失败: {error}");
        }
    }
}
