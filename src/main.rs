// InkBase —— 本地优先的树形知识库（MyBase 风格）
// 纯 Rust 原生桌面程序，适用于 Linux ARM（银河麒麟 / 统信 UOS 等）
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod crypto;
mod docx;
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

    // inkbase --docx-test 文件.docx  ：只做 Word 转换，把结果打印出来，用于排查
    let args: Vec<String> = std::env::args().collect();
    if let Some(pos) = args.iter().position(|a| a == "--docx-test") {
        let Some(path) = args.get(pos + 1) else {
            eprintln!("用法：inkbase --docx-test <文件.docx>");
            std::process::exit(2);
        };
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("读取失败：{}", e);
                std::process::exit(1);
            }
        };
        let stem = std::path::Path::new(path)
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "未命名".into());
        match docx::convert(&bytes, &stem) {
            Ok(d) => {
                println!("标题：{}", d.title);
                println!("图片：{} 张", d.images.len());
                for (n, b) in &d.images {
                    println!("  - {} ({} 字节)", n, b.len());
                }
                for n in &d.notes {
                    println!("提示：{}", n);
                }
                println!("---- Markdown ----");
                println!("{}", d.markdown);
                std::process::exit(0);
            }
            Err(e) => {
                eprintln!("转换失败：{}", e);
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
