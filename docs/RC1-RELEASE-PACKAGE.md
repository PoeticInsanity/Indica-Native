# Indica Native RC1 - Intended Release Package Staging

**Release date:** 29 December 2026
**Artifact family:** Indica Native RC1 sanitized rebuild (unsigned Windows x64 single executable, five bundled components, embedded user-supplied achievement sound)

## 1. Release staging assets

The uploaded release assets are exactly these staged assets; all hashes are recorded in `SHA256SUMS.txt` (which does not cover itself):

| Uploaded release asset | Description / source |
| --- | --- |
| `Indica.exe` | Single unsigned Windows x64 GUI executable (PE32+ x86-64; D3D12SDKVersion 620; D3D12SDKPath `.\D3D12\`). Built by the instructions in [BUILDING.md](BUILDING.md). Its final size/SHA-256 are computed at staging and written to `SHA256SUMS.txt`. |
| `Indica-Native-RC1-source.zip` | Corresponding source archive built from the exact release source tree at the release commit. Includes build files, documentation, top-level `LICENSE`, `NOTICE.md`, `CREDITS.md`, `THIRD-PARTY-NOTICES.md`, the 13 bundled-component license/notice files under `licenses/`, `docs/rc1-payload-manifest.txt`, `docs/BUILDING.md`, `docs/SOUND-PROVENANCE.md`, `docs/RC1-RELEASE-PACKAGE.md`, transitive license copies listed in `THIRD-PARTY-NOTICES.md`, and Purple Haze GPL source assets under `contrib/purple-haze/`. Does **not** include game files, third-party SDK binaries, optional-mod payload binaries, build outputs, or the user-supplied sound file. |
| `Indica-Native-RC1-licenses.zip` | Zip archive containing the 13 exact license/notice files listed in Section 2 (92,470 bytes total) as `licenses/...` entries, matching the source tree `licenses/` and the payload byte-for-byte. GitHub/GTAHub release assets cannot represent nested paths individually, so this zip is the uploaded licenses asset; local staging may retain the extracted `licenses/` directory for verification only. |
| `README.md` | Repository root release overview. |
| `RELEASE-NOTES.md` | Repository root release notes for RC1 (29 December 2026). |
| `LICENSE` | Repository root GPL-3.0-or-later license text (35,823 bytes; unchanged). |
| `NOTICE.md` | Upstream attributions, bundled components and embedded sound notice. |
| `CREDITS.md` | Contributor credits plus bundled component and sound credits. |
| `THIRD-PARTY-NOTICES.md` | Third-party notices, transitive license copy references, bundled component details and 13-file license table. |
| `SHA256SUMS.txt` | SHA-256 checksums covering all uploaded assets: `Indica.exe`, `Indica-Native-RC1-source.zip`, `Indica-Native-RC1-licenses.zip`, `README.md`, `RELEASE-NOTES.md`, `LICENSE`, `NOTICE.md`, `CREDITS.md` and `THIRD-PARTY-NOTICES.md` (does not cover itself). |

No other executables, old artifacts, debug symbols, build logs, local build scripts, or private files belong in the release staging directory.

## 2. Required `licenses/` files (13 files, 92,470 bytes)

The 13 exact files live in the source tree/source archive under `licenses/`, match the payload byte-for-byte, and are zipped into release asset `Indica-Native-RC1-licenses.zip` as `licenses/...` entries. Local staging may retain extracted `licenses/` for verification, but nested paths are not uploaded individually as GitHub/GTAHub release assets. Every copy must match the payload bytes and these SHA-256 values:

| Path under `Indica-Native-RC1-licenses.zip` / `licenses/` | Bytes | SHA-256 |
| --- | ---: | --- |
| `licenses/FairRaces/LICENSE` | 1,314 | `0754ac292c3eb90b439e5b05159c50f66281ca249a35f5c0f68b413f1c630682` |
| `licenses/FairRaces/README.md` | 6,762 | `87e0387582b6c0ab13d9d3d82d7a007363d4b9ca8b9ea47b03528c0d93e32d2a` |
| `licenses/Indica-Purple-Haze/CREDITS.txt` | 2,032 | `bd16b4f9eac739167caa44656e182ffa1830439d8b5ec050bc3c4f72a9efe076` |
| `licenses/Kerosene/Kerosene-LICENSE.txt` | 1,155 | `b02fe5bfe7a3d44c52223b68621d5455e01a3e0e5694893b59c42a4f1e9ecd18` |
| `licenses/Kerosene/SDL3-LICENSE.txt` | 884 | `1c040b8271b37e5076359f8fd54240e371114112924d2df81ef87c7d6a1dfdfd` |
| `licenses/Kerosene/THIRD-PARTY.txt` | 23,188 | `7ee8a9b67feb4c2ebcaf5d6a7fce30eac59b770bf822084055d8b021644c1981` |
| `licenses/Kerosene/ViceHook-LICENSE.txt` | 1,070 | `60427ca4ff6796cbc6cb620ceeca02187f6f4e9db3e92bda7119c59fe9a84201` |
| `licenses/Kerosene/ViceHook-NOTICE.md` | 15,829 | `9abe4bd8b4924e838dd43582a05581760c42d617ac3e5cdd3250afa29f646f8c` |
| `licenses/Spotify/LICENSE` | 1,063 | `7ec50e34bdb7fc2f6ef1a547e63c5d475bc0bf02a34ff96e49fee1fc813cb9dc` |
| `licenses/Spotify/README.md` | 17,791 | `4d2064168dddb008c2885823397daa4fec6d90e06e8690464d4039e33998c111` |
| `licenses/ViceHook/LICENSE` | 1,091 | `fe15bbb2017be99571f485bf0c811f8aab5ea858ab18d776c45d077245838cfb` |
| `licenses/ViceHook/LOADER.md` | 4,437 | `f9c67aed82f5fd5a6ff14ab3d0d70c3b78f69507734cf7b89ecf763b1b7bf91b` |
| `licenses/ViceHook/NOTICE.md` | 15,854 | `eac821ca888feb915e592d3d66dcc4981b19341f49ff95230de68018acdee4ea` |

## 3. Embedded content expected in `Indica.exe`

- **Payload:** the reviewed RC1 payload, **261 files / 27,565,263 B** plus `manifest.txt` (30,066 B, SHA-256 `49b8403f4ce0a389d3c90327fba5b6d49f0f5f7fd1c70849370c5b40fc6e3214`) = **262 embedded preview blobs**; 261 verified allowlist pins. Fresh Kerosene seed: `live/Kerosene/settings.ini` **878 B**, SHA-256 `bfab060e6330e7e9ffcc80249ca350480757e1b70d3ef8522109dd541a1a200f`, ending `theme_file=indica-purple-haze.ini`.
- **Bundled components (five):** Kerosene 0.14.1-alpha (244 files / 22,569,263 B), ViceHook 0.33.0 shared host (5 / 3,410,211 B), Indica Purple Haze (4 / 63,815 B), Fair Races 0.4.1 (4 / 358,629 B), Spotify Radio 0.3.3 (4 / 1,163,345 B). License files: 13 / 92,470 B above.
- **Achievement sound:** user-supplied Xbox 360 achievement sound, **20,826 B**, SHA-256 `fc91ac82495869b191e70a3bf555f7f5b44ef63704da0bae4106414bb1f40bae`; compiled into the native DLL and outer executable payload; no runtime Downloads lookup; no license claim by Indica; provenance/redistribution review status in `docs/SOUND-PROVENANCE.md`.
- **Embedded runtime parts:** `D3D12Core.dll` (4,874,024 B, SHA-256 `70a6d47d335b4a15180544c01a35b84474522a369dc582d85fe057313a3aeaa0`) with `microsoft-d3d12-license.txt` (13,152 B, SHA-256 `c30b054818f141f016901bbb6260069bed3bdb0ee30bbad52f389258ec1a50af`), `darner_native.dll`, `darner-native.exe`, and `render.pipelines` (50,787,993 B, SHA-256 `18f99d02535cdaa09466d0768af331ca1a02593fb38c58751c6c4c56a1971983`).

## 4. Corresponding source and GPL compliance

- `Indica-Native-RC1-source.zip` must be generated from the exact release commit/tree, with no uncommitted files and no local build outputs, and must include the 13 bundled-component license/notice files under `licenses/`, the Purple Haze GPL-3.0-or-later source assets under `contrib/purple-haze/` (exact files/hashes documented in `contrib/purple-haze/README.md`), and the exact payload manifest copy at `docs/rc1-payload-manifest.txt` (SHA-256 `49b8403f4ce0a389d3c90327fba5b6d49f0f5f7fd1c70849370c5b40fc6e3214`).
- The source archive provides the corresponding source for the GPL-3.0-or-later project and the included Purple Haze theme; top-level `LICENSE` (GPL-3.0-or-later) must be included unchanged. MIT component notices are included in the source tree/source archive under `licenses/`, in the payload, and zipped in `Indica-Native-RC1-licenses.zip`; they are summarized in `NOTICE.md` / `THIRD-PARTY-NOTICES.md`.
- The source archive does **not** include the user-supplied sound file (see `docs/SOUND-PROVENANCE.md` and `docs/BUILDING.md`).

## 5. Staging verification and `SHA256SUMS.txt`

At staging:

1. Verify every uploaded asset's SHA-256 against `SHA256SUMS.txt` (confirm `SHA256SUMS.txt` does not list itself); verify `Indica-Native-RC1-licenses.zip` contains exactly the 13 `licenses/` entries with the bytes/checksums above matching the source tree `licenses/` and payload (local staging may retain extracted `licenses/` for verification); verify `Indica-Native-RC1-source.zip` extracts to the exact release source tree including `licenses/`, `contrib/purple-haze/` and `docs/rc1-payload-manifest.txt`.
2. Verify embedded payload 262 blobs/261 pins, 878-B seed, exact 20,826-B sound parity, D3D12/native/pipeline blobs, and absence of machine-specific local paths in the executable/docs/source.
3. Keep build logs, PDBs, staged private sound files, old artifacts, and local staging notes out of the release package.
4. Do not publish until the release hold/rights/privacy/package review gates are cleared; no live game or audible playback verification is claimed by staging alone.
