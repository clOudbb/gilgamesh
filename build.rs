use std::{env, path::PathBuf};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    println!("cargo:rustc-check-cfg=cfg(native_updates)");
    println!("cargo:rerun-if-env-changed=GILGAMESH_UPDATE_SDK");
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=Backends.toml");
    println!("cargo:rerun-if-changed=Backends.lock");
    let manifest = include_str!("Backends.toml").parse::<toml::Table>()?;
    let lock = include_str!("Backends.lock").parse::<toml::Table>()?;
    let mut declared = lock.clone();
    let schema = declared.remove("schema");
    if schema.and_then(|v| v.as_integer()) != Some(1) {
        return Err("Unsupported Backends.lock schema".into());
    }
    let assets = declared
        .get_mut("magika")
        .and_then(toml::Value::as_table_mut)
        .and_then(|table| table.remove("artifacts"))
        .ok_or("Missing Magika artifacts")?;
    if declared != manifest {
        return Err("Run python3 scripts/backends.py lock after editing Backends.toml".into());
    }
    let version = |name: &str| {
        lock[name]["version"]
            .as_str()
            .ok_or("Missing locked version")
    };
    println!(
        "cargo:rustc-env=GALLERY_DL_VERSION={}",
        version("gallery-dl")?
    );
    println!("cargo:rustc-env=MAGIKA_VERSION={}", version("magika")?);
    let target = env::var("TARGET")?;
    if let Some(artifact) = assets.get(&target) {
        for field in ["size", "binary_size"] {
            let value = artifact
                .get(field)
                .and_then(toml::Value::as_integer)
                .filter(|&n| n > 0)
                .ok_or("Invalid Magika size")?;
            println!("cargo:rustc-env=MAGIKA_{}={value}", field.to_uppercase());
        }
        for field in ["url", "member", "sha256", "binary_sha256"] {
            let value = artifact[field].as_str().ok_or("Invalid Magika artifact")?;
            if value.contains(['\n', '\r']) {
                return Err("Invalid artifact metadata".into());
            }
            println!("cargo:rustc-env=MAGIKA_{}={value}", field.to_uppercase());
        }
    }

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
