//! The Windows packages: the NSIS installer, the MSIs (WiX 3) and the portable program file. Their sources are in
//! `crates/jq-app/packaging/windows/` (`nsis/installer.nsi`, `wix/main.wxs`).

use std::path::Path;
use std::process::Command;

use crate::{Context, Result, copy, marker, run, tools};

/// The program file's name in Windows' version resources and the installers: `0.6.0-beta.1` → `0.6.0.0`.
fn numeric_version(version: &str) -> String {
    let release = version.split(['-', '+']).next().unwrap_or(version);
    format!("{release}.0")
}

/// The NSIS installer, signed for the updater.
pub fn nsis(ctx: &Context, program: &Path) -> Result {
    let nsis = tools::unpacked(ctx, &tools::NSIS)?.join("nsis-3.13");
    let work = ctx.work_dir("nsis")?;
    let sources = ctx.packaging().join("windows/nsis");
    for entry in walk(&sources)? {
        copy(&entry, &work.join(entry.strip_prefix(&sources).map_err(|e| e.to_string())?))?;
    }
    let exe = work.join("jq-player.exe");
    marker::copy_marked(program, &exe, "nsis")?;
    let size = std::fs::metadata(&exe).map_err(|e| e.to_string())?.len() / 1024;
    let out = ctx.bundle_dir("nsis").join(format!("jQ Player_{}_x64-setup.exe", ctx.version));
    std::fs::create_dir_all(ctx.bundle_dir("nsis")).map_err(|e| e.to_string())?;
    let define = |name: &str, value: &dyn AsRef<std::ffi::OsStr>| {
        let mut arg = std::ffi::OsString::from(format!("/D{name}="));
        arg.push(value);
        arg
    };
    run(Command::new(nsis.join("makensis.exe"))
        .current_dir(&work)
        .args(["/V3", "/INPUTCHARSET", "UTF8"])
        .arg(define("VERSION", &ctx.version))
        .arg(define("VERSIONWITHBUILD", &numeric_version(&ctx.version)))
        .arg(define("MAINBINARYSRCPATH", &exe))
        .arg(define("OUTFILE", &out))
        .arg(define("ESTIMATEDSIZE", &size.to_string()))
        .arg(define("LICENSE", &ctx.root.join("LICENSE")))
        .arg(define("INSTALLERICON", &ctx.packaging().join("icons/icon.ico")))
        .arg("installer.nsi"))?;
    ctx.sign(&out)
}

/// The MSIs in English and German; the English one is signed for the updater (either upgrades the other).
pub fn msi(ctx: &Context, program: &Path) -> Result {
    let wix = tools::unpacked(ctx, &tools::WIX)?;
    let work = ctx.work_dir("msi")?;
    let sources = ctx.packaging().join("windows/wix");
    let exe = work.join("jq-player.exe");
    marker::copy_marked(program, &exe, "msi")?;
    let license = work.join("license.rtf");
    let text = std::fs::read_to_string(ctx.root.join("LICENSE")).map_err(|e| e.to_string())?;
    std::fs::write(&license, rtf(&text)).map_err(|e| e.to_string())?;
    let version = ctx.version.split(['-', '+']).next().unwrap_or(&ctx.version).to_owned();
    run(Command::new(wix.join("candle.exe"))
        .current_dir(&work)
        .args(["-nologo", "-arch", "x64", "-out", "main.wixobj"])
        .arg(format!("-dVersion={version}"))
        .arg(format!("-dBinaryPath={}", exe.display()))
        .arg(format!("-dIconPath={}", ctx.packaging().join("icons/icon.ico").display()))
        .arg(format!("-dLicenseRtf={}", license.display()))
        .arg(sources.join("main.wxs")))?;
    std::fs::create_dir_all(ctx.bundle_dir("msi")).map_err(|e| e.to_string())?;
    for culture in ["en-US", "de-DE"] {
        let out = ctx.bundle_dir("msi").join(format!("jQ Player_{}_x64_{culture}.msi", ctx.version));
        let cultures =
            if culture == "en-US" { "en-us".to_owned() } else { format!("{};en-us", culture.to_lowercase()) };
        run(Command::new(wix.join("light.exe"))
            .current_dir(&work)
            // `-spdb`: no `.wixpdb` next to the MSI (the bundle folder is uploaded as it is)
            .args(["-nologo", "-spdb", "-ext", "WixUIExtension"])
            .arg(format!("-cultures:{cultures}"))
            .arg("-loc")
            .arg(sources.join(format!("locale-{culture}.wxl")))
            .arg("-out")
            .arg(&out)
            .arg("main.wixobj"))?;
        if culture == "en-US" {
            ctx.sign(&out)?;
        }
    }
    Ok(())
}

/// The portable program file: settings and caches next to it, no self-update (it is not marked).
pub fn portable(ctx: &Context) -> Result {
    let program = ctx.build_program(&["portable"])?;
    let out = ctx.bundle_dir("portable").join(format!("jQ Player_{}_x64-portable.exe", ctx.version));
    copy(&program, &out)
}

/// Every file below `dir`.
fn walk(dir: &Path) -> Result<Vec<std::path::PathBuf>> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))? {
        let path = entry.map_err(|e| e.to_string())?.path();
        if path.is_dir() {
            files.extend(walk(&path)?);
        } else {
            files.push(path);
        }
    }
    Ok(files)
}

/// Plain text as RTF (the MSI's licence page), in a monospaced font: paragraphs kept, non-ASCII escaped.
fn rtf(text: &str) -> String {
    let mut out = String::from(r"{\rtf1\ansi\ansicpg1252\deff0{\fonttbl{\f0\fmodern Consolas;}}\f0\fs16 ");
    for c in text.replace("\r\n", "\n").chars() {
        match c {
            '\\' | '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\par\n"),
            c if c.is_ascii() => out.push(c),
            c => {
                let mut units = [0; 2];
                for unit in c.encode_utf16(&mut units) {
                    out.push_str(&format!("\\u{}?", *unit as i16));
                }
            }
        }
    }
    out.push('}');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_versions_are_numeric() {
        assert_eq!(numeric_version("0.6.0"), "0.6.0.0");
        assert_eq!(numeric_version("0.6.0-beta.1"), "0.6.0.0");
    }

    #[test]
    fn the_licence_becomes_rtf() {
        assert_eq!(
            rtf("a {b}\\\nä"),
            format!("{}a \\{{b\\}}\\\\\\par\n\\u228?}}", &rtf("")[..rtf("").len() - 1])
        );
    }
}
