//! Where the user's files live: under the one isolated Indica Native root
//! (`%LOCALAPPDATA%\IndicaNative`, or an absolute `INDICA_ROOT` for tests).
//! Portable `<exe>\data`/`cache` folders and legacy storage variables are not
//! consulted; `DARNER_GAME_DIR` stays a read-only input naming the game.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};

use crate::policy::ensure_outside_repo;

/// Internal restart-only data folder for the benchmark's copy under
/// `<root>\data\benchmark` (`native/crates/darner-pc/src/scene/bench.rs`). It
/// never selects another storage root, cache, logs or config; any other path
/// is refused.
pub const BENCH_DATA_ENV: &str = "INDICA_BENCHMARK_DATA";

#[derive(Debug, Default, Clone)]
pub struct Config {
    /// The user's dump of the title (`DARNER_GAME_DIR`, read-only input).
    pub game_dir: Option<PathBuf>,
    /// Root for all derived data (`<root>\cache`). Always outside the
    /// repository.
    pub cache_dir: PathBuf,
    /// What titles write and must keep, persistent local storage
    /// (`<root>\data`). Never inside the cache, which may be deleted at
    /// any time.
    pub data_dir: PathBuf,
}

impl Config {
    /// Loads configuration from the isolated root and the read-only game input.
    pub fn load() -> Result<Self> {
        Self::load_with(|k| std::env::var_os(k))
    }

    fn load_with(get: impl Fn(&str) -> Option<OsString>) -> Result<Self> {
        let env_path = |k: &str| get(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let roots = crate::paths::Roots::resolve_with(|k| get(k))?;
        let data_dir = match env_path(BENCH_DATA_ENV) {
            Some(dir) => benchmark_data_dir(&roots, &dir)?,
            None => roots.data_dir(),
        };
        Ok(Config { game_dir: env_path("DARNER_GAME_DIR"), cache_dir: roots.cache_dir(), data_dir })
    }

    /// Returns `<cache>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn cache_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.cache_dir, sub)
    }

    /// Returns `<data>/<sub>`, creating it, after checking that it is outside the source tree.
    pub fn data_subdir(&self, sub: &str) -> Result<PathBuf> {
        subdir(&self.data_dir, sub)
    }
}

/// The benchmark run may play only in the existing copy at
/// `<root>\data\benchmark`, never an arbitrary or relative folder.
fn benchmark_data_dir(roots: &crate::paths::Roots, dir: &Path) -> Result<PathBuf> {
    if !dir.is_absolute() {
        bail!("{BENCH_DATA_ENV} must be an absolute path, not {}", dir.display());
    }
    let expected = roots.data_dir().join("benchmark");
    let canon = |p: &Path| std::fs::canonicalize(p).with_context(|| format!("resolving {}", p.display()));
    if canon(dir)? != canon(&expected)? {
        bail!("{BENCH_DATA_ENV} may only name the benchmark copy {}", expected.display());
    }
    Ok(expected)
}

fn subdir(root: &Path, sub: &str) -> Result<PathBuf> {
    let dir = root.join(sub);
    ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Scratch;
    use crate::paths::Roots;
    use std::collections::BTreeMap;

    fn env_of(pairs: &[(&str, String)]) -> impl Fn(&str) -> Option<OsString> + use<> {
        let map: BTreeMap<String, OsString> = pairs.iter().map(|(k, v)| ((*k).to_owned(), OsString::from(v))).collect();
        move |k| map.get(k).cloned()
    }

    #[test]
    fn the_native_config_uses_the_isolated_root_layout() {
        let root = Scratch::new("config-root");
        let roots = Roots::at(&root.0).unwrap();
        let config = Config {
            game_dir: None,
            cache_dir: roots.cache_dir(),
            data_dir: roots.data_dir(),
        };
        assert_eq!(config.data_dir, root.0.join("data"));
        assert_eq!(config.cache_dir, root.0.join("cache"));
        assert!(config.data_subdir("7952987A").unwrap().starts_with(root.0.join("data")));
        assert!(config.cache_subdir("pipelines").unwrap().starts_with(root.0.join("cache")));
    }

    #[test]
    fn the_benchmark_restart_may_only_use_the_root_data_benchmark_copy() {
        let root = Scratch::new("config-bench");
        let base = root.0.to_string_lossy().into_owned();
        let data = root.0.join("data");
        let copy = data.join("benchmark");
        std::fs::create_dir_all(&copy).unwrap();
        let legacy = root.0.join("legacy-data").to_string_lossy().into_owned();
        let get = env_of(&[
            ("INDICA_ROOT", base.clone()),
            (BENCH_DATA_ENV, copy.to_string_lossy().into_owned()),
            ("DARNER_DATA_DIR", legacy.clone()),
        ]);
        let config = Config::load_with(&get).unwrap();
        assert_eq!(config.data_dir, copy, "the restart-only copy leaves cache and root alone");
        assert_eq!(config.cache_dir, root.0.join("cache"));
        assert_eq!(config.game_dir, None);
        assert_eq!(config.data_subdir("7952987A").unwrap(), copy.join("7952987A"));
        // Without the internal benchmark override, legacy DARNER_DATA_DIR still chooses nothing.
        let get = env_of(&[("INDICA_ROOT", base.clone()), ("DARNER_DATA_DIR", legacy)]);
        let config = Config::load_with(&get).unwrap();
        assert_eq!(config.data_dir, data);
        // Any other folder, a relative path or a missing copy is refused.
        let other = root.0.join("other");
        std::fs::create_dir_all(&other).unwrap();
        for bad in [
            other.to_string_lossy().into_owned(),
            "relative\\benchmark".to_owned(),
            data.join("missing").to_string_lossy().into_owned(),
        ] {
            let get = env_of(&[("INDICA_ROOT", base.clone()), (BENCH_DATA_ENV, bad.clone())]);
            assert!(Config::load_with(&get).is_err(), "{bad}");
        }
        std::fs::remove_dir_all(&root.0).unwrap();
    }

    #[test]
    fn storage_folders_inside_the_source_tree_are_refused() {
        let inside = Path::new(env!("CARGO_MANIFEST_DIR")).join("never-created");
        let config = Config { game_dir: None, cache_dir: inside.clone(), data_dir: inside.clone() };
        assert!(config.data_subdir("x").is_err());
        assert!(config.cache_subdir("y").is_err());
        assert!(!inside.exists());
    }
}