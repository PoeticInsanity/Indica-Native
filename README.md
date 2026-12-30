<p align="center">
  <img src="assets/indica-native-lockup.svg" alt="Indica Native logo: violet Indica leaf above the drawn INDICA wordmark with NATIVE underneath" width="520">
</p>

# Indica Native

**RC1 prerelease · Windows x64 · 29 December 2026**

Indica Native is an independent community project building a single-executable, direct-launch Windows release for use with your own compatible game build and game files. RC1 is a prerelease: no stability, performance, compatibility, or release-date claims are made.

- **Project page:** https://indica-status.pages.dev/indica-native/
- **Indica status page and stable downloads:** https://indica-status.pages.dev/
- **Releases:** [GitHub](https://github.com/PoeticInsanity/Indica-Native/releases) · [GTAHub mirror](https://git.gtahub.st/PoeticInsanity/Indica-Native/releases)
- **Source:** [GitHub](https://github.com/PoeticInsanity/Indica-Native) · [GTAHub mirror](https://git.gtahub.st/PoeticInsanity/Indica-Native)

## Installation

1. Download only `Indica.exe` from the official [GitHub RC1 release](https://github.com/PoeticInsanity/Indica-Native/releases/tag/v0.1.0-rc.1) or [GTAHub mirror](https://git.gtahub.st/PoeticInsanity/Indica-Native/releases/tag/v0.1.0-rc.1).
2. Place `Indica.exe` beside `game_scarlett_master.exe` in your own compatible game folder.
3. Double-click `Indica.exe`.
4. Choose your graphics preset in the first-run window and optionally enable the Desktop shortcut, then select **Play**.
5. Accept the optional graphics SDK offer if you want those files when prompted.
6. Wait for shader preparation and automatic launch.

Subsequent launches: double-click `Indica.exe` again. No separate launcher, installer, or mod downloads are required for RC1.

## Updating

Fully close the game, then replace only `Indica.exe` with the new release. Your saves and settings are preserved.

## Useful hotkeys

- **F1** or **F10** - open or close the settings and tools menu.
- **F2** - show or hide the "What limits FPS" box.
- **F3** - show or hide the stats panel.
- **F4** - open the bundled Kerosene menu when Kerosene is active (default key; a preserved custom key may apply).
- **F6** - capture or release the mouse while using mouse and keyboard.
- **F9** - cycle the performance overlay: Off -> FPS only -> Compact -> Full -> Off.

## What is Indica Native?

Indica Native is an independent, Darner-based, single-executable project. It launches directly from one executable, passing through native shader preparation into the game without a separate desktop launcher, background app, launcher bridge, or extra Play step.

You need your own compatible game build and game files. No game files are included or distributed. Indica Native is not affiliated with or endorsed by the game's publisher or developer.

## RC1 status

RC1 is a prerelease built from reviewed RC1 source as an unsigned Windows x64 single executable. This build retains the reviewed RC1 feature set, including the embedded achievement unlock sound and the five bundled optional components described below. It does not include any additional opt-in mod catalog or downloads.

No live gameplay, GPU, DLAA/DLSS, F9/F10 input, trainer, audible achievement-sound playback, Spotify/music playback, installer, update-feed, or live Discord verification is claimed. Verification is offline/static only except where explicitly stated.

### Included in RC1

- **Direct launch foundation** - one executable through native shader preparation into the game.
- **First-run setup** - four graphics presets (Series S, Series X, PS5 Pro, Ultra), existing-config preservation, and opt-in Desktop shortcut creation.
- **Purple Haze startup and preparation visuals.**
- **F9 performance overlay** - compact and full layouts; F9 cycles Off, Small, and Medium. F6 keeps manual mouse capture.
- **F1/F10 settings and tools** - including presets, graphics and input pages, save backups and recovery, notifications, and local diagnostics. Help and documentation retain upstream Darner attribution and some upstream Darner naming.
- **Automatic save backups and recovery** - guarded backup and recovery handling, including pending backup/restore actions for the next start.
- **TrueKeys by FiveNine defaults** - Left Alt at 40% for on-foot input and Right Alt pressure defaults.
- **Discord Rich Presence (on by default)** - local, in-process Rich Presence using the built-in Discord app ID; optional custom app ID override, minimal `In game` + elapsed-time payload, and clearing on opt-out or exit. See the limitation note for opt-out details.
- **Achievements** - progress sync, unlock notices, achievement browser, and completion trophy. Fresh games receive dated first-unlock notices; existing/imported saves keep the quiet initial-save catch-up.
- **Embedded achievement unlock sound** - a user-supplied Xbox 360 achievement sound is embedded in the executable at build time. There is no runtime Downloads lookup; playback is non-blocking and silent on error, and the visual unlock toast is preserved. The sound is a user-supplied asset with **no license claim or assertion by Indica**; its provenance/redistribution basis is separately under review. See [docs/SOUND-PROVENANCE.md](docs/SOUND-PROVENANCE.md).
- **Bundled optional components (five, included in the package):**
  - **Kerosene 0.14.1-alpha** - trainer/menu plugin and data (MIT).
  - **ViceHook 0.33.0** - single shared host for Kerosene, Fair Races and Spotify Radio (MIT).
  - **Indica Purple Haze** - Kerosene-dependent theme for the bundled Kerosene (GPL-3.0-or-later; source assets included under `contrib/purple-haze/`).
  - **Fair Races 0.4.1** - race AI catch-up/rubber-band limiter (MIT; bundled from a verified local archive with the provenance limitation noted below).
  - **Spotify Radio 0.3.3** - pinned radio-station mod (MIT; requires the Spotify desktop app and Windows 11; non-affiliation disclosures apply).
  Their exact license and notice files (13 files, 92,470 bytes) are included under `licenses/` in the source tree/source archive, in the payload, and in the release asset `Indica-Native-RC1-licenses.zip`; they are listed in [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) and [docs/RC1-RELEASE-PACKAGE.md](docs/RC1-RELEASE-PACKAGE.md).
- **Optional vendor SDK offer** - explicit-consent startup download of vendor upscaling/frame-generation files into the isolated Indica Native folder; declines or offline starts fetch nothing.

### Limitations and missing functionality

- **Prerelease and unsigned:** `Indica.exe` is not code-signed. Windows SmartScreen may warn.
- **Your own game build and game files are required:** Indica Native does not include or supply game files.
- **Offline/static verification only:** live gameplay, GPU, DLAA/DLSS, F9/F10 input, frame generation, trainers, installer, update-feed, and live Discord verification remain pending or unclaimed. The embedded sound was verified for byte parity and offline dispatch only; audible playback in the game was not verified.
- **Embedded sound provenance:** the achievement unlock sound is a user-supplied Xbox 360 achievement sound embedded at build time. Indica makes no license claim or assertion about it. Its provenance and redistribution basis remain under separate review; see [docs/SOUND-PROVENANCE.md](docs/SOUND-PROVENANCE.md).
- **Fair Races provenance limitation:** Fair Races 0.4.1 is bundled from the verified local MIT archive `FairRaces-0-4-1.zip` (173,138 bytes; SHA-256 `17dc19b2c109dbfdbf6b70ffb07c43b4bf42b505b63566ce66b5751edb41cbb8`). No official direct download URL or source repository is pinned. Upstream testing is limited to vodka/larp game 1.0.2.1 with ViceHook 0.3.5; Native compatibility is not live-verified.
- **Bundled components and ViceHook:** the five components are included as reviewed for RC1. Kerosene, Fair Races and Spotify Radio are hosted by the single shared `ViceHook.dll` 0.33.0; if the host fails to load, the managed route fails closed and does not load the ASIs standalone. The Coroq/Kelvaroq adapter and proxy loaders are not included. Kerosene's old bundled ViceHook 0.27, SDL3 runtime and update/install scripts are excluded.
- **Purple Haze theme:** GPL-3.0-or-later, adapted from the prior Vodka Indica Kerosene theme. It is Kerosene-dependent, copied only if absent, and never overwrites existing user themes or Kerosene settings. Stock KEROSENE branding/version/site labels remain visible; no affiliation or endorsement by the Kerosene authors is claimed. Corresponding source assets are provided under `contrib/purple-haze/`.
- **Spotify Radio 0.3.3:** pinned version only; the bundled seed disables its self-updater. It requires the Spotify desktop app (Free or Premium; not the web player) and Windows 11, reads Spotify settings/local-files lists, captures Spotify process audio and controls Spotify playback/volume through Windows; no Spotify account or keys. Not affiliated with Rockstar Games, Take-Two Interactive or Spotify. Newer upstream versions are not automatically adopted.
- **Discord Rich Presence is on by default in RC1:** opt out explicitly with the F10 Discord Rich Presence row, `discord_presence = off` in `menu_style.ini`, or `INDICA_DISCORD_PRESENCE=off`; explicit Off persists across starts. A valid custom 17-20 digit app ID can override the built-in ID via `discord_app_id` in `menu_style.ini` or `INDICA_DISCORD_APP_ID`; an invalid non-empty override stays dormant without falling back. Only `In game` and elapsed time are sent, with no character, account, state, or other private data and no helper process; presence clears when turned off or when the game exits. Discord may display the associated game title externally for the built-in app ID. Live Discord compatibility has not been verified.
- **Deferred features:** session history, screenshot/gallery management UI, portable profile bundles, and automatic updates are not included.
- **Residual upstream naming:** upstream Darner attribution, licence notices, and some upstream help strings/identifiers remain; visible branding and troubleshooting text still use a mix of Indica Native and upstream Darner terms.
- **No stability, performance, compatibility, or release-date claims** are made.

## Downloads and verification

Official RC1 assets are published on the GitHub and GTAHub releases linked from the project page. The release assets are `Indica.exe`, the corresponding-source archive `Indica-Native-RC1-source.zip`, `Indica-Native-RC1-licenses.zip`, `README.md`, `RELEASE-NOTES.md`, `LICENSE`, `NOTICE.md`, `CREDITS.md`, `THIRD-PARTY-NOTICES.md`, and `SHA256SUMS.txt`. `Indica-Native-RC1-licenses.zip` contains the 13 exact license/notice files (92,470 bytes) matching the source tree `licenses/` and the payload; nested `licenses/` paths are not uploaded individually as GitHub/GTAHub release assets (local staging may keep them extracted for verification). Only download from those linked release pages; see [docs/RC1-RELEASE-PACKAGE.md](docs/RC1-RELEASE-PACKAGE.md).

To verify a download, compare its SHA-256 with `SHA256SUMS.txt` from the same release page. `SHA256SUMS.txt` covers all uploaded assets (including `Indica-Native-RC1-licenses.zip`, the top-level docs, source archive and executable) and does not cover itself. The source archive does not include the user-supplied sound file; see [docs/BUILDING.md](docs/BUILDING.md) and [docs/SOUND-PROVENANCE.md](docs/SOUND-PROVENANCE.md).

## Building from source

Requirements: Windows 10/11 x64, Rust via rustup (the version in `rust-toolchain.toml`), Visual Studio 2022 C++ Build Tools, and the Windows 10/11 SDK, plus the RC1 payload directory, D3D12 runtime inputs, render pipeline list, and the separately supplied sound file. Exact placeholder-only instructions, environment variables, path remaps, input pins, and build commands are in [docs/BUILDING.md](docs/BUILDING.md).

The source archive contains the full corresponding source, the 13 license/notice files under `licenses/`, RC1 payload manifest (`docs/rc1-payload-manifest.txt`), Purple Haze GPL source assets (`contrib/purple-haze/`), notices, and build documentation; it does not contain game files, third-party SDK binaries, or the user-supplied sound file.

## Credits and licence

Indica Native is an independent community project. It is built on Darner and the work of upstream Darner contributors and projects; Indica and Coroq contributors are credited where their work is reused. TrueKeys defaults are by FiveNine. Kerosene, ViceHook, Indica Purple Haze, Fair Races and Spotify Radio are credited with their authors and licenses in `CREDITS.md`, `NOTICE.md`, `THIRD-PARTY-NOTICES.md`, the source tree `licenses/` files, and `Indica-Native-RC1-licenses.zip`. Attribution is preserved in About, documentation, and licence notices.

Indica Native is licensed under **GPL-3.0-or-later**. Third-party notices and upstream attributions are preserved with distributions:

- [LICENSE](LICENSE) - GPL-3.0-or-later
- [NOTICE.md](NOTICE.md) - upstream and third-party attributions
- [CREDITS.md](CREDITS.md) - contributor credits
- [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) - third-party notices, bundled component notices and 13-file license list
- [docs/SOUND-PROVENANCE.md](docs/SOUND-PROVENANCE.md) - user-supplied sound provenance statement
- [docs/RC1-RELEASE-PACKAGE.md](docs/RC1-RELEASE-PACKAGE.md) - intended release package contents
- [docs/BUILDING.md](docs/BUILDING.md) - reproducible sanitized build instructions

## Links

- [Indica Native status page](https://indica-status.pages.dev/indica-native/)
- [Indica Native on GitHub](https://github.com/PoeticInsanity/Indica-Native)
- [Indica Native on GTAHub](https://git.gtahub.st/PoeticInsanity/Indica-Native)
- [Indica status page](https://indica-status.pages.dev/)
