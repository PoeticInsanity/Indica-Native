# Embedded Achievement Sound - Provenance and Status

**Release:** Indica Native RC1 (29 December 2026)

## Asset identity

- **Description:** user-supplied Xbox 360 achievement sound.
- **Exact size:** 20,826 bytes.
- **Exact SHA-256:** `fc91ac82495869b191e70a3bf555f7f5b44ef63704da0bae4106414bb1f40bae`.
- **Source:** supplied by the user separately at build time; it is **not included** in this source repository or in `Indica-Native-RC1-source.zip`. The file is not redistributed as a standalone file in the release package; its exact bytes are compiled into the executable described below.

## License and rights status

- This is a **user-supplied asset**.
- **Indica makes no license claim or assertion about this sound.** No license is asserted or implied by Indica for this asset.
- **Provenance and redistribution basis remain separately under review.** No permission or license document for public redistribution is asserted by this document. Any public distribution of the embedded build remains subject to that review and the applicable release-hold/privacy checks.
- Do not extract, redistribute, or reuse the sound as a standalone asset.

## How it is embedded and played

- During the native build, `INDICA_ACHIEVEMENT_SOUND_PATH` points to the separately supplied sound file. The build verifies its exact 20,826-byte size and embeds its exact bytes at compile time via `include_bytes!`; the same bytes are present in the built `darner_native.dll` and in the outer `Indica.exe` payload.
- The build refuses to use a different asset size; only the exact reviewed asset bytes belong in the RC1 build.
- At runtime there is **no Downloads or known-folder lookup** and no dependency on the original file path. On an accepted fresh achievement unlock, playback writes a short-lived uniquely named private copy under the user's temp directory using create-new, opens it with Windows MCI on a dedicated worker thread, issues `play ... wait`, closes it, and removes the temporary copy.
- Playback is non-blocking and **silent on error** (missing embedded asset, temp write failure, MCI error, or thread spawn failure). The visual achievement unlock toast is independent and remains the primary notification.
- Playback runs only in a personal-marked build (`INDICA_PERSONAL_BUILD=1`); non-personal builds remain silent.

## Verification status

- Offline verification covers: exact input size/SHA-256, byte parity in the native DLL, byte parity after inflating the outer payload, absence of runtime Downloads/path lookup markers, and offline dispatch with an injected fake player.
- **No audible playback run or live game unlock test** was performed during packaging verification. Live behavior remains unverified.
- Build instructions and input pins are in [BUILDING.md](BUILDING.md). Package contents are listed in [RC1-RELEASE-PACKAGE.md](RC1-RELEASE-PACKAGE.md).
