# Indica Native RC1

**Prerelease · Windows x64 · 29 December 2026**

Indica Native RC1 is a public prerelease built from reviewed RC1 source as a clean public build with private-preview and personal-build options disabled. It is an independent community release for use with your own compatible game build and game files; no game files are included or distributed.

## Assets

- `Indica.exe` — unsigned Windows x64 single executable (GUI subsystem); requires your own compatible game build and game files.
- `Indica-Native-RC1-source.zip` — corresponding source archive for the exact reviewed public tree, including build files, documentation, licences, and notices.
- `RELEASE-NOTES.md` — this file.
- `LICENSE`, `NOTICE.md`, `CREDITS.md`, `THIRD-PARTY-NOTICES.md` — licence and attribution notices.
- `SHA256SUMS.txt` — SHA-256 checksums for the release assets.

Only download from the official GitHub or GTAHub release pages linked from the Indica Native status page.

## What is included

- Single-executable direct launch through native shader preparation.
- First-run setup with four graphics presets (Series S, Series X, PS5 Pro, Ultra), existing-config preservation, and opt-in Desktop shortcut.
- Purple Haze startup and preparation visuals.
- F9 performance overlay with Off, Small, and Medium cycling; F6 manual mouse capture.
- F1/F10 settings and tools, including presets, graphics and input pages, save backups and recovery, notifications, and diagnostics. Some upstream Darner naming remains in help and documentation.
- Automatic save backups and recovery, including pending backup/restore actions applied at the next start.
- TrueKeys by FiveNine defaults: Left Alt at 40% on-foot input and Right Alt pressure defaults.
- Discord Rich Presence on by default: local, in-process Rich Presence using the built-in Discord app ID, optional custom app ID override, minimal `In game` + elapsed-time payload, and clearing on opt-out or exit. See the limitation note for opt-out details.
- Achievements progress sync, unlock notices, achievement browser, and completion trophy. Fresh games receive dated first-unlock notices; existing/imported saves keep the quiet initial-save catch-up.
- Trainer isolation: fresh/default menus offer Kerosene and Off only (Kerosene preferred); because public Kerosene is unavailable, the active trainer stays Off with no silent fallback. An explicit legacy `trainer_choice = native` remains honored, and Off disables both trainers.
- Explicit-consent, opt-in vendor SDK download into the isolated Indica Native folder; declines and offline starts fetch nothing.

## Known limitations and missing functionality

- **Prerelease and unsigned:** `Indica.exe` is not code-signed; Windows SmartScreen may warn.
- **Offline verification only:** no live gameplay, GPU, DLAA/DLSS, F9/F10 input, trainer, audio, installer, update-feed, or live Discord verification is claimed. Live gameplay verification remains pending.
- **Your own files required:** Indica Native does not include or supply game files.
- **No bundled optional mods; trainer default Off:** Kerosene remains unavailable pending compatibility, credits, and live-verification gates. No verified public mod allowlist or download catalog is included; optional mod loading is opt-in and fail-closed, `DARNER_NO_MODS=1` is an absolute opt-out, and F4 is reserved. Fresh profiles hide the stock Native trainer, so no trainer is active until compatibility is verified (legacy explicit `trainer_choice = native` remains honored).
- **No personal sound lookup:** the public build does not look up or play a local Downloads audio file; achievement unlock notices are visual only.
- **Discord Rich Presence is on by default in RC1:** public and personal RC1 builds use the built-in Discord app ID and default On. Opt out explicitly with the F10 Discord Rich Presence row, `discord_presence = off` in `menu_style.ini`, or `INDICA_DISCORD_PRESENCE=off`; explicit Off persists across starts. A valid custom 17–20 digit app ID can override the built-in ID via `discord_app_id` in `menu_style.ini` or `INDICA_DISCORD_APP_ID`; an invalid non-empty override stays dormant without falling back. Only `In game` and elapsed time are sent, with no character, account, state, or other private data and no helper process; presence clears when turned off or when the game exits. Discord may display the associated game title externally for the built-in app ID. Live Discord compatibility has not been verified.
- **Deferred features:** session history, screenshot/gallery management UI, portable profile bundles, and automatic updates are not included.
- **Residual upstream naming:** some upstream Darner help strings and identifiers remain alongside Indica Native branding; upstream credits and legal notices are preserved.
- **No stability, performance, compatibility, or release-date claims** are made.

## Verification

Compare downloaded files with `SHA256SUMS.txt` from the same release page. The source archive is provided for GPL corresponding-source compliance and contains the exact reviewed public tree, including licence and notice files.

## Credits and licence

Indica Native is licensed under GPL-3.0-or-later. Upstream Darner contributors and projects, Indica and Coroq contributors where work is reused, and TrueKeys by FiveNine are credited in `CREDITS.md`, `NOTICE.md`, `THIRD-PARTY-NOTICES.md`, and the product About/credits surfaces.
