use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=assets/aether.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let mut res = winresource::WindowsResource::new();
        res.set_icon("assets/aether.ico")
            .set("ProductName", "AetherBrowser")
            .set("FileDescription", "AetherBrowser")
            .set("InternalName", "aether.exe")
            .set("OriginalFilename", "aether.exe");
        res.compile().expect("failed to compile Windows resources");

        stage_webview2_loader();
    }
}

fn webview2_arch_dir() -> Option<&'static str> {
    match env::var("CARGO_CFG_TARGET_ARCH").ok().as_deref() {
        Some("x86_64" | "arm64ec") => Some("x64"),
        Some("x86") => Some("x86"),
        Some("aarch64") => Some("arm64"),
        _ => None,
    }
}

fn find_webview2_loader(build_dir: &Path, arch: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(build_dir).ok()?;
    let mut best: Option<(SystemTime, PathBuf)> = None;

    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(name_str) = name.to_str() else {
            continue;
        };
        if !name_str.starts_with("webview2-com-sys-") {
            continue;
        }
        let candidate = entry
            .path()
            .join("out")
            .join(arch)
            .join("WebView2Loader.dll");
        if let Ok(meta) = fs::metadata(&candidate)
            && meta.is_file()
        {
            let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
            let replace = match &best {
                Some((prev_mtime, _)) => mtime > *prev_mtime,
                None => true,
            };
            if replace {
                best = Some((mtime, candidate));
            }
        }
    }

    best.map(|(_, path)| path)
}

fn stage_webview2_loader() {
    let Some(arch) = webview2_arch_dir() else {
        return;
    };
    let Ok(out_dir) = env::var("OUT_DIR") else {
        return;
    };
    let out_path = PathBuf::from(out_dir);
    let Some(target_profile_dir) = out_path.ancestors().nth(3) else {
        return;
    };
    let build_dir = target_profile_dir.join("build");
    let Some(src_dll) = find_webview2_loader(&build_dir, arch) else {
        return;
    };

    println!("cargo:rerun-if-changed={}", src_dll.display());

    let dest_dll = target_profile_dir.join("WebView2Loader.dll");
    let needs_copy = match (fs::metadata(&src_dll), fs::metadata(&dest_dll)) {
        (Ok(src_meta), Ok(dest_meta)) => {
            src_meta.len() != dest_meta.len()
                || matches!(
                    (src_meta.modified(), dest_meta.modified()),
                    (Ok(src_t), Ok(dest_t)) if src_t > dest_t
                )
        }
        (Ok(_), Err(_)) => true,
        _ => false,
    };

    if needs_copy && let Err(err) = fs::copy(&src_dll, &dest_dll) {
        println!(
            "cargo:warning=failed to copy WebView2Loader.dll to {}: {err}",
            dest_dll.display()
        );
    }
}
