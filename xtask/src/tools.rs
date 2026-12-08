//! The installer tools, downloaded at pinned versions (checked by SHA-256) into `target/packaging-tools` and kept
//! there: `curl` fetches them (Windows 10 and later bring it, as `tar.exe`, which unpacks zip archives).

use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::{Context, Result, run};

pub struct Tool {
    pub name: &'static str,
    pub url: &'static str,
    pub sha256: &'static str,
}

/// NSIS 3.13 as Tauri's bundler takes it (its own build of the release, with RestartManager.nsh).
pub const NSIS: Tool = Tool {
    name: "nsis-3.13.zip",
    url: "https://github.com/tauri-apps/binary-releases/releases/download/nsis-3.13/nsis-3.13.zip",
    sha256: "ba63dffc4410ee89193e1cb5a41989991bd77c61068da17e3156d136b7b0b3d8",
};

/// WiX 3.14.1, as Tauri's bundler takes it.
pub const WIX: Tool = Tool {
    name: "wix314-binaries.zip",
    url: "https://github.com/wixtoolset/wix3/releases/download/wix3141rtm/wix314-binaries.zip",
    sha256: "6ac824e1642d6f7277d0ed7ea09411a508f6116ba6fae0aa5f2c7daa2ff43d31",
};

/// linuxdeploy, which gathers the libraries the program needs into the AppImage's folder.
pub const LINUXDEPLOY: Tool = Tool {
    name: "linuxdeploy-x86_64.AppImage",
    url: "https://github.com/linuxdeploy/linuxdeploy/releases/download/1-alpha-20251107-1/linuxdeploy-x86_64.AppImage",
    sha256: "c20cd71e3a4e3b80c3483cef793cda3f4e990aca14014d23c544ca3ce1270b4d",
};

/// appimagetool, which packs the folder.
pub const APPIMAGETOOL: Tool = Tool {
    name: "appimagetool-x86_64.AppImage",
    url: "https://github.com/AppImage/appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage",
    sha256: "ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0",
};

/// The AppImage runtime appimagetool puts in front (else it downloads the latest).
pub const APPIMAGE_RUNTIME: Tool = Tool {
    name: "runtime-x86_64",
    url: "https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64",
    sha256: "2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d",
};

fn sha256(path: &Path) -> Result<String> {
    let bytes = std::fs::read(path).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(Sha256::digest(&bytes).iter().map(|byte| format!("{byte:02x}")).collect())
}

/// The tool's file, downloaded if it is not there (or not the pinned one).
pub fn fetch(ctx: &Context, tool: &Tool) -> Result<PathBuf> {
    let dir = ctx.root.join("target/packaging-tools");
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let file = dir.join(tool.name);
    if !file.is_file() || sha256(&file)? != tool.sha256 {
        run(Command::new("curl").args(["-fsSL", "--retry", "3", "-o"]).arg(&file).arg(tool.url))?;
        let found = sha256(&file)?;
        if found != tool.sha256 {
            let _ = std::fs::remove_file(&file);
            return Err(format!("{}: SHA-256 {found}, expected {}", tool.url, tool.sha256));
        }
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).map_err(|e| e.to_string())?;
    }
    Ok(file)
}

/// The zip tool unpacked into a folder of its name (without `.zip`), once.
pub fn unpacked(ctx: &Context, tool: &Tool) -> Result<PathBuf> {
    let archive = fetch(ctx, tool)?;
    let dir = archive.with_extension("");
    let done = dir.join(".unpacked");
    if !done.is_file() {
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| e.to_string())?;
        }
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        // Windows' own bsdtar reads zip archives (Git's GNU tar earlier on the path does not).
        let tar = std::env::var("SystemRoot")
            .map_or_else(|_| "tar".into(), |root| format!(r"{root}\System32\tar.exe"));
        run(Command::new(tar).arg("-xf").arg(&archive).arg("-C").arg(&dir))?;
        std::fs::write(&done, tool.sha256).map_err(|e| e.to_string())?;
    }
    Ok(dir)
}
