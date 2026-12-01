//! 把 assets/icon.ico 作为应用图标嵌入 Windows exe。
//! 只在 Windows 宿主机上执行；Linux 交叉编译（GitHub Actions）自动跳过，
//! 所以不会影响 ARM64 构建。

#[cfg(windows)]
fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");

    let manifest = std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR");
    let ico = std::path::Path::new(&manifest)
        .join("assets")
        .join("icon.ico");
    if !ico.exists() {
        println!("cargo:warning=未找到 assets/icon.ico，exe 将使用系统默认图标");
        return;
    }

    let out = std::env::var("OUT_DIR").expect("OUT_DIR");
    let rc = std::path::Path::new(&out).join("icon.rc");
    let res = std::path::Path::new(&out).join("icon.res");
    let ico_path = ico.to_string_lossy().replace('\\', "/");
    if std::fs::write(&rc, format!("1 ICON \"{}\"\n", ico_path)).is_err() {
        println!("cargo:warning=图标脚本写入失败，跳过图标嵌入");
        return;
    }

    let result = std::process::Command::new("windres")
        .arg("-i")
        .arg(&rc)
        .arg("-o")
        .arg(&res)
        .arg("-O")
        .arg("coff")
        .status();

    match result {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg={}", res.display()),
        Ok(s) => println!("cargo:warning=windres 退出码 {}，跳过图标嵌入", s),
        Err(e) => println!("cargo:warning=找不到 windres（{}），跳过图标嵌入", e),
    }
}

#[cfg(not(windows))]
fn main() {}
