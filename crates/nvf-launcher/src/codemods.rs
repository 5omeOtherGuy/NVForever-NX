//! Repository catalogs and the launcher-owned code-mod install boundary.

mod install;
pub(crate) use install::lock as lock_home;
mod version;
pub(crate) mod view;

use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::sync::LazyLock;

use serde::{Deserialize, Serialize};
use ureq::http::Uri;

const OFFICIAL: &str = "LootJunkieAzza/NVForever-Codemods";
const INDEX: &str = "codemods-index.json";
const SUMS: &str = "SHA256SUMS.txt";
const MAX_METADATA: u64 = 1024 * 1024;
const MAX_DOWNLOAD: u64 = 32 * 1024 * 1024;
const API: &str = "0.1";

const PERMISSIONS: &[(&str, &str)] = &[
    ("game.read", "Reads the game world"),
    ("game.write", "Changes the game world"),
    ("events", "Reacts to game events"),
    ("script.functions", "Adds script functions"),
    ("hooks", "Changes game rules"),
    ("save", "Keeps data in your saves"),
    ("config", "Has settings"),
    ("ui", "Changes menus and the HUD"),
    ("visual.bones", "Moves character bones (looks only)"),
    ("visual.nif-data", "Reads model data"),
    ("visual.world", "Looks at the world around actors"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SourceTrust {
    OfficialVerified,
    ThirdParty,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(try_from = "String", into = "String")]
struct Repo(String);

impl TryFrom<String> for Repo {
    type Error = String;

    fn try_from(value: String) -> Result<Self, String> {
        let valid = value.split_once('/').is_some_and(|(owner, name)| {
            token(owner, 39) && token(name, 100) && !name.to_ascii_lowercase().ends_with(".git")
        });
        if !valid {
            return Err("Enter a GitHub repository as owner/repo.".into());
        }
        Ok(Self(value))
    }
}

impl From<Repo> for String {
    fn from(value: Repo) -> Self {
        value.0
    }
}

impl Repo {
    fn matches(&self, other: &Self) -> bool {
        self.0.eq_ignore_ascii_case(&other.0)
    }

    fn trust(&self) -> SourceTrust {
        if self.0.eq_ignore_ascii_case(OFFICIAL) {
            SourceTrust::OfficialVerified
        } else {
            SourceTrust::ThirdParty
        }
    }

    fn verified(&self) -> bool {
        self.trust() == SourceTrust::OfficialVerified
    }

    fn url(&self) -> String {
        format!("https://github.com/{}", self.0)
    }

    fn asset(&self, tag: &str, file: &str) -> String {
        format!("{}/releases/download/{tag}/{file}", self.url())
    }

    fn release_path<'a>(&self, url: &'a str) -> Option<(&'a str, &'a str)> {
        let (repo, tail) = url
            .strip_prefix("https://github.com/")?
            .split_once("/releases/download/")?;
        if !repo.eq_ignore_ascii_case(&self.0) {
            return None;
        }
        tail.split_once('/')
    }

    fn is_release_asset(&self, url: &str, tag: &str, file: &str) -> bool {
        self.release_path(url) == Some((tag, file))
    }

    fn check_asset_url(&self, url: &str, tag: &str) -> Result<(), String> {
        let file = url.rsplit('/').next().unwrap_or_default();
        if !token(tag, 128)
            || !token(file, 180)
            || !file.ends_with(".zip")
            || !self.is_release_asset(url, tag, file)
        {
            return Err(format!("Invalid GitHub release asset URL for {}.", self.0));
        }
        Ok(())
    }
}

fn token(s: &str, max: usize) -> bool {
    !s.is_empty()
        && s.len() <= max
        && s != "."
        && s != ".."
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
}

fn valid_id(id: &str) -> bool {
    (3..=40).contains(&id.len())
        && id
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
}

fn https_uri(url: &str) -> Option<Uri> {
    if url
        .bytes()
        .any(|c| c.is_ascii_control() || b"\\#".contains(&c))
    {
        return None;
    }
    let uri: Uri = url.parse().ok()?;
    let authority = uri.authority()?;
    if uri.scheme_str() != Some("https")
        || authority.as_str().contains('@')
        || !authority.host().split('.').all(|label| {
            !label.is_empty()
                && label
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'-')
        })
    {
        return None;
    }
    Some(uri)
}

fn add_source(input: &str) -> Result<Repo, String> {
    let input = input.trim();
    let query = if let Some(query) = input.strip_prefix("nvforever://add-source?") {
        query
    } else if input.starts_with("https://") {
        let uri = https_uri(input).filter(|uri| uri.path() == "/add-source");
        if uri.is_none() {
            return Err("Use an HTTPS /add-source link.".into());
        }
        input
            .split_once('?')
            .map(|(_, query)| query)
            .unwrap_or_default()
    } else {
        return input.to_owned().try_into();
    };
    let repo = query.strip_prefix("github=").unwrap_or_default();
    // The only encoded character needed by this query is the repository separator.
    repo.replace("%2F", "/").replace("%2f", "/").try_into()
}

pub(crate) fn cli_source(
    args: impl IntoIterator<Item = std::ffi::OsString>,
) -> Option<Result<String, String>> {
    let mut args = args.into_iter();
    let mut source = None;
    while let Some(arg) = args.next() {
        if arg != "--add-source" {
            continue;
        }
        if source.is_some() {
            return Some(Err("Use --add-source once.".into()));
        }
        let Some(value) = args.next().and_then(|s| s.into_string().ok()) else {
            return Some(Err(
                "Provide a repository or Add Source link after --add-source.".into(),
            ));
        };
        source = Some(add_source(&value).map(String::from));
    }
    source
}

#[derive(Debug, Clone, Copy, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
enum Tier {
    Visual,
    Gameplay,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Requirement {
    id: String,
    version: String,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
struct Load {
    requires: Vec<Requirement>,
    after: Vec<String>,
    plugins: Vec<String>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
#[serde(default, deny_unknown_fields)]
struct Limits {
    #[serde(rename = "memory-mb")]
    memory_mb: u32,
}

impl Default for Limits {
    fn default() -> Self {
        Self { memory_mb: 32 }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq, Eq)]
struct ManifestInfo {
    name: String,
    version: String,
    api: String,
    component: String,
    description: String,
    authors: Vec<String>,
    license: String,
    #[serde(rename = "function-prefix")]
    function_prefix: String,
    #[serde(default)]
    permissions: BTreeSet<String>,
    #[serde(default)]
    limits: Limits,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Manifest {
    id: String,
    #[serde(flatten)]
    info: ManifestInfo,
    #[serde(default)]
    load: Load,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
struct Release {
    #[serde(flatten)]
    info: ManifestInfo,
    requires: Vec<Requirement>,
    after: Vec<String>,
    plugins: Vec<String>,
    tier: Tier,
    tag: String,
    download_url: String,
    sha256: String,
    size_bytes: u64,
    changelog: String,
}

impl Release {
    fn compatible(&self) -> bool {
        self.info.api == API
    }

    fn validate(&self, repo: &Repo) -> Result<(), String> {
        let info = &self.info;
        let script_prefix = info.function_prefix.as_bytes();
        let valid_prefix = script_prefix
            .first()
            .is_some_and(|c| c.is_ascii_alphabetic() || *c == b'_')
            && script_prefix
                .iter()
                .all(|c| c.is_ascii_alphanumeric() || *c == b'_');
        if version::Version::parse(&info.version).is_none()
            || !version::api_syntax(&info.api)
            || [info.name.as_str(), &info.description, &info.license]
                .iter()
                .any(|s| s.trim().is_empty())
            || info.authors.is_empty()
            || info.authors.iter().any(|s| s.trim().is_empty())
            || !valid_prefix
            || install::component_path(&info.component).is_none()
            || info
                .permissions
                .iter()
                .any(|p| !PERMISSIONS.iter().any(|(token, _)| p == token))
            || self
                .requires
                .iter()
                .any(|r| !valid_id(&r.id) || version::Requirement::parse(&r.version).is_none())
            || self.after.iter().any(|id| !valid_id(id))
            || self
                .plugins
                .iter()
                .any(|name| !install::safe_leaf(name) || !fnv_install::plugins::is_plugin(name))
            || !valid_hash(&self.sha256)
            || !(1..=MAX_DOWNLOAD).contains(&self.size_bytes)
        {
            return Err(format!("Invalid release metadata for {}.", info.name));
        }
        repo.check_asset_url(&self.download_url, &self.tag)
    }

    fn file(&self) -> &str {
        self.download_url.rsplit('/').next().unwrap_or_default()
    }
}

#[derive(Debug, Deserialize)]
struct Entry {
    id: String,
    #[serde(flatten)]
    current: Release,
    #[serde(default)]
    previous_versions: Vec<Release>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    schema_version: u32,
    source_id: String,
    name: String,
    repo: Repo,
    homepage: String,
    generated_at: String,
    mods: Vec<Entry>,
}

impl Catalog {
    fn parse(bytes: &[u8], source: &Repo) -> Result<Self, String> {
        if bytes.len() as u64 > MAX_METADATA {
            return Err("Code-mod index exceeds its size limit.".into());
        }
        let catalog: Self =
            serde_json::from_slice(bytes).map_err(|e| format!("Invalid code-mod index: {e}"))?;
        if catalog.schema_version != 1
            || !catalog.repo.matches(source)
            || !valid_id(&catalog.source_id)
            || catalog.name.trim().is_empty()
            || !valid_timestamp(&catalog.generated_at)
            || https_uri(&catalog.homepage).is_none()
        {
            return Err(
                "Unsupported index version, repository mismatch, or invalid source metadata."
                    .into(),
            );
        }
        let mut ids = BTreeSet::new();
        let mut assets = BTreeSet::new();
        for entry in &catalog.mods {
            if !valid_id(&entry.id) || !ids.insert(&entry.id) {
                return Err(format!("Invalid or duplicate mod ID: {}", entry.id));
            }
            let mut versions = BTreeSet::new();
            for release in std::iter::once(&entry.current).chain(&entry.previous_versions) {
                release.validate(&catalog.repo)?;
                if !versions.insert(&release.info.version)
                    || !assets.insert((&release.tag, release.file()))
                {
                    return Err(format!("Duplicate release in the index for {}.", entry.id));
                }
                if version::compare(&release.info.version, &entry.current.info.version)
                    .is_some_and(|o| o.is_gt())
                {
                    return Err(format!(
                        "Historical release is newer than the current release for {}.",
                        entry.id
                    ));
                }
            }
        }
        Ok(catalog)
    }
}

// Catalogs use UTC with seconds (no fractional seconds or offsets).
fn valid_timestamp(value: &str) -> bool {
    let s = value.as_bytes();
    if s.len() != 20 || [4, 7, 10, 13, 16, 19].map(|i| s[i]) != *b"--T::Z" {
        return false;
    }
    let Some((year, month, day, hour, minute, second)) = (|| {
        let n = |r| {
            std::str::from_utf8(s.get(r)?).ok().and_then(|s| {
                s.bytes()
                    .all(|c| c.is_ascii_digit())
                    .then(|| s.parse::<u32>().ok())
                    .flatten()
            })
        };
        Some((
            n(0..4)?,
            n(5..7)?,
            n(8..10)?,
            n(11..13)?,
            n(14..16)?,
            n(17..19)?,
        ))
    })() else {
        return false;
    };
    let days = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 => {
            28 + u32::from(
                year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400)),
            )
        }
        _ => 0,
    };
    year > 0 && (1..=days).contains(&day) && hour < 24 && minute < 60 && second < 60
}

fn valid_hash(s: &str) -> bool {
    s.len() == 64
        && s.bytes()
            .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

fn parse_sums(bytes: &[u8]) -> Result<BTreeMap<&str, &str>, String> {
    if bytes.len() as u64 > MAX_METADATA {
        return Err("Checksum file exceeds its size limit.".into());
    }
    let text = std::str::from_utf8(bytes).map_err(|e| e.to_string())?;
    let mut sums = BTreeMap::new();
    for line in text.lines() {
        let (hash, file) = line
            .split_once("  ")
            .or_else(|| line.split_once(" *"))
            .ok_or("Malformed SHA256SUMS.txt line.")?;
        if !valid_hash(hash) || !token(file, 180) || sums.insert(file, hash).is_some() {
            return Err("Invalid or duplicate SHA256SUMS.txt entry.".into());
        }
    }
    Ok(sums)
}

static AGENT: LazyLock<ureq::Agent> = LazyLock::new(|| {
    let tls = ureq::tls::TlsConfig::builder()
        .provider(ureq::tls::TlsProvider::NativeTls)
        .root_certs(ureq::tls::RootCerts::PlatformVerifier)
        .build();
    ureq::Agent::config_builder()
        .tls_config(tls)
        .timeout_global(Some(std::time::Duration::from_secs(35)))
        .https_only(true)
        .max_redirects(0)
        .user_agent(concat!("NVForever-Launcher/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
});

fn redirect(repo: &Repo, from: &str, to: &str, file: &str) -> Result<String, String> {
    let to = if to.starts_with('/') && !to.starts_with("//") {
        format!("https://github.com{to}")
    } else {
        to.to_string()
    };
    let uri = https_uri(&to).ok_or("Unsafe release redirect.")?;
    let latest = format!("{}/releases/latest/download/{file}", repo.url());
    let direct_asset = |url: &str| {
        repo.release_path(url)
            .is_some_and(|(tag, name)| token(tag, 128) && name == file)
    };
    // GitHub may resolve latest to a tag, then serve the file from its release CDN.
    // The signed CDN URL is terminal; any redirection by that host fails.
    if (from == latest && direct_asset(&to))
        || ((from == latest || direct_asset(from))
            && uri
                .authority()
                .is_some_and(|a| a.as_str() == "release-assets.githubusercontent.com")
            && uri.path().starts_with("/github-production-release-asset/")
            && uri.query().is_some())
    {
        Ok(to)
    } else {
        Err("Release redirect left the selected GitHub repository or its asset server.".into())
    }
}

fn fetch(repo: &Repo, mut url: String, file: &str, cap: u64) -> Result<Vec<u8>, String> {
    for _ in 0..3 {
        let mut response = AGENT.get(&url).call().map_err(|e| match e {
            ureq::Error::StatusCode(code) => {
                format!("GitHub returned HTTP {code} for {} ({file}).", repo.0)
            }
            _ => format!("Could not download {file} from {}.", repo.0),
        })?;
        if response.status().is_redirection() {
            let location = response
                .headers()
                .get("location")
                .and_then(|h| h.to_str().ok())
                .ok_or("Missing GitHub redirect destination.")?;
            url = redirect(repo, &url, location, file)?;
            continue;
        }
        if response.status() != 200 {
            return Err(format!("Unexpected download status {}.", response.status()));
        }
        let mut bytes = Vec::new();
        response
            .body_mut()
            .as_reader()
            .take(cap + 1)
            .read_to_end(&mut bytes)
            .map_err(|e| e.to_string())?;
        if bytes.len() as u64 > cap {
            return Err(format!("{file} exceeds its download size limit."));
        }
        return Ok(bytes);
    }
    Err("Too many GitHub release redirects.".into())
}

fn fetch_catalog(repo: &Repo) -> Result<Catalog, String> {
    let bytes = fetch(
        repo,
        format!("{}/releases/latest/download/{INDEX}", repo.url()),
        INDEX,
        MAX_METADATA,
    )?;
    Catalog::parse(&bytes, repo)
}

#[cfg(test)]
mod tests;
