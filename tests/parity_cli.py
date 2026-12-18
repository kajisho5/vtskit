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
* `titleset SPEC.json FOLDER`: `titleset.write` for the titles a JSON file
  describes (no menus, no title buttons: those layers are not ported);
  prints what was written.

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
"next_pgc": 0, "prev_pgc": 0, "up_pgc": 0}; each key may be left out
(Title's defaults)."""

import argparse
import json
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent.parent))

from vtskit import VtsError, nav, ps, titleset  # noqa: E402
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
        next_pgc=d.get("next_pgc", 0), prev_pgc=d.get("prev_pgc", 0), up_pgc=d.get("up_pgc", 0))


def write_titleset(args):
    with open(args.spec, encoding="utf-8") as f:
        spec = json.load(f)
    ts = titleset.write(args.folder, spec.get("vts", 1), [_title(t) for t in spec.get("titles", ())],
                        pan_scan=spec.get("pan_scan", True), letterbox=spec.get("letterbox", True),
                        captions=tuple(spec.get("captions", (False, False))))
    out = [f"titleset {ts.vts} ifo {ts.ifo_sectors} vob {ts.vob_sectors} sectors {ts.sectors}",
           "files " + " ".join(ts.files)]
    for w in ts.titles:
        out.append(f"title {w.number} vob {w.vob_id} sectors {w.sectors} first {w.first_sector} "
                   f"angles {w.angles} programs {' '.join(map(str, w.programs))} cells {len(w.cells)} "
                   f"vobus {len(w.vobu_sectors)} end {w.end}")
    print("\n".join(out))


def main(argv=None):
    argv = sys.argv[1:] if argv is None else argv
    if not argv or argv[0] not in ("scan", "fill", "titleset"):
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
    args = p.parse_args(argv)
    try:
        {"scan": scan, "fill": fill, "titleset": write_titleset}[args.command](args)
    except (VtsError, OSError) as e:
        print(f"vtskit: error: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
