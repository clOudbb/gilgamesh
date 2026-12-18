use std::{env, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rustc-check-cfg=cfg(native_updates)");
    println!("cargo:rerun-if-env-changed=GILGAMESH_UPDATE_SDK");
    println!("cargo:rerun-if-changed=build.rs");
    let Some(sdk) = env::var_os("GILGAMESH_UPDATE_SDK") else {
        return Ok(());
    };
    let sdk = PathBuf::from(sdk).canonicalize()?;
    match env::var("CARGO_CFG_TARGET_OS")?.as_str() {
        "macos" => {
            println!("cargo:rerun-if-changed=src/update/sparkle.m");
            println!("cargo:rerun-if-changed={}/Sparkle.framework", sdk.display());
            cc::Build::new()
                .file("src/update/sparkle.m")
                .flag("-fobjc-arc")
                .flag("-fblocks")
                .flag(format!("-F{}", sdk.display()))
                .try_compile("gilgamesh_sparkle")?;
            println!("cargo:rustc-link-search=framework={}", sdk.display());
            println!("cargo:rustc-link-lib=framework=Sparkle");
            println!("cargo:rustc-link-arg=-Wl,-rpath,@executable_path/../Frameworks");
        }
        "windows" => {
            let lib = sdk.join("x64/Release");
            println!("cargo:rerun-if-changed={}/WinSparkle.lib", lib.display());
            println!("cargo:rustc-link-search=native={}", lib.display());
            println!("cargo:rustc-link-lib=dylib=WinSparkle");
        }
        _ => return Err("Updates require macOS or Windows".into()),
    }
    println!("cargo:rustc-cfg=native_updates");
    Ok(())
}
