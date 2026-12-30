# Fair Races

A ViceHook plugin (`FairRaces.asi`) that stops the AI catch-up boost (rubber banding) in races.

The race scripts push AI cars far past their normal speed when they fall behind, so they come
back to you from nowhere, then drop to your pace. Fair Races caps every AI race car at its own
estimated top speed, never below a minimum (55 m/s, about 123 mph, by default). AI cars can still
slipstream, and your own car is never touched.

It also detours a few speed natives (`SET_VEHICLE_CHEAT_POWER_INCREASE`, `MODIFY_VEHICLE_TOP_SPEED`,
`SET_VEHICLE_MAX_SPEED`, ...). When a game script calls one of these on an AI car, the plugin can
log the call or hold the value the car got at the start of the race.

## Install

Two zips come out of `package.ps1`:

- `FairRaces-<version>.zip`: the plugin alone, for people who already have ViceHook. Copy
  `FairRaces.asi` and `FairRaces.ini` into larp's `mods\vicehook\` (usually
  `%LOCALAPPDATA%\larp\mods\vicehook`). If you already have a `FairRaces.ini`, keep yours: new keys
  are added to it on the next start.
- `FairRaces-<version>-with-ViceHook.zip`: unzips straight into larp's `mods` folder
  (`vicehook-loader.dll`, `vicehook\ViceHook.dll`, `vicehook\FairRaces.asi` + `.ini`). Its
  `INSTALL.txt` has the steps for a playtester.

After loading in, a notification says "Fair Races <version> loaded: Scroll Lock for settings".

## In game

| Key | What it does |
|---|---|
| Scroll Lock | Opens and closes the settings panel (`menu_key`) |
| (none) | Switches Fair Races on and off, with a notification (`toggle_key`; off by default, use the panel's Enabled item) |
| Up / Down | Select a setting (pad: d-pad) |
| Left / Right | Change it (pad: d-pad) |
| Enter | Flip a toggle or move the speed cap on (pad: A) |
| Backspace | Close the panel (pad: B) |

Before 0.4.1 the keys were F7 and Shift+F7, but F7 is first person in vodka (which binds F5-F10, and F11
for its advisor). Scroll Lock is used by none of vodka, Kerosene (F1-F12, Insert, Home/End, PgUp/PgDn,
the number pad, Pause), ViceHook (Insert, `) or VI-Emotes (B).

### Changing the keys

Edit `[general] menu_key` and `toggle_key` in `FairRaces.ini` with the game closed. Key names:
`Scroll Lock`, `Pause`, `Home`, `End`, `Insert`, `Delete`, `Page Up`, `Page Down`, `F1`-`F24`,
`Num 0`-`Num 9`, a letter or digit, or a hex virtual-key code (`0x91`), with an optional `Shift+`,
`Ctrl+` or `Alt+` (`Ctrl+Shift+P`); `none` for no key. The modifiers must match exactly. A name it
doesn't know is logged and the default is used. ViceHook's own keys (Insert, `) never reach plugins.
An ini that still has the old F7 defaults is moved to the new ones once (`config_version=5`).

While the panel is open, the keyboard and the pad's d-pad, A and B don't reach the game. Changes
apply at once and are saved to `FairRaces.ini`.

Panel settings: Enabled, Speed cap (Off / Own top speed / Player-relative), Cap margin (0.90-1.20),
Minimum cap (40-80 m/s, shown in mph too), Player margin (0-30%), Speed log (CSV), Event log.

On a newer ViceHook that has a menu registry (`menuPageAdd`), the same settings also show as a
"Fair Races" page in its menu (ViceMenu: under Plugins). ViceHook 0.3.5 doesn't have one.

Switching Fair Races off, or setting the speed cap to Off, releases the cars it capped. Reloading the
plugins (ViceHook's reload key) in the middle of a race does not: the cars keep their last cap until
the race ends. Switch Fair Races off first if you need to reload mid-race.

## FairRaces.ini

| Section | Key | Values | Default |
|---|---|---|---|
| general | `enabled` | 1 / 0 | 1 |
| general | `menu_key` | key name, see above | Scroll Lock |
| general | `toggle_key` | key name, see above | none |
| general | `log` | 1 / 0: write FairRaces.log | 1 |
| general | `debug` | 1 / 0: SURGE/SLOWDOWN lines, recorder lines, probe and velocity loggers | 0 |
| general | `max_log_lines` | lines per session | 3000 |
| race | `speed_cap` | `off` / `own` / `player` | `own` |
| race | `cap_margin` | multiplier on the car's estimated top speed | 1.00 |
| race | `min_cap` | m/s: the cap is never below this | 55 |
| race | `player_margin` | with `player`: a car more than 30 m behind you is held at your speed × (1 + this), never under 15 m/s | 0.10 |
| race | `waypoint_mode` | `race` (leave it alone) / `default` (the route recording's own speeds) / `fixed` | `race` |
| race | `waypoint_speed` | m/s, used with `fixed` | 75 |
| natives | `cheat_power`, `top_speed`, `max_speed` | `off` / `log` / `fix` | `fix` |
| natives | `cruise`, `driver`, `waypoint`, `slipstream` | `off` / `log` / `fix` | `log` |
| natives | `velocity`, `probe` | `off` / `log` (only hooked with `debug=1`) | `log` |
| natives | `speeds` | `off` / `log`: write FairRaces-speeds.csv | `off` |

`speed_cap=own` is the setting that fixed the rubber banding.

## Logs

Both are written next to the `.asi`:

- `FairRaces.log`: start-up, hooked natives, each race car's estimated top speed, caps applied and
  released, and settings changes. With `debug=1`, also SURGE / SLOWDOWN lines for sudden speed changes.
- `FairRaces-speeds.csv` (with `speeds=log`): the speed of each race car every 250 ms.

The `*.md` files in this repo are the analyses of the 18 Dec 2026 test races. The logs and CSV
they are based on are here too.

## Build

Needs Visual Studio 2022 (x64) and CMake (Visual Studio's bundled one is fine), plus a checkout of
ViceHook's `larp-support` branch for its headers, import library and MinHook.

```powershell
.\build.ps1 -ViceHook F:\GIT\refs\vicehook-larp                     # build\Release\FairRaces.asi
.\build.ps1 -ViceHook F:\GIT\refs\vicehook-larp -Mods <larp>\mods   # build and copy into mods\vicehook
.\package.ps1 -ViceHook F:\GIT\refs\vicehook-larp                   # dist\FairRaces-<version>.zip and -with-ViceHook.zip
```

`package.ps1` also builds `vicehook-loader.dll` (`loader/loader.cpp`, the same source as the
launcher's) and takes `ViceHook.dll` from `<ViceHook>\build\ViceHook.dll`, the build that was tested.
`INSTALL.txt` is the with-ViceHook zip's install note (the version numbers are filled in).

`FairRaces.ini` in the repo is the default settings file: it is built into the `.asi` (written out
on the first start) and goes into the zip.

## Tested

0.3.0 tested 18 December 2026 on larp (vodka) with ViceHook 0.3.5, game build 1.0.2.1.
0.4.0 (panel) tested in game 18 December 2026 on the same set-up. 0.4.1 changes only the keys and
the start-up notification.

See [CHANGELOG.md](CHANGELOG.md).

## License

MIT. See [LICENSE](LICENSE). The native-handler scan is adapted from ViceHook (MIT).
