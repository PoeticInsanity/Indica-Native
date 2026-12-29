# Achievements

Darner keeps the title's 54 achievements (1000 gamerscore) on your PC, plus a
separate derived completion trophy. It shows them on a page of their own,
which you open from the title's pause menu.

## How they unlock

The title reports its achievement progress in the engine's progress table.
Darner reads the achievement's number and percent at the one function that
puts a new count into that table. It reads nothing else from the title's
memory and changes nothing in what the title does.

A first unlock shows a notice at the top of the screen for five seconds. The
notice has the achievement's name and gamerscore. Progress on locked ones
(when the title reports a percentage) is kept as well.

Progress is kept per active player profile under the isolated root
(`%LOCALAPPDATA%\IndicaNative`; `INDICA_ROOT` overrides it for tests and
review):

- **First profile:** `<root>\data\7952987A\Achievements\progress.txt`.
- **Every other profile:** `<root>\data\7952987A\profiles\<id>\Achievements\progress.txt`.

No global cross-profile progress file is used, so profiles never mix or
overwrite each other's progress. Pins move with the profile too
(`pinned-achievements.txt` beside that profile's `progress.txt`). A legacy
root-level `<root>\data\Achievements\progress.txt` (and its pins until a
profile pins file exists) is safely read and merged into the first profile's
store, without overwriting or removing the legacy file.

The file keeps the format Darner and earlier builds wrote, one line per
achievement: `id percent unlocked_unix` after `# id percent unlocked_unix`.
`unlocked_unix` is Unix seconds when the unlock transition was actually
observed; `0` while locked, or `100 0` for an unlocked achievement whose
unlock date is unknown. Dates are never invented or backfilled. A damaged line
is skipped, not the whole file. An unreadable file stops achievements from
starting rather than being written over. Writes happen only when a report
changes something, through a temporary file that is read back and then
replaces the progress file.

### Quiet initial sync and honest dates

The first accepted report for a profile starts a 60-second quiet initial sync
window (kept in a comment line such as `# sync <started_unix> <seeded 0|1>`).
While that window is open, existing-save reports are stored quietly: 100%
entries become unlocked with an unknown date (`100 0`) and show no notice or
prompt. Once the window has elapsed, a fresh `<100 -> 100` transition records
the observed date and shows the notice. Equal or lower reports are ignored and
never backfill an unknown date. Existing progress files from older builds are
read unchanged and start a quiet window on their first accepted change.

## The pause menu

On build b99f876b the title's pause menu gets three more entries, next to its own
Settings entry:

- **Achievements** opens the achievements page.
- **Darner menu** opens Darner's F1 menu over the pause menu; the game stays paused.
- **Quit game** closes the pause menu and opens the F1 menu with **Save and close game**
  chosen: one more press closes the game. Progress since your last game save is lost. It works with a gamepad.

All three are copies of the title's own Settings entry, made with the title's
own menu code. Darner checks the code bytes at each address it uses before it
adds them. On any other build, or if a check fails, the pause menu is left as it
is. The log then says why (`pause menu entries: not added`), and when another mod
changed that code first, so does F1 > Display and info > Pause menu entries. Achievements
still unlock and show their notice either way.

## The achievements page

The page covers the whole screen:

- Filter tabs at the top: **All**, **Unlocked**, **Locked**, **Pinned** and
  **Rare** (fewer than 10% of players have it).
- A list on the left: the derived completion trophy is always pinned first,
  followed by seven base achievements a page. Under each base one's gamerscore
  stands the share of players who have it, rare ones in pink.
- The selected achievement on the right: its name, what to do, its gamerscore,
  the share of players who have it, and the unlock date, the localized
  "unlock date unknown" line, or the percent reached.
- Under it: overall progress, your gamerscore and how many of the 54 are unlocked.

The completion trophy is derived, never a 55th stored achievement: it unlocks
only when all 54 base achievements are at 100%, is never counted in the 54
totals, filters or gamerscore, and stays visible in every filter. Its date is
the latest known base unlock date only when every base unlock has a known date;
otherwise its date is shown as unknown.

| Action | Controller | Keyboard |
|---|---|---|
| Move | D-pad or left stick | Up / Down |
| Page | D-pad left / right | Left / Right |
| Filter tab | LB / RB | Q / E |
| Order: the title's, rarest first, most common first | X (Square) | Space |
| Pin or unpin | A | Enter |
| Back to the pause menu | B | Esc or Backspace |

The shares are fixed numbers in `crates/darner-hle/src/achievements/rarity.rs`: the
mean of two public figures, for Xbox and PS5, read on 2026-12-18. Nothing is looked
up online, so they drift with time.

While the page is open, the title gets no input. Pins are kept in
`pinned-achievements.txt` beside the active profile's progress file.

The prompts show the pad's buttons once a pad is used on the page: PlayStation
symbols where the game shows them (or after a DualSense or DualShock 4 is used),
otherwise Xbox buttons. After a key, they show key caps.

Its background is an optional local/embedded picture, or a plain gradient in
the pause menu's colours without one.

## Turning them off

F1 > Display and info > Achievements (`DARNER_ACHIEVEMENTS=0`) turns the whole
feature off from the next start: the game's updates are not read, nothing is
kept or shown, and the pause menu has no Achievements entry (its Darner menu
entry stays). What was kept before stays in the profile's progress file.

## Pictures and provenance

No achievement artwork is shipped in this repository (it holds no achievement
binary artwork). Each base achievement shows its picture, greyed while locked;
the derived trophy uses the already credited trophy glyph, and a missing
picture is drawn as a simple mark. The optional external pictures are not in
this repository: `NOTICE.md` (Achievements) records their provenance,
including Meritline's icons and background used with their owner's permission.

- **Built into the program:** to embed artwork at build time, point
  `DARNER_EMBED_ACH_ICONS_DIR` at a folder **outside the repository** holding
  `1.png` to `54.png` (or `.jpg`) and optionally `background.png`/`.jpg`. The
  build validates each file is a bounded PNG/JPEG and rejects paths inside the
  repository. It also requires provenance in
  `DARNER_EMBED_ACH_ICONS_PROVENANCE` or `PROVENANCE.txt` inside that folder
  with non-empty `source=` and `license=` (or `permission=`) lines.
- **Beside the isolated root:** a build without embedded artwork reads
  `<root>\data\Achievements\icons\<number>.png` or `.jpg`, and
  `<root>\data\Achievements\background.png` or `.jpg` (shared by profiles).
  Local invalid or missing files are ignored and fall back to the mark or
  gradient. Nothing is downloaded or read from outside the isolated root.

The page's background is optionally `background.png`/`.jpg` (1920 x 1080, the
source's `pause-hub-background.rgb` saved as PNG), from the validated embedded
folder at build time or from the local isolated-root path above.

## Translations

Names and descriptions are in all of Darner's languages (`achievements.NN.name`
and `achievements.NN.desc` in `locales/*.json`). The page follows Darner's
language setting. Unknown-date text and the derived completion trophy labels
use `achievements.date_unknown`, `achievements.hub.trophy`,
`achievements.hub.trophy_name`, `achievements.hub.trophy_desc` and
`achievements.hub.trophy_progress`.
