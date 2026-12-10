//! jQ Player's packaging, in place of Tauri's bundler (`cargo xtask bundle [kinds] [--features f]`):
//!
//! - Windows: `nsis` (the installer, `jQ Player_<v>_x64-setup.exe`), `msi` (English and German,
//!   `jQ Player_<v>_x64_<culture>.msi`; not for a pre-release, which an MSI version cannot express), `portable`
//!   (`jQ Player_<v>_x64-portable.exe`, the feature `portable`).
//! - Linux: `deb` (`jq-player_<v>_amd64.deb`), `appimage` (`jq-player_<v>_amd64.AppImage`).
//!
//! Without kinds, all of the system's. It builds the remote page (`npm run build` in `remote/`) and the release
//! program, writes the installer's name into each copy (`marker.rs`, read by the updater), runs the installer tools
//! (downloaded at pinned versions into `target/packaging-tools`, `tools.rs`) and, with the release key in
//! `TAURI_SIGNING_PRIVATE_KEY` (and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`), signs the updater files (`<file>.sig`).
//! Everything lands in `target/release/bundle/<kind>/`, as the Tauri bundler's did (the Build workflow uploads it).

mod linux;
mod marker;
mod sign;
mod tools;
mod windows;

use std::path::{Path, PathBuf};
use std::process::Command;

pub type Result<T = ()> = std::result::Result<T, String>;

/// What a build is about.
pub struct Context {
    /// The repository.
    pub root: PathBuf,
    /// `[workspace.package] version`.
    pub version: String,
    /// Features for jq-app beyond `portable` (`asio`).
    pub features: Vec<String>,
    /// The release key, if the updater files are to be signed.
    pub key: Option<minisign::SecretKey>,
}

impl Context {
    pub fn bundle_dir(&self, kind: &str) -> PathBuf {
        self.root.join("target/release/bundle").join(kind)
    }

    /// A clean folder for `kind`'s intermediate files.
    pub fn work_dir(&self, kind: &str) -> Result<PathBuf> {
        let dir = self.root.join("target/release/bundle-work").join(kind);
        if dir.exists() {
            std::fs::remove_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        }
        std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok(dir)
    }

    pub fn packaging(&self) -> PathBuf {
        self.root.join("crates/jq-app/packaging")
    }

    /// Whether this is a pre-release version (`0.6.0-beta.1`).
    pub fn prerelease(&self) -> bool {
        self.version.contains('-')
    }

    /// Builds the release program with `extra` features; its path.
    pub fn build_program(&self, extra: &[&str]) -> Result<PathBuf> {
        let features: Vec<&str> =
            self.features.iter().map(String::as_str).chain(extra.iter().copied()).collect();
        let mut cargo = Command::new(std::env::var("CARGO").unwrap_or_else(|_| "cargo".into()));
        cargo.current_dir(&self.root).args(["build", "--release", "--locked", "--package", "jq-app"]);
        // Where the program is looked for below, whatever the environment or a configuration says.
        cargo.arg("--target-dir").arg(self.root.join("target"));
        if !features.is_empty() {
            cargo.args(["--features", &features.join(",")]);
        }
        run(&mut cargo)?;
        let exe = self.root.join("target/release").join(format!("jq-player{}", std::env::consts::EXE_SUFFIX));
        if !exe.is_file() {
            return Err(format!("the build left no {}", exe.display()));
        }
        Ok(exe)
    }

    /// Signs `file` into `<file>.sig` if there is a key; without one, a signature of an earlier file goes.
    pub fn sign(&self, file: &Path) -> Result {
        match &self.key {
            Some(key) => sign::sign_file(key, file, &self.version),
            None => {
                eprintln!("not signed (no TAURI_SIGNING_PRIVATE_KEY): {}", file.display());
                sign::remove_signature(file)
            }
        }
    }
}

/// Runs a command, failing if it does. It does not get the release key, which npm's and cargo's build scripts and
/// the installer tools have no business with.
pub fn run(command: &mut Command) -> Result {
    command.env_remove(sign::KEY).env_remove(sign::PASSWORD);
    eprintln!("> {command:?}");
    let status = command.status().map_err(|e| format!("{command:?}: {e}"))?;
    if status.success() { Ok(()) } else { Err(format!("{command:?} failed: {status}")) }
}

/// Copies `from` to `to`, making `to`'s folder.
pub fn copy(from: &Path, to: &Path) -> Result {
    if let Some(dir) = to.parent() {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    }
    std::fs::copy(from, to).map(drop).map_err(|e| format!("{} → {}: {e}", from.display(), to.display()))
}

fn workspace_version(root: &Path) -> Result<String> {
    let manifest = std::fs::read_to_string(root.join("Cargo.toml")).map_err(|e| e.to_string())?;
    let section = manifest.split("[workspace.package]").nth(1).ok_or("no [workspace.package]")?;
    section
        .lines()
        .find_map(|line| line.trim().strip_prefix("version").map(str::trim))
        .and_then(|rest| rest.strip_prefix('='))
        .map(|value| value.trim().trim_matches('"').to_owned())
        .ok_or_else(|| "no workspace version".into())
}

/// The remote page, which the release program embeds.
fn build_page(root: &Path) -> Result {
    let remote = root.join("remote");
    let npm = |args: &[&str]| {
        let mut command = if cfg!(windows) {
            let mut command = Command::new("cmd");
            command.arg("/C").arg("npm");
            command
        } else {
            Command::new("npm")
        };
        command.current_dir(&remote).args(args);
        run(&mut command)
    };
    if !remote.join("node_modules").is_dir() {
        npm(&["ci"])?;
    }
    npm(&["run", "build"])?;
    if !remote.join("dist/index.html").is_file() {
        return Err("the remote page was not built (remote/dist/index.html)".into());
    }
    Ok(())
}

const USAGE: &str = "usage: cargo xtask bundle [nsis] [msi] [portable] [deb] [appimage] [--features <f,…>]";

fn main() {
    if let Err(error) = main_inner() {
        eprintln!("error: {error}");
        std::process::exit(1);
    }
}

fn main_inner() -> Result {
    let mut args = std::env::args().skip(1);
    if args.next().as_deref() != Some("bundle") {
        return Err(USAGE.into());
    }
    let (mut kinds, mut features) = (Vec::new(), Vec::new());
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--features" => features
                .extend(args.next().ok_or(USAGE)?.split(',').filter(|f| !f.is_empty()).map(str::to_owned)),
            "nsis" | "msi" | "portable" | "deb" | "appimage" => kinds.push(arg),
            _ => return Err(USAGE.into()),
        }
    }
    if kinds.is_empty() {
        let all: &[&str] = if cfg!(windows) { &["nsis", "msi", "portable"] } else { &["deb", "appimage"] };
        kinds = all.iter().map(|kind| (*kind).to_owned()).collect();
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
    let root = root.canonicalize().map_err(|e| e.to_string())?;
    let root = PathBuf::from(root.to_string_lossy().trim_start_matches(r"\\?\"));
    let ctx = Context { version: workspace_version(&root)?, features, key: sign::key_from_env()?, root };
    build_page(&ctx.root)?;
    // The portable build first: the others' build takes the same file's place.
    if kinds.iter().any(|kind| kind == "portable") {
        windows::portable(&ctx)?;
    }
    let installers: Vec<&String> = kinds.iter().filter(|kind| *kind != "portable").collect();
    if installers.is_empty() {
        return Ok(());
    }
    let program = ctx.build_program(&[])?;
    for kind in installers {
        match kind.as_str() {
            "nsis" => windows::nsis(&ctx, &program)?,
            "msi" if ctx.prerelease() => eprintln!("no MSI for the pre-release {}", ctx.version),
            "msi" => windows::msi(&ctx, &program)?,
            "deb" => linux::deb(&ctx, &program)?,
            "appimage" => linux::appimage(&ctx, &program)?,
            _ => unreachable!(),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_workspace_version() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("..");
        let version = workspace_version(&root).unwrap();
        assert_eq!(version, env!("CARGO_PKG_VERSION"));
    }
}
