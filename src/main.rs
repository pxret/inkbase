// InkBase —— 本地优先的树形知识库（MyBase 风格）
// 纯 Rust 原生桌面程序，适用于 Linux ARM（银河麒麟 / 统信 UOS 等）
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod md;
mod picker;
mod store;

use eframe::egui;

fn main() -> eframe::Result<()> {
    if std::env::args().any(|a| a == "--selftest") {
        match store::selftest() {
            Ok(msg) => {
                println!("{}", msg);
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("自检失败：{}", e);
                std::process::exit(1);
            }
        }
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1280.0, 820.0])
            .with_min_inner_size([880.0, 560.0])
            .with_title("InkBase — 本地知识库"),
        ..Default::default()
    };

    eframe::run_native(
        "InkBase",
        options,
        Box::new(|cc| Ok(Box::new(app::InkApp::new(cc)))),
    )
}
