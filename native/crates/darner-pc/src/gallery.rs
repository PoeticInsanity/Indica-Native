//! Read-only screenshot gallery core for the isolated root only.
//!
//! Enumeration is limited to `Roots::screenshots_dir()` and its allowed
//! category subfolders (`darner` = the screenshots folder itself, `pictures`,
//! `captures`). Arbitrary external `DARNER_SCREENSHOT_DIR` paths are never
//! scanned; `scan_current` only maps the allowed category words and otherwise
//! stays inside the isolated root. Nothing here writes, moves, deletes or loads
//! a whole screenshot; only fixed-size PNG signature + IHDR header reads (33
//! bytes) are performed. Symlinks/junctions/reparse points and
//! paths escaping the isolated root are rejected. Safe management actions
//! (open folder / delete with confirmation) and any F10 UI are deliberately
//! left for a later slice; future actions must resolve listed entries through
//! [`GalleryIndex::resolve`].
//!
//! Listing is deterministic and memory-bounded, not tied to raw directory
//! enumeration order: every allowed category folder is streamed into a global
//! newest-first top [`MAX_GALLERY_ENTRIES`] kept in a bounded heap keyed by the
//! final sort order (modified descending with missing timestamps last, then
//! file name and relative id). Candidates outside the retained top set set
//! `truncated` and their PNG headers are not read. Skipped diagnostics are
//! likewise kept as a deterministic lexicographically smallest prefix of at
//! most [`MAX_GALLERY_SKIPPED_ENTRIES`] items. There is no raw directory-entry
//! enumeration cutoff: metadata inspection is linear in directory entries while
//! memory stays bounded by those caps, and PNG headers are read only for
//! candidates that can enter the retained top set.

use std::cmp::Ordering;
use std::collections::BinaryHeap;
use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use darner_core::paths::Roots;

/// Maximum number of screenshot entries returned by one public scan.
pub const MAX_GALLERY_ENTRIES: usize = 1024;
/// Maximum skipped diagnostics retained in deterministic lexicographic order.
pub const MAX_GALLERY_SKIPPED_ENTRIES: usize = 1024;
/// PNG signature + IHDR chunk (length, type, 13 data bytes, CRC).
pub const PNG_HEADER_BYTES: usize = 33;
/// Standard 8-byte PNG signature.
pub const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A];

/// The allowed screenshot folder categories under the isolated root.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum GalleryCategory {
    /// Default `screenshots` folder (`screenshot_folder` = `darner`).
    Darner,
    /// `screenshots/pictures`.
    Pictures,
    /// `screenshots/captures`.
    Captures,
}

impl GalleryCategory {
    pub const ALL: [GalleryCategory; 3] = [GalleryCategory::Darner, GalleryCategory::Pictures, GalleryCategory::Captures];

    pub fn as_str(self) -> &'static str {
        match self {
            GalleryCategory::Darner => "darner",
            GalleryCategory::Pictures => "pictures",
            GalleryCategory::Captures => "captures",
        }
    }

    /// Subfolder under `Roots::screenshots_dir()`, or none for the default folder.
    pub fn subdir(self) -> Option<&'static str> {
        match self {
            GalleryCategory::Darner => None,
            GalleryCategory::Pictures => Some("pictures"),
            GalleryCategory::Captures => Some("captures"),
        }
    }

    /// Maps the F10 `screenshot_folder` setting text to an isolated category
    /// with the same exact lowercase matching as screenshot capture: after
    /// trimming, only `pictures` and `captures` select those categories;
    /// anything else (including `darner`, differently-cased words or arbitrary
    /// paths) falls back to the default `darner` category.
    pub fn from_folder_setting(text: &str) -> Self {
        match text.trim() {
            "pictures" => GalleryCategory::Pictures,
            "captures" => GalleryCategory::Captures,
            _ => GalleryCategory::Darner,
        }
    }
}

/// Private scan-issued identity: prevents external literal construction and
/// lets lookup reject any public-field mutation or injected clone.
#[derive(Clone, Debug, PartialEq, Eq)]
struct EntryIdentity {
    id: String,
    name: String,
    relative_path: String,
    category: GalleryCategory,
}

impl EntryIdentity {
    fn matches(&self, entry: &GalleryEntry) -> bool {
        self.id == entry.id
            && self.name == entry.name
            && self.relative_path == entry.relative_path
            && self.category == entry.category
    }
}

/// One indexed `.png` file (regular file inside an allowed category folder).
/// Invalid/truncated PNGs are still returned with `valid = false` and a safe
/// `reason` (never a panic), so a future UI can show or skip them explicitly.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryEntry {
    /// Stable lookup id: relative path with `/` separators (`name` in the
    /// default folder, `pictures/name` or `captures/name` in a subfolder).
    pub id: String,
    /// File name without any folder.
    pub name: String,
    /// Stable relative path; identical to `id`.
    pub relative_path: String,
    pub category: GalleryCategory,
    pub bytes: u64,
    pub modified: Option<SystemTime>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub valid: bool,
    pub reason: Option<String>,
    /// Keeps entries scan-issued and unchanged: external code cannot construct
    /// a literal, and mutated copies fail lookup against their origin fields.
    _identity: EntryIdentity,
}

/// A `.png`-named item that was skipped before indexing (reparse point,
/// non-regular file, unsafe name, unreadable metadata, or a rejected folder).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GallerySkip {
    pub id: String,
    pub reason: String,
}

/// Result of a bounded, read-only scan. `missing` is true when none of the
/// scanned folder(s) existed; `truncated` is true when the entry cap or the
/// skipped-diagnostic cap was reached.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryIndex {
    pub entries: Vec<GalleryEntry>,
    pub skipped: Vec<GallerySkip>,
    pub truncated: bool,
    pub missing: bool,
    /// Keeps indices scan-issued: external code cannot construct a literal.
    _sealed: (),
}

/// A validated, contained path for a listed entry (for future safe actions).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResolvedGalleryEntry {
    pub id: String,
    pub name: String,
    pub relative_path: String,
    pub path: PathBuf,
    /// Only [`GalleryIndex::resolve`] can issue a resolved entry.
    _sealed: (),
}

/// PNG dimensions read from the IHDR chunk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PngDimensions {
    pub width: u32,
    pub height: u32,
}

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in bytes {
        crc ^= u32::from(byte);
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}

/// Validates the 8-byte PNG signature and the 13-byte IHDR chunk (including
/// its CRC) from a caller-supplied header slice (at most 33 bytes are needed).
pub fn parse_png_header(bytes: &[u8]) -> Result<PngDimensions, String> {
    if bytes.len() < PNG_SIGNATURE.len() {
        return Err("truncated PNG signature".to_owned());
    }
    if bytes[..PNG_SIGNATURE.len()] != PNG_SIGNATURE {
        return Err("invalid PNG signature (not a PNG)".to_owned());
    }
    if bytes.len() < PNG_HEADER_BYTES {
        return Err("truncated PNG IHDR header".to_owned());
    }
    let length = u32::from_be_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]);
    if length != 13 {
        return Err("invalid PNG IHDR length".to_owned());
    }
    if &bytes[12..16] != b"IHDR" {
        return Err("missing PNG IHDR chunk".to_owned());
    }
    let stored_crc = u32::from_be_bytes([bytes[29], bytes[30], bytes[31], bytes[32]]);
    if crc32(&bytes[12..29]) != stored_crc {
        return Err("invalid PNG IHDR CRC".to_owned());
    }
    let width = u32::from_be_bytes([bytes[16], bytes[17], bytes[18], bytes[19]]);
    let height = u32::from_be_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    if width == 0 || height == 0 || width > i32::MAX as u32 || height > i32::MAX as u32 {
        return Err("invalid PNG dimensions".to_owned());
    }
    Ok(PngDimensions { width, height })
}

fn read_png_header(path: &Path) -> Result<PngDimensions, String> {
    let mut file = File::open(path).map_err(|_| "could not open PNG file".to_owned())?;
    let mut header = [0u8; PNG_HEADER_BYTES];
    let mut got = 0usize;
    while got < PNG_HEADER_BYTES {
        match file.read(&mut header[got..]) {
            Ok(0) => break,
            Ok(n) => got += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err("could not read PNG header".to_owned()),
        }
    }
    parse_png_header(&header[..got])
}

#[cfg(windows)]
fn metadata_is_reparse(meta: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn metadata_is_reparse(meta: &std::fs::Metadata) -> bool {
    meta.file_type().is_symlink()
}

/// Verify `path` is inside the isolated `roots.root()` and no existing
/// component from the root to the path is a symlink/junction/reparse point;
/// canonical containment is checked when the path exists.
fn verify_contained(roots: &Roots, path: &Path) -> Result<(), String> {
    let root = roots.root();
    let relative = path.strip_prefix(root).map_err(|_| "path escapes isolated root".to_owned())?;
    if let Ok(meta) = std::fs::symlink_metadata(root)
        && metadata_is_reparse(&meta)
    {
        return Err("isolated root is a reparse point".to_owned());
    }
    let mut current = root.to_path_buf();
    for component in relative.components() {
        let Component::Normal(part) = component else {
            return Err("invalid path component".to_owned());
        };
        current.push(part);
        match std::fs::symlink_metadata(&current) {
            Ok(meta) => {
                if metadata_is_reparse(&meta) {
                    return Err("reparse point (symlink/junction) in path".to_owned());
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(_) => return Err("cannot inspect path".to_owned()),
        }
    }
    let canon_root = std::fs::canonicalize(root).map_err(|_| "cannot resolve isolated root".to_owned())?;
    let canon_path = std::fs::canonicalize(path).map_err(|_| "cannot resolve path".to_owned())?;
    if !canon_path.starts_with(&canon_root) {
        return Err("path escapes isolated root after canonicalization".to_owned());
    }
    Ok(())
}

fn is_png_name(name: &str) -> bool {
    Path::new(name).extension().and_then(|ext| ext.to_str()).is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
}

fn windows_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end_matches(' ').to_ascii_uppercase();
    matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM0"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT0"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

/// A single safe filename component: non-empty, no separators, drive/UNC
/// forms, control characters, traversal/dot names, trailing dot/space or
/// Windows reserved device names, and a single `Component::Normal`.
fn safe_component(name: &str) -> bool {
    if name.is_empty() || name.len() > 240 || name == "." || name == ".." {
        return false;
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return false;
    }
    if name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
        return false;
    }
    if windows_reserved_name(name) {
        return false;
    }
    let mut components = Path::new(name).components();
    matches!(components.next(), Some(Component::Normal(_))) && components.next().is_none()
}

fn category_dir(roots: &Roots, category: GalleryCategory) -> PathBuf {
    let base = roots.screenshots_dir();
    match category.subdir() {
        Some(sub) => base.join(sub),
        None => base,
    }
}

fn entry_relative_id(category: GalleryCategory, name: &str) -> String {
    match category.subdir() {
        Some(sub) => format!("{sub}/{name}"),
        None => name.to_owned(),
    }
}

fn compare_entries(a: &GalleryEntry, b: &GalleryEntry) -> Ordering {
    compare_rank(&a.modified, &a.name, &a.id, &b.modified, &b.name, &b.id)
}

/// Final deterministic output order: newest modified first, missing timestamps
/// last, then file name and stable relative id ascending.
fn compare_rank(
    a_modified: &Option<SystemTime>,
    a_name: &str,
    a_id: &str,
    b_modified: &Option<SystemTime>,
    b_name: &str,
    b_id: &str,
) -> Ordering {
    b_modified
        .cmp(a_modified)
        .then_with(|| a_name.cmp(b_name))
        .then_with(|| a_id.cmp(b_id))
}

fn compare_skips(a: &GallerySkip, b: &GallerySkip) -> Ordering {
    a.id.cmp(&b.id).then_with(|| a.reason.cmp(&b.reason))
}

/// Heap item ordered from best (least) to worst (greatest), so the max-heap
/// root is always the worst retained entry and can be replaced by a better one.
#[derive(Debug)]
struct RankedEntry(GalleryEntry);

impl PartialEq for RankedEntry {
    fn eq(&self, other: &Self) -> bool {
        compare_entries(&self.0, &other.0) == Ordering::Equal
    }
}

impl Eq for RankedEntry {}

impl PartialOrd for RankedEntry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for RankedEntry {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_entries(&self.0, &other.0)
    }
}

/// Heap item ordered lexicographically ascending; the max-heap root is the
/// worst retained skipped diagnostic.
#[derive(Debug)]
struct RankedSkip(GallerySkip);

impl PartialEq for RankedSkip {
    fn eq(&self, other: &Self) -> bool {
        compare_skips(&self.0, &other.0) == Ordering::Equal
    }
}

impl Eq for RankedSkip {}

impl PartialOrd for RankedSkip {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for RankedSkip {
    fn cmp(&self, other: &Self) -> Ordering {
        compare_skips(&self.0, &other.0)
    }
}

struct IndexCollector {
    entries: BinaryHeap<RankedEntry>,
    skipped: BinaryHeap<RankedSkip>,
    entry_limit: usize,
    truncated: bool,
}

impl IndexCollector {
    fn new(entry_limit: usize) -> Self {
        Self { entries: BinaryHeap::new(), skipped: BinaryHeap::new(), entry_limit, truncated: false }
    }

    fn would_retain_entry(&self, modified: &Option<SystemTime>, name: &str, id: &str) -> bool {
        if self.entry_limit == 0 {
            return false;
        }
        if self.entries.len() < self.entry_limit {
            return true;
        }
        let Some(worst) = self.entries.peek() else {
            return true;
        };
        compare_rank(modified, name, id, &worst.0.modified, &worst.0.name, &worst.0.id) == Ordering::Less
    }

    fn offer_entry(&mut self, entry: GalleryEntry) {
        if self.entry_limit == 0 {
            self.truncated = true;
            return;
        }
        if self.entries.len() < self.entry_limit {
            self.entries.push(RankedEntry(entry));
            return;
        }
        // The heap root is the worst retained entry (last in newest-first order).
        if compare_entries(&entry, &self.entries.peek().expect("full heap has a root").0) == Ordering::Less {
            self.entries.pop();
            self.entries.push(RankedEntry(entry));
        }
        self.truncated = true;
    }

    fn offer_skip(&mut self, skip: GallerySkip) {
        if self.skipped.len() < MAX_GALLERY_SKIPPED_ENTRIES {
            self.skipped.push(RankedSkip(skip));
            return;
        }
        if compare_skips(&skip, &self.skipped.peek().expect("full skip heap has a root").0) == Ordering::Less {
            self.skipped.pop();
            self.skipped.push(RankedSkip(skip));
        }
        self.truncated = true;
    }
}

fn inspect_gallery_entry(
    roots: &Roots,
    category: GalleryCategory,
    dir: &Path,
    collector: &mut IndexCollector,
    raw_name: OsString,
) {
    let Some(name) = raw_name.to_str() else {
        let lossy = raw_name.to_string_lossy();
        if is_png_name(&lossy) {
            collector.offer_skip(GallerySkip {
                id: entry_relative_id(category, &lossy),
                reason: "non-UTF-8 filename".to_owned(),
            });
        }
        return;
    };
    if !is_png_name(name) {
        return;
    }
    let id = entry_relative_id(category, name);
    if !safe_component(name) {
        collector.offer_skip(GallerySkip { id, reason: "unsafe filename".to_owned() });
        return;
    }
    let path = dir.join(name);
    if path.parent() != Some(dir) || !path.starts_with(roots.screenshots_dir()) {
        collector.offer_skip(GallerySkip { id, reason: "path escapes isolated screenshots folder".to_owned() });
        return;
    }
    if let Err(why) = verify_contained(roots, &path) {
        collector.offer_skip(GallerySkip { id, reason: why });
        return;
    }
    let meta = match std::fs::symlink_metadata(&path) {
        Ok(meta) => meta,
        Err(_) => {
            collector.offer_skip(GallerySkip { id, reason: "file could not be inspected".to_owned() });
            return;
        }
    };
    if metadata_is_reparse(&meta) {
        collector.offer_skip(GallerySkip { id, reason: "reparse point (symlink/junction) is not indexed".to_owned() });
        return;
    }
    if !meta.is_file() {
        collector.offer_skip(GallerySkip { id, reason: "not a regular file".to_owned() });
        return;
    }
    let bytes = meta.len();
    let modified = meta.modified().ok();
    if !collector.would_retain_entry(&modified, name, &id) {
        // Outside the global newest-first top set (or limit is zero): no header read.
        collector.truncated = true;
        return;
    }
    let (width, height, valid, reason) = match read_png_header(&path) {
        Ok(dims) => (Some(dims.width), Some(dims.height), true, None),
        Err(why) => (None, None, false, Some(why)),
    };
    let name = name.to_owned();
    let relative_path = id.clone();
    let identity = EntryIdentity { id: id.clone(), name: name.clone(), relative_path: relative_path.clone(), category };
    collector.offer_entry(GalleryEntry {
        id,
        name,
        relative_path,
        category,
        bytes,
        modified,
        width,
        height,
        valid,
        reason,
        _identity: identity,
    });
}

/// Streams one allowed category folder into the shared collector. Returns
/// `false` only when the category folder is missing; any other state counts
/// as present (and rejected/non-directory folders are reported in `skipped`).
fn scan_category_into(roots: &Roots, category: GalleryCategory, collector: &mut IndexCollector) -> bool {
    let dir = category_dir(roots, category);
    if let Err(why) = verify_contained(roots, &dir) {
        collector.offer_skip(GallerySkip { id: category.as_str().to_owned(), reason: why });
        return true;
    }
    match std::fs::symlink_metadata(&dir) {
        Ok(meta) => {
            if metadata_is_reparse(&meta) {
                collector.offer_skip(GallerySkip { id: category.as_str().to_owned(), reason: "category folder is a reparse point".to_owned() });
                return true;
            }
            if !meta.is_dir() {
                collector.offer_skip(GallerySkip { id: category.as_str().to_owned(), reason: "category path is not a directory".to_owned() });
                return true;
            }
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => return false,
        Err(_) => {
            collector.offer_skip(GallerySkip { id: category.as_str().to_owned(), reason: "category folder could not be read".to_owned() });
            return true;
        }
    }
    let read = match std::fs::read_dir(&dir) {
        Ok(read) => read,
        Err(_) => {
            collector.offer_skip(GallerySkip { id: category.as_str().to_owned(), reason: "category folder could not be listed".to_owned() });
            return true;
        }
    };
    // Stream in native enumeration order without an order-dependent cutoff.
    // The bounded global top-K heap makes retention independent of that order.
    for item in read {
        match item {
            Ok(entry) => inspect_gallery_entry(roots, category, &dir, collector, entry.file_name()),
            Err(_) => collector.offer_skip(GallerySkip { id: category.as_str().to_owned(), reason: "directory entry could not be read".to_owned() }),
        }
    }
    true
}

fn scan_categories_limited(roots: &Roots, categories: &[GalleryCategory], limit: usize) -> GalleryIndex {
    let mut collector = IndexCollector::new(limit);
    let mut any_exists = false;
    for &category in categories {
        if scan_category_into(roots, category, &mut collector) {
            any_exists = true;
        }
    }
    let entries_heap = collector.entries;
    let skipped_heap = collector.skipped;
    let truncated = collector.truncated;
    let mut entries: Vec<GalleryEntry> = entries_heap.into_vec().into_iter().map(|ranked| ranked.0).collect();
    entries.sort_by(compare_entries);
    let mut skipped: Vec<GallerySkip> = skipped_heap.into_vec().into_iter().map(|ranked| ranked.0).collect();
    skipped.sort_by(compare_skips);
    GalleryIndex { entries, skipped, truncated, missing: !any_exists, _sealed: () }
}

/// Deterministic read-only scan of all allowed isolated screenshot categories
/// (`darner`, `pictures`, `captures`) up to [`MAX_GALLERY_ENTRIES`]. Results are
/// newest first by modified time, then file name/id; entries with no modified
/// timestamp sort last.
pub fn scan(roots: &Roots) -> GalleryIndex {
    scan_categories_limited(roots, &GalleryCategory::ALL, MAX_GALLERY_ENTRIES)
}

/// Read-only scan of one allowed isolated category folder.
pub fn scan_category(roots: &Roots, category: GalleryCategory) -> GalleryIndex {
    scan_categories_limited(roots, &[category], MAX_GALLERY_ENTRIES)
}

/// Maps the capture folder setting/environment to an isolated category with
/// the same trimmed, exact lowercase matching as screenshot capture. Only the
/// exact lowercase words `darner`, `pictures` and `captures` are recognized;
/// any other non-empty `DARNER_SCREENSHOT_DIR` value (such as an external or
/// personal folder, or a differently-cased word) is ignored and maps to the
/// default `darner` category, never outside `Roots::screenshots_dir()`. An
/// absent or blank env value falls back to the `screenshot_folder` setting
/// mapped with the same exact matching.
pub fn current_category(folder_setting: &str, env_dir: Option<&str>) -> GalleryCategory {
    if let Some(env) = env_dir.map(str::trim).filter(|text| !text.is_empty()) {
        return match env {
            "pictures" => GalleryCategory::Pictures,
            "captures" => GalleryCategory::Captures,
            "darner" => GalleryCategory::Darner,
            _ => GalleryCategory::Darner,
        };
    }
    GalleryCategory::from_folder_setting(folder_setting)
}

/// Testable current-folder scan: `folder_setting` and `env_dir` follow the
/// same category rules as capture, but never allow an external path.
pub fn scan_current_with(roots: &Roots, folder_setting: &str, env_dir: Option<&str>) -> GalleryIndex {
    scan_category(roots, current_category(folder_setting, env_dir))
}

/// Scan the category currently selected by `DARNER_SCREENSHOT_DIR` (category
/// words only) or the Native `screenshot_folder` setting, under the isolated
/// root's screenshots directory only.
pub fn scan_current(roots: &Roots) -> GalleryIndex {
    let env_dir = std::env::var("DARNER_SCREENSHOT_DIR").ok();
    scan_current_with(roots, crate::settings::screenshot_folder(), env_dir.as_deref())
}

fn valid_query_shape(query: &str) -> Result<(), String> {
    if query.is_empty() || query.len() > 512 {
        return Err("invalid gallery entry lookup".to_owned());
    }
    if query.chars().any(|c| c.is_control() || matches!(c, '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|')) {
        return Err("invalid gallery entry lookup".to_owned());
    }
    match query.split_once('/') {
        Some((category, name)) => {
            if !matches!(category, "pictures" | "captures") || name.contains('/') || !safe_component(name) {
                return Err("invalid gallery entry lookup".to_owned());
            }
        }
        None => {
            if !safe_component(query) {
                return Err("invalid gallery entry lookup".to_owned());
            }
        }
    }
    Ok(())
}

impl GalleryIndex {
    /// Resolves a listed entry by its stable relative id (e.g. `pictures/a.png`)
    /// or unique file name to a validated, contained path under the isolated
    /// screenshots folder. Rejects traversal, absolute/UNC/device names,
    /// unlisted names, ambiguous names and any current reparse/escape state.
    pub fn resolve(&self, roots: &Roots, id_or_name: &str) -> Result<ResolvedGalleryEntry, String> {
        valid_query_shape(id_or_name)?;
        let matches: Vec<&GalleryEntry> = if id_or_name.contains('/') {
            self.entries.iter().filter(|entry| entry.id == id_or_name && entry.relative_path == id_or_name).collect()
        } else {
            self.entries.iter().filter(|entry| entry.name == id_or_name).collect()
        };
        match matches.as_slice() {
            [] => Err("gallery entry is not in the index".to_owned()),
            [entry] => resolve_gallery_entry(roots, entry),
            _ => Err("ambiguous gallery file name; use the relative id".to_owned()),
        }
    }
}

/// Private helper: re-validates a listed entry's relative path/name/category
/// and returns its contained path after fresh existence, regular-file and
/// reparse checks. Not public so arbitrary constructed entries cannot be
/// resolved; callers go through [`GalleryIndex::resolve`].
fn resolve_gallery_entry(roots: &Roots, entry: &GalleryEntry) -> Result<ResolvedGalleryEntry, String> {
    if !entry._identity.matches(entry) {
        return Err("gallery entry was not issued unchanged by a scan".to_owned());
    }
    if entry.id != entry.relative_path || !valid_query_shape(&entry.relative_path).is_ok() {
        return Err("unsafe listed gallery entry path".to_owned());
    }
    let (category, name) = match entry.relative_path.split_once('/') {
        Some(("pictures", name)) if !name.contains('/') => (GalleryCategory::Pictures, name),
        Some(("captures", name)) if !name.contains('/') => (GalleryCategory::Captures, name),
        Some(_) => return Err("unsafe listed gallery entry path".to_owned()),
        None => (GalleryCategory::Darner, entry.relative_path.as_str()),
    };
    if entry.category != category || entry.name != name || !safe_component(name) || !is_png_name(name) {
        return Err("unsafe or invalid gallery entry name".to_owned());
    }
    let dir = category_dir(roots, category);
    let path = dir.join(name);
    if path.parent() != Some(dir.as_path()) || !path.starts_with(roots.screenshots_dir()) {
        return Err("gallery path escapes isolated screenshots folder".to_owned());
    }
    verify_contained(roots, &dir)?;
    verify_contained(roots, &path)?;
    let meta = std::fs::symlink_metadata(&path).map_err(|_| "listed gallery file is missing".to_owned())?;
    if metadata_is_reparse(&meta) || !meta.is_file() {
        return Err("listed gallery path is not a regular file".to_owned());
    }
    Ok(ResolvedGalleryEntry {
        id: entry.id.clone(),
        name: entry.name.clone(),
        relative_path: entry.relative_path.clone(),
        path,
        _sealed: (),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, UNIX_EPOCH};

    static NEXT: AtomicU64 = AtomicU64::new(1);

    fn temp_root(tag: &str) -> (PathBuf, Roots) {
        let base = std::env::temp_dir().join(format!(
            "indica-gallery-{tag}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        let roots = Roots::at(base.join("root")).unwrap();
        (base, roots)
    }

    fn png_header(width: u32, height: u32) -> Vec<u8> {
        let mut header = Vec::with_capacity(PNG_HEADER_BYTES);
        header.extend_from_slice(&PNG_SIGNATURE);
        header.extend_from_slice(&13u32.to_be_bytes());
        header.extend_from_slice(b"IHDR");
        header.extend_from_slice(&width.to_be_bytes());
        header.extend_from_slice(&height.to_be_bytes());
        header.extend_from_slice(&[8, 6, 0, 0, 0]); // bit depth, color type, compression, filter, interlace
        let crc = crc32(&header[12..29]);
        header.extend_from_slice(&crc.to_be_bytes());
        assert_eq!(header.len(), PNG_HEADER_BYTES);
        header
    }

    fn write_png(path: &Path, width: u32, height: u32, mtime_secs: Option<u64>) {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(path, png_header(width, height)).unwrap();
        if let Some(secs) = mtime_secs {
            let file = fs::OpenOptions::new().write(true).open(path).unwrap();
            let time = UNIX_EPOCH + Duration::from_secs(secs);
            file.set_times(fs::FileTimes::new().set_modified(time)).unwrap();
        }
    }

    fn screenshots(roots: &Roots) -> PathBuf {
        roots.screenshots_dir()
    }

    #[test]
    fn png_header_validation_detects_valid_truncated_and_corrupt_headers() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        let valid = png_header(1920, 1080);
        assert_eq!(parse_png_header(&valid), Ok(PngDimensions { width: 1920, height: 1080 }));
        assert!(parse_png_header(&valid[..7]).unwrap_err().contains("truncated PNG signature"));
        assert!(parse_png_header(&valid[..20]).unwrap_err().contains("truncated PNG IHDR header"));
        let mut bad_sig = valid.clone();
        bad_sig[0] = 0;
        assert!(parse_png_header(&bad_sig).unwrap_err().contains("invalid PNG signature"));
        let mut bad_len = valid.clone();
        bad_len[11] = 12;
        assert!(parse_png_header(&bad_len).unwrap_err().contains("invalid PNG IHDR length"));
        let mut bad_type = valid.clone();
        bad_type[12..16].copy_from_slice(b"IDAT");
        assert!(parse_png_header(&bad_type).unwrap_err().contains("missing PNG IHDR chunk"));
        let mut bad_crc = valid.clone();
        bad_crc[29] ^= 0xFF;
        assert!(parse_png_header(&bad_crc).unwrap_err().contains("invalid PNG IHDR CRC"));
        assert!(parse_png_header(&png_header(0, 1080)).unwrap_err().contains("invalid PNG dimensions"));
        assert!(parse_png_header(&png_header(1920, 0)).unwrap_err().contains("invalid PNG dimensions"));
        assert!(parse_png_header(&[]).unwrap_err().contains("truncated PNG signature"));
    }

    #[test]
    fn scan_orders_newest_first_then_name_and_extracts_dimensions_and_metadata() {
        let (base, roots) = temp_root("order");
        let shots = screenshots(&roots);
        write_png(&shots.join("old.png"), 1280, 720, Some(100));
        write_png(&shots.join("new.PNG"), 2560, 1440, Some(300));
        write_png(&shots.join("mid.PnG"), 3840, 2160, Some(200));
        // Same timestamp as mid: name tie-break puts alpha before mid.
        write_png(&shots.join("alpha.png"), 800, 600, Some(200));
        let index = scan_category(&roots, GalleryCategory::Darner);
        assert!(!index.missing && !index.truncated);
        assert!(index.skipped.is_empty());
        assert_eq!(index.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["new.PNG", "alpha.png", "mid.PnG", "old.png"]);
        let new = &index.entries[0];
        assert_eq!((new.width, new.height, new.bytes, new.valid), (Some(2560), Some(1440), PNG_HEADER_BYTES as u64, true));
        assert_eq!(new.category, GalleryCategory::Darner);
        assert_eq!(new.name, "new.PNG");
        assert_eq!(new.relative_path, "new.PNG");
        assert!(new.modified.is_some());
        assert!(new.reason.is_none());
        assert_eq!((index.entries[1].width, index.entries[1].height), (Some(800), Some(600)));
        assert_eq!((index.entries[3].width, index.entries[3].height), (Some(1280), Some(720)));
        // Repeated scans are deterministic.
        assert_eq!(scan_category(&roots, GalleryCategory::Darner), index);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn scan_reports_invalid_and_truncated_pngs_with_reasons_and_ignores_non_png() {
        let (base, roots) = temp_root("invalid");
        let shots = screenshots(&roots);
        fs::create_dir_all(&shots).unwrap();
        write_png(&shots.join("good.png"), 1024, 768, Some(10));
        fs::write(shots.join("empty.png"), b"").unwrap();
        fs::write(shots.join("truncated.png"), &png_header(640, 480)[..12]).unwrap();
        fs::write(shots.join("not-png.png"), b"just some text, not a png").unwrap();
        let mut bad_crc = png_header(640, 480);
        bad_crc[32] ^= 0xFF;
        fs::write(shots.join("bad-crc.png"), bad_crc).unwrap();
        fs::write(shots.join("zero.png"), png_header(0, 480)).unwrap();
        fs::write(shots.join("notes.txt"), b"not a screenshot").unwrap();
        fs::write(shots.join("no-extension"), b"not a screenshot").unwrap();
        fs::create_dir_all(shots.join("folder.png")).unwrap();
        let index = scan_category(&roots, GalleryCategory::Darner);
        assert!(!index.missing);
        // .png regular files are indexed (including invalid header ones); non-.png files ignored.
        let by_name: std::collections::BTreeMap<&str, &GalleryEntry> = index.entries.iter().map(|e| (e.name.as_str(), e)).collect();
        assert_eq!(
            by_name.keys().copied().collect::<Vec<_>>(),
            ["bad-crc.png", "empty.png", "good.png", "not-png.png", "truncated.png", "zero.png"]
        );
        assert!(by_name["good.png"].valid && by_name["good.png"].width == Some(1024) && by_name["good.png"].height == Some(768));
        for (name, needle) in [
            ("bad-crc.png", "CRC"),
            ("empty.png", "truncated"),
            ("not-png.png", "signature"),
            ("truncated.png", "truncated"),
            ("zero.png", "dimensions"),
        ] {
            let entry = by_name[name];
            assert!(!entry.valid, "{name} should be invalid");
            assert!(entry.width.is_none() && entry.height.is_none(), "{name}");
            assert!(entry.reason.as_deref().is_some_and(|r| r.contains(needle)), "{name}: {:?}", entry.reason);
        }
        // Directory named .png is skipped with a reason, not indexed.
        assert!(index.skipped.iter().any(|s| s.id == "folder.png" && s.reason.contains("not a regular file")), "{:?}", index.skipped);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn nested_allowed_categories_are_scanned_and_missing_or_empty_dirs_reported_honestly() {
        let (base, roots) = temp_root("nested");
        // Missing root/categories.
        let missing = scan(&roots);
        assert!(missing.missing && missing.entries.is_empty() && missing.skipped.is_empty() && !missing.truncated);
        let missing_pictures = scan_category(&roots, GalleryCategory::Pictures);
        assert!(missing_pictures.missing && missing_pictures.entries.is_empty());
        // Create only empty screenshots folder: root category exists and is empty.
        fs::create_dir_all(screenshots(&roots)).unwrap();
        let empty_root = scan_category(&roots, GalleryCategory::Darner);
        assert!(!empty_root.missing && empty_root.entries.is_empty());
        assert!(scan_category(&roots, GalleryCategory::Captures).missing);
        // Populate all three categories with nested ids.
        let shots = screenshots(&roots);
        write_png(&shots.join("root.png"), 100, 100, Some(30));
        write_png(&shots.join("pictures").join("pic.png"), 200, 200, Some(20));
        write_png(&shots.join("captures").join("cap.png"), 300, 300, Some(10));
        // Arbitrary nested folders are not allowed gallery categories.
        write_png(&shots.join("other").join("hidden.png"), 400, 400, Some(40));
        let all = scan(&roots);
        assert!(!all.missing && !all.truncated);
        assert_eq!(all.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["root.png", "pictures/pic.png", "captures/cap.png"]);
        assert_eq!(all.entries.iter().map(|e| (e.name.as_str(), e.category, e.relative_path.as_str())).collect::<Vec<_>>(), [
            ("root.png", GalleryCategory::Darner, "root.png"),
            ("pic.png", GalleryCategory::Pictures, "pictures/pic.png"),
            ("cap.png", GalleryCategory::Captures, "captures/cap.png"),
        ]);
        let pictures = scan_category(&roots, GalleryCategory::Pictures);
        assert_eq!(pictures.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["pictures/pic.png"]);
        assert_eq!((pictures.entries[0].width, pictures.entries[0].height), (Some(200), Some(200)));
        // Category matching uses exact trimmed lowercase words like screenshot
        // capture; arbitrary other env values (including external paths) map to
        // the default darner category and are never scanned.
        assert_eq!(GalleryCategory::from_folder_setting("darner"), GalleryCategory::Darner);
        assert_eq!(GalleryCategory::from_folder_setting(" pictures "), GalleryCategory::Pictures);
        assert_eq!(GalleryCategory::from_folder_setting("captures"), GalleryCategory::Captures);
        assert_eq!(GalleryCategory::from_folder_setting("Pictures"), GalleryCategory::Darner);
        assert_eq!(GalleryCategory::from_folder_setting("CAPTURES"), GalleryCategory::Darner);
        assert_eq!(GalleryCategory::from_folder_setting(r"D:\Pictures"), GalleryCategory::Darner);
        assert_eq!(current_category("darner", None), GalleryCategory::Darner);
        assert_eq!(current_category("pictures", None), GalleryCategory::Pictures);
        assert_eq!(current_category("captures", None), GalleryCategory::Captures);
        assert_eq!(current_category("Pictures", None), GalleryCategory::Darner);
        assert_eq!(current_category("pictures", Some("captures")), GalleryCategory::Captures);
        assert_eq!(current_category("pictures", Some(" captures ")), GalleryCategory::Captures);
        assert_eq!(current_category("captures", Some("darner")), GalleryCategory::Darner);
        assert_eq!(current_category("captures", Some("Pictures")), GalleryCategory::Darner);
        assert_eq!(current_category("captures", Some("CAPTURES")), GalleryCategory::Darner);
        assert_eq!(current_category("pictures", Some(r"D:\Personal\Shots")), GalleryCategory::Darner);
        assert_eq!(current_category("captures", Some("  ")), GalleryCategory::Captures);
        let current = scan_current_with(&roots, "pictures", None);
        assert_eq!(current.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["pictures/pic.png"]);
        let external = base.join("personal");
        write_png(&external.join("outside.png"), 500, 500, Some(50));
        let ignored_external = scan_current_with(&roots, "captures", external.to_str());
        assert_eq!(ignored_external.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["root.png"]);
        assert!(!ignored_external.entries.iter().any(|e| e.name == "outside.png"));
        let ignored_case = scan_current_with(&roots, "pictures", Some("Pictures"));
        assert_eq!(ignored_case.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(), ["root.png"]);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn entry_cap_is_bounded_and_deterministic() {
        let (base, roots) = temp_root("cap");
        let shots = screenshots(&roots);
        for (i, name) in ["e.png", "b.png", "d.png", "a.png", "c.png"].into_iter().enumerate() {
            write_png(&shots.join(name), 10 + i as u32, 20 + i as u32, Some(100));
        }
        let limited = scan_categories_limited(&roots, &[GalleryCategory::Darner], 3);
        assert!(limited.truncated);
        assert_eq!(limited.entries.len(), 3);
        // Deterministic pre-cap order by name, then same-timestamp name sort.
        assert_eq!(limited.entries.iter().map(|e| e.name.as_str()).collect::<Vec<_>>(), ["a.png", "b.png", "c.png"]);
        assert_eq!(scan_categories_limited(&roots, &[GalleryCategory::Darner], 3), limited);
        let full = scan_category(&roots, GalleryCategory::Darner);
        assert!(!full.truncated);
        assert_eq!(full.entries.len(), 5);
        assert!(MAX_GALLERY_ENTRIES >= 3 && full.entries.len() <= MAX_GALLERY_ENTRIES);
        // Exactly at the limit is not truncated.
        let exact = scan_categories_limited(&roots, &[GalleryCategory::Darner], 5);
        assert!(!exact.truncated && exact.entries.len() == 5);
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn global_top_cap_keeps_newest_across_categories_deterministically() {
        let (base, roots) = temp_root("global-cap");
        let shots = screenshots(&roots);
        write_png(&shots.join("darner-old.png"), 100, 100, Some(100));
        write_png(&shots.join("darner-mid.png"), 101, 101, Some(200));
        write_png(&shots.join("captures").join("cap.png"), 200, 200, Some(300));
        write_png(&shots.join("pictures").join("pic.png"), 300, 300, Some(400));
        // Global ordering across all categories.
        let all = scan(&roots);
        assert!(!all.missing && !all.truncated);
        assert_eq!(
            all.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            ["pictures/pic.png", "captures/cap.png", "darner-mid.png", "darner-old.png"]
        );
        // Newer files in later categories are retained over older files in the
        // first category (no category-priority truncation).
        let top2 = scan_categories_limited(&roots, &GalleryCategory::ALL, 2);
        assert!(top2.truncated);
        assert_eq!(
            top2.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            ["pictures/pic.png", "captures/cap.png"]
        );
        assert_eq!(top2, scan_categories_limited(&roots, &GalleryCategory::ALL, 2));
        // Exactly at the global limit is not truncated.
        let exact = scan_categories_limited(&roots, &GalleryCategory::ALL, 4);
        assert!(!exact.truncated);
        assert_eq!(exact.entries, all.entries);
        // Tie-break across categories: same modified time, then name, then id.
        write_png(&shots.join("same.png"), 10, 10, Some(500));
        write_png(&shots.join("pictures").join("same.png"), 11, 11, Some(500));
        write_png(&shots.join("captures").join("aaa.png"), 12, 12, Some(500));
        let tied = scan(&roots);
        assert_eq!(
            tied.entries.iter().map(|e| e.id.as_str()).collect::<Vec<_>>(),
            [
                "captures/aaa.png",
                "pictures/same.png",
                "same.png",
                "pictures/pic.png",
                "captures/cap.png",
                "darner-mid.png",
                "darner-old.png",
            ]
        );
        assert_eq!(tied, scan(&roots));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn top_cap_is_deterministic_across_more_than_4096_directory_entries() {
        let (base, roots) = temp_root("over-4096");
        let shots = screenshots(&roots);
        fs::create_dir_all(&shots).unwrap();
        let header = png_header(32, 32);
        let old_count = 4096usize;
        let new_count = 8usize;
        let write_with_mtime = |name: String, secs: u64| {
            let path = shots.join(name);
            fs::write(&path, &header).unwrap();
            let file = fs::OpenOptions::new().write(true).open(&path).unwrap();
            file.set_times(fs::FileTimes::new().set_modified(UNIX_EPOCH + Duration::from_secs(secs))).unwrap();
        };
        for i in 0..old_count {
            write_with_mtime(format!("old-{i:04}.png"), 1_000);
        }
        // Newer names that sort after the old batch: a raw read_dir order cap
        // would drop them, the global top-K keeps them deterministically.
        for i in 0..new_count {
            write_with_mtime(format!("zz-new-{i}.png"), 2_000);
        }
        let index = scan_category(&roots, GalleryCategory::Darner);
        assert!(index.truncated && !index.missing);
        assert_eq!(index.entries.len(), MAX_GALLERY_ENTRIES);
        for (i, entry) in index.entries[..new_count].iter().enumerate() {
            assert_eq!(entry.name, format!("zz-new-{i}.png"));
            assert!(entry.valid && entry.width == Some(32) && entry.height == Some(32));
        }
        assert_eq!(index.entries[new_count].id, "old-0000.png");
        assert_eq!(
            index.entries.last().unwrap().id,
            format!("old-{:04}.png", MAX_GALLERY_ENTRIES - new_count - 1)
        );
        assert_eq!(index, scan_category(&roots, GalleryCategory::Darner));
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn public_resolve_is_listed_only_and_refuses_unlisted_or_constructed_entries() {
        let (base, roots) = temp_root("listed-only");
        let shots = screenshots(&roots);
        write_png(&shots.join("listed.png"), 64, 64, Some(10));
        let index = scan_category(&roots, GalleryCategory::Darner);
        assert_eq!(index.entries.len(), 1);
        // Files that exist in the isolated folder after the scan are not listed.
        write_png(&shots.join("unlisted.png"), 64, 64, Some(20));
        write_png(&shots.join("pictures").join("unlisted-pic.png"), 64, 64, Some(30));
        assert!(index.resolve(&roots, "unlisted.png").unwrap_err().contains("not in the index"));
        assert!(index.resolve(&roots, "pictures/unlisted-pic.png").unwrap_err().contains("not in the index"));
        // A constructed entry for an existing but unlisted file is not part of the
        // scanned index and cannot be resolved through the public string lookup.
        let constructed = GalleryEntry {
            id: "unlisted.png".into(),
            name: "unlisted.png".into(),
            relative_path: "unlisted.png".into(),
            category: GalleryCategory::Darner,
            bytes: PNG_HEADER_BYTES as u64,
            modified: Some(UNIX_EPOCH + Duration::from_secs(20)),
            width: Some(64),
            height: Some(64),
            valid: true,
            reason: None,
            _identity: EntryIdentity {
                id: "unlisted.png".into(),
                name: "unlisted.png".into(),
                relative_path: "unlisted.png".into(),
                category: GalleryCategory::Darner,
            },
        };
        assert!(!index.entries.contains(&constructed));
        assert!(index.resolve(&roots, &constructed.id).unwrap_err().contains("not in the index"));
        assert!(index.resolve(&roots, &constructed.name).unwrap_err().contains("not in the index"));
        // Even a mutated clone injected into the public entries vector is rejected
        // because its scan-issued identity no longer matches its public fields.
        let mut tampered = index.clone();
        let mut forged = index.entries[0].clone();
        forged.id = "unlisted.png".into();
        forged.name = "unlisted.png".into();
        forged.relative_path = "unlisted.png".into();
        tampered.entries.push(forged);
        assert!(tampered.resolve(&roots, "unlisted.png").unwrap_err().contains("not issued unchanged"));
        // Fresh rescans list the files, and only then does lookup succeed.
        let rescanned = scan(&roots);
        assert!(rescanned.resolve(&roots, "unlisted.png").is_ok());
        assert!(rescanned.resolve(&roots, "pictures/unlisted-pic.png").is_ok());
        // A missing category index never falls back to filesystem names.
        let missing = scan_category(&roots, GalleryCategory::Captures);
        assert!(missing.missing && missing.entries.is_empty());
        assert!(missing.resolve(&roots, "unlisted.png").unwrap_err().contains("not in the index"));
        // Traversal/escape via the public API still refuses.
        for bad in [
            "../unlisted.png",
            "pictures/../unlisted.png",
            "/unlisted.png",
            r"C:\unlisted.png",
            r"\\server\share\unlisted.png",
            "pictures/CON.png",
        ] {
            assert!(rescanned.resolve(&roots, bad).is_err(), "accepted unsafe lookup {bad:?}");
        }
        let _ = fs::remove_dir_all(&base);
    }

    #[test]
    fn lookup_resolves_listed_entries_and_rejects_traversal_absolute_unc_device_and_escape() {
        let (base, roots) = temp_root("lookup");
        let shots = screenshots(&roots);
        write_png(&shots.join("root.png"), 100, 100, Some(30));
        write_png(&shots.join("pictures").join("pic.png"), 200, 200, Some(20));
        write_png(&shots.join("captures").join("cap.png"), 300, 300, Some(10));
        write_png(&shots.join("captures").join("pic.png"), 301, 301, Some(5));
        let index = scan(&roots);
        let resolved = index.resolve(&roots, "pictures/pic.png").unwrap();
        assert_eq!(resolved.path, shots.join("pictures").join("pic.png"));
        assert_eq!((resolved.id.as_str(), resolved.name.as_str()), ("pictures/pic.png", "pic.png"));
        assert!(resolved.path.starts_with(shots.as_path()));
        let by_name = index.resolve(&roots, "root.png").unwrap();
        assert_eq!(by_name.path, shots.join("root.png"));
        // Duplicate file name across categories is ambiguous by bare name and resolves by id.
        assert!(index.resolve(&roots, "pic.png").unwrap_err().contains("ambiguous"));
        assert!(index.resolve(&roots, "captures/pic.png").is_ok());
        // Traversal, absolute, UNC, device, non-png and unlisted names are refused.
        for bad in [
            "",
            ".",
            "..",
            "../outside.png",
            "..\\outside.png",
            "pictures/../root.png",
            "pictures/../../outside.png",
            "pictures/./pic.png",
            "pictures/sub/pic.png",
            "/absolute.png",
            "C:\\Windows\\win.png",
            "C:relative.png",
            "\\\\server\\share\\pic.png",
            "//server/share/pic.png",
            "CON.png",
            "pictures/CON.png",
            "nul.txt",
            "pictures\\pic.png",
            "pic.txt",
            "not-listed.png",
            "darner/root.png",
            "root.png.",
            "root.png:stream",
        ] {
            assert!(index.resolve(&roots, bad).is_err(), "accepted unsafe lookup {bad:?}");
        }
        // Crafted listed entries with traversal/device/absolute/mismatched fields are refused.
        let good = index.entries.iter().find(|e| e.id == "pictures/pic.png").unwrap();
        for mutate in [
            |e: &mut GalleryEntry| e.relative_path = "../outside.png".into(),
            |e: &mut GalleryEntry| e.relative_path = "pictures/../outside.png".into(),
            |e: &mut GalleryEntry| e.relative_path = "C:\\outside.png".into(),
            |e: &mut GalleryEntry| e.relative_path = "\\\\server\\share\\x.png".into(),
            |e: &mut GalleryEntry| e.relative_path = "pictures/CON.png".into(),
            |e: &mut GalleryEntry| e.id = "other.png".into(),
            |e: &mut GalleryEntry| e.name = "other.png".into(),
            |e: &mut GalleryEntry| e.category = GalleryCategory::Captures,
            |e: &mut GalleryEntry| e.relative_path = "captures/x.png".into(),
        ] {
            let mut crafted = good.clone();
            mutate(&mut crafted);
            assert!(resolve_gallery_entry(&roots, &crafted).is_err(), "accepted crafted entry {crafted:?}");
        }
        // Entry that disappears after listing is refused on fresh existence check.
        fs::remove_file(shots.join("root.png")).unwrap();
        let stale = index.entries.iter().find(|e| e.id == "root.png").unwrap();
        assert!(resolve_gallery_entry(&roots, stale).unwrap_err().contains("missing"));
        // The resolved path is only an isolated root path; outside sentinel is untouched.
        let outside = base.join("outside.png");
        write_png(&outside, 9, 9, Some(1));
        assert!(index.resolve(&roots, "outside.png").is_err());
        assert_eq!(fs::read(&outside).unwrap(), png_header(9, 9));
        let _ = fs::remove_dir_all(&base);
    }

    #[cfg(windows)]
    fn try_junction(link: &Path, target: &Path) -> bool {
        std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(link)
            .arg(target)
            .output()
            .is_ok_and(|out| out.status.success())
    }

    #[test]
    #[cfg(windows)]
    fn junctions_and_reparse_points_do_not_escape_the_isolated_gallery() {
        let (base, roots) = temp_root("junction");
        let outside = base.join("outside-shots");
        write_png(&outside.join("secret.png"), 999, 999, Some(500));
        let shots = screenshots(&roots);
        fs::create_dir_all(shots.join("pictures")).unwrap();
        let outside_link = shots.join("pictures").join("linked.png");
        // A junction named like a PNG inside an allowed category must be skipped.
        if !try_junction(&outside_link, &outside) {
            let _ = fs::remove_dir_all(&base);
            panic!("could not create test junction (mklink /J failed)");
        }
        let index = scan_category(&roots, GalleryCategory::Pictures);
        assert!(index.entries.is_empty(), "junction content was indexed: {:?}", index.entries);
        assert!(index.skipped.iter().any(|s| s.id.ends_with("linked.png") && s.reason.contains("reparse")), "{:?}", index.skipped);
        assert_eq!(fs::read(outside.join("secret.png")).unwrap(), png_header(999, 999));
        let _ = fs::remove_dir(&outside_link);
        // A category folder itself as a junction is refused, not traversed.
        fs::remove_dir_all(shots.join("pictures")).unwrap();
        if !try_junction(&shots.join("pictures"), &outside) {
            let _ = fs::remove_dir_all(&base);
            panic!("could not create test category junction (mklink /J failed)");
        }
        let all = scan(&roots);
        assert!(all.entries.is_empty(), "category junction content was indexed: {:?}", all.entries);
        assert!(all.skipped.iter().any(|s| s.id == "pictures" && s.reason.contains("reparse")), "{:?}", all.skipped);
        let _ = fs::remove_dir(&shots.join("pictures"));
        let _ = fs::remove_dir_all(&base);
    }
}
