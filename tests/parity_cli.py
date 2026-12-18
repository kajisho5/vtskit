"""The command line of the Rust implementation (rust/), in Python: the same
commands, calling vtskit's own functions, so that tests/test_rust_parity.py
can run both on the same inputs and compare their bytes.

vtskit itself is a library; its only command is `python -m vtskit
contract`. This driver adds, for the layers ported to Rust so far:

* `scan STREAM [--packs]`: what `ps.scan` reads from a program stream
  (and, with --packs, what `ps.read_packs` gives), as text;
* `fill STREAM OUT [--lbn N] [--uops N] [--chapter T ...]`: one VOB's
  navigation packs filled (`nav.fill`), its packs of padding alone dropped
  and a cell at each chapter (`titleset.cell_starts`); prints the VOBUs;
* `titleset SPEC.json FOLDER`: `titleset.write` for the titles and menus
  a JSON file describes; prints what was written;
* `subtitles SPEC.json OUT`: `subtitles.mux` of the cues a JSON file
  describes (a cue may be a title's buttons, `TitleButtons.cue`) into OUT;
* `spu SPEC.json OUT`: `spu.encode` of a picture into OUT (or given bytes),
  `spu.packs` of the unit into OUT.packs, `spu.decode` of it.

Any other command line goes to `python -m vtskit` (`contract`,
`--version`). A VtsError or an OSError is printed as `vtskit: error: ...`
with exit status 1.

The JSON of `titleset`: {"vts": 1, "pan_scan": true, "letterbox": true,
"captions": [false, false], "titles": [TITLE, ...]}, a TITLE {"stream":
path, or "parts": [path or {"angles": [path, ...], "seamless": true,
"ilvu_vobus": null}], "chapters": [seconds], "audio": [{"lang": "en",
"channels": 2}], "subpictures": [{"lang": "en", "content": "forced"}],
"palette": [[y, cr, cb]], "pre": [hex], "post": [hex], "cell_commands":
{"chapter": hex}, "stills": {"chapter": seconds or null}, "uops": 0,
"next_pgc": 0, "prev_pgc": 0, "up_pgc": 0, "buttons": [BUTTONS]}, and
"menus": [MENU], "language": "en". A MENU {"stream": path or null,
"buttons": [BUTTON], "overlay": OVERLAY, "highlight": [y, cr, cb(,
contrast)], "select": [...], "normal": [...] or null, "cells": [seconds],
"pre": [hex], "post": [hex], "entry": "root", "first_button": 0,
"button_offset": 0, "uops": 0, "still": null, "up": 0,
"letterbox_buttons": true}; a BUTTON {"rect": [x0, y0, x1, y1], "command":
hex, "up": 0, "down": 0, "left": 0, "right": 0, "auto": false}; BUTTONS
(a title's) {"start": s, "end": s or null, "buttons": [BUTTON],
"highlight": [entry, contrast], "select": [...], "normal": [...] or null,
"overlay": OVERLAY, "first_button": 0, "button_offset": 0}; an OVERLAY
{"width": w, "height": h, "pixels": hex} or {"width": w, "height": h,
"rects": [[x0, y0, x1, y1]], "code": 1}. Each key may be left out (the
dataclasses' defaults).

The JSON of `subtitles`: {"stream": path, "lead": 0.15, "memory": false,
"streams": {"0": [CUE]}}, a CUE {"start": s, "end": s, "picture": OVERLAY,
"x": 0, "y": 0, "colours": [4], "contrasts": [4], "forced": false} or
{"buttons": BUTTONS, "width": w, "height": h, "length": s or null}. Of
`spu`: {"picture": OVERLAY, "forced": true, "colours": [4], "contrasts":
[4], "at": [x, y] or null, "stop": ticks or null} or {"raw": size}, and
"packs": {"pts": t, "sub": 32, "scr": c, "like": hex}, "decode": true."""

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from vtskit import VtsError, menu, nav, ps, spu, subtitles, titleset  # noqa: E402
from vtskit.titleset import Angles, Audio, Subpicture, Title  # noqa: E402


def _end(st):
    try:
        return st.end
    except ValueError:          # (nothing has a time: no end)
        return None


def scan(args):
    with open(args.stream, "rb") as f:
        data = f.read()
    packs = [] if args.packs else None
    st = ps.scan(data, packs)
    end, video_end = _end(st), st.video_end
    out = [f"sectors {st.sectors}", f"frame {st.frame}",
           "sequence " + (" ".join(map(str, st.sequence)) if st.sequence else "None"),
           f"end {end} video_end {video_end}"]
    out += [f"nav {s} {scr}" for s, scr in st.navs]
    out += [f"picture {p.type} {p.start} {p.end} {p.pts} {p.fields} {p.order} {p.closed}"
            for p in st.pictures]
    for (sid, sub), packets in st.audio.items():
        out.append(f"audio {sid} {sub} {len(packets)}")
        out += [f"  {s} {pts} {n}" for s, pts, n in packets]
    out += [f"lpcm {sub} " + " ".join(map(str, sorted(fmts))) for sub, fmts in st.lpcm.items()]
    out += [f"mpeg {sid} {n} {first.hex()}" for sid, (n, first) in st.mpeg_audio.items()]
    out += [f"subpicture {sub} {s} {a} {b}" for sub, units in st.subpictures.items() for s, a, b in units]
    for p in packs or ():
        out.append(f"pack {p.sector} {p.scr} {p.nav} " +
                   " ".join(f"{e.sid},{e.sub},{e.pts},{e.start},{e.end},{e.frames},{e.lpcm}" for e in p.pes))
    print("\n".join(out))


def fill(args):
    with open(args.stream, "rb") as f:
        vob = ps.drop_padding(f.read())
    st = ps.scan(vob)
    vs = nav.vobus(st)
    starts = titleset.cell_starts(vs, st.frame, args.chapter or [])
    bounds = starts + [len(vs)]
    cells = [(1, c, a, b - 1) for c, (a, b) in enumerate(zip(bounds, bounds[1:]), 1)]
    nav.fill(vob, cells, args.lbn, args.uops, stream=st)
    with open(args.out, "wb") as f:
        f.write(vob)
    out = [f"cell {c} {a} {b}" for _, c, a, b in cells]
    out += [f"vobu {v.start} {v.end} {v.scr} {v.s_ptm} {v.e_ptm} {v.video} {' '.join(map(str, v.refs))}"
            for v in vs]
    print("\n".join(out))


def _title(d):
    parts = []
    for p in d.get("parts", ()):
        if isinstance(p, str):
            parts.append(p)
        else:
            parts.append(Angles(tuple(p["angles"]), p.get("seamless", True), p.get("ilvu_vobus")))
    return Title(
        stream=d.get("stream"),
        chapters=tuple(d.get("chapters", (0.0,))),
        audio=tuple(Audio(a.get("lang"), a.get("channels", 2)) for a in d.get("audio", ())),
        subpictures=tuple(Subpicture(s.get("lang"), s.get("content")) for s in d.get("subpictures", ())),
        palette=tuple(tuple(c) for c in d.get("palette", ())),
        pre=tuple(bytes.fromhex(c) for c in d.get("pre", ())),
        post=tuple(bytes.fromhex(c) for c in d.get("post", (titleset.EXIT.hex(),))),
        cell_commands={int(k): bytes.fromhex(c) for k, c in d.get("cell_commands", {}).items()},
        stills={int(k): s for k, s in d.get("stills", {}).items()},
        uops=d.get("uops", 0),
        parts=tuple(parts),
        next_pgc=d.get("next_pgc", 0), prev_pgc=d.get("prev_pgc", 0), up_pgc=d.get("up_pgc", 0),
        buttons=tuple(_title_buttons(b) for b in d.get("buttons", ())))


def _overlay(d):
    if d is None:
        return None
    if "rects" in d:
        return spu.Overlay.from_rects(d["width"], d["height"], [tuple(r) for r in d["rects"]], d.get("code", 1))
    return spu.Overlay(d["width"], d["height"], bytes.fromhex(d["pixels"]))


def _button(d):
    return menu.Button(tuple(d["rect"]), bytes.fromhex(d["command"]), d.get("up", 0), d.get("down", 0),
                       d.get("left", 0), d.get("right", 0), d.get("auto", False))


def _pair(v):
    return None if v is None else tuple(v)


def _title_buttons(d):
    return menu.TitleButtons(d["start"], d.get("end"), [_button(b) for b in d.get("buttons", ())],
                             tuple(d["highlight"]), tuple(d["select"]), _pair(d.get("normal")),
                             _overlay(d.get("overlay")), d.get("first_button", 0), d.get("button_offset", 0))


def _menu(d):
    return menu.Menu(
        d.get("stream"), [_button(b) for b in d.get("buttons", ())], _overlay(d.get("overlay")),
        tuple(d.get("highlight", menu.YELLOW)), tuple(d.get("select", menu.RED)), _pair(d.get("normal")),
        tuple(d.get("cells", (0.0,))), tuple(bytes.fromhex(c) for c in d.get("pre", ())),
        tuple(bytes.fromhex(c) for c in d.get("post", ())), d.get("entry"), d.get("first_button", 0),
        d.get("button_offset", 0), d.get("uops", 0), d.get("still"), d.get("up", 0),
        d.get("letterbox_buttons", True))


def write_titleset(args):
    with open(args.spec, encoding="utf-8") as f:
        spec = json.load(f)
    ts = titleset.write(args.folder, spec.get("vts", 1), [_title(t) for t in spec.get("titles", ())],
                        [_menu(m) for m in spec.get("menus", ())], spec.get("language", "en"),
                        pan_scan=spec.get("pan_scan", True), letterbox=spec.get("letterbox", True),
                        captions=tuple(spec.get("captions", (False, False))))
    out = [f"titleset {ts.vts} ifo {ts.ifo_sectors} vob {ts.vob_sectors} sectors {ts.sectors}",
           f"menus {ts.menus} menu_sectors {ts.menu_sectors}", "files " + " ".join(ts.files)]
    for w in ts.titles:
        out.append(f"title {w.number} vob {w.vob_id} sectors {w.sectors} first {w.first_sector} "
                   f"angles {w.angles} programs {' '.join(map(str, w.programs))} cells {len(w.cells)} "
                   f"vobus {len(w.vobu_sectors)} end {w.end}")
    print("\n".join(out))


def _cue(d):
    if "buttons" in d:
        return _title_buttons(d["buttons"]).cue(d["width"], d["height"], d.get("length"))
    return subtitles.Cue(d["start"], d["end"], _overlay(d["picture"]), d.get("x", 0), d.get("y", 0),
                         tuple(d.get("colours", (0, 1, 2, 3))), tuple(d.get("contrasts", (0, 15, 15, 15))),
                         d.get("forced", False))


def write_subtitles(args):
    with open(args.spec, encoding="utf-8") as f:
        spec = json.load(f)
    streams = {int(k): [_cue(c) for c in v] for k, v in spec.get("streams", {}).items()}
    with open(spec["stream"], "rb") as f:
        data = f.read()
    lead = spec.get("lead", subtitles.LEAD)
    if spec.get("memory"):
        out = subtitles.mux(data, streams, lead)
        with open(args.out, "wb") as f:
            f.write(out)
    else:
        with open(args.out, "wb") as f:
            subtitles.mux(data, streams, lead, out=f)
    with open(args.out, "rb") as f:
        size = len(f.read())
    print(f"packs {size // ps.SECTOR} added {size // ps.SECTOR - len(data) // ps.SECTOR}")


def write_spu(args):
    with open(args.spec, encoding="utf-8") as f:
        spec = json.load(f)
    if "raw" in spec:
        unit = bytes((7 * i + 3) % 256 for i in range(spec["raw"]))
    else:
        at = spec.get("at")
        unit = spu.encode(_overlay(spec["picture"]), spec.get("forced", True),
                          tuple(spec.get("colours", (0, 0, 0, 0))), tuple(spec.get("contrasts", (0, 0, 0, 0))),
                          None if at is None else tuple(at), spec.get("stop"))
    with open(args.out, "wb") as f:
        f.write(unit)
    out = [f"unit {len(unit)}"]
    if "packs" in spec:
        p = spec["packs"]
        like = bytes.fromhex(p.get("like", "000001ba4400040004010189c3f8"))
        packs, scr = spu.packs(unit, p.get("pts", 90000), p.get("sub", 0x20), p.get("scr", 0), like)
        with open(args.out + ".packs", "wb") as f:
            f.write(b"".join(packs))
        out.append(f"packs {len(packs)} scr {scr}")
    if spec.get("decode"):
        area, pixels, cmds = spu.decode(unit)
        out.append(f"area {area} pixels {len(pixels)} sum {sum(pixels.values())} commands {cmds.hex()}")
        xs = sorted(pixels)
        out.append("first " + " ".join(f"{x},{y}={pixels[x, y]}" for x, y in xs[:8]))
    print("\n".join(out))


COMMANDS = {"scan": scan, "fill": fill, "titleset": write_titleset, "subtitles": write_subtitles, "spu": write_spu}


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if not argv or argv[0] not in COMMANDS:
        from vtskit.__main__ import main as vtskit_main
        return vtskit_main(argv)
    p = argparse.ArgumentParser(prog="vtskit")
    sub = p.add_subparsers(dest="command", required=True)
    s = sub.add_parser("scan")
    s.add_argument("stream")
    s.add_argument("--packs", action="store_true")
    s = sub.add_parser("fill")
    s.add_argument("stream")
    s.add_argument("out")
    s.add_argument("--lbn", type=int, default=0)
    s.add_argument("--uops", type=int, default=0)
    s.add_argument("--chapter", type=float, action="append")
    s = sub.add_parser("titleset")
    s.add_argument("spec")
    s.add_argument("folder")
    for name in ("subtitles", "spu"):
        s = sub.add_parser(name)
        s.add_argument("spec")
        s.add_argument("out")
    args = p.parse_args(argv)
    try:
        COMMANDS[args.command](args)
    except (VtsError, OSError) as e:
        print(f"vtskit: error: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
