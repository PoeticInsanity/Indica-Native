# Building Indica Native RC1 (Sanitized Reproducible Build)

This document records the exact reproducible build recipe for the Indica Native RC1 sanitized rebuild (29 December 2026): five bundled optional components, embedded user-supplied achievement sound, path sanitization, and corresponding source included in the release package. All paths below are placeholders; no local machine path is required or recorded.

## 1. Prerequisites

- Windows 10/11 x64.
- Rust via rustup, using the toolchain in `rust-toolchain.toml` (build commands use `--locked --offline`; dependency crates must already be available in the local cargo cache).
- Visual Studio 2022 C++ Build Tools and Windows 10/11 SDK.
- A clean checkout of the release source tree at `<repo>` (the exact release commit/tree recorded with the source archive).
- No game files are required or used by the build.

## 2. Required inputs and exact pins

Use placeholders in your own environment; keep these values outside the repository when building the release artifact:

| Placeholder | What it is | Required pin |
| --- | --- | --- |
| `<payload-dir>` | RC1 embedded optional-mod payload directory, containing the 261 payload files and `manifest.txt` | 261 files / **27,565,263 B**; `manifest.txt` 30,066 B SHA-256 **`49b8403f4ce0a389d3c90327fba5b6d49f0f5f7fd1c70849370c5b40fc6e3214`**. The exact manifest copy is in `docs/rc1-payload-manifest.txt`. |
| `<payload-dir>\live\Kerosene\settings.ini` | Fresh Kerosene settings seed selecting Indica Purple Haze | **878 B** SHA-256 **`bfab060e6330e7e9ffcc80249ca350480757e1b70d3ef8522109dd541a1a200f`** (ends with `theme_file=indica-purple-haze.ini`) |
| `<sound.mp3>` | User-supplied Xbox 360 achievement sound supplied separately at build time; **not included in the source archive** | **20,826 B** SHA-256 **`fc91ac82495869b191e70a3bf555f7f5b44ef63704da0bae4106414bb1f40bae`** |
| `<d3d12-dir>\D3D12Core.dll` | Microsoft Direct3D 12 Agility SDK runtime (SDK version 620 / package 1.620.2) | **4,874,024 B** SHA-256 **`70a6d47d335b4a15180544c01a35b84474522a369dc582d85fe057313a3aeaa0`** |
| `<d3d12-dir>\microsoft-d3d12-license.txt` | Microsoft D3D12 runtime license accompanying `D3D12Core.dll` | **13,152 B** SHA-256 **`c30b054818f141f016901bbb6260069bed3bdb0ee30bbad52f389258ec1a50af`** |
| `<render.pipelines>` | Prebuilt list of engine pipelines included as the release input | **50,787,993 B** SHA-256 **`18f99d02535cdaa09466d0768af331ca1a02593fb38c58751c6c4c56a1971983`** |

Payload contents (261 files / 27,565,263 B): Kerosene 244 files / 22,569,263 B, ViceHook 5 files / 3,410,211 B, Indica Purple Haze 4 files / 63,815 B, Fair Races 4 files / 358,629 B, Spotify Radio 4 files / 1,163,345 B; includes **13 license/notice files / 92,470 B** under `licenses/` (exact list and hashes in `THIRD-PARTY-NOTICES.md`). The same 13 files are included under `licenses/` in this source tree/source archive and are packaged as the release asset `Indica-Native-RC1-licenses.zip`. The sound file is not part of the payload or source archive.

Purple Haze GPL-3.0-or-later source assets are included in this repository/source archive under `contrib/purple-haze/` (`indica-purple-haze.ini` 2,753 B SHA-256 `5365cc4379a1a0e798683ff2ee6572dc2a9401521ace6ad2a554ebafce21c609`; `indica-purple-haze-credits.txt` 2,032 B SHA-256 `bd16b4f9eac739167caa44656e182ffa1830439d8b5ec050bc3c4f72a9efe076`; `indica-logo.png` 56,998 B SHA-256 `e846a0eecc0078c395d2835f101261d319647d150cca4d8e55437a6abec12ba7`). The payload manifest manifest copy is `docs/rc1-payload-manifest.txt`.

Before building, verify the inputs (PowerShell placeholder example):

```powershell
$Repo = '<repo>'
$Output = '<output>'
$PayloadDir = '<payload-dir>'
$Sound = '<sound.mp3>'
$D3D12Dir = '<d3d12-dir>'
$RenderPipelines = '<render.pipelines>'

(Get-Item "$PayloadDir\manifest.txt").Length                         # 30066
(Get-FileHash "$PayloadDir\manifest.txt" -Algorithm SHA256).Hash     # 49b8403f...
(Get-Item "$PayloadDir\live\Kerosene\settings.ini").Length           # 878
(Get-FileHash "$PayloadDir\live\Kerosene\settings.ini" -Algorithm SHA256).Hash # bfab060e...
(Get-Item $Sound).Length                                             # 20826
(Get-FileHash $Sound -Algorithm SHA256).Hash                         # fc91ac82...
(Get-FileHash "$D3D12Dir\D3D12Core.dll" -Algorithm SHA256).Hash      # 70a6d47d...
(Get-FileHash "$D3D12Dir\microsoft-d3d12-license.txt" -Algorithm SHA256).Hash # c30b0548...
(Get-Item $RenderPipelines).Length                                   # 50787993
(Get-FileHash $RenderPipelines -Algorithm SHA256).Hash               # 18f99d02...
```

All hashes are lowercase SHA-256 hex. Refuse to build if any pin differs.

## 3. Required environment variables

Set these for both build stages (or at least the stage noted):

```powershell
$env:INDICA_PRIVATE_PREVIEW = '1'
$env:INDICA_PERSONAL_BUILD = '1'
$env:INDICA_ACHIEVEMENT_SOUND_PATH = $Sound
$env:INDICA_PRIVATE_PREVIEW_MANIFEST = "$PayloadDir\manifest.txt"
$env:DARNER_PREVIEW_PAYLOAD_DIR = $PayloadDir
$env:DARNER_OPUS_SRC = '..\..\third-party\opus-1.5.2'
$env:DARNER_BUILD = 'Indica Native RC1'
$env:DARNER_BUILD_ID = 'indica-native-rc1'
# Path remaps: replace placeholders with your actual paths; outputs must not embed machine/user paths.
$env:RUSTFLAGS = '--remap-path-prefix=<cargo-home>=cargo --remap-path-prefix=<repo>=source --remap-path-prefix=<output>=build'
```

The three `RUSTFLAGS` remaps are required for the privacy-clean build: map the cargo home/registry root to `cargo`, the repository root to `source`, and the build output directory to `build`. Do not put real local paths in the release source/docs. The embedded sound is read only at compile time from `INDICA_ACHIEVEMENT_SOUND_PATH`; the runtime does not read the original file or Downloads/known folders. The generated build script embedding line may contain the build-time path in the build output directory, so keep build outputs private and do not ship them.

## 4. Build commands

Build the native runtime first, then the outer executable with the native output and inputs supplied. Use fresh target directories for reproducibility.

```powershell
Set-Location $Repo

# Native stage
$env:CARGO_TARGET_DIR = "$Output\native-release-target"
cargo build --release --locked --offline --manifest-path native\Cargo.toml -p darner-native --target x86_64-pc-windows-msvc
if ($LASTEXITCODE -ne 0) { throw 'native build failed' }

# Outer stage
$env:DARNER_NATIVE_DIR = "$Output\native-release-target\x86_64-pc-windows-msvc\release"
$env:DARNER_D3D12_DIR = $D3D12Dir
$env:DARNER_NATIVE_LIST = $RenderPipelines
$env:CARGO_TARGET_DIR = "$Output\outer-release-target"
cargo build --release --locked --offline -p darner
if ($LASTEXITCODE -ne 0) { throw 'outer build failed' }

# Artifact copy
New-Item -ItemType Directory -Force -Path "$Output\artifact" | Out-Null
Copy-Item "$Output\outer-release-target\release\darner.exe" "$Output\artifact\Indica.exe" -Force
Get-FileHash "$Output\artifact\Indica.exe" -Algorithm SHA256
Get-Item "$Output\artifact\Indica.exe" | Select-Object FullName, Length
```

The resulting `Indica.exe` is an unsigned PE32+ x86-64 GUI executable exporting `D3D12SDKVersion=620` and `D3D12SDKPath=.\D3D12\`. It embeds:

- the 261-file / 27,565,263 B optional-mod payload (262 embedded blobs including `manifest.txt`; 261 allowlist pins);
- the 20,826 B sound bytes (exact SHA-256 `fc91ac82...`) in `darner_native.dll` and the outer executable payload;
- the D3D12 runtime plus its `microsoft-d3d12-license.txt`, the native executable, and `render.pipelines`.

## 5. Post-build verification and release checksums

1. Confirm the source checkout is clean and record its commit/tree; the source archive `Indica-Native-RC1-source.zip` must correspond to that exact tree and include `docs/rc1-payload-manifest.txt` and `contrib/purple-haze/` (and must not include the user-supplied sound file).
2. Verify byte parity: the embedded sound bytes in the native DLL and outer payload match the 20,826 B input SHA-256; embedded payload blobs match the 261 manifest pins; `D3D12Core.dll`, its license, `darner-native.exe`, and `render.pipelines` match inputs.
3. Offline tests (no audible playback): use isolated scratch directories for achievements/sound dispatch tests with an injected fake player; no live game launch is part of the build.
4. Privacy/path scan: scan the built executables and release docs/source for local user/workspace path patterns (the release must not contain machine-specific absolute paths); verify the `RUSTFLAGS` remaps took effect.
5. Stage the release assets listed in [RC1-RELEASE-PACKAGE.md](RC1-RELEASE-PACKAGE.md) — `Indica.exe`, `Indica-Native-RC1-source.zip`, `Indica-Native-RC1-licenses.zip`, `README.md`, `RELEASE-NOTES.md`, `LICENSE`, `NOTICE.md`, `CREDITS.md` and `THIRD-PARTY-NOTICES.md` — and build `Indica-Native-RC1-licenses.zip` from the exact 13 `licenses/` files (92,470 B; local staging may retain the extracted `licenses/` directory for verification only). Compute SHA-256 for every uploaded asset, write `SHA256SUMS.txt` covering all uploaded assets including `Indica-Native-RC1-licenses.zip` and the top-level docs/source/executable (not `SHA256SUMS.txt` itself), and verify every asset hash/byte count against that file. Record the final `Indica.exe` size/SHA-256 in `SHA256SUMS.txt`; the release is only publishable after the required rights/privacy/package review gates pass.

## 6. What the source archive contains

`Indica-Native-RC1-source.zip` is built from the exact release source tree and includes build files, documentation, top-level licences and notices, the 13 bundled-component licence/notice files under `licenses/`, `docs/rc1-payload-manifest.txt`, `docs/BUILDING.md`, `docs/SOUND-PROVENANCE.md`, `docs/RC1-RELEASE-PACKAGE.md`, and the Purple Haze GPL source assets under `contrib/purple-haze/`, together with the transitive license copies listed in `THIRD-PARTY-NOTICES.md`. It does **not** contain game files, third-party SDK binaries, the optional-mod payload binaries, or the user-supplied sound file.
