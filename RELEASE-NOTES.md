# Indica Native RC1

**Prerelease · Windows x64 · 29 December 2026**

Indica Native RC1 is a prerelease built from reviewed RC1 source as an unsigned Windows x64 single executable. This build retains the reviewed RC1 feature set, including the embedded achievement unlock sound and the five bundled optional components, with complete credits, notices and corresponding source included in the release package. It is an independent community release for use with your own compatible game build and game files; no game files are included or distributed.

## Assets

- `Indica.exe` — unsigned Windows x64 single executable (GUI subsystem); requires your own compatible game build and game files.
- `Indica-Native-RC1-source.zip` — corresponding source archive for this release, including build files, documentation, the 13 licence/notice files under `licenses/`, `docs/rc1-payload-manifest.txt`, and the Purple Haze GPL source assets under `contrib/purple-haze/`. It does not include the user-supplied sound file or third-party SDK binaries.
- `Indica-Native-RC1-licenses.zip` — zip containing the 13 exact license/notice files (92,470 bytes) matching the source tree `licenses/` and the bundled payload: `FairRaces/{LICENSE,README.md}`, `Indica-Purple-Haze/CREDITS.txt`, `Kerosene/{Kerosene-LICENSE.txt,SDL3-LICENSE.txt,THIRD-PARTY.txt,ViceHook-LICENSE.txt,ViceHook-NOTICE.md}`, `Spotify/{LICENSE,README.md}`, `ViceHook/{LICENSE,LOADER.md,NOTICE.md}`. Nested `licenses/` paths cannot be uploaded individually as GitHub/GTAHub release assets; the zip is the uploaded asset, and local staging may retain extracted `licenses/` for verification.
- `README.md` — project and release overview.
- `RELEASE-NOTES.md` — this file.
- `LICENSE` — GPL-3.0-or-later.
- `NOTICE.md`, `CREDITS.md`, `THIRD-PARTY-NOTICES.md` — licence, attribution and third-party notices.
- `SHA256SUMS.txt` — SHA-256 checksums covering all uploaded release assets: `Indica.exe`, `Indica-Native-RC1-source.zip`, `Indica-Native-RC1-licenses.zip`, `README.md`, `RELEASE-NOTES.md`, `LICENSE`, `NOTICE.md`, `CREDITS.md` and `THIRD-PARTY-NOTICES.md` (it does not cover itself).

Only download from the official GitHub or GTAHub release pages linked from the Indica Native status page. Verify downloads against `SHA256SUMS.txt` from the same release page.

## What is included

- Single-executable direct launch through native shader preparation.
- First-run setup with four graphics presets (Series S, Series X, PS5 Pro, Ultra), existing-config preservation, and opt-in Desktop shortcut.
- Purple Haze startup and preparation visuals.
- F9 performance overlay with Off, Small, and Medium cycling; F6 manual mouse capture.
- F1/F10 settings and tools, including presets, graphics and input pages, save backups and recovery, notifications, and diagnostics. Some upstream Darner naming remains in help and documentation.
- Automatic save backups and recovery, including pending backup/restore actions applied at the next start.
- TrueKeys by FiveNine defaults: Left Alt at 40% on-foot input and Right Alt pressure defaults.
- Discord Rich Presence on by default: local, in-process Rich Presence using the built-in Discord app ID, optional custom app ID override, minimal `In game` + elapsed-time payload, and clearing on opt-out or exit. See the limitation note below for opt-out details.
- Achievements progress sync, unlock notices, achievement browser, and completion trophy. Fresh games receive dated first-unlock notices; existing/imported saves keep the quiet initial-save catch-up.
- **Embedded achievement unlock sound:** a user-supplied Xbox 360 achievement sound is embedded in the executable at build time. There is no runtime Downloads lookup. Playback is dispatched off-thread, is non-blocking and silent on error, and the visual unlock toast is preserved. This is a user-supplied asset; Indica makes **no license claim or assertion** about it. Provenance and redistribution basis remain separately under review (see `docs/SOUND-PROVENANCE.md`).
- **Five bundled optional components (included in the package):**
  - **Kerosene 0.14.1-alpha** (MIT) — trainer/menu plugin and data, with its five license/notice files; old bundled ViceHook 0.27, SDL3 runtime and update/install scripts are excluded.
  - **ViceHook 0.33.0** (MIT) — single shared host for Kerosene, Fair Races and Spotify Radio; required ViceHook LICENSE/NOTICE/LOADER docs and Kerosene's unchanged ViceHook notices are included. The Coroq/Kelvaroq adapter and proxy loaders are not included.
  - **Indica Purple Haze** — GPL-3.0-or-later Kerosene-dependent theme for the bundled Kerosene, adapted from the prior Vodka Indica Kerosene theme; copy-if-absent, manual selection, never overwrites existing user theme/settings; credits and GPL source assets under `contrib/purple-haze/` are included.
  - **Fair Races 0.4.1** (MIT) — race AI catch-up/rubber-band limiter, bundled from the verified local MIT archive with its LICENSE and README; provenance limitation below.
  - **Spotify Radio 0.3.3** (MIT) — pinned radio-station mod, with its separate tag LICENSE and README; its bundled seed disables the mod's self-updater.
- Explicit-consent, opt-in vendor SDK download into the isolated Indica Native folder; declines and offline starts fetch nothing.

## Known limitations and missing functionality

- **Prerelease and unsigned:** `Indica.exe` is not code-signed; Windows SmartScreen may warn.
- **Offline/static verification only:** no live gameplay, GPU, DLAA/DLSS, F9/F10 input, trainer, installer, update-feed, or live Discord verification is claimed. The embedded sound was verified for byte parity and offline dispatch only; audible playback in the game was not verified. Spotify Radio/Spotify desktop integration was not live-tested.
- **Your own files required:** Indica Native does not include or supply game files.
- **Embedded sound rights/provenance pending review:** the achievement unlock sound is a user-supplied Xbox 360 achievement sound embedded at build time; no license is claimed or asserted by Indica. Its provenance and redistribution basis remain under separate review. See `docs/SOUND-PROVENANCE.md`.
- **Fair Races 0.4.1 provenance limitation:** bundled from the verified local MIT archive `FairRaces-0-4-1.zip` (173,138 bytes; SHA-256 `17dc19b2c109dbfdbf6b70ffb07c43b4bf42b505b63566ce66b5751edb41cbb8`). No official direct download URL or source repository is pinned. Upstream testing is limited to vodka/larp game 1.0.2.1 with ViceHook 0.3.5; Native compatibility is not live-verified.
- **Spotify Radio 0.3.3:** pinned baseline only; newer upstream versions are not automatically adopted. Requires the Spotify desktop app (Free or Premium; not the web player) and Windows 11; reads Spotify settings/local-files list, captures Spotify process audio and controls Spotify playback/volume through Windows; no Spotify account or keys; not affiliated with Rockstar Games, Take-Two Interactive or Spotify.
- **Bundled components/shared host:** Kerosene, Fair Races and Spotify Radio are ASI plugins hosted by the single shared `ViceHook.dll` 0.33.0. If the host fails to load, the managed route fails closed and does not load the ASIs standalone. Production compatibility with the bundled host and guest build is not live-verified.
- **Discord Rich Presence is on by default in RC1:** opt out explicitly with the F10 Discord Rich Presence row, `discord_presence = off` in `menu_style.ini`, or `INDICA_DISCORD_PRESENCE=off`; explicit Off persists across starts. A valid custom 17-20 digit app ID can override the built-in ID via `discord_app_id` in `menu_style.ini` or `INDICA_DISCORD_APP_ID`; an invalid non-empty override stays dormant without falling back. Only `In game` and elapsed time are sent, with no character, account, state, or other private data and no helper process; presence clears when turned off or when the game exits. Discord may display the associated game title externally for the built-in app ID. Live Discord compatibility has not been verified.
- **Deferred features:** session history, screenshot/gallery management UI, portable profile bundles, and automatic updates are not included. No additional opt-in mod catalog or downloads are included in RC1.
- **Residual upstream naming:** some upstream Darner help strings and identifiers remain alongside Indica Native branding; upstream credits and legal notices are preserved.
- **No stability, performance, compatibility, or release-date claims** are made.

## Verification

Compare downloaded files with `SHA256SUMS.txt` from the same release page; it covers all uploaded assets including `Indica-Native-RC1-licenses.zip`, the top-level docs, `Indica-Native-RC1-source.zip` and `Indica.exe`, and does not cover itself. The source archive is provided for GPL corresponding-source compliance and contains the exact release source tree, including the 13 licence/notice files under `licenses/`, top-level licence and notice files, the payload manifest, build instructions, and the Purple Haze GPL source assets. The user-supplied sound file is not included in the source archive or package; it is supplied separately at build time as described in `docs/BUILDING.md` and `docs/SOUND-PROVENANCE.md`.

## Credits and licence

Indica Native is licensed under GPL-3.0-or-later. Upstream Darner contributors and projects, Indica and Coroq contributors where work is reused, and TrueKeys by FiveNine are credited in `CREDITS.md`, `NOTICE.md`, and `THIRD-PARTY-NOTICES.md`. Kerosene, ViceHook, Indica Purple Haze, Fair Races and Spotify Radio are credited with their authors and licenses in the same files, in `THIRD-PARTY-NOTICES.md`, in the source tree `licenses/` files, and in `Indica-Native-RC1-licenses.zip`. The embedded achievement sound is a user-supplied asset with no license claim or assertion by Indica; see `docs/SOUND-PROVENANCE.md`.
