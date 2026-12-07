use crate::files::{read_bounded_file, MAX_MANIFEST_BYTES};
use anyhow::{bail, ensure, Context, Result};
use semver::{Version, VersionReq};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::path::{Component, Path};

pub const API_VERSION: &str = "0.1";
const DEFAULT_MEMORY_MB: u32 = 32;
const MAX_MEMORY_MB: u32 = 256;

const PERMISSIONS: &[&str] = &[
    "game.read",
    "game.write",
    "events",
    "script.functions",
    "hooks",
    "save",
    "config",
    "ui",
    "visual.bones",
    "visual.nif-data",
    "visual.world",
];

#[derive(Debug, Deserialize)]
#[serde(rename_all = "kebab-case", deny_unknown_fields)]
pub struct Manifest {
    pub id: String,
    pub name: String,
    pub version: Version,
    pub api: String,
    pub component: String,
    pub authors: Vec<String>,
    pub license: String,
    pub description: String,
    #[serde(default)]
    pub permissions: BTreeSet<String>,
    pub function_prefix: String,
    #[serde(default)]
    pub load: Load,
    #[serde(default)]
    pub limits: Limits,
}

#[derive(Debug, Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Load {
    pub after: Vec<String>,
    pub requires: Vec<Requirement>,
    pub plugins: Vec<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Requirement {
    pub id: String,
    pub version: VersionReq,
}

#[derive(Debug, Deserialize)]
#[serde(default, rename_all = "kebab-case", deny_unknown_fields)]
pub struct Limits {
    memory_mb: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            memory_mb: DEFAULT_MEMORY_MB,
        }
    }
}

impl Limits {
    pub fn memory_bytes(&self) -> usize {
        self.memory_mb.clamp(1, MAX_MEMORY_MB) as usize * 1024 * 1024
    }
}

pub fn validate_id(id: &str) -> Result<()> {
    ensure!(
        (3..=40).contains(&id.len())
            && id
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-'),
        "code-mod ID {id:?} must match [a-z0-9-]{{3,40}}"
    );
    Ok(())
}

impl Manifest {
    pub fn read(folder: &Path) -> Result<Self> {
        let folder = folder.canonicalize()?;
        let path = folder.join("codemod.toml").canonicalize()?;
        ensure!(
            path.starts_with(&folder),
            "manifest resolves outside its code-mod folder"
        );
        let bytes = read_bounded_file(&path, MAX_MANIFEST_BYTES)
            .with_context(|| path.display().to_string())?;
        Self::parse(std::str::from_utf8(&bytes)?).with_context(|| path.display().to_string())
    }

    pub fn parse(toml: &str) -> Result<Self> {
        let manifest: Self = toml::from_str(toml)?;
        validate_id(&manifest.id)?;
        ensure!(
            manifest.api == API_VERSION,
            "unsupported code-mod API {}",
            manifest.api
        );
        for (key, value) in [
            ("name", &manifest.name),
            ("license", &manifest.license),
            ("description", &manifest.description),
        ] {
            ensure!(!value.trim().is_empty(), "{key} must be nonempty");
        }
        ensure!(
            !manifest.authors.is_empty() && manifest.authors.iter().all(|a| !a.trim().is_empty()),
            "authors must contain at least one nonempty name"
        );
        let mut prefix = manifest.function_prefix.bytes();
        ensure!(
            prefix
                .next()
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'_')
                && prefix.all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "function-prefix must be a script identifier"
        );
        let path = Path::new(&manifest.component);
        ensure!(
            !manifest.component.contains([':', '\\'])
                && path.components().all(|p| matches!(p, Component::Normal(_)))
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("wasm")),
            "component must be a relative .wasm path inside the mod folder"
        );
        for permission in &manifest.permissions {
            if !PERMISSIONS.contains(&permission.as_str()) {
                bail!("unknown permission {permission:?}");
            }
        }
        for id in manifest
            .load
            .after
            .iter()
            .chain(manifest.load.requires.iter().map(|r| &r.id))
        {
            validate_id(id)?;
        }
        Ok(manifest)
    }
}
