//! Headless code-mod authoring and load plan.

use crate::{install_cmd::home_from, HomeArg};
use anyhow::{ensure, Context, Result};
use clap::Subcommand;
use fnv_codemod::{
    discover, resolve, validate_id, DiscoveryOptions, Host, Manifest, Package, Plan, Settings,
};
use fnv_install::{guard_write, plugins::PluginList, Config, GameInstall};
use fnv_vfs::{
    anchored::{relative_names, AnchoredDir},
    Vfs,
};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

mod package;
mod watch;

const TARGET: &str = "wasm32-wasip2";

#[derive(Subcommand)]
pub enum Cmd {
    /// Validate a code-mod manifest, component imports, and lifecycle exports.
    Check { folder: PathBuf },
    /// Show code mods in load order and the reason each disabled mod is off.
    List {
        #[command(flatten)]
        home: HomeArg,
        #[arg(long)]
        data_dir: Option<PathBuf>,
        #[arg(long)]
        codemod: Option<PathBuf>,
        #[arg(long)]
        no_codemods: bool,
    },
    /// Check or install the Rust target for authoring code mods.
    Doctor {
        #[arg(long)]
        install: bool,
    },
    /// Create a standalone project from the hello code mod.
    New { id: String },
    /// Build the guest in release mode and run codemod check on the result.
    Build {
        #[arg(default_value = ".")]
        folder: PathBuf,
    },
    /// Create a reproducible mod-manager ZIP.
    Package {
        folder: PathBuf,
        #[arg(long)]
        out: Option<PathBuf>,
    },
    /// Rebuild and check the guest when the project changes.
    Watch {
        folder: PathBuf,
        #[arg(long)]
        once: bool,
    },
}

pub fn run(cmd: Cmd) -> Result<Value> {
    match cmd {
        Cmd::Check { folder } => check(&folder),
        Cmd::List {
            home,
            data_dir,
            codemod,
            no_codemods,
        } => list(
            &home,
            data_dir,
            DiscoveryOptions {
                dev_override: codemod,
                no_codemods,
            },
        ),
        Cmd::Doctor { install } => doctor(install),
        Cmd::New { id } => scaffold(&id),
        Cmd::Build { folder } => build(&folder),
        Cmd::Package { folder, out } => package::package(&folder, out.as_deref()),
        Cmd::Watch { folder, once } => watch::watch(&folder, once),
    }
}

fn check(folder: &Path) -> Result<Value> {
    let package = Package::open(folder)?;
    let info = Host::new(None, 0, Duration::ZERO)?.check(&package)?;
    Ok(json!({
        "id": package.manifest.id, "api": package.manifest.api,
        "function_prefix": package.manifest.function_prefix,
        "permissions": package.manifest.permissions, "imports": info.imports, "exports": info.exports,
    }))
}

fn list(home: &HomeArg, data_dir: Option<PathBuf>, options: DiscoveryOptions) -> Result<Value> {
    let home = home_from(home)?;
    let data_dir = match data_dir {
        Some(path) => Some(path),
        None => Config::load(&home)?
            .game_dir
            .as_deref()
            .map(GameInstall::open)
            .transpose()?
            .map(|game| game.data),
    };
    let vfs = data_dir
        .as_deref()
        .map(|path| Vfs::open(path, &[]))
        .transpose()?;
    let settings = Settings::read(&home.root)?;
    let plugins = match std::fs::read_to_string(home.plugins_file()) {
        Ok(text) => PluginList::parse(&text)
            .entries
            .into_iter()
            .filter(|plugin| plugin.active)
            .map(|plugin| plugin.name)
            .collect(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(e.into()),
    };
    let found = discover(&home.root, vfs.as_ref(), &options)?;
    let plan = resolve(
        &found,
        &settings,
        &options,
        &Plan::read_order(&home.root)?,
        &plugins,
    );
    Ok(json!({
        "load_order": plan.order, "disabled": plan.disabled,
        "warnings": plan.warnings, "diagnostics": found.diagnostics,
    }))
}

fn doctor(install: bool) -> Result<Value> {
    let rustup = Command::new("rustup").arg("--version").output();
    let present = rustup.is_ok_and(|out| out.status.success());
    if install {
        ensure!(present, "install Rust first from https://rustup.rs/");
        let status = Command::new("rustup")
            .args(["target", "add", TARGET])
            .status()?;
        ensure!(status.success(), "rustup target add {TARGET} failed");
    }
    let target_installed = present
        && Command::new("rustup")
            .args(["target", "list", "--installed"])
            .output()
            .is_ok_and(|out| {
                out.status.success()
                    && String::from_utf8_lossy(&out.stdout)
                        .lines()
                        .any(|line| line == TARGET)
            });
    Ok(json!({
        "rustup": present, "target": TARGET, "target_installed": target_installed,
        "install_rustup_windows": "winget install --id Rustlang.Rustup -e",
        "install_rustup_unix": "curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh",
        "install_target": format!("rustup target add {TARGET}"),
    }))
}

fn scaffold(id: &str) -> Result<Value> {
    validate_id(id)?;
    let folder = std::env::current_dir()?.join(id);
    guard_write(&folder, None)?;
    let template = include_str!("../../../examples/codemods/hello/codemod.toml");
    // Prefix with an ASCII letter and encode hyphens for the script identifier.
    let prefix = format!("Mod_{}_", id.replace('-', "_"));
    let manifest = template
        .replace("\"hello\"", &format!("\"{id}\""))
        .replace("\"Hello\"", &format!("\"{id}\""))
        .replace("Hello_", &prefix);
    Manifest::parse(&manifest)?;
    // The Cargo package name stays fixed. Code mod IDs may begin with a digit
    // or a hyphen, both of which are invalid Cargo package names.
    let guest = include_str!("../../../examples/codemods/hello/src/lib.rs")
        .replace("../../../schemas/codemod/wit", "wit")
        .replace("Hello_", &prefix);
    let files = [
        (
            "Cargo.toml",
            include_str!("../../../examples/codemods/hello/Cargo.toml"),
        ),
        (
            "Cargo.lock",
            include_str!("../../../examples/codemods/hello/Cargo.lock"),
        ),
        ("codemod.toml", &manifest),
        ("src/lib.rs", &guest),
        (
            "wit/world.wit",
            include_str!("../../../schemas/codemod/wit/world.wit"),
        ),
        (
            ".gitignore",
            include_str!("../../../examples/codemods/hello/.gitignore"),
        ),
        (
            "README.md",
            include_str!("../../../examples/codemods/hello/README.md"),
        ),
    ];
    std::fs::create_dir(&folder).with_context(|| folder.display().to_string())?;
    for (path, contents) in files {
        let path = folder.join(path);
        std::fs::create_dir_all(path.parent().context("scaffold has no parent")?)?;
        std::fs::write(path, contents)?;
    }
    Ok(json!({ "id": id, "folder": folder }))
}

fn build(folder: &Path) -> Result<Value> {
    let folder = folder.canonicalize()?;
    let manifest = Manifest::read(&folder)?;
    let relative = Path::new(&manifest.component);
    let anchor = AnchoredDir::open(&folder)?;
    validate_output(&anchor, relative)?;
    guard_write(&folder.join(relative), None)?;
    let Output { stdout, status, .. } = Command::new("cargo")
        .current_dir(&folder)
        .args([
            "build",
            "--target",
            TARGET,
            "--release",
            "--message-format=json-render-diagnostics",
        ])
        .stderr(std::process::Stdio::inherit())
        .output()
        .context("run Cargo for the guest component")?;
    ensure!(
        status.success(),
        "guest build failed; run fnvtool codemod doctor to check the target"
    );
    let root_manifest = folder.join("Cargo.toml").canonicalize()?;
    let mut wasm = Vec::new();
    for line in String::from_utf8_lossy(&stdout).lines() {
        let Ok(message) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if message["reason"] == "compiler-message" {
            if let Some(rendered) = message["message"]["rendered"].as_str() {
                eprint!("{rendered}");
            }
        }
        if message["reason"] != "compiler-artifact" {
            continue;
        }
        let Some(path) = message["manifest_path"].as_str() else {
            continue;
        };
        if Path::new(path).canonicalize().ok().as_ref() != Some(&root_manifest) {
            continue;
        }
        if let Some(files) = message["filenames"].as_array() {
            wasm.extend(
                files
                    .iter()
                    .filter_map(Value::as_str)
                    .filter(|path| path.ends_with(".wasm"))
                    .map(PathBuf::from),
            );
        }
    }
    let [artifact] = wasm.as_slice() else {
        anyhow::bail!("expected one .wasm artifact from the code-mod package")
    };
    let bytes = fnv_codemod::read_bounded_file(artifact, fnv_codemod::MAX_COMPONENT_BYTES)?;
    guard_write(&folder.join(relative), None)?;
    publish_output(&anchor, relative, &bytes)?;
    check(&folder)
}

fn validate_output(root: &AnchoredDir, relative: &Path) -> Result<()> {
    let names = relative_names(relative)?;
    let (leaf, parents) = names.split_last().unwrap();
    match root.walk(parents, false) {
        Ok(parent) => parent.check_destination(leaf)?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    Ok(())
}

fn publish_output(root: &AnchoredDir, relative: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let names = relative_names(relative)?;
    let (leaf, parents) = names.split_last().unwrap();
    let parent = root.walk(parents, true)?;
    parent.publish(leaf, |file| file.write_all(bytes))?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_does_not_create_dirs_through_links_or_touch_the_old_tmp_name() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("mod");
        let outside = temp.path().join("outside");
        std::fs::create_dir(&root).unwrap();
        std::fs::create_dir(&outside).unwrap();
        let junction = root.join("linked");
        let root = root.canonicalize().unwrap();
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &junction).unwrap();
        #[cfg(windows)]
        assert!(Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(junction.components().collect::<PathBuf>())
            .arg(&outside)
            .status()
            .unwrap()
            .success());
        let anchor = AnchoredDir::open(&root).unwrap();
        assert!(
            publish_output(&anchor, Path::new("linked/missing/mod.wasm"), b"unwanted").is_err()
        );
        assert!(!outside.join("missing").exists());
        assert!(publish_output(&anchor, Path::new("linked"), b"unwanted").is_err());
        assert!(
            publish_output(&anchor, Path::new("missing/../../escape.wasm"), b"unwanted").is_err()
        );
        assert!(!root.join("missing").exists());

        let sentinel = outside.join("sentinel");
        std::fs::write(&sentinel, b"preserve").unwrap();
        std::fs::hard_link(&sentinel, root.join("mod.wasm.tmp")).unwrap();
        publish_output(&anchor, Path::new("mod.wasm"), b"first").unwrap();
        publish_output(&anchor, Path::new("mod.wasm"), b"second").unwrap();
        assert_eq!(std::fs::read(root.join("mod.wasm")).unwrap(), b"second");
        assert_eq!(std::fs::read(sentinel).unwrap(), b"preserve");
    }

    #[test]
    fn output_publication_keeps_the_verified_parent() {
        let temp = tempfile::tempdir().unwrap();
        let root = AnchoredDir::open(&temp.path().canonicalize().unwrap()).unwrap();
        let parent = root.walk(&[std::ffi::OsStr::new("nested")], true).unwrap();
        let outside = temp.path().join("outside");
        std::fs::create_dir(&outside).unwrap();
        let nested = temp.path().join("nested");
        let parked = temp.path().join("parked");
        #[cfg(windows)]
        let published = {
            assert!(
                std::fs::rename(&nested, &parked).is_err(),
                "Windows holds the verified directory open"
            );
            nested
        };
        #[cfg(unix)]
        let published = {
            std::fs::rename(&nested, &parked).unwrap();
            std::os::unix::fs::symlink(&outside, &nested).unwrap();
            parked
        };
        parent
            .publish(std::ffi::OsStr::new("mod.wasm"), |file| {
                use std::io::Write;
                file.write_all(b"inside")
            })
            .unwrap();
        assert_eq!(
            std::fs::read(published.join("mod.wasm")).unwrap(),
            b"inside"
        );
        assert!(!outside.join("mod.wasm").exists());
    }
}
