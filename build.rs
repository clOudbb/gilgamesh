use std::{env, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rustc-check-cfg=cfg(native_updates)");
    println!("cargo:rerun-if-env-changed=GILGAMESH_UPDATE_SDK");
    println!("cargo:rerun-if-changed=build.rs");
    // The application and both packaging paths use the very same pip pin.
    println!("cargo:rerun-if-changed=scripts/engines/gallery_dl/requirements.txt");
    let requirements = include_str!("scripts/engines/gallery_dl/requirements.txt");
    let mut pins = requirements
        .lines()
        .filter_map(|line| line.trim().strip_prefix("gallery-dl=="));
    let version = pins.next().ok_or("Missing gallery-dl pin")?;
    let mut parts = version.split('.');
    if pins.next().is_some()
        || parts.clone().count() != 3
        || !parts.all(|part| !part.is_empty() && part.bytes().all(|c| c.is_ascii_digit()))
    {
        return Err("Expected one gallery-dl==X.Y.Z requirement".into());
    }
    println!("cargo:rustc-env=GALLERY_DL_VERSION={version}");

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
