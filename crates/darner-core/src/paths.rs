//! The one per-user root Indica Native keeps its files in.
//!
//! Production uses `%LOCALAPPDATA%\IndicaNative`; tests and review use an
//! absolute `INDICA_ROOT`. Legacy storage variables (`DARNER_HOME`,
//! `DARNER_DATA_DIR`, `DARNER_CACHE_DIR`, `DARNER_PIPELINE_CACHE_DIR`, folder
//! picks and moves) are deliberately ignored: there is no migration, fallback
//! or sharing with Darner, Indica, Coroq, Sativa, larp or game folders.

use std::ffi::OsString;
use std::path::{Component, Path, PathBuf};

use anyhow::{Context, Result, bail};

/// The folder under `%LOCALAPPDATA%` (or the platform data base) that belongs
/// to Indica Native alone.
pub const APP_DIR: &str = "IndicaNative";
/// The only environment variable that changes where storage lives.
pub const ROOT_ENV: &str = "INDICA_ROOT";
/// Legacy variables that must never choose a storage directory.
pub const IGNORED_STORAGE_ENV: [&str; 8] = [
    "DARNER_HOME",
    "DARNER_DATA_DIR",
    "DARNER_CACHE_DIR",
    "DARNER_PIPELINE_CACHE_DIR",
    "DARNER_CONTROLS_INI",
    "DARNER_MNK_BINDINGS",
    "MOVE_HOME_FROM",
    "MOVE_CACHE_FROM",
];

/// The resolved root and the fixed layout below it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Roots {
    root: PathBuf,
}

impl Roots {
    /// Resolves the root from the current process environment.
    pub fn resolve() -> Result<Self> {
        Self::resolve_with(|key| std::env::var_os(key))
    }

    /// Resolves the root from an injected environment lookup (for tests).
    pub fn resolve_with(get: impl Fn(&str) -> Option<OsString>) -> Result<Self> {
        let root = match get(ROOT_ENV) {
            Some(value) if !value.is_empty() => {
                let path = PathBuf::from(value);
                if !path.is_absolute() {
                    bail!("{ROOT_ENV} must be an absolute path, not {}", path.display());
                }
                validate_override(&path)?;
                path
            }
            _ => default_root(|key| get(key))?,
        };
        Ok(Roots { root: normalize_lexically(&root) })
    }

    /// Uses an explicit root (tests or maintenance), validating it like `INDICA_ROOT`.
    pub fn at(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        if !root.is_absolute() {
            bail!("the storage root must be absolute, not {}", root.display());
        }
        validate_override(&root)?;
        Ok(Roots { root: normalize_lexically(&root) })
    }

    /// The root itself.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Persistent user data: title `settings.ini`, saves, profiles, trainer.
    pub fn data_dir(&self) -> PathBuf {
        self.root.join("data")
    }

    /// Disposable derived data: pipeline caches, unpacked images.
    pub fn cache_dir(&self) -> PathBuf {
        self.root.join("cache")
    }

    /// Extracted or generated runtime files.
    pub fn runtime_dir(&self) -> PathBuf {
        self.root.join("runtime")
    }

    /// The game's extracted/embedded runtime folder (the old `native` folder).
    pub fn native_runtime_dir(&self) -> PathBuf {
        self.runtime_dir().join("native")
    }

    /// Logs, including play, preload, native and zip logs.
    pub fn logs_dir(&self) -> PathBuf {
        self.root.join("logs")
    }

    /// Root-local configuration: F1 storage picks, keybinds, TrueKeys files.
    pub fn config_dir(&self) -> PathBuf {
        self.root.join("config")
    }

    /// Explicit vendor SDK fetches only.
    pub fn downloads_dir(&self) -> PathBuf {
        self.root.join("downloads")
    }

    /// Save share exports, imports and backups.
    pub fn exports_dir(&self) -> PathBuf {
        self.root.join("exports")
    }

    /// Default screenshots.
    pub fn screenshots_dir(&self) -> PathBuf {
        self.root.join("screenshots")
    }

    /// Optional root-local mods (reserved until N6; never auto-loaded in N2).
    pub fn mods_dir(&self) -> PathBuf {
        self.root.join("mods")
    }

    /// Future plugin root (reserved; no loader in N2).
    pub fn plugins_dir(&self) -> PathBuf {
        self.root.join("plugins")
    }

    /// Future Kerosene plugin folder (reserved; never loaded in N2).
    pub fn kerosene_dir(&self) -> PathBuf {
        self.plugins_dir().join("kerosene")
    }

    /// Future Kerosene independent settings folder (reserved; never loaded in N2).
    pub fn kerosene_config_dir(&self) -> PathBuf {
        self.config_dir().join("kerosene")
    }

    /// `truekeys.ini` and TrueKeys status/log/backup files.
    pub fn truekeys_dir(&self) -> PathBuf {
        self.config_dir()
    }

    /// Whether this root overlaps `other` in either direction.
    pub fn overlaps(&self, other: &Path) -> bool {
        within(&self.root, other) || within(other, &self.root)
    }

    /// Every directory of the fixed layout, under the root.
    pub fn all_dirs(&self) -> Vec<(&'static str, PathBuf)> {
        vec![
            ("data", self.data_dir()),
            ("cache", self.cache_dir()),
            ("runtime", self.runtime_dir()),
            ("logs", self.logs_dir()),
            ("config", self.config_dir()),
            ("downloads", self.downloads_dir()),
            ("exports", self.exports_dir()),
            ("screenshots", self.screenshots_dir()),
            ("mods", self.mods_dir()),
            ("plugins", self.plugins_dir()),
        ]
    }
}

fn validate_override(root: &Path) -> Result<()> {
    if root.components().any(|c| matches!(c, Component::CurDir | Component::ParentDir)) {
        bail!("the storage root must not contain '.' or '..': {}", root.display());
    }
    crate::policy::ensure_outside_repo(root)
        .with_context(|| format!("storage root {} is not allowed", root.display()))?;
    Ok(())
}

fn default_root(get: impl Fn(&str) -> Option<OsString>) -> Result<PathBuf> {
    let nonempty = |key: &str| get(key).filter(|value| !value.is_empty());
    let base = nonempty("LOCALAPPDATA")
        .or_else(|| nonempty("XDG_DATA_HOME"))
        .map(PathBuf::from)
        .or_else(|| nonempty("HOME").map(|home| PathBuf::from(home).join(".local").join("share")))
        .context("cannot determine a user data folder; set INDICA_ROOT")?;
    Ok(base.join(APP_DIR))
}

fn normalize_lexically(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

fn resolved(path: &Path) -> PathBuf {
    let absolute = match std::fs::canonicalize(path) {
        Ok(canon) => canon,
        Err(_) => std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf()),
    };
    normalize_lexically(&absolute)
}

fn within(path: &Path, root: &Path) -> bool {
    let (path, root) = (resolved(path), resolved(root));
    let path = path.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    let root = root.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
    path == root || path.starts_with(&format!("{}\\", root.trim_end_matches('\\')))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::fs;

    fn env(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<OsString> {
        let map: BTreeMap<String, OsString> = pairs.iter().map(|(k, v)| ((*k).to_owned(), OsString::from(v))).collect();
        move |key| map.get(key).cloned()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("indica-paths-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_default_root_is_localappdata_indicanative() {
        let base = scratch("default");
        let roots = Roots::resolve_with(env(&[("LOCALAPPDATA", base.to_str().unwrap())])).unwrap();
        let root = roots.root();
        assert_eq!(root, base.join("IndicaNative"));
        assert!(root.ends_with("IndicaNative"));
        assert!(!root.ends_with("Indica"));
        assert!(!root.ends_with("darner"));
        assert_eq!(roots.data_dir(), root.join("data"));
        assert_eq!(roots.cache_dir(), root.join("cache"));
        assert_eq!(roots.runtime_dir(), root.join("runtime"));
        assert_eq!(roots.native_runtime_dir(), root.join("runtime").join("native"));
        assert_eq!(roots.logs_dir(), root.join("logs"));
        assert_eq!(roots.config_dir(), root.join("config"));
        assert_eq!(roots.downloads_dir(), root.join("downloads"));
        assert_eq!(roots.exports_dir(), root.join("exports"));
        assert_eq!(roots.screenshots_dir(), root.join("screenshots"));
        assert_eq!(roots.mods_dir(), root.join("mods"));
        assert_eq!(roots.kerosene_dir(), root.join("plugins").join("kerosene"));
        assert_eq!(roots.kerosene_config_dir(), root.join("config").join("kerosene"));
        assert_eq!(roots.truekeys_dir(), root.join("config"));
        for (_, dir) in roots.all_dirs() {
            assert!(dir.starts_with(root), "{}", dir.display());
        }
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn an_absolute_indica_root_override_wins_and_ignores_legacy_storage_variables() {
        let base = scratch("override");
        let root = base.join("isolated root");
        let chosen = Roots::resolve_with(env(&[
            ("INDICA_ROOT", root.to_str().unwrap()),
            ("LOCALAPPDATA", base.join("local").to_str().unwrap()),
            ("DARNER_HOME", base.join("legacy-home").to_str().unwrap()),
            ("DARNER_DATA_DIR", base.join("legacy-data").to_str().unwrap()),
            ("DARNER_CACHE_DIR", base.join("legacy-cache").to_str().unwrap()),
            ("DARNER_PIPELINE_CACHE_DIR", base.join("legacy-pipes").to_str().unwrap()),
            ("MOVE_HOME_FROM", base.join("move-home").to_str().unwrap()),
            ("MOVE_CACHE_FROM", base.join("move-cache").to_str().unwrap()),
        ]))
        .unwrap();
        assert_eq!(chosen.root(), root);
        assert!(chosen.data_dir().starts_with(&root));
        assert!(chosen.cache_dir().starts_with(&root));
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn relative_and_empty_overrides_are_rejected() {
        for bad in ["relative\\root", ".", "..\\root"] {
            assert!(Roots::resolve_with(env(&[("INDICA_ROOT", bad)])).is_err(), "{bad}");
        }
        // An empty override falls back to the default root.
        let base = scratch("empty");
        let chosen = Roots::resolve_with(env(&[
            ("INDICA_ROOT", ""),
            ("LOCALAPPDATA", base.to_str().unwrap()),
        ]))
        .unwrap();
        assert_eq!(chosen.root(), base.join("IndicaNative"));
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn a_root_inside_the_source_tree_is_rejected() {
        let inside = Path::new(env!("CARGO_MANIFEST_DIR")).join("not-a-storage-root");
        assert!(Roots::at(&inside).is_err());
        assert!(Roots::resolve_with(env(&[("INDICA_ROOT", inside.to_str().unwrap())])).is_err());
    }

    #[test]
    fn legacy_and_foreign_roots_are_not_touched() {
        let base = scratch("sentinels");
        let local = base.join("Local");
        let roaming = base.join("Roaming");
        let game = base.join("Game");
        let legacy = [
            local.join("Indica"),
            roaming.join("Indica"),
            local.join("darner"),
            local.join("larp"),
            base.join("Coroq"),
            base.join("Sativa"),
            game.clone(),
        ];
        for dir in &legacy {
            fs::create_dir_all(dir).unwrap();
            fs::write(dir.join("sentinel.txt"), b"untouched").unwrap();
        }
        let before: Vec<_> = legacy
            .iter()
            .map(|dir| (dir.clone(), fs::read(dir.join("sentinel.txt")).unwrap(), fs::read_dir(dir).unwrap().count()))
            .collect();
        let roots = Roots::resolve_with(env(&[
            ("LOCALAPPDATA", local.to_str().unwrap()),
            ("APPDATA", roaming.to_str().unwrap()),
            ("DARNER_HOME", local.join("darner").to_str().unwrap()),
            ("DARNER_DATA_DIR", local.join("darner").join("data").to_str().unwrap()),
            ("INDICA_ROOT", base.join("isolated").to_str().unwrap()),
        ]))
        .unwrap();
        for (_, dir) in roots.all_dirs() {
            fs::create_dir_all(&dir).unwrap();
        }
        let after: Vec<_> = before
            .iter()
            .map(|(dir, bytes, count)| {
                (dir.clone(), fs::read(dir.join("sentinel.txt")).unwrap(), fs::read_dir(dir).unwrap().count(), bytes.clone(), *count)
            })
            .collect();
        for (dir, bytes, count, was, had) in after {
            assert_eq!((bytes, count), (was, had), "{}", dir.display());
        }
        for dir in &legacy {
            assert!(!roots.overlaps(dir) || dir == &game, "{}", dir.display());
        }
        assert!(!roots.overlaps(&game));
        assert!(!roots.root().exists() || roots.root() == base.join("isolated"));
        let _ = fs::remove_dir_all(base);
    }

    #[test]
    fn the_legacy_storage_variables_are_explicitly_listed() {
        for key in ["DARNER_HOME", "DARNER_DATA_DIR", "DARNER_CACHE_DIR", "DARNER_PIPELINE_CACHE_DIR"] {
            assert!(IGNORED_STORAGE_ENV.contains(&key), "{key}");
        }
    }

    #[test]
    fn kerosene_paths_are_only_reserved_boundaries_under_the_root() {
        let base = scratch("kerosene");
        let roots = Roots::at(base.join("root")).unwrap();
        assert_eq!(roots.kerosene_dir(), base.join("root").join("plugins").join("kerosene"));
        assert_eq!(roots.kerosene_config_dir(), base.join("root").join("config").join("kerosene"));
        // Resolving or creating the fixed layout never loads, creates or scans
        // Kerosene/plugin files; the N6 boundary is reserved only.
        for (_, dir) in roots.all_dirs() {
            assert!(!dir.ends_with("kerosene"));
            fs::create_dir_all(&dir).unwrap();
        }
        assert!(!roots.kerosene_dir().exists());
        assert!(!roots.kerosene_config_dir().exists());
        assert!(!roots.kerosene_config_dir().join("kerosene.ini").exists());
        let _ = fs::remove_dir_all(base);
    }
}
