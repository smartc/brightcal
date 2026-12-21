//! Embeds assets/BrightCAL.ico as the Windows executable icon (GNU toolchain,
//! via windres). Without windres the build still succeeds, just iconless.

fn main() {
    println!("cargo:rerun-if-changed=assets/BrightCAL.ico");
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let ico = std::path::Path::new("assets/BrightCAL.ico");
    if target_os != "windows" || target_env != "gnu" || !ico.exists() {
        return;
    }
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap());
    let rc = out.join("icon.rc");
    let abs = std::fs::canonicalize(ico).unwrap();
    let path = abs.display().to_string().replace("\\\\?\\", "").replace('\\', "/");
    std::fs::write(&rc, format!("1 ICON \"{path}\"\n")).unwrap();
    let obj = out.join("icon.o");
    let windres = std::env::var("WINDRES").unwrap_or_else(|_| "windres".into());
    match std::process::Command::new(&windres).arg(&rc).arg("-O").arg("coff").arg("-o").arg(&obj).status() {
        Ok(s) if s.success() => println!("cargo:rustc-link-arg-bins={}", obj.display()),
        other => println!("cargo:warning=app icon not embedded ({windres}: {other:?})"),
    }
}
