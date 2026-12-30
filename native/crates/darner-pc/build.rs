//! The texts of the F1 menu: Darner's own in every language it has (`locales/*.json`), as a table in the program.
mod build_pictures;

use std::collections::BTreeMap;
use std::fmt::Write;
use std::path::Path;

struct Locale {
    tag: String,
    name: String,
    aliases: Vec<String>,
    messages: BTreeMap<String, String>,
}

struct Parser<'a> {
    src: &'a [u8],
    pos: usize,
}

impl<'a> Parser<'a> {
    fn new(src: &'a str) -> Self {
        let src = src.strip_prefix('\u{feff}').unwrap_or(src);
        Self { src: src.as_bytes(), pos: 0 }
    }

    fn skip_ws(&mut self) {
        while let Some(&b) = self.src.get(self.pos) {
            if matches!(b, b' ' | b'\t' | b'\r' | b'\n') {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn peek(&mut self) -> Option<u8> {
        self.skip_ws();
        self.src.get(self.pos).copied()
    }

    fn expect(&mut self, expected: u8) -> Result<(), String> {
        self.skip_ws();
        match self.src.get(self.pos) {
            Some(&b) if b == expected => {
                self.pos += 1;
                Ok(())
            }
            Some(&b) => Err(format!("expected {:?} at byte {}, got {:?}", expected as char, self.pos, b as char)),
            None => Err(format!("expected {:?} at EOF", expected as char)),
        }
    }

    fn parse_hex4(&mut self) -> Result<u16, String> {
        let mut val = 0u16;
        for _ in 0..4 {
            let b = *self.src.get(self.pos).ok_or("unexpected EOF in \\u escape")?;
            self.pos += 1;
            let digit = match b {
                b'0'..=b'9' => b - b'0',
                b'a'..=b'f' => b - b'a' + 10,
                b'A'..=b'F' => b - b'A' + 10,
                _ => return Err(format!("invalid hex digit {:?} in \\u escape", b as char)),
            };
            val = (val << 4) | u16::from(digit);
        }
        Ok(val)
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.expect(b'"')?;
        let mut out = String::new();
        while self.pos < self.src.len() {
            let b = self.src[self.pos];
            if b == b'"' {
                self.pos += 1;
                return Ok(out);
            }
            if b == b'\\' {
                self.pos += 1;
                let esc = *self.src.get(self.pos).ok_or("unexpected EOF after \\")?;
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\u{0008}'),
                    b'f' => out.push('\u{000c}'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let code = self.parse_hex4()?;
                        if (0xD800..=0xDBFF).contains(&code) {
                            if self.src.get(self.pos..self.pos + 2) != Some(b"\\u") {
                                return Err("unpaired high surrogate in \\u escape".into());
                            }
                            self.pos += 2;
                            let low = self.parse_hex4()?;
                            if !(0xDC00..=0xDFFF).contains(&low) {
                                return Err("invalid low surrogate in \\u escape".into());
                            }
                            let cp = 0x10000 + (((u32::from(code) - 0xD800) << 10) | (u32::from(low) - 0xDC00));
                            let ch = char::from_u32(cp).ok_or("invalid Unicode scalar value")?;
                            out.push(ch);
                        } else {
                            let ch = char::from_u32(u32::from(code)).ok_or("invalid Unicode scalar value")?;
                            out.push(ch);
                        }
                    }
                    other => return Err(format!("unsupported escape \\{}", other as char)),
                }
                continue;
            }
            if b < 0x20 {
                return Err(format!("unescaped control byte 0x{b:02X} in string"));
            }
            let rest = std::str::from_utf8(&self.src[self.pos..]).map_err(|e| format!("invalid UTF-8: {e}"))?;
            let ch = rest.chars().next().unwrap();
            out.push(ch);
            self.pos += ch.len_utf8();
        }
        Err("unterminated string".into())
    }

    fn parse_string_array(&mut self) -> Result<Vec<String>, String> {
        self.expect(b'[')?;
        let mut items = Vec::new();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(items);
        }
        loop {
            items.push(self.parse_string()?);
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(items);
                }
                other => return Err(format!("expected ',' or ']' in array, got {other:?}")),
            }
        }
    }

    fn parse_messages(&mut self) -> Result<BTreeMap<String, String>, String> {
        self.expect(b'{')?;
        let mut map = BTreeMap::new();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(map);
        }
        loop {
            let key = self.parse_string()?;
            self.expect(b':')?;
            let val = self.parse_string()?;
            if map.insert(key.clone(), val).is_some() {
                return Err(format!("duplicate message key {key:?}"));
            }
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(map);
                }
                other => return Err(format!("expected ',' or '}}' in messages, got {other:?}")),
            }
        }
    }

    fn parse_locale(&mut self) -> Result<Locale, String> {
        self.expect(b'{')?;
        let mut tag = None;
        let mut name = None;
        let mut aliases = Vec::new();
        let mut messages = None;

        if self.peek() != Some(b'}') {
            loop {
                let field = self.parse_string()?;
                self.expect(b':')?;
                match field.as_str() {
                    "tag" => tag = Some(self.parse_string()?),
                    "name" => name = Some(self.parse_string()?),
                    "aliases" => aliases = self.parse_string_array()?,
                    "messages" => messages = Some(self.parse_messages()?),
                    other => return Err(format!("unknown top-level field {other:?}")),
                }
                match self.peek() {
                    Some(b',') => self.pos += 1,
                    Some(b'}') => {
                        self.pos += 1;
                        break;
                    }
                    other => return Err(format!("expected ',' or '}}' at top level, got {other:?}")),
                }
            }
        } else {
            self.pos += 1;
        }
        if self.peek().is_some() {
            return Err(format!("trailing content at byte {}", self.pos));
        }

        Ok(Locale {
            tag: tag.ok_or("missing \"tag\"")?,
            name: name.ok_or("missing \"name\"")?,
            aliases,
            messages: messages.ok_or("missing \"messages\"")?,
        })
    }
}

/// `forward/nvngx.rs` as a library in `OUT_DIR`, which `render/neural_direct.rs` has in it. (As in Darner's build.)
fn forwarder() {
    println!("cargo:rerun-if-changed=forward/nvngx.rs");
    let var = |name: &str| std::env::var_os(name).expect("cargo sets it");
    // (A cross build names its linker to cargo, which hands it on.)
    let linker = std::env::var_os("RUSTC_LINKER").map(|path| {
        let mut arg = std::ffi::OsString::from("linker=");
        arg.push(path);
        ["-C".into(), arg]
    });
    let status = std::process::Command::new(var("RUSTC"))
        .args(["--crate-type", "cdylib", "--crate-name", "darner_nvngx", "--edition", "2021"])
        .args(["-C", "opt-level=2", "-C", "panic=abort", "-C", "strip=symbols", "-C", "target-feature=+crt-static"])
        // (A debug record would name this machine's folders in the program.)
        .args(["-C", "link-arg=/DEBUG:NONE"])
        .arg("--target")
        .arg(var("TARGET"))
        .arg("-o")
        .arg(Path::new(&var("OUT_DIR")).join("darner_nvngx.dll"))
        .arg("forward/nvngx.rs")
        .args(linker.into_iter().flatten())
        .status()
        .expect("rustc runs");
    assert!(status.success(), "forward/nvngx.rs did not compile");
}

/// `DARNER_NATIVE_USUAL=<file>`: the names of what runs usually draw with (`render/usual.rs`, whose tests make the file). Without it there are none.
fn usual() {
    println!("cargo:rerun-if-env-changed=DARNER_NATIVE_USUAL");
    let names = match std::env::var_os("DARNER_NATIVE_USUAL").filter(|file| !file.is_empty()) {
        Some(file) => {
            println!("cargo:rerun-if-changed={}", Path::new(&file).display());
            std::fs::read(&file).unwrap_or_else(|e| panic!("DARNER_NATIVE_USUAL: {}: {e}", Path::new(&file).display()))
        }
        None => Vec::new(),
    };
    assert!(names.len().is_multiple_of(16), "DARNER_NATIVE_USUAL is no list of names");
    std::fs::write(Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("usual.bin"), names).expect("writing usual.bin");
}

/// Personal-achievement-sound embedding: `INDICA_ACHIEVEMENT_SOUND_PATH` names
/// the exact user-supplied MP3 compiled into the binary; it is read at compile
/// time only and never from Downloads at runtime. A marked personal build
/// (`INDICA_PERSONAL_BUILD=1`) refuses to compile without it.
fn embedded_achievement_sound() {
    const EXPECTED_SIZE: u64 = 20_826;
    println!("cargo:rerun-if-env-changed=INDICA_ACHIEVEMENT_SOUND_PATH");
    let personal = std::env::var("INDICA_PERSONAL_BUILD").as_deref() == Ok("1");
    let path = std::env::var_os("INDICA_ACHIEVEMENT_SOUND_PATH").filter(|value| !value.is_empty());
    let generated = match path {
        Some(path) => {
            let path = Path::new(&path);
            println!("cargo:rerun-if-changed={}", path.display());
            let meta = std::fs::metadata(path)
                .unwrap_or_else(|e| panic!("INDICA_ACHIEVEMENT_SOUND_PATH {}: {e}", path.display()));
            assert!(meta.is_file(), "INDICA_ACHIEVEMENT_SOUND_PATH is not a regular file: {}", path.display());
            assert_eq!(
                meta.len(),
                EXPECTED_SIZE,
                "INDICA_ACHIEVEMENT_SOUND_PATH must be the exact {EXPECTED_SIZE}-byte supplied MP3: {}",
                path.display()
            );
            let path = path
                .canonicalize()
                .unwrap_or_else(|e| panic!("INDICA_ACHIEVEMENT_SOUND_PATH {}: {e}", path.display()));
            let path = path.to_str().expect("embedded achievement sound path must be UTF-8");
            format!("pub(super) static EMBEDDED_SOUND: Option<&[u8]> = Some(include_bytes!({path:?}));\n")
        }
        None => {
            assert!(!personal, "INDICA_PERSONAL_BUILD=1 requires INDICA_ACHIEVEMENT_SOUND_PATH to the supplied MP3");
            "pub(super) static EMBEDDED_SOUND: Option<&[u8]> = None;\n".to_owned()
        }
    };
    let out = Path::new(&std::env::var_os("OUT_DIR").unwrap()).join("embedded_achievement_sound.rs");
    std::fs::write(out, generated).expect("writing embedded_achievement_sound.rs");
}

fn main() {
    println!("cargo:rustc-check-cfg=cfg(darner_profile_train)");
    println!("cargo:rustc-check-cfg=cfg(indica_private_preview)");
    println!("cargo:rerun-if-env-changed=INDICA_PERSONAL_BUILD");
    println!("cargo:rerun-if-env-changed=DARNER_PROFILE_TRAIN");
    println!("cargo:rerun-if-env-changed=INDICA_PRIVATE_PREVIEW");
    println!("cargo:rerun-if-env-changed=INDICA_PRIVATE_PREVIEW_MANIFEST");
    if std::env::var("DARNER_PROFILE_TRAIN").as_deref() == Ok("1") {
        println!("cargo:rustc-cfg=darner_profile_train");
    }
    if std::env::var("INDICA_PRIVATE_PREVIEW").as_deref() == Ok("1") {
        println!("cargo:rustc-cfg=indica_private_preview");
        private_preview_allowlist();
    }
    println!("cargo:rerun-if-changed=build.rs");
    embedded_achievement_sound();
    build_pictures::write();
    forwarder();
    usual();
    let dir = Path::new("../../../locales");
    println!("cargo:rerun-if-changed={}", dir.display());
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap_or_else(|e| panic!("{}: {e}", dir.display()))
        .map(|entry| entry.unwrap().path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "json"))
        .collect();
    files.sort();
    for path in &files {
        println!("cargo:rerun-if-changed={}", path.display());
    }
    let locales: Vec<Locale> = files
        .iter()
        .map(|path| {
            let text = std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            Parser::new(&text)
                .parse_locale()
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()))
        })
        .collect();
    let english = locales
        .iter()
        .position(|locale| locale.tag == "en")
        .expect("missing English catalog");
    let mut output = format!("const ENGLISH: usize = {english};\nconst CATALOGS: &[Catalog] = &[\n");
    for (i, locale) in locales.iter().enumerate() {
        let path = &files[i];
        assert!(
            !locale.tag.trim().is_empty() && !locale.name.trim().is_empty(),
            "{}: missing language tag or name",
            path.display()
        );
        assert!(
            !locales[..i].iter().any(|other| other.tag.eq_ignore_ascii_case(&locale.tag)),
            "{}: duplicate language tag {:?}",
            path.display(),
            locale.tag,
        );
        writeln!(
            output,
            "Catalog {{ tag: {:?}, name: {:?}, aliases: &{:?}, messages: &[",
            locale.tag, locale.name, locale.aliases
        )
        .unwrap();
        for (key, text) in &locale.messages {
            assert!(
                key.contains('.')
                    && key.split('.').all(|part| {
                        !part.is_empty()
                            && part
                                .bytes()
                                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
                    }),
                "{}: invalid message key {key:?}",
                path.display(),
            );
            assert!(
                locales[english].messages.contains_key(key),
                "{}: message key {key:?} has no English text",
                path.display(),
            );
            writeln!(output, "({key:?}, {text:?}),").unwrap();
        }
        output.push_str("]},\n");
    }
    output.push_str("];\n");
    let out = std::env::var_os("OUT_DIR").unwrap();
    std::fs::write(Path::new(&out).join("locales.rs"), output).unwrap();
}


/// Private-preview-only compile-time allowlist generated from the exact
/// embedded package manifest (`INDICA_PRIVATE_PREVIEW_MANIFEST`). Public builds
/// never set `INDICA_PRIVATE_PREVIEW=1`, so their unverified production gate
/// remains unchanged. This is a test-pin allowlist, not a live-compatibility
/// claim; runtime verification still checks the manifest/tree/pins/hashes.
fn private_preview_allowlist() {
    let path = std::env::var_os("INDICA_PRIVATE_PREVIEW_MANIFEST")
        .filter(|value| !value.is_empty())
        .expect("INDICA_PRIVATE_PREVIEW_MANIFEST is required with INDICA_PRIVATE_PREVIEW=1");
    let path = std::path::PathBuf::from(path);
    println!("cargo:rerun-if-changed={}", path.display());
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut format = None;
    let mut id = None;
    let mut version = None;
    let mut guest_build = None;
    let mut proof = None;
    let mut entry = None;
    let mut files = Vec::new();
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (key, value) = line
            .split_once('=')
            .unwrap_or_else(|| panic!("{}:{}: expected key = value", path.display(), index + 1));
        let (key, value) = (key.trim(), value.trim());
        let once = |slot: &mut Option<String>, value: &str| {
            assert!(slot.is_none() && !value.is_empty(), "{}:{}: duplicate/empty {key}", path.display(), index + 1);
            *slot = Some(value.to_owned());
        };
        match key {
            "format" => once(&mut format, value),
            "id" => once(&mut id, value),
            "version" => once(&mut version, value),
            "guest_build" => once(&mut guest_build, value),
            "proof" => once(&mut proof, value),
            "entry" => once(&mut entry, value),
            "file" => {
                let parts: Vec<&str> = value.split('|').map(str::trim).collect();
                assert!(parts.len() == 3, "{}:{}: bad file pin", path.display(), index + 1);
                let size: u64 = parts[1]
                    .parse()
                    .unwrap_or_else(|_| panic!("{}:{}: bad file size", path.display(), index + 1));
                let digest = parts[2].to_ascii_lowercase();
                assert!(
                    digest.len() == 64 && digest.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
                    "{}:{}: bad file SHA-256",
                    path.display(),
                    index + 1
                );
                files.push((parts[0].to_owned(), size, digest));
            }
            other => panic!("{}:{}: unknown manifest key {other}", path.display(), index + 1),
        }
    }
    let format = format.expect("preview manifest format");
    let id = id.expect("preview manifest id");
    let version = version.expect("preview manifest version");
    let guest_build = guest_build.expect("preview manifest guest_build");
    let proof = proof.expect("preview manifest proof");
    let entry = entry.expect("preview manifest entry");
    assert_eq!(format, "indica-optional-plugin-v2", "preview manifest format");
    assert_eq!(id, "kerosene", "preview manifest id");
    assert_eq!(version, "0.14.1-alpha", "preview manifest version");
    assert_eq!(
        guest_build, "b99f876b74d4a77f03af5f878223b27bd647b5c35a79d5decd9f716504239e93",
        "preview manifest guest_build"
    );
    assert!(
        proof.len() == 64 && proof.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "preview manifest proof must be lowercase 64-hex"
    );
    assert!(!files.is_empty(), "preview manifest has no file pins");
    assert!(files.iter().any(|(name, _, _)| name == &entry), "preview manifest entry is not pinned");
    let mut seen = std::collections::BTreeSet::new();
    for (name, _, _) in &files {
        assert!(seen.insert(name.to_ascii_lowercase()), "duplicate preview file pin: {name}");
    }
    let mut output = String::from("fn private_preview_allowlist() -> Vec<AllowlistEntry> {\n    vec![AllowlistEntry::verified(\n");
    let _ = writeln!(output, "        {:?},", id);
    let _ = writeln!(output, "        {:?},", version);
    let _ = writeln!(output, "        {:?},", guest_build);
    let _ = writeln!(output, "        {:?},", proof);
    let _ = writeln!(output, "        {:?},", entry);
    output.push_str("        vec![\n");
    for (name, size, sha256) in files {
        let _ = writeln!(
            output,
            "            PluginFilePin {{ name: {:?}.to_owned(), size: {size}, sha256: {:?}.to_owned() }},",
            name, sha256
        );
    }
    output.push_str("        ],\n    )]\n}\n");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap()).join("preview_allowlist.rs");
    std::fs::write(&out, output).expect("writing preview_allowlist.rs");
}
