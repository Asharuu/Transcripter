use std::env;
use std::fs;
use std::path::PathBuf;
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=assets/icon.ico");
    println!("cargo:rerun-if-changed=build.rs");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let icon_path = manifest_dir.join("assets").join("icon.ico");
    if !icon_path.exists() {
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc_path = out_dir.join("transcripter.rc");
    let obj_path = out_dir.join("transcripter_res.o");

    let icon_escaped = icon_path.to_string_lossy().replace('\\', "/");
    let rc_content = format!(
        r#"1 ICON "{icon}"
1 VERSIONINFO
FILEVERSION 2,0,0,0
PRODUCTVERSION 2,0,0,0
FILEFLAGSMASK 0x3fL
FILEFLAGS 0x0L
FILEOS 0x40004L
FILETYPE 0x1L
FILESUBTYPE 0x0L
BEGIN
    BLOCK "StringFileInfo"
    BEGIN
        BLOCK "040904b0"
        BEGIN
            VALUE "CompanyName", "Asharuu\0"
            VALUE "FileDescription", "Transcripter - Real-time AI Audio & Meeting Transcription\0"
            VALUE "FileVersion", "2.0.0.0\0"
            VALUE "InternalName", "Transcripter\0"
            VALUE "OriginalFilename", "Transcripter.exe\0"
            VALUE "ProductName", "Transcripter\0"
            VALUE "ProductVersion", "2.0.0.0\0"
        END
    END
    BLOCK "VarFileInfo"
    BEGIN
        VALUE "Translation", 0x409, 1200
    END
END
"#,
        icon = icon_escaped
    );

    if fs::write(&rc_path, rc_content).is_err() {
        return;
    }

    // Try windres (LLVM-MinGW / GNU) first, then rc.exe (MSVC)
    let windres_ok = Command::new("windres")
        .args([
            "-i",
            rc_path.to_str().unwrap(),
            "-o",
            obj_path.to_str().unwrap(),
            "-O",
            "coff",
        ])
        .status()
        .map(|s| s.success())
        .unwrap_or(false);

    if windres_ok && obj_path.exists() {
        println!("cargo:rustc-link-arg-bins={}", obj_path.display());
    } else {
        let res_path = out_dir.join("transcripter.res");
        let rc_ok = Command::new("rc.exe")
            .args([
                "/fo",
                res_path.to_str().unwrap(),
                rc_path.to_str().unwrap(),
            ])
            .status()
            .map(|s| s.success())
            .unwrap_or(false);
        if rc_ok && res_path.exists() {
            println!("cargo:rustc-link-arg-bins={}", res_path.display());
        }
    }
}
