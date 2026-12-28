<p><img src="docs/images/logo/lockup-dark.svg" alt="vtskit" height="56"></p>

# vtskit

DVD-Video authoring in pure Python, in place of dvdauthor. vtskit writes
VIDEO_TS itself: the IFO files, the VOBs' navigation packs, menus,
subtitles, angle blocks and the DVD's navigation commands, which it also
compiles from dvdauthor's command language. Where dvdauthor writes the same
thing, vtskit's bytes are dvdauthor's (see
[What is here now](#what-is-here-now)); [oncemore](https://github.com/kajisho5/oncemore)
writes its discs with it since [oncemore#90](https://github.com/kajisho5/oncemore/pull/90)
(angles since [#91](https://github.com/kajisho5/oncemore/pull/91)).

日本語の説明は [README.ja.md](README.ja.md) にあります。

## Why

Open-source DVD authoring today means dvdauthor. It is old, and some things
it cannot do at all, multi-angle titles for one. ffmpeg writes DVD program
streams, but leaves their navigation packs empty. vtskit is meant to be a
complete, tested writer that tools can build on, as
[bdmvkit](https://github.com/kajisho5/bdmvkit) is for Blu-ray.

## Plan

It grows out of [oncemore](https://github.com/kajisho5/oncemore), step by
step, each step checked against the same playback tests. The full plan is in
[oncemore#75](https://github.com/kajisho5/oncemore/issues/75).

1. **A titleset writer, for ordinary titles first:** the VOBs (split at
   1 GiB), their navigation packs (PCI / DSI) and the VTS IFO with its BUP,
   compared with what dvdauthor writes for the same title. It includes a
   small encoder for the navigation commands oncemore's titles carry (pre,
   post and cell commands, given as numbers, not as a language), so it can
   replace dvdauthor's titlesets for real discs.
2. **Titles with several angles,** which dvdauthor cannot make: interleaved
   angle blocks, and the VMG's title table and titleset attributes kept in
   step with them.
3. **Menus, the VMG, and a compiler for DVD navigation commands.**
4. **oncemore without dvdauthor.**

Ordinary titles come first because they can be checked against dvdauthor
field by field, and an angle block cannot be checked before the titleset
around it is right.

**Input:** the MPEG-2 program stream oncemore's encoder makes (ffmpeg
`-f dvd`, 2048-byte packs, a navigation pack at every GOP with its PCI and
DSI left empty), with subtitles added by spumux if there are any. vtskit
fills in the navigation packs; every other pack keeps its place, except
packs of padding alone (spumux leaves some), which are dropped as dvdauthor
drops them.

**Clean implementation:** the DVD-Video specification itself is not public
(it was licensed under NDA by DVD FLLC). vtskit is written from public
descriptions of the format:

* [DVD-Video information](https://dvdnav.mplayerhq.hu/dvdinfo/) (IFO, PGC,
  PCI / DSI, the instruction set; its author worked without the
  specification);
* [Inside DVD-Video](https://en.wikibooks.org/wiki/Inside_DVD-Video)
  (Wikibooks, CC BY-SA).

Where they say nothing, the bytes dvdauthor writes are observed; its source
is not read, nor libdvdread's or libdvdnav's. libdvdnav is only used in the
tests, through its public API (the function declarations of `dvdnav.h`), to
play the discs vtskit writes.

## Installing

vtskit is one package of plain Python (3.11 or later), with nothing else
to install:

```
pip install vtskit
```

A release is made by the version: when the version in `pyproject.toml`
(and `vtskit/__init__.py`) reaches `main` without a tag of its own,
`.github/workflows/release.yml` runs the tests, builds the package, makes
the GitHub release with its tag and publishes to PyPI. Merging the version
bump is the whole act; a tag `v*` pushed by hand releases the same way.
PyPI knows this repository and workflow as the project's trusted
publisher. oncemore does not install vtskit: it
carries a copy of each release as `oncemore/_vendor/vtskit`, taken from
PyPI with its `tools/vendor.py vtskit --pypi <version>` (a pull request
does it there each day a newer release is out).

## Versions

1.0.0 is 0.7.3 with one fault repaired (in a title with buttons, a start command
that goes to another line went to the one before it):
[oncemore](https://github.com/kajisho5/oncemore) makes its DVDs with it, and the
Python package and the Rust crate write the same bytes. It covers what this README describes: the functions, the command
line and `contract/contract.json`. From here on the first number goes up when a
change breaks a caller of these, or when the same input gives other bytes and no
fault was the reason.

## What is here now

The four steps of the plan are in: discs with titles, menus, subtitles and
angles, dvdauthor's command language, what they are checked with, and
oncemore writing its discs with vtskit.

* `vtskit.titleset` writes a titleset: the title VOBs (one a title, cut
  into files under 1 GiB) with their navigation packs filled, and
  VTS_nn_0.IFO with its BUP: the streams' attributes, each title's chapters,
  a program chain a title (programs and cells one a chapter, its pre, post
  and cell commands given as bytes), the time maps, the cell and VOBU
  address tables. A chapter starts at the VOBU nearest its time, as
  dvdauthor places it. An LPCM sound stream's attributes give its bits a
  sample (16, 20 or 24) and its sample rate (48 or 96 kHz) as its packets
  do (dvdinfo lpcm.html), as dvdauthor writes them; until 0.6.0 every LPCM
  stream was described as 16 bits at 48 kHz. A subpicture stream's
  attributes may say what it holds (`Subpicture(lang, content)`: "forced",
  "normal", "large", "children", the captions and the director's comments,
  SPRM 19's values), as dvdauthor writes `<subpicture content=...>`; since
  0.7.0, and nothing when it is not given. A title's stream is read through a memory map and
  copied out in blocks, its navigation packs kept aside, so a title of
  gigabytes is not held in memory. With menus (`vtskit.menu`: a Menu's stream, its
  Buttons with their rectangles, arrow-key neighbours and commands, its
  cells and which remote key it answers) it also writes the menu VOB, with
  the button overlay as a subpicture (`vtskit.spu`; invisible until a
  button is selected, or drawn in a normal colour all the time) and the
  highlight information in every navigation pack, and the menu tables of
  the IFO. A menu without a stream is a program chain of commands alone, as
  dvdauthor writes a `<pgc>` without a `<vob>` (a title menu that only
  jumps on, a titleset's root menu that only routes). Menus answer the
  remote keys they are marked for (root, audio, subpicture, angle, PTT);
  as dvdauthor arranges it, a domain whose menus name no root menu makes
  its first menu the root, and a titleset without a chapter menu gets one
  that links to the first menu. A menu may hold its last picture with its buttons
  active instead of ending (`still`: 1 to 254 seconds, or 255 /
  `"infinite"`), written as its last cell's still time where dvdauthor
  writes `<vob pause>`, and may name the menu of its domain the Return
  key leads to (`up`: its number), the program chain's GoUp PGCN, which
  dvdauthor does not write. A 16:9 menu with buttons has them right on a
  4:3 set too: as dvdauthor writes it, its highlight information holds a
  group of buttons for each way the picture may be shown (wide,
  letterboxed, panned and scanned; up to 12 buttons with all three, 18
  with two), and vtskit adds a second subpicture stream for the
  letterboxed picture, the overlay and the buttons squeezed into the
  letterbox band (the pan-scan group repeats the wide buttons, as
  dvdauthor writes it without a pan-scan stream). A 16:9 menu may opt out
  (`letterbox_buttons=False`, for a menu with more buttons than the groups
  leave room for): it is written as 0.4.2 wrote it, one group of up to 36
  buttons and no letterbox stream, its program chain naming no letterbox
  stream; beside menus that have one, each program chain names its own
  streams, as dvdauthor does. Since 1.1.0 the overlay may use the pixel
  codes 2 and 3 with colours of their own in each state (`emphasis`: normal,
  selected, activated): a button's letters in one colour inside a frame in
  another, or a frame that is thinner selected than not; a menu without it
  is written as before. A menu that sets none of `still`, `up` and
  `letterbox_buttons` is written as in 0.4.2, unless it is 16:9 with
  buttons. A title may name the program chains that
  follow, precede and contain it (`next_pgc`, `prev_pgc`, `up_pgc`): under
  libdvdnav a title whose post commands run out plays on into its next
  program chain; dvdauthor writes none of these. A title may be
  several parts in a row, streams and `Angles` blocks of 2 to 9 streams: an
  angle block is interleaved on the disc and its cells are marked as an
  angle block. A seamless block (the default) is switched at the end of an
  interleaved unit: its navigation packs point from each unit to every
  angle's next (SML_AGLI) and its cells say "seamless angle"; a block
  switched with a break (`seamless=False`) points instead at every angle's
  VOBU of the same moment (NSML_AGLI). Only one of the two is filled, as
  players take NSML_AGLI whenever it is there. A stream whose interleaved
  units start with open groups of pictures (B-pictures leaning on the group
  before, another angle's after a switch) is refused. A title may carry
  buttons over stretches of it (`vtskit.menu.TitleButtons`: from a start
  to an end, the buttons, the palette entries that draw them): their
  overlay is a forced subpicture added with `vtskit.subtitles`, and the
  highlight information goes only into the VOBUs that play during the
  stretch (where two stretches meet inside a VOBU, the one covering more
  of it), with the stretch's start and end as its start time, end time
  and the end of the selection (dvdinfo's hli_s_ptm, hli_e_ptm,
  btn_sl_e_ptm). dvdauthor gives a title's buttons the whole title (every
  VOBU, never ending), which is what buttons without an end write. As
  dvdauthor does, a title with buttons starts with its first button
  highlighted (SetHL_BTNN 1 before its own pre commands).
* `vtskit.subtitles` adds subtitles to a title's program stream, as spumux
  does: each cue a picture of up to four colours placed on the screen and
  shown for a while, as subpicture packs a little before their time A
  cue may be forced (`Cue.forced`): shown even with subtitles off. Until
  0.7.2 a unit (a subtitle's, or a menu's overlay) whose last pack had 1
  to 5 bytes left over, too few for a padding packet, could not be written
  (units of 2014 to 2018 bytes, 4038 to 4042, and so on); those bytes now
  go into the packet's header as stuffing, as spumux was observed to write
  them, and every other unit is packed as before. Since 0.7.3 an overlay
  whose pixels reach past 1023 across or down (the unit's display area) is
  a VtsError, as a picture placed there already was, and
  `Overlay.from_rects` takes codes 0 to 3 only.
* `vtskit.lang` compiles dvdauthor's command language (`jump title 2;`,
  `if (g5 != 0) { button = g5; }`, `call menu entry root;`) for the domain
  a text runs in, to the same commands dvdauthor writes for it: a tool
  that already speaks the language, as oncemore does, keeps its text. A
  button of several commands, a menu's or a title's, runs them from the
  program chain's post through a dispatcher, and a jump to a chapter of another titleset goes through pad
  program chains, as dvdauthor's "jumppads" do. Conditions join with `or`
  or `||` and with `and` or `&&`; until 0.7.3 `||` and `&&` were not read.
  Since 0.7.3 a word where a number belongs (`random(g2)`, `call menu
  resume x`) is a VtsError, and so is a jump through a pad to a chapter
  over 255, which the pad's code cannot carry (it used to land on another
  chapter without a word).
* `vtskit.vmg` writes the video manager: VIDEO_TS.IFO and its BUP, with
  the first-play commands, the table of titles and the titlesets'
  attributes, and VIDEO_TS.VOB with the title menu when there is one. With
  `vtskit.titleset` it writes a whole VIDEO_TS.
* `vtskit.vm` encodes the navigation commands (dvdinfo vmi.html): jumps,
  calls and links, the system and general registers, and `If` blocks
  assembled into Goto lines the way dvdauthor compiles its language (a Set
  followed by a Link folded into one command, as it does).
* `vtskit.nav` fills the navigation packs of a VOB: the PCI (times) and DSI
  (where the VOBU and its reference pictures end, where the VOBUs 0.5 s to
  120 s away start, where its sound and subtitles start). `vtskit.ps` reads
  the program stream for both. Since 0.7.1 it reads the packs 512 at a
  time and looks only at the start codes that matter (a slice's are skipped
  in one search), `vtskit.subtitles.mux` reads its stream once instead of
  twice, and a mapped title is written out from the map between its
  navigation packs: about a third less time for a title muxed with
  subtitles and written, half for the titleset alone, with the same bytes
  (`tests/test_ps_identity.py` holds a synthetic stream's results to
  0.7.0's).
* `vtskit.ifo` reads where each chapter of each title starts, as a sector of
  the disc, from the IFO files. A damaged IFO is a VtsError; since 0.7.3
  that includes a titleset IFO cut short of its header, and a chapter whose
  program or entry cell is past those its program chain counts.
* `vtskit.plan` plans a long programme (a day of sessions, 1 to 4 hours)
  on one disc before it is encoded: from a chapter list, a line a session
  ("1:05:00 Panel"), and the programme's length, it gives the average video
  bitrate on DVD-5 or DVD-9 (DVD-5 when it is enough), whether that is at
  or above a quality floor (3.5 Mbit/s unless another is given) and, when
  it is not, a warning with the shortfall in bytes and in minutes, and the
  chapters, one a session, as the times a `Title` takes. Sound tracks,
  subtitles, a reserve for the file system and menus, a safety margin, the
  navigation packs and the pack headers are counted; the reasons are in
  [docs/adr/0001-bitrate-planner.md](docs/adr/0001-bitrate-planner.md).
  Since 0.7.3 a length or a figure whose arithmetic goes beyond a float
  (a programme of 1e-320 s, a reserve of NaN) is a VtsError.
* `tests/dvdnav_sim.py` plays a disc with libdvdnav through ctypes: titles,
  chapters, menus and buttons, sound and subtitle tracks, and angles.

The tests give the same titles to dvdauthor and to vtskit, and the IFO and
the VOBs must be the same byte for byte: NTSC and PAL, 4:3 and 16:9,
chapters on and between VOBU starts, two titles in a titleset, AC-3, LPCM
and MPEG sound with languages, LPCM of 24 bits at 48 and 96 kHz (ffmpeg's
pcm_dvd, which libdvdnav also reads as dvdauthor's), B-pictures, short GOPs, a 40-second title,
a subtitle track, a forced subtitle stream and a captions stream, two titlesets and three (whose attributes take the VMG
a second sector); every command form is the bytes dvdauthor
compiles for the same statement, and a disc described in its language
(menus of commands alone, buttons of several commands, cell commands, two
titlesets) comes out with the same IFOs; for menus, the highlight
information of every navigation pack and the IFOs' menu tables are
dvdauthor's (its buttons made with spumux), and a menu's overlay in a
normal colour is spumux's unit byte for byte; a menu whose buttons light up in several
colours shows every pixel, not selected, selected and activated, in the colour it has
on the disc spumux and dvdauthor make from pictures of the same buttons; still menus (for ever, for some
seconds, a cell of two) have dvdauthor's menu tables byte for byte, and a
16:9 menu given spumux's buttons for the wide and the letterboxed picture
(shown every way, without pan-scan, without letterbox) has dvdauthor's
highlight information and menu tables; a menu opted out of the letterbox buttons beside one
that has them gets the subpicture entry dvdauthor writes for a menu whose
VOB has no letterbox stream, and the two play under libdvdnav; subtitles muxed by vtskit are
spumux's units, placed where spumux places them, and the title written
from that stream (4:3, and 16:9 with and without pan-scan or letterbox) is
dvdauthor's; a title with buttons over the whole of it (one of them of
several commands) is dvdauthor's VOB and IFO byte for byte, but for the
palette. A VIDEO_TS written by vtskit alone plays
its titles and chapters in order under libdvdnav, its commands jumping
between titles, its menus' buttons lead where they say, a still menu holds its picture
with its buttons answering, the Return key leads to the menu named, and its jumps into
another titleset's chapters land; a title with an angle block plays and
switches angles under libdvdnav, every pointer of its navigation packs
landing on the unit it names, and the pictures libdvdnav hands a player
through a switch, decoded with ffmpeg, are every picture once, in order,
the new angle from the end of a unit (dvdauthor writes no angles, so a
set-top player is the check still owed); a title's buttons over a stretch
are offered by libdvdnav in that stretch's VOBUs alone, and run their
commands
(`python -m unittest discover -s tests -t .`; a test is skipped when a tool
it needs is missing). oncemore's switch to vtskit (step 4) is merged:
[oncemore#90](https://github.com/kajisho5/oncemore/pull/90) and
[#91](https://github.com/kajisho5/oncemore/pull/91) keep a copy of `vtskit/`
as `oncemore/_vendor/vtskit`.

`vtskit.ifo` and `tests/dvdnav_sim.py` come from
[oncemore](https://github.com/kajisho5/oncemore) (its `layerbreak.py` and
`tests/dvdnav_sim.py`, GPL-3.0 there) and are relicensed here under
LGPL-3.0-or-later by their author.

`python -m vtskit contract --json` prints the machine-readable contract (the
AI Video Production OS registry's shape); it is the package's only command.

`contract/contract.json` is that contract committed as a file (the `contract --json` output,
unchanged), so any release's contract is `git show vX.Y.Z:contract/contract.json`, with nothing
installed or run. Regenerate it with `python contract/generate.py` after a contract change or a
version bump; a unit test fails when it is stale.

## Rust implementation

`rust/` holds a second implementation of vtskit in Rust (standard library
only, no other crates), ported from vtskit's own Python source under the
same clean-implementation rule. It is phase 2 of oncemore's Rust roadmap.
Every module of the Python package is ported, and each is checked byte for
byte against the Python code.

Ported: reading a program stream (`vtskit.ps`: packs, pictures, sound,
subpictures; a title is mapped, not read into memory), filling the
navigation packs (`vtskit.nav`: PCI and DSI, the search pointers, sound and
subpicture sync, interleaved units and angle pointers, and the highlight
information of buttons), subpicture units (`vtskit.spu`: encoding,
decoding, inserting into a pack, and the packs of a unit with their gaps
stuffed), subtitles (`vtskit.subtitles`: cues muxed into a title as
subpicture streams), menus and a title's buttons (`vtskit.menu`: buttons,
colours, overlays and the letterbox overlay, the highlight information),
writing a titleset (`vtskit.titleset`: titles of several parts, chapters,
seamless and non-seamless angle blocks, pre, post and cell commands as
bytes, stills, palettes, the streams' attributes, buttons over a title,
the menus with VTS_nn_0.VOB, VTS_nn_0.IFO and .BUP and the title VOBs),
the virtual machine's commands (`vtskit.vm`: every instruction, conditions,
If, Any, Label and Goto, a Set folded with a Link), dvdauthor's command
language (`vtskit.lang`: the jumps and calls of each domain, the system
registers, a menu's buttons with their dispatcher, the pads between
titlesets; Python's integers and its Unicode digits and letters as its
regular expressions read them), the video manager (`vtskit.vmg`:
VIDEO_TS.IFO, .BUP and the menu VOB, the first-play chain, the title table
and the titlesets' attributes), reading the chapters back from the IFOs
(`vtskit.ifo`) and the bitrate plan (`vtskit.plan`: its float arithmetic,
time and chapter-list parsing and summary). Every refusal of the Python
code is the same in Rust.

The Rust command `vtskit` takes `contract [--json]` and `--version` as
`python -m vtskit` does, and ten commands for the ported layers, which
`tests/parity_cli.py` gives in Python by calling vtskit's own functions:
`scan STREAM [--packs]`, `fill STREAM OUT [--lbn N] [--uops N] [--chapter
SECONDS ...]`, `titleset SPEC.json FOLDER` (the titles and menus as JSON,
described in that file), `subtitles SPEC.json OUT`, `spu SPEC.json OUT`,
`vm SPEC.json`, `compile SPEC.json`, `vmg SPEC.json FOLDER`, `ifo FOLDER`
and `plan SPEC.json`. `tests/test_rust_parity.py` runs both on the same
inputs, 817 command lines (a synthetic stream and broken copies of it,
streams made with ffmpeg: NTSC and PAL, AC-3, MPEG and LPCM sound,
B-pictures, subtitles, angles, 4:3 and 16:9 menus; programs of every
instruction, command texts in every domain, whole discs, damaged IFOs and
bitrate plans), and checks that they give the same bytes: the written
files, standard output and the error messages.

```sh
cargo build --release --manifest-path rust/Cargo.toml   # rust/target/release/vtskit
cargo test --manifest-path rust/Cargo.toml
python rust/tools/bench.py --minutes 4                  # Python and Rust timed on one title
```

Measured with `rust/tools/bench.py` in CPU seconds (user and system time,
median of 7 runs; Linux x86_64, 4 CPUs, Intel Xeon @ 2.10GHz, Python
3.13), on a 4-minute NTSC title (188 MiB) with two subtitle streams (118
cues), buttons over its first minute and a root menu of six buttons; the
outputs of each stage are the same bytes:

| stage | Python | Rust |
|---|---|---|
| `scan`: reading the stream | 0.79 s | 0.24 s |
| `fill`: navigation packs filled in memory and written | 1.22 s | 0.48 s |
| `subtitles`: the cues muxed in | 1.62 s | 0.33 s |
| `titleset`: the subtitled title, a chapter every 30 s, the menu | 0.77 s | 0.18 s |
| `disc` (`vmg`): that titleset and a title menu, the whole VIDEO_TS | 0.81 s | 0.17 s |
| `ifo`: the chapters read back from its IFOs | 0.08 s | 0.002 s |
| `compile`: 580 menus, command texts and pads in dvdauthor's language | 0.26 s | 0.03 s |
| `plan`: 180 bitrate plans of a 98-chapter programme | 0.15 s | 0.03 s |

Since 0.7.1 the Python code finds start codes in C (its regular
expressions), so on the stream stages the difference is three to five
times, not more; reading and writing the files is a large part of both.
The last three stages take little time either way: about 0.06 s of their
Python figures is the interpreter starting and importing vtskit.

The Python package is still the one released to PyPI and the one oncemore
uses; the Rust crate is not published.

## Support

vtskit is free and stays free. If it saves you time, you can support its
development through [GitHub Sponsors](https://github.com/sponsors/kajisho5)
(the **Sponsor** button at the top of this repository). Bug reports help just
as much: [Issues](https://github.com/kajisho5/vtskit/issues).

The logo, colours and writing rules: [docs/DESIGN.md](docs/DESIGN.md).

## License

GNU Lesser General Public License, version 3 or later. See
[COPYING.LESSER](COPYING.LESSER) and [COPYING](COPYING).
