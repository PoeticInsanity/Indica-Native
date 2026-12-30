# Third-party notices

## BCPack BC2 constants and reconstruction (MIT)

The BC2 constants in `crates/darner-formats/src/bcpack_bc2_tables.rs` and the BC2
reconstruction are adapted from revision `d049001ab9a906588f47868277b77e9a00e27053` of a
third-party project, under this licence:

```
MIT License

Copyright (c) 2026 Xbox2Windows contributors

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

## NVIDIA Image Scaling SDK 1.0.3 (MIT)

The sharpener "NIS": `crates/darner-gpu/src/nis/` and `native/crates/hustler-pc/shaders/nis/`, unchanged.

The MIT License(MIT)

Copyright(c) 2022 NVIDIA CORPORATION & AFFILIATES. All rights reserved.

Permission is hereby granted, free of charge, to any person obtaining a copy of
this software and associated documentation files(the "Software"), to deal in
the Software without restriction, including without limitation the rights to
use, copy, modify, merge, publish, distribute, sublicense, and / or sell copies of
the Software, and to permit persons to whom the Software is furnished to do so,
subject to the following conditions :

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS
FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.IN NO EVENT SHALL THE AUTHORS OR
COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN
CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE SOFTWARE.

## Archivo and IBM Plex fonts (SIL Open Font License 1.1)

The shader-preparation window embeds four unmodified font files under
`apps/darner/assets/prep/`: Archivo Expanded ExtraBold (`ArchivoExpanded-ExtraBold.ttf`),
IBM Plex Sans Regular and SemiBold (`IBMPlexSans-Regular.ttf`,
`IBMPlexSans-SemiBold.ttf`), and IBM Plex Mono Medium (`IBMPlexMono-Medium.ttf`).

- Archivo: Copyright 2020 The Archivo Project Authors
  (https://github.com/Omnibus-Type/Archivo), licensed under the SIL Open Font License,
  Version 1.1. Full licence: `apps/darner/licenses/OFL-1.1-archivo.txt`.
- IBM Plex: Copyright 2017 IBM Corp. (https://github.com/IBM/plex), licensed under the
  SIL Open Font License, Version 1.1. Full licence:
  `apps/darner/licenses/OFL-1.1-ibm-plex.txt`.

## D3D12 Agility SDK and redistributable runtime

The executable embeds Microsoft's Direct3D 12 Agility SDK runtime (`D3D12Core.dll`, SDK version 620 / package 1.620.2) together with Microsoft's D3D12 runtime license (`microsoft-d3d12-license.txt`), and writes both to the `D3D12\` folder beside the executable when needed. Those files remain under Microsoft's license; the license text accompanies the runtime and its content/pin is recorded in `docs/BUILDING.md`. Runtime vendor SDK files (NVIDIA DLSS/Streamline, AMD FidelityFX/FSR, Intel XeSS) are not bundled by this repository; they are fetched only through the explicit-consent SDK offer into the isolated user folder and remain under their owners' licenses.

## Rust dependencies and transitive third-party license copies

Rust dependencies are pinned by `Cargo.lock` and `native/Cargo.lock`; each crate remains under its own license (the lockfiles and crate manifests in the corresponding source archive identify exact versions). License/notice copies carried in this source tree include:

- `apps/darner/licenses/OFL-1.1-archivo.txt`, `apps/darner/licenses/OFL-1.1-ibm-plex.txt` (fonts; see the font section above)
- `crates/darner-coop/LICENSE-MIT`, `crates/darner-mp/LICENSE-MIT`, `crates/darner-mp-relay/LICENSE-MIT` (Menyoo DX12 multiplayer derivatives, MIT)
- `crates/darner-gpu/d3d12ma/LICENSE.txt` and `NOTICES.txt` (D3D12 Memory Allocator and its third-party notices)
- `crates/darner-gpu/src/nis/LICENSE.txt` and `native/crates/darner-pc/shaders/nis/LICENSE.txt` (NVIDIA Image Scaling SDK, MIT)
- `native/third-party/libdeflate-1.27/COPYING`, `native/third-party/opus-1.5.2/COPYING` (compiled native dependencies)
- `native/LICENSE`, `native/truekeys/LICENSE`, `native/truekeys/THIRD-PARTY.md`, `native/truekeys/assets/kenney/License.txt` (native layer and TrueKeys by FiveNine with third-party assets)
- upstream project attributions and license terms recorded throughout `NOTICE.md` (including GPL-3.0-or-later, GPL-3.0-only, MIT, BSD, CC0, CC BY 4.0, Bitstream Vera and SIL OFL components)

## Indica Native RC1 bundled optional components (13 license/notice files, 92,470 B)

Indica Native RC1 bundles five optional components from the reviewed RC1 working set. Their complete license and notice texts are included unchanged under `licenses/` in the source tree/source archive and in the payload, and are shipped as the release asset `Indica-Native-RC1-licenses.zip` (a zip containing those exact 13 files, 92,470 B); local staging may retain the extracted `licenses/` directory for verification. The source archive copy, payload copy and zip contents match byte-for-byte. Full credits are in `CREDITS.md` and package asset details in `docs/RC1-RELEASE-PACKAGE.md`.

- **Kerosene 0.14.1-alpha** - MIT License, Copyright (c) 2026 ACDevkit and the Kerosene contributors (https://github.com/ACDevkit/Kerosene, https://kerosene.gg). Required shipped notices: `licenses/Kerosene/Kerosene-LICENSE.txt`, `SDL3-LICENSE.txt`, `THIRD-PARTY.txt`, `ViceHook-LICENSE.txt`, `ViceHook-NOTICE.md`. `THIRD-PARTY.txt` carries Kerosene's third-party credits (including MIT, zlib/SDL3, BSD and GPL-3.0-or-later research credits); preserve it unchanged. Kerosene's old bundled ViceHook 0.27, XInput proxy, SDL3 runtime and vendor update/install scripts are excluded from this release.
- **ViceHook 0.33.0 (single shared host for Kerosene, Fair Races and Spotify Radio)** - MIT License, Copyright (c) 2026 Ethan Aldrich. `NOTICE.md` must ship with `LICENSE` wherever its binaries ship; required files: `licenses/ViceHook/LICENSE`, `NOTICE.md`, `LOADER.md`, plus Kerosene's unchanged `licenses/Kerosene/ViceHook-LICENSE.txt` and `Kerosene/ViceHook-NOTICE.md` (the two ViceHook NOTICE copies differ; keep both). `NOTICE.md` carries third-party notices including MinHook (BSD-2-Clause), GTA VI NativeDB names (CC BY 4.0 - attribution only; grants no game/trademark rights), VISE/gta6-mod-sdk headers, QuickJS, Roslyn, Lua and Luau. The Coroq/Kelvaroq adapter and proxy loaders are excluded from the Native route.
- **Indica Purple Haze (Kerosene theme)** - GPL-3.0-or-later, Copyright (C) 2026 the Indica contributors; adapted from the prior Vodka Indica Kerosene theme. Required files: `licenses/Indica-Purple-Haze/CREDITS.txt` and the identical `live/Kerosene/themes/indica-purple-haze-credits.txt`, with theme assets `indica-purple-haze.ini` and `indica-logo.png`; distribution includes the project GPL-3.0-or-later `LICENSE`, credits, and corresponding source assets under `contrib/purple-haze/` in the source archive. It is Kerosene-dependent, copy-if-absent, never overwrites existing user themes/settings, keeps the stock KEROSENE logo/site/version visible, and claims no Kerosene affiliation or endorsement.
- **Fair Races 0.4.1** - MIT License, Copyright (c) 2026 Glenn McClelland; `LICENSE` notes its native-handler scan is adapted from ViceHook (MIT). Required files: `licenses/FairRaces/LICENSE` and `README.md`. Bundled from the verified local MIT archive `FairRaces-0-4-1.zip` (173,138 B; SHA-256 `17dc19b2c109dbfdbf6b70ffb07c43b4bf42b505b63566ce66b5751edb41cbb8`); no official direct URL or source repository is pinned. Upstream testing is limited to vodka/larp 1.0.2.1 with ViceHook 0.3.5; Native compatibility is not live-verified.
- **Spotify Radio 0.3.3** - MIT License, Copyright (c) 2026 c4k3ss (https://github.com/c4k3ss/GTA-VI-Spotify-Radio). Required files: `licenses/Spotify/LICENSE` and `README.md` (pinned from tag `v0.3.3`; the zip contains only `vi_radio.asi`). Pinned baseline 0.3.3 only; the bundled seed disables its updater. It requires the Spotify desktop app (Free or Premium; not the web player) and Windows 11, reads Spotify settings/local-files list, captures Spotify process audio and controls Spotify playback/volume through Windows; no Spotify account or keys. Not affiliated with Rockstar Games, Take-Two Interactive or Spotify; no trademark endorsement is claimed.

Exact 13-file `licenses/` table (source archive, payload, and `Indica-Native-RC1-licenses.zip`):

| Payload license path | Bytes | SHA-256 |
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

Do not remove, rewrite or normalize these notices.

## Embedded achievement unlock sound (user-supplied)

The RC1 executable embeds a user-supplied Xbox 360 achievement sound at build time (20,826 bytes; SHA-256 `fc91ac82495869b191e70a3bf555f7f5b44ef63704da0bae4106414bb1f40bae`) for non-blocking, silent-on-error playback alongside the visual unlock toast. There is no runtime Downloads lookup. This is a user-supplied asset: **Indica makes no license claim or assertion about it**. Its provenance and redistribution basis remain separately under review; the sound file is not included in the source archive. See `docs/SOUND-PROVENANCE.md`.
