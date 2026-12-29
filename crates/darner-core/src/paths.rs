//! The one per-user root Indica Native keeps its files in.
//!
//! Production uses `%LOCALAPPDATA%\IndicaNative`; tests and review use an
//! absolute `INDICA_ROOT`. Legacy storage variables (`DARNER_HOME`,
//! `DARNER_DATA_DIR`, `DARNER_CACHE_DIR`, `DARNER_PIPELINE_CACHE_DIR`, folder
//! picks and moves) are deliberately ignored: there is no migration, fallback
//! or sharing of settings, saves or other user data with Darner, Indica, Coroq,
//! Sativa, larp or game folders. Read-only stock vendor-SDK discovery is handled
//! separately by [`SdkPaths`] and never writes into or copies from that layout.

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

// ---- Vendor SDK lookup paths (shared by the outer offer and the native renderer) -------------

/// NVIDIA files the native renderer needs (`render/nvidia_files.rs`).
pub const NVIDIA_NEURAL: &str = "nvngx_dlssnr.dll";
pub const NVIDIA_UPSCALER: &str = "nvngx_dlss.dll";
pub const NVIDIA_FRAMEGEN: &str = "nvngx_dlssg.dll";
pub const NVIDIA_RAYS: &str = "nvngx_dlssd.dll";
/// A fetched NVIDIA folder counts only with all of these (Ray Reconstruction's model is
/// additionally required when Ray Reconstruction is asked for, as it was added later).
pub const NVIDIA_FETCHED: [&str; 8] = [
    "sl.interposer.dll",
    "sl.common.dll",
    "sl.dlss.dll",
    "sl.dlss_g.dll",
    "sl.reflex.dll",
    "sl.pcl.dll",
    NVIDIA_UPSCALER,
    NVIDIA_FRAMEGEN,
];
pub const STREAMLINE_INTERPOSER: &str = "sl.interposer.dll";
pub const STREAMLINE_PLUGINS: [&str; 4] = ["sl.common.dll", "sl.dlss_g.dll", "sl.reflex.dll", "sl.pcl.dll"];
/// AMD's FSR runtime files: the loader and upscaler are needed for upscaling; the frame
/// generation library too when frame generation is asked for. A fetched folder counts only
/// with all three.
pub const AMD_USED: [&str; 2] = ["amd_fidelityfx_loader_dx12.dll", "amd_fidelityfx_upscaler_dx12.dll"];
pub const AMD_FRAMEGEN: &str = "amd_fidelityfx_framegeneration_dx12.dll";
pub const AMD_FETCHED: [&str; 3] = [AMD_USED[0], AMD_USED[1], AMD_FRAMEGEN];
/// Intel's XeSS frame generation and low-latency libraries.
pub const INTEL_FILES: [&str; 2] = ["libxess_fg.dll", "libxell.dll"];

/// One place a vendor SDK folder is looked for, and what files it needs there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SdkPlace {
    pub what: &'static str,
    pub folder: Option<PathBuf>,
    pub files: &'static [&'static str],
}

/// All SDK folders resolved once for both the outer offer (`sdk_offer.rs`) and the native
/// renderer (`render/nvidia_files.rs`, `render/fsr_files.rs`, `render/streamline.rs`).
/// `downloads` is the isolated fetch destination (`<root>\downloads`); `stock_root` is the
/// read-only legacy Darner SDK folder (`%LOCALAPPDATA%\darner`), never a settings/save source
/// and never a fetch destination.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SdkPaths {
    pub downloads: PathBuf,
    pub native_runtime: PathBuf,
    pub runtime_parent: PathBuf,
    pub outer_install: Option<PathBuf>,
    pub stock_root: Option<PathBuf>,
    pub named_dlss: Option<PathBuf>,
    pub named_streamline: Option<PathBuf>,
    pub named_fsr: Option<PathBuf>,
    pub named_xess: Option<PathBuf>,
}

fn sdk_push_unique(all: &mut Vec<PathBuf>, folder: PathBuf) {
    if !all.contains(&folder) {
        all.push(folder);
    }
}

fn sdk_outer_install(current_exe: Option<&Path>, handoff: Option<&str>, native_runtime: &Path) -> Option<PathBuf> {
    if let Some(exe) = handoff.and_then(|text| text.split('|').next()).map(PathBuf::from)
        && exe.is_absolute()
        && exe.is_file()
    {
        return exe.parent().filter(|parent| !parent.as_os_str().is_empty()).map(Path::to_path_buf);
    }
    let exe = current_exe.filter(|exe| exe.is_absolute() && exe.is_file())?;
    let parent = exe.parent()?;
    // A native program without an outer handoff must not mistake its runtime folder for the
    // outer install folder.
    if parent == native_runtime || parent.starts_with(native_runtime) {
        return None;
    }
    (!parent.as_os_str().is_empty()).then(|| parent.to_path_buf())
}

impl Roots {
    /// Resolve every vendor SDK lookup folder for this process. `env` is the environment of
    /// the outer and native processes (same root and handoff), so both see the same folders.
    pub fn sdk_paths(&self, current_exe: Option<&Path>, env: &dyn Fn(&str) -> Option<OsString>) -> SdkPaths {
        let name_string = |name: &str| env(name).and_then(|value| value.into_string().ok()).filter(|value| !value.is_empty());
        let name_path = |name: &str| env(name).filter(|value| !value.is_empty()).map(PathBuf::from);
        let handoff = name_string("DARNER_NATIVE_RAW_BY");
        let native_runtime = self.native_runtime_dir();
        let outer_install = sdk_outer_install(current_exe, handoff.as_deref(), &native_runtime);
        // Read-only stock SDK folder only for the normal production root; an explicit
        // INDICA_ROOT test/review root keeps legacy folders out of the lookup.
        let stock_root = if name_string("INDICA_ROOT").is_some() {
            None
        } else {
            name_path("LOCALAPPDATA").map(|base| base.join("darner"))
        };
        SdkPaths {
            downloads: self.downloads_dir(),
            native_runtime,
            runtime_parent: self.runtime_dir(),
            outer_install,
            stock_root,
            named_dlss: name_path("DARNER_DLSS_PATH"),
            named_streamline: name_path("DARNER_STREAMLINE_DIR"),
            named_fsr: name_path("DARNER_FSR_PATH"),
            named_xess: name_path("DARNER_XESS_PATH"),
        }
    }
}

impl SdkPaths {
    /// The program folders whose `dlss` / beside places count, in order: native program
    /// folder, outer `Indica.exe` folder, and the folder above the native runtime program.
    pub fn nvidia_programs(&self) -> Vec<PathBuf> {
        let mut all = Vec::new();
        sdk_push_unique(&mut all, self.native_runtime.clone());
        if let Some(outer) = &self.outer_install {
            sdk_push_unique(&mut all, outer.clone());
        }
        sdk_push_unique(&mut all, self.runtime_parent.clone());
        all
    }

    /// DLSS/Streamline model folders in the renderer's order: `DARNER_DLSS_PATH`, `dlss`
    /// beside each program, each program folder holding the neural library or upscaler, the
    /// isolated fetched folder, and finally a complete read-only stock fetched folder.
    pub fn nvidia_folders(&self) -> Vec<PathBuf> {
        let has = |folder: &Path, file: &str| folder.join(file).is_file();
        let programs = self.nvidia_programs();
        let mut candidates = Vec::new();
        if let Some(named) = &self.named_dlss {
            candidates.push(named.clone());
        }
        for program in &programs {
            candidates.push(program.join("dlss"));
        }
        for program in &programs {
            if has(program, NVIDIA_NEURAL) || has(program, NVIDIA_UPSCALER) {
                candidates.push(program.clone());
            }
        }
        let fetched = [Some(&self.downloads), self.stock_root.as_ref()]
            .into_iter()
            .flatten()
            .map(|base| base.join("nvidia-sdk").join("Streamline").join("bin").join("x64"))
            .filter(|folder| NVIDIA_FETCHED.iter().all(|file| has(folder, file)));
        let mut all = Vec::new();
        for folder in candidates.into_iter().chain(fetched).filter(|folder| folder.is_dir()) {
            sdk_push_unique(&mut all, folder);
        }
        all
    }

    /// Streamline's folders: `DARNER_STREAMLINE_DIR`, else the first existing `streamline`
    /// folder beside the outer `Indica.exe` or above the native program, then the NVIDIA
    /// model folders (`nvidia_folders`) which also include the fetched/stock Streamline folder.
    pub fn streamline_folders(&self) -> Vec<PathBuf> {
        let first = match &self.named_streamline {
            Some(named) => Some(named.clone()),
            None => {
                let outside = self.outer_install.as_ref().map(|folder| folder.join("streamline"));
                let beside = Some(self.runtime_parent.join("streamline"));
                [outside, beside].into_iter().flatten().find(|folder| folder.is_dir())
            }
        }
        .filter(|folder| folder.is_dir());
        let mut all = Vec::new();
        for folder in first.into_iter().chain(self.nvidia_folders()) {
            sdk_push_unique(&mut all, folder);
        }
        all
    }

    /// Whether the first Streamline folder with an interposer has all four plugins and some
    /// folder has the DLSS-G model (the same presence check as `render/streamline.rs::files`;
    /// loading and its signature checks remain there and in the fetch).
    pub fn streamline_present(&self) -> bool {
        let folders = self.streamline_folders();
        let Some(folder) = folders.iter().find(|folder| folder.join(STREAMLINE_INTERPOSER).is_file()) else {
            return false;
        };
        if STREAMLINE_PLUGINS.iter().any(|file| !folder.join(file).is_file()) {
            return false;
        }
        folders.iter().any(|folder| folder.join(NVIDIA_FRAMEGEN).is_file())
    }

    fn push_place(all: &mut Vec<SdkPlace>, place: SdkPlace) {
        if let Some(folder) = &place.folder
            && all.iter().any(|existing| existing.folder.as_ref() == Some(folder))
        {
            return;
        }
        all.push(place);
    }

    /// AMD FSR folders in the renderer's order: `DARNER_FSR_PATH`, `fsr` beside the native
    /// program, `fsr` beside the outer `Indica.exe` (when its handoff names the install
    /// folder), the isolated fetched folder, then a read-only stock fetched folder.
    pub fn fsr_places(&self) -> Vec<SdkPlace> {
        let mut all = Vec::new();
        Self::push_place(&mut all, SdkPlace { what: "DARNER_FSR_PATH", folder: self.named_fsr.clone(), files: &AMD_USED });
        Self::push_place(
            &mut all,
            SdkPlace { what: "beside the program", folder: Some(self.native_runtime.join("fsr")), files: &AMD_USED },
        );
        if let Some(install) = &self.outer_install {
            Self::push_place(
                &mut all,
                SdkPlace { what: "beside Indica.exe", folder: Some(install.join("fsr")), files: &AMD_USED },
            );
        }
        Self::push_place(
            &mut all,
            SdkPlace { what: "what Indica.exe get-fsr fetches", folder: Some(self.downloads.join("amd-fidelityfx")), files: &AMD_FETCHED },
        );
        if let Some(stock) = &self.stock_root {
            Self::push_place(
                &mut all,
                SdkPlace { what: "stock SDK folder (read-only)", folder: Some(stock.join("amd-fidelityfx")), files: &AMD_FETCHED },
            );
        }
        all
    }

    /// Intel XeSS folders in the renderer's order: `DARNER_XESS_PATH`, `xess` beside the
    /// native program, `xess` beside the outer `Indica.exe`, the isolated fetched folder,
    /// then a read-only stock fetched folder.
    pub fn intel_places(&self) -> Vec<SdkPlace> {
        let mut all = Vec::new();
        Self::push_place(&mut all, SdkPlace { what: "DARNER_XESS_PATH", folder: self.named_xess.clone(), files: &INTEL_FILES });
        Self::push_place(
            &mut all,
            SdkPlace { what: "beside the program", folder: Some(self.native_runtime.join("xess")), files: &INTEL_FILES },
        );
        if let Some(install) = &self.outer_install {
            Self::push_place(
                &mut all,
                SdkPlace { what: "beside Indica.exe", folder: Some(install.join("xess")), files: &INTEL_FILES },
            );
        }
        Self::push_place(
            &mut all,
            SdkPlace { what: "what Indica.exe get-xess fetches", folder: Some(self.downloads.join("intel-xess")), files: &INTEL_FILES },
        );
        if let Some(stock) = &self.stock_root {
            Self::push_place(
                &mut all,
                SdkPlace { what: "stock SDK folder (read-only)", folder: Some(stock.join("intel-xess")), files: &INTEL_FILES },
            );
        }
        all
    }
}

/// The first SDK place whose files are all there, with the folders passed by before it; or
/// the list of every place looked in and what it lacked.
pub fn first_sdk_place(places: &[SdkPlace]) -> Result<(PathBuf, String), String> {
    let (mut looked, mut passed) = (Vec::new(), Vec::new());
    for place in places {
        let Some(folder) = &place.folder else {
            looked.push(format!("{} (not set)", place.what));
            continue;
        };
        let lacks: Vec<_> = place.files.iter().copied().filter(|file| !folder.join(file).is_file()).collect();
        if lacks.is_empty() {
            return Ok((folder.clone(), passed.join(", ")));
        }
        if folder.is_dir() {
            passed.push(format!("{} ({}: lacks {})", folder.display(), place.what, lacks.join(" and ")));
            looked.extend(passed.last().cloned());
        } else {
            looked.push(format!("{} ({}: no such folder)", folder.display(), place.what));
        }
    }
    Err(looked.join(", "))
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
