//! Exports the two data symbols the D3D12 loader reads to pick the Agility
//! SDK's runtime (`src/agility.rs`), and packs what the program carries: Microsoft's D3D12 runtime, the game's Windows program (`native/`) and the list
//! of its pipelines. (Our own shaders are compiled by `crates/darner-pack/build.rs`.)
//!
//! The program's icon (`indica.ico` beside this file, with `darner.ico` kept as fallback) goes
//! in as a compiled resource file written here, so no resource compiler is needed: the icon
//! of the file in Explorer, on the taskbar and in the Indica Native preparation window.

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "src/pipeline_list_format.rs"]
#[allow(dead_code)]
mod pipeline_list_format;

/// The commit the program is built from, for the first line of its log
/// (`src/header.rs`): `DARNER_COMMIT` where the build sets it (a source
/// archive has no repository), else what git says of the checkout, with
/// `-dirty` when tracked files differ from it. "unknown" without either.
fn source_commit() {
    println!("cargo:rerun-if-env-changed=DARNER_COMMIT");
    println!("cargo:rerun-if-env-changed=DARNER_BUILD");
    let git = |args: &[&str]| -> Option<String> {
        let out = Command::new("git").args(args).output().ok()?;
        let text = String::from_utf8(out.stdout).ok()?;
        (out.status.success() && !text.trim().is_empty()).then(|| text.trim().to_owned())
    };
    // A commit or a checkout moves HEAD's log (a linked worktree has its own).
    for file in ["HEAD", "logs/HEAD"] {
        if let Some(path) = git(&["rev-parse", "--git-path", file]) {
            println!("cargo:rerun-if-changed={path}");
        }
    }
    let commit = std::env::var("DARNER_COMMIT").ok().filter(|c| !c.trim().is_empty()).or_else(|| {
        let commit = git(&["rev-parse", "--short=12", "HEAD"])?;
        let dirty = Command::new("git").args(["diff", "--quiet", "HEAD"]).status().is_ok_and(|s| !s.success());
        Some(if dirty { format!("{commit}-dirty") } else { commit })
    });
    let commit = commit.unwrap_or_else(|| "unknown".to_owned());
    let commit: String = commit.trim().chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '.' | '_')).collect();
    println!("cargo:rustc-env=DARNER_COMMIT_BUILT={commit}");
}

/// `src` deflated (best compression) into `OUT_DIR/packed/<name>`, its path: the program
/// carries files this way and inflates them where it writes them out (`packed`), which keeps
/// darner.exe under the 50 MB a chat upload takes.
fn pack(src: &Path, name: &str) -> PathBuf {
    use std::io::Write;
    let dir = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("packed");
    std::fs::create_dir_all(&dir).expect("packed folder");
    let bytes = std::fs::read(src).unwrap_or_else(|e| panic!("{}: {e}", src.display()));
    let mut z = flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::best());
    z.write_all(&bytes).expect("deflate");
    let out = dir.join(name);
    std::fs::write(&out, z.finish().expect("deflate")).unwrap_or_else(|e| panic!("{}: {e}", out.display()));
    out
}

fn main() {
    println!("cargo:rerun-if-env-changed=DARNER_EMBED_DLSS_DIR");
    println!("cargo:rerun-if-env-changed=DARNER_EMBED_DLSS5");
    let mut models = String::from("const MODELS: &[(&str, &[u8])] = &[");
    let windows = std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows");
    let release = std::env::var("PROFILE").as_deref() == Ok("release");
    let provided = std::env::var_os("DARNER_EMBED_DLSS_DIR").map(std::path::PathBuf::from);
    // The DLSS 5 compatibility runtime (276 MB) is handed out beside the executable, not in
    // it: only a build that asks (`DARNER_EMBED_DLSS5=1`) still carries it. Standard
    // upscaling continues to use the existing NVIDIA SDK installer.
    let embed = std::env::var("DARNER_EMBED_DLSS5").as_deref() == Ok("1");
    if windows && embed && (release || provided.is_some()) {
        let asked = provided.is_some();
        let dir = provided.unwrap_or_else(|| {
            std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/CompatInputs")
        });
        let input = dir.join("dlss5-compat/nvngx_dlssnr.dll");
        println!("cargo:rerun-if-changed={}", input.display());
        if asked || input.is_file() {
            let path = input.canonicalize().unwrap_or_else(|error| {
                panic!("DLSS 5 compatibility model {}: {error}", input.display())
            });
            let path = path.to_str().expect("runtime path must be UTF-8");
            models.push_str(&format!("(\"nvngx_dlssnr.dll\", include_bytes!({path:?})),"));
        } else {
            println!("cargo:warning=DLSS 5 compatibility model missing at {}", input.display());
        }
    }
    // NVIDIA's Frame Warp runtime, only where a build names the file (private test builds:
    // the runtime may not be handed out, so no release takes it from a folder by default).
    // Written out beside the program with the other models (`embedded_dlss`), where
    // `darner_gpu::dlss::framewarp` looks for it.
    println!("cargo:rerun-if-env-changed=DARNER_EMBED_LATEWARP");
    if let Some(input) = std::env::var_os("DARNER_EMBED_LATEWARP").filter(|v| !v.is_empty()) {
        let input = std::path::PathBuf::from(input);
        println!("cargo:rerun-if-changed={}", input.display());
        let path = input.canonicalize().unwrap_or_else(|error| panic!("Frame Warp runtime {}: {error}", input.display()));
        let path = path.to_str().expect("runtime path must be UTF-8");
        models.push_str(&format!("(\"nvngx_latewarp.dll\", include_bytes!({path:?})),"));
    }
    models.push_str("];");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("embedded_dlss.rs"), models).expect("write embedded DLSS manifest");
    println!("cargo:rustc-check-cfg=cfg(darner_profile_train)");
    println!("cargo:rerun-if-env-changed=DARNER_PROFILE_TRAIN");
    if std::env::var("DARNER_PROFILE_TRAIN").as_deref() == Ok("1") {
        println!("cargo:rustc-cfg=darner_profile_train");
    }
    println!("cargo:rustc-check-cfg=cfg(darner_private_preview)");
    println!("cargo:rerun-if-env-changed=INDICA_PRIVATE_PREVIEW");
    println!("cargo:rerun-if-env-changed=DARNER_PREVIEW_PAYLOAD_DIR");
    if std::env::var("INDICA_PRIVATE_PREVIEW").as_deref() == Ok("1") {
        println!("cargo:rustc-cfg=darner_private_preview");
        bundle_preview_payload();
    }
    println!("cargo:rerun-if-changed=build.rs");
    source_commit();
    bundle_d3d12();
    bundle_native();
    if std::env::var("CARGO_CFG_TARGET_ENV").as_deref() == Ok("msvc") {
        icon();
        version();
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKVersion,DATA");
        println!("cargo:rustc-link-arg-bins=/EXPORT:D3D12SDKPath,DATA");
        // A `winmm.dll` proxy beside the program is a mod's: the game's program loads it, not this one while Windows starts it.
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:winmm.dll");
        // And the libraries Windows loads before this program runs come from Windows' folder alone: a mod's `dxgi.dll` beside it, made for
        // the game, had Windows refuse the start ("entry point CreateDXGIFactory2 not found"). (LOAD_LIBRARY_SEARCH_SYSTEM32.)
        println!("cargo:rustc-link-arg-bins=/DEPENDENTLOADFLAG:0x800");
        // Windows reads `D3D12SDKVersion` when `d3d12.dll` is loaded: on
        // its first use, after `agility::choose` set it in `main`.
        println!("cargo:rustc-link-arg-bins=/DELAYLOAD:d3d12.dll");
        println!("cargo:rustc-link-arg-bins=delayimp.lib");
    }
}

/// Writes the Indica icon (`indica.ico`, else the legacy `darner.ico`) as a `.res` (an empty
/// first entry, each picture as RT_ICON, then the RT_GROUP_ICON that lists them) and hands it
/// to the linker.
fn icon() {
    let dir = std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR");
    let preferred = std::path::Path::new(&dir).join("indica.ico");
    let legacy = std::path::Path::new(&dir).join("darner.ico");
    let file = if preferred.is_file() { preferred } else { legacy };
    println!("cargo:rerun-if-changed={}", file.display());
    let Ok(ico) = std::fs::read(&file) else { return };
    let word = |at: usize| u16::from_le_bytes([ico[at], ico[at + 1]]) as usize;
    let long = |at: usize| u32::from_le_bytes([ico[at], ico[at + 1], ico[at + 2], ico[at + 3]]) as usize;
    if ico.len() < 6 || word(0) != 0 || word(2) != 1 || ico.len() < 6 + 16 * word(4) {
        println!("cargo:warning={} is not an icon file: no icon", file.display());
        return;
    }
    fn entry(out: &mut Vec<u8>, kind: u16, id: u16, data: &[u8]) {
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(32u32.to_le_bytes());
        for n in [0xFFFF, kind, 0xFFFF, id] {
            out.extend(n.to_le_bytes());
        }
        out.extend(0u32.to_le_bytes()); // data version
        out.extend(0x1030u16.to_le_bytes()); // moveable, pure, discardable
        out.extend(0x0409u16.to_le_bytes()); // language
        out.extend([0u8; 8]); // version, characteristics
        out.extend(data);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    }
    let mut res = Vec::new();
    entry(&mut res, 0, 0, &[]);
    let count = word(4);
    let mut group = ico[..6].to_vec();
    for i in 0..count {
        let at = 6 + 16 * i;
        let (size, offset) = (long(at + 8), long(at + 12));
        let Some(picture) = ico.get(offset..offset + size) else {
            println!("cargo:warning={} is cut short: no icon", file.display());
            return;
        };
        entry(&mut res, 3, i as u16 + 1, picture);
        group.extend(&ico[at..at + 12]);
        group.extend((i as u16 + 1).to_le_bytes());
    }
    entry(&mut res, 14, 1, &group);
    let out = std::path::Path::new(&std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("darner-icon.res");
    std::fs::write(&out, res).expect("the .res is written into OUT_DIR");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

/// Writes the Windows VERSIONINFO resource for the shipped executable name and release line.
fn version() {
    fn align4(v: &mut Vec<u8>) {
        while !v.len().is_multiple_of(4) {
            v.push(0);
        }
    }
    fn utf16z(s: &str) -> Vec<u8> {
        s.encode_utf16().chain([0]).flat_map(u16::to_le_bytes).collect()
    }
    fn finish(mut block: Vec<u8>) -> Vec<u8> {
        align4(&mut block);
        let len = u16::try_from(block.len()).expect("version block fits u16");
        block[..2].copy_from_slice(&len.to_le_bytes());
        block
    }
    fn string(key: &str, value: &str) -> Vec<u8> {
        let value_len = value.encode_utf16().count() + 1;
        let mut block = Vec::new();
        block.extend(0u16.to_le_bytes());
        block.extend(u16::try_from(value_len).expect("version string fits u16").to_le_bytes());
        block.extend(1u16.to_le_bytes());
        block.extend(utf16z(key));
        align4(&mut block);
        block.extend(value.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        finish(block)
    }
    fn string_table(pairs: &[(&str, &str)]) -> Vec<u8> {
        let mut children = Vec::new();
        for (key, value) in pairs {
            children.extend(string(key, value));
        }
        let mut block = Vec::new();
        block.extend(0u16.to_le_bytes());
        block.extend(0u16.to_le_bytes());
        block.extend(1u16.to_le_bytes());
        block.extend(utf16z("040904B0"));
        align4(&mut block);
        block.extend(children);
        finish(block)
    }
    fn string_file_info(pairs: &[(&str, &str)]) -> Vec<u8> {
        let child = string_table(pairs);
        let mut block = Vec::new();
        block.extend(0u16.to_le_bytes());
        block.extend(0u16.to_le_bytes());
        block.extend(1u16.to_le_bytes());
        block.extend(utf16z("StringFileInfo"));
        align4(&mut block);
        block.extend(child);
        finish(block)
    }
    fn var_file_info() -> Vec<u8> {
        let mut translation = Vec::new();
        translation.extend(0u16.to_le_bytes());
        translation.extend(4u16.to_le_bytes());
        translation.extend(0u16.to_le_bytes());
        translation.extend(utf16z("Translation"));
        align4(&mut translation);
        translation.extend(0x0409u16.to_le_bytes());
        translation.extend(0x04B0u16.to_le_bytes());
        let translation = finish(translation);
        let mut block = Vec::new();
        block.extend(0u16.to_le_bytes());
        block.extend(0u16.to_le_bytes());
        block.extend(1u16.to_le_bytes());
        block.extend(utf16z("VarFileInfo"));
        align4(&mut block);
        block.extend(translation);
        finish(block)
    }

    let strings = [
        ("CompanyName", "Indica contributors"),
        ("FileDescription", "Indica Native"),
        ("FileVersion", "0.1.0 RC1"),
        ("InternalName", "Indica"),
        ("LegalCopyright", "GPL-3.0-or-later; contributors credited in NOTICE.md"),
        ("OriginalFilename", "Indica.exe"),
        ("ProductName", "Indica Native"),
        ("ProductVersion", "0.1.0 RC1"),
    ];
    let mut fixed = Vec::new();
    fixed.extend(0xFEEF04BDu32.to_le_bytes());
    fixed.extend(0x00010000u32.to_le_bytes());
    fixed.extend(0x00000001u32.to_le_bytes()); // file version 0.1.0.0
    fixed.extend(0x00000000u32.to_le_bytes());
    fixed.extend(0x00000001u32.to_le_bytes()); // product version 0.1.0.0
    fixed.extend(0x00000000u32.to_le_bytes());
    fixed.extend(0x0000003Fu32.to_le_bytes());
    fixed.extend(0u32.to_le_bytes());
    fixed.extend(0x00040004u32.to_le_bytes());
    fixed.extend(1u32.to_le_bytes());
    fixed.extend(0u32.to_le_bytes());
    fixed.extend(0u32.to_le_bytes());
    fixed.extend(0u32.to_le_bytes());

    let mut root = Vec::new();
    root.extend(0u16.to_le_bytes());
    root.extend(52u16.to_le_bytes());
    root.extend(0u16.to_le_bytes());
    root.extend(utf16z("VS_VERSION_INFO"));
    align4(&mut root);
    root.extend(fixed);
    root.extend(string_file_info(&strings));
    root.extend(var_file_info());
    let data = finish(root);

    let mut res = Vec::new();
    let entry = |out: &mut Vec<u8>, kind: u16, id: u16, lang: u16, data: &[u8]| {
        out.extend((data.len() as u32).to_le_bytes());
        out.extend(32u32.to_le_bytes());
        for n in [0xFFFF, kind, 0xFFFF, id] {
            out.extend(n.to_le_bytes());
        }
        out.extend(0u32.to_le_bytes());
        out.extend(0x1030u16.to_le_bytes());
        out.extend(lang.to_le_bytes());
        out.extend([0u8; 8]);
        out.extend(data);
        while !out.len().is_multiple_of(4) {
            out.push(0);
        }
    };
    entry(&mut res, 0, 0, 0, &[]);
    entry(&mut res, 16, 1, 0x0409, &data);
    let out = std::path::Path::new(&std::env::var("OUT_DIR").expect("cargo sets OUT_DIR")).join("darner-version.res");
    std::fs::write(&out, res).expect("the version .res is written into OUT_DIR");
    println!("cargo:rustc-link-arg-bins={}", out.display());
}

/// `DARNER_D3D12_DIR=<folder>` (release builds): the folder's `D3D12Core.dll`, Microsoft's
/// Agility SDK runtime, and its `microsoft-d3d12-license.txt` go into the program, which
/// writes them to `D3D12\` beside itself where none is (`agility::ensure`). Without the
/// variable none are carried.
fn bundle_d3d12() {
    println!("cargo:rerun-if-env-changed=DARNER_D3D12_DIR");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("bundled_d3d12.rs");
    let dir = std::env::var_os("DARNER_D3D12_DIR").map(PathBuf::from).filter(|d| d.join("D3D12Core.dll").is_file());
    let item = |name: &str, path: Option<PathBuf>| match path {
        Some(p) => {
            println!("cargo:rerun-if-changed={}", p.display());
            // Deflated (`packed::inflate` before use).
            let packed = pack(&p, &format!("{}.z", name.to_ascii_lowercase()));
            format!("pub static {name}: Option<&[u8]> = Some(include_bytes!({:?}));\n", packed.to_string_lossy())
        }
        None => format!("pub static {name}: Option<&[u8]> = None;\n"),
    };
    let core = dir.as_ref().map(|d| d.join("D3D12Core.dll"));
    let license = dir.as_ref().map(|d| d.join("microsoft-d3d12-license.txt")).filter(|p| p.is_file());
    let text = item("CORE", core) + &item("LICENSE", license);
    std::fs::write(&out, text).expect("writing bundled_d3d12.rs");
}

/// `DARNER_NATIVE_DIR=<folder>`: `darner_native.dll` and `darner-native.exe`, built from `native/`, go into the program with their BLAKE3; a start writes
/// them to `native\` beside itself (`src/native/parts.rs`). Without the variable none are carried; with it, one that is missing fails the build.
/// `DARNER_NATIVE_LIST=<file>`, the same for the non-empty, canonical list of the engine's pipelines that `darner pipeline-list --carry` made.
/// A file that is not such a list fails the build with the path and reason.
fn bundle_native() {
    println!("cargo:rerun-if-env-changed=DARNER_NATIVE_DIR");
    println!("cargo:rerun-if-env-changed=DARNER_NATIVE_LIST");
    let mut text = String::from("pub static PARTS: &[Part] = &[\n");
    if let Some(dir) = std::env::var_os("DARNER_NATIVE_DIR").filter(|d| !d.is_empty()).map(PathBuf::from) {
        for name in ["darner_native.dll", "darner-native.exe"] {
            let file = dir.join(name);
            println!("cargo:rerun-if-changed={}", file.display());
            let bytes = std::fs::read(&file).unwrap_or_else(|e| panic!("DARNER_NATIVE_DIR: {}: {e}", file.display()));
            let packed = pack(&file, &format!("{name}.z"));
            text.push_str(&format!("    Part {{ name: {name:?}, hash: \"{}\", packed: include_bytes!({:?}) }},\n", blake3::hash(&bytes), packed));
        }
    }
    text.push_str("];\n");
    text.push_str("pub static GIVEN: Option<Part> = ");
    match std::env::var_os("DARNER_NATIVE_LIST").filter(|file| !file.is_empty()).map(PathBuf::from) {
        Some(file) => {
            println!("cargo:rerun-if-changed={}", file.display());
            let bytes = std::fs::read(&file).unwrap_or_else(|e| panic!("DARNER_NATIVE_LIST: {}: {e}", file.display()));
            pipeline_list_format::validate_carry(&bytes).unwrap_or_else(|why| panic!("DARNER_NATIVE_LIST: {}: {why}", file.display()));
            let packed = pack(&file, "render.pipelines.z");
            text.push_str(&format!("Some(Part {{ name: \"render.pipelines\", hash: \"{}\", packed: include_bytes!({:?}) }});\n", blake3::hash(&bytes), packed));
        }
        None => text.push_str("None;\n"),
    }
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("bundled_native.rs");
    std::fs::write(&out, text).expect("writing bundled_native.rs");
}


/// Private-preview-only payload: `DARNER_PREVIEW_PAYLOAD_DIR` (required with
/// `INDICA_PRIVATE_PREVIEW=1`) holds the exact pinned package tree (including
/// `manifest.txt`). Every regular file is deflated with the same `pack` helper
/// and carried in the executable; the preview installer materializes them under
/// the existing optional-plugin store without overwriting anything.
fn bundle_preview_payload() {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, PathBuf)>) {
        let mut entries: Vec<_> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
            .map(|entry| entry.unwrap().path())
            .collect();
        entries.sort();
        for path in entries {
            let meta = std::fs::symlink_metadata(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            if meta.file_type().is_symlink() || is_reparse(&meta) {
                panic!("preview payload contains a reparse point: {}", path.display());
            }
            if meta.is_dir() {
                println!("cargo:rerun-if-changed={}", path.display());
                walk(&path, base, out);
            } else if meta.is_file() {
                let rel = path.strip_prefix(base).unwrap().components().map(|part| part.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
                if rel.is_empty() || rel.contains('\\') || rel.contains(':') {
                    panic!("preview payload has an unsafe relative path: {}", path.display());
                }
                println!("cargo:rerun-if-changed={}", path.display());
                out.push((rel, path));
            } else {
                panic!("preview payload entry is not a regular file or directory: {}", path.display());
            }
        }
    }
    let dir = PathBuf::from(
        std::env::var_os("DARNER_PREVIEW_PAYLOAD_DIR")
            .filter(|value| !value.is_empty())
            .expect("DARNER_PREVIEW_PAYLOAD_DIR is required with INDICA_PRIVATE_PREVIEW=1"),
    );
    let dir = dir.canonicalize().unwrap_or_else(|e| panic!("DARNER_PREVIEW_PAYLOAD_DIR {}: {e}", dir.display()));
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files = Vec::new();
    walk(&dir, &dir, &mut files);
    files.sort_by(|a, b| a.0.cmp(&b.0));
    if files.is_empty() {
        panic!("DARNER_PREVIEW_PAYLOAD_DIR has no files: {}", dir.display());
    }
    let mut text = String::from("pub(super) const PARTS: &[Part] = &[\n");
    for (index, (rel, path)) in files.iter().enumerate() {
        let bytes = std::fs::read(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        let hash = blake3::hash(&bytes).to_hex();
        let packed = pack(path, &format!("preview-{index}.z"));
        text.push_str(&format!(
            "    Part {{ name: {:?}, hash: {:?}, packed: include_bytes!({:?}) }},\n",
            rel,
            hash.as_str(),
            packed.to_string_lossy()
        ));
    }
    text.push_str("];\n");
    let out = PathBuf::from(std::env::var_os("OUT_DIR").expect("OUT_DIR")).join("bundled_preview.rs");
    std::fs::write(&out, text).expect("writing bundled_preview.rs");
}

fn is_reparse(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(not(windows))]
    {
        meta.file_type().is_symlink()
    }
}
