<p align="center">
  <img src="assets/indica-native-lockup.svg" alt="Indica Native logo: violet Indica leaf above the drawn INDICA wordmark with NATIVE underneath" width="520">
</p>

# Indica Native

**RC1 prerelease · Windows x64**

Indica Native is an independent community project building a single-executable, direct-launch Windows release for use with your own compatible game build and game files. RC1 is a prerelease: no stability, performance, compatibility, or release-date claims are made.

- **Project page:** https://indica-status.pages.dev/indica-native/
- **Indica status page and stable downloads:** https://indica-status.pages.dev/
- **Releases:** [GitHub](https://github.com/PoeticInsanity/Indica-Native/releases) · [GTAHub mirror](https://git.gtahub.st/PoeticInsanity/Indica-Native/releases)
- **Source:** [GitHub](https://github.com/PoeticInsanity/Indica-Native) · [GTAHub mirror](https://git.gtahub.st/PoeticInsanity/Indica-Native)

## What is Indica Native?

Indica Native is an independent, Darner-based, single-executable project. It launches directly from one executable, passing through native shader preparation into the game without a separate desktop launcher, background app, launcher bridge, or extra Play step.

You need your own compatible game build and game files. No game files are included or distributed. Indica Native is not affiliated with or endorsed by the game's publisher or developer.

## RC1 status

RC1 is a public prerelease prepared from reviewed RC1 source and a clean public build. The public build has private-preview and personal-build options disabled. No public-build installation, live gameplay, GPU, update-feed, or live Discord verification is claimed.

### Included in RC1

- **Direct launch foundation** — one executable through native shader preparation into the game.
- **First-run setup** — four graphics presets (Series S, Series X, PS5 Pro, Ultra), existing-config preservation, and opt-in Desktop shortcut creation.
- **Purple Haze startup and preparation visuals.**
- **F9 performance overlay** — compact and full layouts; F9 cycles Off, Small, and Medium. F6 keeps manual mouse capture.
- **F1/F10 settings and tools** — including presets, graphics and input pages, save backups and recovery, notifications, and local diagnostics. Help and documentation retain upstream Darner attribution and some upstream Darner naming.
- **Automatic save backups and recovery** — guarded backup and recovery handling, including pending backup/restore actions for the next start.
- **TrueKeys by FiveNine defaults** — Left Alt at 40% for on-foot input and Right Alt pressure defaults.
- **Discord Rich Presence (on by default)** — local, in-process Rich Presence using the built-in Discord app ID; optional custom app ID override, minimal `In game` + elapsed-time payload, and clearing on opt-out or exit. See the limitation note for opt-out details.
- **Achievements** — progress sync, unlock notices, achievement browser, and completion trophy. Fresh games receive dated first-unlock notices; existing/imported saves keep the quiet initial-save catch-up.
- **Trainer isolation** — fresh/default menus offer Kerosene and Off only (Kerosene preferred); because public Kerosene is unavailable, the active trainer stays Off with no silent fallback. An explicit legacy `trainer_choice = native` remains honored, and Off disables both trainers.
- **Optional vendor SDK offer** — explicit-consent startup download of vendor upscaling/frame-generation files into the isolated Indica Native folder; declines or offline starts fetch nothing.

### Limitations and missing functionality

- **Prerelease and unsigned:** `Indica.exe` is not code-signed. Windows SmartScreen may warn.
- **Your own game build and game files are required:** Indica Native does not include or supply game files.
- **Offline verification only:** live gameplay, GPU, DLAA/DLSS, F9/F10 input, frame generation, trainers, audio, installer, and update-feed verification remain pending or unclaimed except where explicitly stated.
- **No bundled optional mods; trainer default Off:** no optional-mod payloads are included. Kerosene remains unavailable pending compatibility, credits, and live-verification gates. No verified public mod allowlist or download catalog is included; the optional-plugin route is opt-in and fail-closed, and `DARNER_NO_MODS=1` is an absolute opt-out. F4 is reserved. Fresh profiles hide the stock Native trainer, so no trainer is active until compatibility is verified (legacy explicit `trainer_choice = native` remains honored).
- **No personal sound lookup:** the public build does not look for or play a local Downloads audio file; achievement unlock notices are visual only.
- **Discord Rich Presence is on by default in RC1:** public and personal RC1 builds use the built-in Discord app ID and default On. Opt out explicitly with the F10 Discord Rich Presence row, `discord_presence = off` in `menu_style.ini`, or `INDICA_DISCORD_PRESENCE=off`; explicit Off persists across starts. A valid custom 17–20 digit app ID can override the built-in ID via `discord_app_id` in `menu_style.ini` or `INDICA_DISCORD_APP_ID`; an invalid non-empty override stays dormant without falling back. Only `In game` and elapsed time are sent, with no character, account, state, or other private data and no helper process; presence clears when turned off or when the game exits. Discord may display the associated game title externally for the built-in app ID. Live Discord compatibility has not been verified.
- **Deferred features:** session history, screenshot/gallery management UI, portable profile bundles, and automatic updates are not included.
- **Residual upstream naming:** upstream Darner attribution, licence notices, and some upstream help strings/identifiers remain; visible branding and troubleshooting text still use a mix of Indica Native and upstream Darner terms.
- **No release dates:** planned work may change; no ETA is promised.

## Downloads and verification

Official RC1 assets are published on the GitHub and GTAHub releases listed above. The release includes `Indica.exe`, a corresponding-source archive, the project notices/licences, release notes, and checksums. Only download from those linked release pages.

To verify a download, compare its SHA-256 with `SHA256SUMS.txt` from the same release page.

## Building from source

Requirements: Windows 10/11 x64, Rust via rustup (the version in `rust-toolchain.toml`), Visual Studio 2022 C++ Build Tools, and the Windows 10/11 SDK.

The native runtime is built first, then the outer executable is built with its path supplied:

```powershell
cargo build --release --locked --offline --manifest-path native\Cargo.toml -p darner-native --target x86_64-pc-windows-msvc
$env:DARNER_NATIVE_DIR = "$PWD\native\target\x86_64-pc-windows-msvc\release"
cargo build --release --locked --offline -p darner
```

Public release builds leave `INDICA_PRIVATE_PREVIEW` and `INDICA_PERSONAL_BUILD` unset. Optional release inputs (D3D12 runtime, pipeline list) are supplied through `DARNER_D3D12_DIR` and `DARNER_NATIVE_LIST`; no game files are required or bundled by the repository.

The full upstream source documentation and build notes remain under `docs/` and in the upstream files in this repository.

## Credits and licence

Indica Native is an independent community project. It is built on Darner and the work of upstream Darner contributors and projects; Indica and Coroq contributors are credited where their work is reused. TrueKeys defaults are by FiveNine. Attribution is preserved in About, documentation, and licence notices.

Indica Native is licensed under **GPL-3.0-or-later**. Third-party notices and upstream attributions are preserved with distributions:

- [LICENSE](LICENSE) — GPL-3.0-or-later
- [NOTICE.md](NOTICE.md) — upstream and third-party attributions
- [CREDITS.md](CREDITS.md) — contributor credits
- [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) — third-party notices

## Links

- [Indica Native status page](https://indica-status.pages.dev/indica-native/)
- [Indica Native on GitHub](https://github.com/PoeticInsanity/Indica-Native)
- [Indica Native on GTAHub](https://git.gtahub.st/PoeticInsanity/Indica-Native)
- [Indica status page](https://indica-status.pages.dev/)
