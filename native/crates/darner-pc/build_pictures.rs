//! The achievements page's pictures (`src/achievements/pictures.rs`), built into the program from a folder outside the repository:
//! `DARNER_EMBED_ACH_ICONS_DIR`, with `1.png` to `54.png` and `background.png`, or the same as `.jpg`. Without the folder none are, and the page
//! reads the isolated root's local artwork (`<root>\data\Achievements\icons`, `background.png|.jpg`) or draws a mark/gradient.
//!
//! Provenance gate: no achievement artwork is shipped in this repository. Embedded artwork must come from a folder outside the repository,
//! each file must be a bounded, real PNG/JPEG, and a provenance file is required (`DARNER_EMBED_ACH_ICONS_PROVENANCE`, or `PROVENANCE.txt`
//! inside the folder) with non-empty `source=` and `license=` (or `permission=`) lines documenting where it came from and its authorization.
//! (Darner's `darner-hle/build.rs`, GPL-3.0-or-later.)

use std::path::{Path, PathBuf};

const ICON_MAX_BYTES: u64 = 4 * 1024 * 1024;
const BACKGROUND_MAX_BYTES: u64 = 16 * 1024 * 1024;
const PROVENANCE_MAX_BYTES: u64 = 16 * 1024;

fn repo_root() -> PathBuf {
    Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR")).join("../../..").canonicalize().expect("repository root")
}

fn is_png_or_jpeg(bytes: &[u8]) -> bool {
    bytes.starts_with(b"\x89PNG\r\n\x1a\n") || bytes.starts_with(&[0xFF, 0xD8, 0xFF])
}

/// `<name>.jpg` in `dir`, else `<name>.png`, validated and outside the source repository.
fn picture(dir: &Path, name: &str, max_bytes: u64, repo: &Path) -> Option<PathBuf> {
    for kind in ["jpg", "png"] {
        let file = dir.join(format!("{name}.{kind}"));
        if std::fs::symlink_metadata(&file).is_err() {
            continue;
        }
        let meta = std::fs::symlink_metadata(&file).expect("artwork metadata");
        assert!(meta.file_type().is_file(), "achievement artwork {} must be a regular file (not a link or folder)", file.display());
        assert!(meta.len() <= max_bytes, "achievement artwork {} is too large ({} bytes > {} bytes)", file.display(), meta.len(), max_bytes);
        let canonical = file.canonicalize().expect("artwork canonical path");
        assert!(!canonical.starts_with(repo), "achievement artwork {} is inside the repository; no artwork may be shipped in source", canonical.display());
        let bytes = std::fs::read(&canonical).expect("read artwork");
        assert!(is_png_or_jpeg(&bytes), "achievement artwork {} is not a PNG or JPEG", canonical.display());
        println!("cargo:rerun-if-changed={}", canonical.display());
        return Some(canonical);
    }
    None
}

fn provenance_text(dir: &Path, _repo: &Path) -> String {
    let path = match std::env::var_os("DARNER_EMBED_ACH_ICONS_PROVENANCE").filter(|value| !value.is_empty()) {
        Some(value) => {
            let path = PathBuf::from(value);
            path.canonicalize().unwrap_or_else(|e| panic!("DARNER_EMBED_ACH_ICONS_PROVENANCE {}: {e}", path.display()))
        }
        None => {
            let path = dir.join("PROVENANCE.txt");
            path.canonicalize().unwrap_or_else(|_| {
                panic!(
                    "embedding achievement artwork requires provenance: set DARNER_EMBED_ACH_ICONS_PROVENANCE or add {} with source= and license=/permission= lines",
                    path.display()
                )
            })
        }
    };
    // A provenance note may be kept in source control (text only), but the artwork files themselves never are.
    let meta = std::fs::symlink_metadata(&path).expect("provenance metadata");
    assert!(meta.file_type().is_file(), "achievement artwork provenance {} must be a regular file", path.display());
    assert!(meta.len() <= PROVENANCE_MAX_BYTES && meta.len() > 0, "achievement artwork provenance {} must be 1..={} bytes", path.display(), PROVENANCE_MAX_BYTES);
    println!("cargo:rerun-if-changed={}", path.display());
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("achievement artwork provenance {}: {e}", path.display()));
    let field = |keys: &[&str]| {
        text.lines().any(|line| {
            let Some((key, value)) = line.split_once('=') else { return false };
            keys.iter().any(|wanted| key.trim().eq_ignore_ascii_case(wanted)) && !value.trim().is_empty()
        })
    };
    assert!(field(&["source"]), "achievement artwork provenance {} must have a non-empty source= line", path.display());
    assert!(field(&["license", "permission"]), "achievement artwork provenance {} must have a non-empty license= or permission= line", path.display());
    text
}

pub fn write() {
    println!("cargo:rerun-if-changed=build_pictures.rs");
    println!("cargo:rerun-if-env-changed=DARNER_EMBED_ACH_ICONS_DIR");
    println!("cargo:rerun-if-env-changed=DARNER_EMBED_ACH_ICONS_PROVENANCE");
    let asked = std::env::var_os("DARNER_EMBED_ACH_ICONS_DIR").filter(|v| !v.is_empty()).map(std::path::PathBuf::from);
    let dir = asked.clone().unwrap_or_default();
    if asked.is_some() && !dir.is_dir() {
        panic!("DARNER_EMBED_ACH_ICONS_DIR {} is not a folder", dir.display());
    }
    let repo = if asked.is_some() { Some(repo_root()) } else { None };
    let dir = if asked.is_some() { Some(dir.canonicalize().expect("icons folder canonical path")) } else { None };
    if let (Some(folder), Some(repo)) = (dir.as_ref(), repo.as_ref()) {
        assert!(!folder.starts_with(repo), "DARNER_EMBED_ACH_ICONS_DIR {} is inside the repository; achievement artwork must come from outside source", folder.display());
    }
    let mut out = String::from("pub(super) const EMBEDDED: [Option<&[u8]>; 54] = [");
    let mut found = 0;
    let mut any = false;
    for id in 1..=54 {
        let found_icon = match (dir.as_ref(), repo.as_ref()) {
            (Some(dir), Some(repo)) => picture(dir, &id.to_string(), ICON_MAX_BYTES, repo),
            _ => None,
        };
        match found_icon {
            Some(path) => {
                let path = path.to_str().expect("icon path must be UTF-8");
                out.push_str(&format!("Some(include_bytes!({path:?})),"));
                found += 1;
                any = true;
            }
            None => out.push_str("None,"),
        }
    }
    out.push_str("];\n");
    let found_background = match (dir.as_ref(), repo.as_ref()) {
        (Some(dir), Some(repo)) => picture(dir, "background", BACKGROUND_MAX_BYTES, repo),
        _ => None,
    };
    match found_background {
        Some(path) => {
            let path = path.to_str().expect("background path must be UTF-8");
            out.push_str(&format!("pub(super) const EMBEDDED_BACKGROUND: Option<&[u8]> = Some(include_bytes!({path:?}));\n"));
            any = true;
        }
        None => out.push_str("pub(super) const EMBEDDED_BACKGROUND: Option<&[u8]> = None;\n"),
    }
    if asked.is_some() && found == 0 {
        panic!("DARNER_EMBED_ACH_ICONS_DIR {} holds none of 1.png to 54.png (or .jpg)", dir.as_ref().expect("icons folder").display());
    }
    if any
        && let (Some(folder), Some(repo)) = (dir.as_ref(), repo.as_ref())
    {
        let _ = provenance_text(folder, repo);
    }
    let target = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("achievement_icons.rs");
    std::fs::write(target, out).expect("write the achievement icons manifest");
}
