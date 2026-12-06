use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=assets/rshell-icon.ico");
    println!("cargo:rerun-if-env-changed=CARGO_PKG_VERSION");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let major: u16 = env::var("CARGO_PKG_VERSION_MAJOR")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let minor: u16 = env::var("CARGO_PKG_VERSION_MINOR")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let patch: u16 = env::var("CARGO_PKG_VERSION_PATCH")
            .ok()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        let version = env::var("CARGO_PKG_VERSION").unwrap_or_else(|_| "0.0.0".into());
        let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
        let icon = manifest_dir
            .join("assets")
            .join("rshell-icon.ico")
            .to_string_lossy()
            .replace('\\', "\\\\");
        let rc = format!(
            "1 ICON \"{icon}\"\n\
             \n\
             1 VERSIONINFO\n\
             FILEVERSION {major},{minor},{patch},0\n\
             PRODUCTVERSION {major},{minor},{patch},0\n\
             FILEFLAGSMASK 0x3fL\n\
             FILEFLAGS 0x0L\n\
             FILEOS 0x40004L\n\
             FILETYPE 0x1L\n\
             FILESUBTYPE 0x0L\n\
             BEGIN\n\
                 BLOCK \"StringFileInfo\"\n\
                 BEGIN\n\
                     BLOCK \"040904b0\"\n\
                     BEGIN\n\
                         VALUE \"FileDescription\", \"RShell\"\n\
                         VALUE \"FileVersion\", \"{version}\"\n\
                         VALUE \"InternalName\", \"rshell.exe\"\n\
                         VALUE \"OriginalFilename\", \"rshell.exe\"\n\
                         VALUE \"ProductName\", \"RShell\"\n\
                         VALUE \"ProductVersion\", \"{version}\"\n\
                     END\n\
                 END\n\
                 BLOCK \"VarFileInfo\"\n\
                 BEGIN\n\
                     VALUE \"Translation\", 0x409, 1200\n\
                 END\n\
             END\n"
        );
        let out_rc = PathBuf::from(env::var("OUT_DIR").unwrap()).join("rshell.rc");
        fs::write(&out_rc, rc).unwrap();
        embed_resource::compile_for(&out_rc, ["rshell"], embed_resource::NONE)
            .manifest_required()
            .unwrap();
    }
}
