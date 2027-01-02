fn main() {
    println!("cargo:rerun-if-changed=slint-project.json");
    let config = slint_build::CompilerConfiguration::new()
        .with_style("material-dark".into());
    slint_build::compile_with_config("slint-project.json", config).unwrap();

    #[cfg(target_os = "windows")]
    embed_windows_icon();
}

#[cfg(target_os = "windows")]
fn embed_windows_icon() {
    use std::env;
    use std::fs;
    use std::path::PathBuf;
    use std::process::Command;

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico_path = manifest_dir
        .join("..")
        .join("packaging")
        .join("windows")
        .join("metrorust.ico");
    println!("cargo:rerun-if-changed={}", ico_path.display());

    if !ico_path.exists() {
        println!("cargo:warning=Windows icon not found at {}", ico_path.display());
        return;
    }

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
    let rc_path = out_dir.join("metrorust_icon.rc");
    let escaped_ico = ico_path.to_string_lossy().replace('\\', "/");
    let rc_content = format!("1 ICON \"{escaped_ico}\"\n");
    if let Err(err) = fs::write(&rc_path, rc_content) {
        println!("cargo:warning=Failed to write Windows icon .rc file: {err}");
        return;
    }

    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_env == "gnu" {
        let obj_path = out_dir.join("metrorust_icon.o");
        match Command::new("windres")
            .arg(&rc_path)
            .arg("-o")
            .arg(&obj_path)
            .status()
        {
            Ok(status) if status.success() => {
                println!("cargo:rustc-link-arg-bins={}", obj_path.display());
            }
            _ => println!("cargo:warning=windres failed; metrorust.exe will not embed icon"),
        }
        return;
    }

    let res_path = out_dir.join("metrorust_icon.res");
    let rc_exe = find_windows_rc_exe();
    match rc_exe {
        Some(tool) => match Command::new(&tool)
            .arg("/nologo")
            .arg(format!("/fo{}", res_path.display()))
            .arg(&rc_path)
            .status()
        {
            Ok(status) if status.success() => {
                println!("cargo:rustc-link-arg-bins={}", res_path.display());
            }
            _ => println!(
                "cargo:warning={} failed; metrorust.exe will not embed icon",
                tool.display()
            ),
        },
        None => println!("cargo:warning=rc.exe not found; metrorust.exe will not embed icon"),
    }
}

#[cfg(target_os = "windows")]
fn find_windows_rc_exe() -> Option<std::path::PathBuf> {
    use std::path::{Path, PathBuf};
    use std::process::Command;

    if Command::new("rc.exe").arg("/?").output().is_ok() {
        return Some(PathBuf::from("rc.exe"));
    }

    let kits_bin = Path::new(r"C:\Program Files (x86)\Windows Kits\10\bin");
    let Ok(entries) = std::fs::read_dir(kits_bin) else {
        return None;
    };
    let mut versions: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.join("x64").join("rc.exe").exists())
        .collect();
    versions.sort();
    versions.pop().map(|v| v.join("x64").join("rc.exe"))
}