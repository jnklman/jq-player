//! The Linux packages: the deb package (`dpkg-deb`) and the AppImage (`linuxdeploy`, `appimagetool`), with the files of
//! `crates/jq-app/packaging/linux/` and the icons, at the paths the Tauri builds used: `/usr/bin/jq-player`,
//! `/usr/share/applications/jq-player.desktop`, `/usr/share/mime/packages/jq-player.xml`,
//! `/usr/share/icons/hicolor/<size>/apps/jq-player.png`.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::{Context, Result, copy, marker, run, tools};

/// What the deb package needs when `dpkg-shlibdeps` cannot tell (the Tauri builds' list).
const FALLBACK_DEPENDS: &str = "libasound2t64 | libasound2, libpipewire-0.3-0t64 | libpipewire-0.3-0";

/// Libraries the AppImage takes from the system: the sound system's client libraries must match its server and
/// plugins.
const SYSTEM_LIBRARIES: &[&str] = &["libasound.so*", "libpipewire-0.3.so*", "libjack.so*"];

/// The icons by their place in `hicolor`.
const ICONS: &[(&str, &str)] = &[
    ("32x32.png", "32x32"),
    ("64x64.png", "64x64"),
    ("128x128.png", "128x128"),
    ("128x128@2x.png", "256x256"),
];

/// The program and its desktop files under `root` (`usr/…`), the program marked for `installer`.
fn install_tree(ctx: &Context, program: &Path, root: &Path, installer: &str) -> Result {
    let packaging = ctx.packaging();
    marker::copy_marked(program, &root.join("usr/bin/jq-player"), installer)?;
    copy(&packaging.join("linux/jq-player.desktop"), &root.join("usr/share/applications/jq-player.desktop"))?;
    copy(&packaging.join("linux/jq-player-mime.xml"), &root.join("usr/share/mime/packages/jq-player.xml"))?;
    for (file, size) in ICONS {
        copy(
            &packaging.join("icons").join(file),
            &root.join(format!("usr/share/icons/hicolor/{size}/apps/jq-player.png")),
        )?;
    }
    Ok(())
}

/// A Debian version: a pre-release sorts before its release (`0.6.0-beta.1` → `0.6.0~beta.1`).
fn deb_version(version: &str) -> String {
    version.replace('-', "~")
}

/// `dpkg-shlibdeps`' dependencies, each `t64` package (Ubuntu 24.04's names) with the name before as an alternative,
/// so the package installs on older systems too.
fn widen_depends(depends: &str) -> String {
    depends
        .split(',')
        .map(str::trim)
        .filter(|dep| !dep.is_empty())
        .map(|dep| {
            let (name, rest) = dep.split_once(' ').map_or((dep, ""), |(name, rest)| (name, rest));
            match name.strip_suffix("t64") {
                Some(before) if !dep.contains('|') => format!(
                    "{dep} | {before}{}",
                    if rest.is_empty() { String::new() } else { format!(" {rest}") }
                ),
                _ => dep.to_owned(),
            }
        })
        .collect::<Vec<_>>()
        .join(", ")
}

/// What the program needs, by `dpkg-shlibdeps` (from the libraries it links).
fn depends(program: &Path) -> String {
    // `dpkg-shlibdeps` wants to be in a source package: a folder with `debian/control`.
    let dir = std::env::temp_dir().join(format!("jq-player-shlibdeps-{}", std::process::id()));
    let control = "Source: jq-player

Package: jq-player
Architecture: any
";
    let made = std::fs::create_dir_all(dir.join("debian"))
        .and_then(|()| std::fs::write(dir.join("debian/control"), control));
    if made.is_err() {
        return FALLBACK_DEPENDS.into();
    }
    let output = Command::new("dpkg-shlibdeps")
        .current_dir(&dir)
        .arg("-O")
        .arg(format!("-e{}", program.display()))
        .output();
    let _ = std::fs::remove_dir_all(&dir);
    match output {
        Ok(output) if output.status.success() => String::from_utf8_lossy(&output.stdout)
            .lines()
            .find_map(|line| line.strip_prefix("shlibs:Depends="))
            .map(widen_depends)
            .unwrap_or_else(|| FALLBACK_DEPENDS.into()),
        _ => {
            eprintln!("dpkg-shlibdeps failed: the deb package takes the fixed dependencies");
            FALLBACK_DEPENDS.into()
        }
    }
}

fn size_kib(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|entry| {
            let path = entry.path();
            if path.is_dir() { size_kib(&path) * 1024 } else { entry.metadata().map_or(0, |meta| meta.len()) }
        })
        .sum::<u64>()
        .div_ceil(1024)
}

/// Sets the modes a package's files should have whatever the build's umask: 0755 for folders and programs, 0644 for
/// the rest (a umask of 002 would make them group-writable).
#[cfg(unix)]
fn normalize_modes(path: &Path) -> Result {
    use std::os::unix::fs::PermissionsExt;
    let meta = std::fs::symlink_metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    let mode = if meta.is_dir() || meta.permissions().mode() & 0o111 != 0 { 0o755 } else { 0o644 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.is_dir() {
        for entry in std::fs::read_dir(path).map_err(|e| format!("{}: {e}", path.display()))? {
            normalize_modes(&entry.map_err(|e| e.to_string())?.path())?;
        }
    }
    Ok(())
}

/// The deb package, signed for the updater.
pub fn deb(ctx: &Context, program: &Path) -> Result {
    let root = ctx.work_dir("deb")?.join("jq-player");
    install_tree(ctx, program, &root, "deb")?;
    let control = format!(
        "Package: jq-player\n\
         Version: {version}\n\
         Architecture: amd64\n\
         Installed-Size: {size}\n\
         Maintainer: Julius Henkelmann\n\
         Section: sound\n\
         Priority: optional\n\
         Homepage: https://github.com/jnklman/jq-player\n\
         Depends: {depends}\n\
         Description: Cue player for theatre operation\n \
         Free, native cue player for Linux and Windows for theatre operation\n",
        version = deb_version(&ctx.version),
        size = size_kib(&root),
        depends = depends(&root.join("usr/bin/jq-player")),
    );
    std::fs::create_dir_all(root.join("DEBIAN")).map_err(|e| e.to_string())?;
    std::fs::write(root.join("DEBIAN/control"), control).map_err(|e| e.to_string())?;
    #[cfg(unix)]
    normalize_modes(&root)?;
    let out = ctx.bundle_dir("deb").join(format!("jq-player_{}_amd64.deb", ctx.version));
    std::fs::create_dir_all(ctx.bundle_dir("deb")).map_err(|e| e.to_string())?;
    run(Command::new("dpkg-deb").args(["--build", "--root-owner-group", "-Zxz"]).arg(&root).arg(&out))?;
    ctx.sign(&out)
}

/// The AppImage, signed for the updater.
pub fn appimage(ctx: &Context, program: &Path) -> Result {
    let linuxdeploy = tools::fetch(ctx, &tools::LINUXDEPLOY)?;
    let appimagetool = tools::fetch(ctx, &tools::APPIMAGETOOL)?;
    let runtime = tools::fetch(ctx, &tools::APPIMAGE_RUNTIME)?;
    let work = ctx.work_dir("appimage")?;
    let app_dir = work.join("AppDir");
    install_tree(ctx, program, &app_dir, "appimage")?;
    let icon: PathBuf = app_dir.join("usr/share/icons/hicolor/256x256/apps/jq-player.png");
    let mut deploy = Command::new(linuxdeploy);
    // No FUSE on build machines: the tools unpack themselves.
    deploy.env("APPIMAGE_EXTRACT_AND_RUN", "1").arg("--appdir").arg(&app_dir);
    deploy.arg("--executable").arg(app_dir.join("usr/bin/jq-player"));
    deploy.arg("--desktop-file").arg(app_dir.join("usr/share/applications/jq-player.desktop"));
    deploy.arg("--icon-file").arg(&icon);
    for library in SYSTEM_LIBRARIES {
        deploy.args(["--exclude-library", library]);
    }
    run(&mut deploy)?;
    let out = ctx.bundle_dir("appimage").join(format!("jq-player_{}_amd64.AppImage", ctx.version));
    std::fs::create_dir_all(ctx.bundle_dir("appimage")).map_err(|e| e.to_string())?;
    run(Command::new(appimagetool)
        .env("APPIMAGE_EXTRACT_AND_RUN", "1")
        .env("ARCH", "x86_64")
        .arg("--no-appstream")
        .arg("--runtime-file")
        .arg(runtime)
        .arg(&app_dir)
        .arg(&out))?;
    ctx.sign(&out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[cfg(unix)]
    #[test]
    fn package_files_get_fixed_modes() {
        use std::os::unix::fs::PermissionsExt;
        let root = std::env::temp_dir().join(format!("jq-player-modes-{}", std::process::id()));
        std::fs::create_dir_all(root.join("usr/bin")).unwrap();
        std::fs::write(root.join("usr/bin/program"), "").unwrap();
        std::fs::write(root.join("usr/data"), "").unwrap();
        let set = |path: &str, mode| {
            std::fs::set_permissions(root.join(path), std::fs::Permissions::from_mode(mode)).unwrap()
        };
        set("usr/bin", 0o775);
        set("usr/bin/program", 0o775);
        set("usr/data", 0o664);
        normalize_modes(&root).unwrap();
        let mode = |path: &str| std::fs::metadata(root.join(path)).unwrap().permissions().mode() & 0o7777;
        let modes = (mode("usr/bin"), mode("usr/bin/program"), mode("usr/data"));
        std::fs::remove_dir_all(&root).unwrap();
        assert_eq!(modes, (0o755, 0o755, 0o644));
    }

    #[test]
    fn a_pre_release_sorts_before_its_release() {
        assert_eq!(deb_version("0.6.0"), "0.6.0");
        assert_eq!(deb_version("0.6.0-beta.1"), "0.6.0~beta.1");
    }

    #[test]
    fn t64_packages_take_their_earlier_name_as_an_alternative() {
        assert_eq!(
            widen_depends("libasound2t64 (>= 1.0.17), libc6 (>= 2.39), libfoo1t64 | libfoo1"),
            "libasound2t64 (>= 1.0.17) | libasound2 (>= 1.0.17), libc6 (>= 2.39), libfoo1t64 | libfoo1"
        );
    }
}
