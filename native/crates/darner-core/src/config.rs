//! Where the user's files live: under the one isolated Indica Native root
//! (`%LOCALAPPDATA%\IndicaNative`, or an absolute `INDICA_ROOT` for tests).
//! Portable `<exe>\data`/`cache` folders and legacy storage variables are not
//! consulted; `DARNER_GAME_DIR` stays a read-only input naming the game.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result};

use crate::policy::ensure_outside_repo;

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
        let env_path = |k: &str| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
        let roots = crate::paths::Roots::resolve()?;
        Ok(Config { game_dir: env_path("DARNER_GAME_DIR"), cache_dir: roots.cache_dir(), data_dir: roots.data_dir() })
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

fn subdir(root: &Path, sub: &str) -> Result<PathBuf> {
    let dir = root.join(sub);
    ensure_outside_repo(&dir)?;
    std::fs::create_dir_all(&dir).with_context(|| format!("creating {}", dir.display()))?;
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Roots;
    use crate::Scratch;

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
    fn storage_folders_inside_the_source_tree_are_refused() {
        let inside = Path::new(env!("CARGO_MANIFEST_DIR")).join("never-created");
        let config = Config { game_dir: None, cache_dir: inside.clone(), data_dir: inside.clone() };
        assert!(config.data_subdir("x").is_err());
        assert!(config.cache_subdir("y").is_err());
        assert!(!inside.exists());
    }
}