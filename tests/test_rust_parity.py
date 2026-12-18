"""The Rust implementation (rust/) against the Python one, byte for byte.

The test builds the Rust command with cargo, then runs it and the Python
driver (tests/parity_cli.py, which calls vtskit's own functions) on the
same command lines, each in its own empty folder, and compares everything
they give back: the exit status, standard output and standard error as
bytes, and every file written (filled VOBs, VTS_nn_0.IFO and .BUP, the
title VOBs). `contract` and `--version` are compared with `python -m
vtskit` itself.

What is ported, and so compared: reading a program stream (vtskit.ps:
packs, pictures, sound, subpictures), filling its navigation packs
(vtskit.nav, with buttons), writing a titleset (vtskit.titleset: titles of
several parts, chapters, angle blocks seamless or not, commands, stills,
palettes, the streams' attributes; menus of vtskit.menu, 4:3 and 16:9,
still, with a Return target, of commands alone; a title's buttons; every
refusal on the way), subtitles muxed into a stream (vtskit.subtitles) and
subpicture units and their packs (vtskit.spu).

The inputs: a synthetic stream made byte by byte (tests/test_ps_identity:
video packets cut inside start codes, AC-3, LPCM, MPEG sound, a
subpicture unit over two packs, packs of padding alone), broken copies of
it, and, where ffmpeg is installed, streams like oncemore's (NTSC and PAL,
4:3 and 16:9, AC-3, MPEG and LPCM sound of 24 bits at 96 kHz, two sound
tracks, B-pictures, short GOPs, sound that outlasts the picture, subtitles
muxed by vtskit, angles with open and closed GOPs, 4:3 and 16:9 menu
backgrounds). Subpicture units, subtitles, menus and a title's buttons are
run on both kinds of stream.

Where Python stops with a traceback (an exception the driver does not
catch), the Rust command prints a stand-in; there only the traceback's last
line is compared. Help text and argparse's own errors differ between Python
versions: there only the exit status is compared. The synthetic cases need
cargo alone; the ffmpeg cases are skipped without ffmpeg (CI on Ubuntu
installs it and fails on any skip).
"""

import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

from vtskit import spu, subtitles
from vtskit.ps import Mapped

from .test_ps_identity import stream as synthetic

ROOT = Path(__file__).resolve().parent.parent
CARGO = shutil.which("cargo")
FFMPEG = shutil.which("ffmpeg")
PY = [sys.executable, str(ROOT / "tests" / "parity_cli.py")]

BIN = None


def setUpModule():
    global BIN
    if not CARGO:
        return
    out = subprocess.run([CARGO, "build", "--release", "--manifest-path", str(ROOT / "rust" / "Cargo.toml"),
                          "--message-format=json-render-diagnostics"], capture_output=True, text=True)
    if out.returncode:
        raise RuntimeError("cargo build failed:\n" + out.stderr)
    for line in out.stdout.splitlines():
        msg = json.loads(line)
        if (msg.get("reason") == "compiler-artifact" and msg.get("executable")
                and msg["target"]["name"] == "vtskit"):
            BIN = msg["executable"]
    if not BIN:
        raise RuntimeError("cargo built no vtskit executable")


class Case:
    def __init__(self, argv, files=None, status_only=False, python=None):
        self.argv = argv
        self.files = dict(files or {})
        self.status_only = status_only
        self.python = python            # the Python command, when not the driver


def snapshot(d):
    return {str(p.relative_to(d)): p.read_bytes() for p in sorted(d.rglob("*")) if p.is_file()}


def run(cmd, case, d):
    d.mkdir()
    for name, data in case.files.items():
        p = d / name
        p.parent.mkdir(parents=True, exist_ok=True)
        p.write_bytes(data)
    env = {k: v for k, v in os.environ.items() if k not in ("COLUMNS", "LINES")}
    env.update(PYTHONPATH=str(ROOT), PYTHONIOENCODING="utf-8", PYTHONDONTWRITEBYTECODE="1")
    t = time.perf_counter()
    r = subprocess.run(cmd + case.argv, cwd=d, env=env, capture_output=True, stdin=subprocess.DEVNULL)
    return r, snapshot(d), time.perf_counter() - t


def spec(**kw):
    return {"spec.json": json.dumps(kw).encode()}


def job(command, out="out", **kw):
    """A case of a command that takes a JSON description and an output."""
    return Case([command, "spec.json", out], spec(**kw))


def ts(*titles, **kw):
    """A titleset case: its description in spec.json, written into out/."""
    return Case(["titleset", "spec.json", "out"], spec(titles=list(titles), **kw))


class Parity(unittest.TestCase):
    times = {"python": 0.0, "rust": 0.0}
    count = 0

    def compare(self, name, case):
        with tempfile.TemporaryDirectory(prefix="vtskit-parity-") as tmp:
            py, py_files, py_t = run(case.python or PY, case, Path(tmp) / "py")
            rs, rs_files, rs_t = run([BIN], case, Path(tmp) / "rs")
        Parity.times["python"] += py_t
        Parity.times["rust"] += rs_t
        Parity.count += 1
        self.assertEqual(rs.returncode, py.returncode, f"{name}: exit status\n{py.stderr!r}\n{rs.stderr!r}")
        if case.status_only:
            return
        self.assertEqual(rs.stdout, py.stdout, f"{name}: standard output")
        if py.stderr.startswith(b"Traceback (most recent call last):"):
            self.assertTrue(rs.stderr.startswith(b"Traceback (most recent call last):"), f"{name}: {rs.stderr!r}")
            self.assertEqual(rs.stderr.splitlines()[-1], py.stderr.splitlines()[-1], f"{name}: the exception")
        else:
            self.assertEqual(rs.stderr, py.stderr, f"{name}: standard error")
        self.assertEqual(sorted(rs_files), sorted(py_files), f"{name}: the files")
        for f in py_files:
            self.assertTrue(rs_files[f] == py_files[f], f"{name}: {f} differs")

    def run_cases(self, cases):
        n = 0
        for name, case in cases:
            with self.subTest(name):
                self.compare(name, case)
            n += 1
        return n

    @classmethod
    def tearDownClass(cls):
        print(f"\n(parity runs so far: {cls.count}; python {cls.times['python']:.1f} s, "
              f"rust {cls.times['rust']:.1f} s)", file=sys.stderr)


# -- the synthetic stream and broken copies of it (no tool needed) ----------------------

def synthetic_fixtures(fx):
    s = synthetic()
    files = {
        "s.mpg": s,
        "s3.mpg": synthetic(gops=3),
        "s1.mpg": synthetic(gops=1),
        "pad.mpg": synthetic(padding=True),
        "empty.mpg": b"",
        "odd.mpg": synthetic(gops=2) + b"x" * 100,
        "padodd.mpg": synthetic(padding=True) + b"x" * 100,
        "nonav.mpg": s[2048:],
    }
    b = bytearray(s)
    b[5 * 2048 + 3] = 0xBB                                   # sector 5 is no pack
    files["notpack.mpg"] = bytes(b)
    b = bytearray(s)
    b[5 * 2048 + 4] = 0x04                                   # an MPEG-1 pack header
    files["mpeg1.mpg"] = bytes(b)
    b = bytearray(s)
    o = 3 * 2048 + 14
    b[o + 4:o + 6] = (2040).to_bytes(2, "big")               # a packet runs past its pack
    files["runpast.mpg"] = bytes(b)
    files["notmpeg1.mpg"] = s.replace(b"\xff\xfd\xc4\x00", b"\x00\xfd\xc4\x00", 1)
    files["badbitrate.mpg"] = s.replace(b"\xff\xfd\xc4\x00", b"\xff\xfd\x04\x00", 1)
    files["layer3.mpg"] = s.replace(b"\xff\xfd\xc4\x00", b"\xff\xfb\xc4\x00", 1)
    k = s.find(b"\xa0\x05\x00\x01\x00\x01")
    k = s.find(b"\xa0\x05\x00\x01\x00\x01", k + 1)
    files["lpcmchange.mpg"] = s[:k] + b"\xa0\x05\x00\x01\x00\x81" + s[k + 6:]
    files["lpcmreserved.mpg"] = s.replace(b"\xa0\x05\x00\x01\x00\x01", b"\xa0\x05\x00\x01\x00\xc1")
    files["lpcm96.mpg"] = s.replace(b"\xa0\x05\x00\x01\x00\x01", b"\xa0\x05\x00\x01\x00\x91")
    files["notnav.mpg"] = s.replace(b"\x00\x00\x01\xbf\x03\xfa\x01", b"\x00\x00\x01\xbf\x03\xfa\x02", 1)
    files["spunopts.mpg"] = s.replace(b"\x00\x00\x01\xbd\x05\xe4\x81\x80\x05", b"\x00\x00\x01\xbd\x05\xe4\x81\x00\x05", 1)
    files["slow.mpg"] = with_clocks(s, lambda i: 3 * i)
    files["backwards.mpg"] = with_clocks(s, lambda i: 10 ** 6 - i)
    for name, data in files.items():
        (fx / name).write_bytes(data)
    return sorted(files)


def with_clocks(s, scr):
    """The stream with pack i's clock scr(i)."""
    b = bytearray(s)
    for i in range(len(b) // 2048):
        c = scr(i)
        o = i * 2048
        b[o + 4] = 0x44 | ((c >> 30) & 7) << 3 | (c >> 28) & 3
        b[o + 5] = (c >> 20) & 0xFF
        b[o + 6] = 0x04 | ((c >> 15) & 0x1F) << 3 | (c >> 13) & 3
        b[o + 7] = (c >> 5) & 0xFF
        b[o + 8] = 0x04 | (c & 0x1F) << 3 | (b[o + 8] & 3)
    return bytes(b)


def synthetic_cases(fx, names):
    p = lambda name: str(fx / name)                          # noqa: E731
    for name in names:
        yield f"scan {name}", Case(["scan", p(name)])
    yield "scan --packs", Case(["scan", "--packs", p("s.mpg")])
    yield "scan --packs, padding", Case(["scan", p("pad.mpg"), "--packs"])
    yield "scan, missing", Case(["scan", p("nothing.mpg")])
    yield "scan, a folder", Case(["scan", str(fx)])
    for name in names:
        yield f"fill {name}", Case(["fill", p(name), "o.vob"])
    for argv in (["--lbn", "100", "--chapter", "0.4", "--chapter", "1.0"], ["--uops", "5", "--chapter", "0"],
                 ["--chapter", "99"], ["--chapter=-1"], ["--chapter", "-0.5"], ["--lbn=7", "--uops=33554431"],
                 ["--chapter", "0.2", "--chapter", "0.2", "--chapter", "0.75"], ["--lbn", "4294967290"]):
        yield f"fill s.mpg {' '.join(argv)}", Case(["fill", p("s.mpg"), "o.vob", *argv])
        yield f"fill pad.mpg {' '.join(argv)}", Case(["fill", p("pad.mpg"), "o.vob", *argv])
    yield "fill, out in a missing folder", Case(["fill", p("s.mpg"), "no/o.vob"])

    one = {"stream": p("s.mpg"), "chapters": [0, 1.0], "audio": [{"lang": "en"}, {"lang": "ja"}, {}]}
    yield "titleset, the identity title", ts(one)
    yield "titleset, padded", ts({**one, "stream": p("pad.mpg")})
    yield "titleset, padded and odd", ts({**one, "stream": p("padodd.mpg")})
    yield "titleset, every field", ts({
        "stream": p("s.mpg"), "chapters": [0.3, 0.9, 1.2], "audio": [{"lang": "EN", "channels": 6}],
        "subpictures": [{"lang": "fr", "content": "forced"}], "palette": [[16, 128, 128], [235, 128, 128], [81, 90, 240]],
        "pre": ["7100000000050000"], "post": ["2004000000000001", "3001000000000000"],
        "cell_commands": {"2": "2004000000000001", "1": "3001000000000000"}, "stills": {"1": 5, "3": None},
        "uops": 3, "next_pgc": 1, "prev_pgc": 1, "up_pgc": 0}, vts=7)
    yield "titleset, 16:9 without pan-scan", ts(one, pan_scan=False)
    yield "titleset, 16:9 without letterbox", ts(one, letterbox=False)
    yield "titleset, 16:9 neither", ts(one, pan_scan=False, letterbox=False, captions=[True, True])
    yield "titleset, captions field 2", ts(one, captions=[False, True])
    yield "titleset, two titles", ts(one, {"stream": p("pad.mpg"), "chapters": [0.3], "audio": [{"lang": "en"}]})
    yield "titleset, three titles, chained", ts(
        {**one, "next_pgc": 2}, {"stream": p("s3.mpg"), "prev_pgc": 1, "next_pgc": 3, "post": []},
        {"stream": p("s1.mpg"), "up_pgc": 1, "chapters": []})
    yield "titleset, parts", ts({"parts": [p("s3.mpg"), p("s.mpg"), p("s1.mpg")], "chapters": [0, 0.2, 0.25, 0.5, 1.3, 9]})
    yield "titleset, chapters as ints and floats", ts({"stream": p("s.mpg"), "chapters": [1, 0.5, 2, 1e400, 0.0]})
    yield "titleset, a still for ever", ts({"stream": p("s.mpg"), "chapters": [0, 1], "stills": {"2": None, "02": 7}})
    angles = {"angles": [p("s.mpg"), p("s.mpg")], "ilvu_vobus": 100}
    yield "titleset, angles in one unit", ts({"parts": [angles]})
    yield "titleset, angles in one unit, with a break", ts({"parts": [{**angles, "seamless": False}]})
    yield "titleset, angles between parts", ts({"parts": [p("s3.mpg"), {**angles, "angles": [p("s.mpg")] * 3},
                                                          p("s1.mpg"), {**angles, "seamless": 0}],
                                                "chapters": [0, 0.3, 1.0, 1.6]})
    yield "titleset, angles at an open GOP", ts({"parts": [{"angles": [p("s.mpg"), p("s.mpg")], "ilvu_vobus": 2}]})
    yield "titleset, angles, one unit a VOBU", ts({"parts": [{"angles": [p("s.mpg"), p("s.mpg")], "ilvu_vobus": 1}]})
    yield "titleset, angles of a second", ts({"parts": [{"angles": [p("s.mpg"), p("s.mpg")]}]})
    yield "titleset, angles that differ", ts({"parts": [{"angles": [p("s.mpg"), p("s3.mpg")]}]})
    yield "titleset, angles of one VOBU", ts({"parts": [{"angles": [p("s1.mpg"), p("s1.mpg")]}]})
    yield "titleset, one angle", ts({"parts": [{"angles": [p("s.mpg")]}]})
    yield "titleset, ten angles", ts({"parts": [{"angles": [p("s.mpg")] * 10}]})
    yield "titleset, a unit of no VOBU", ts({"parts": [{"angles": [p("s.mpg")] * 2, "ilvu_vobus": 0}]})
    for name in names:
        yield f"titleset of {name}", ts({"stream": p(name)})
    yield "titleset, missing stream", ts({"stream": p("nothing.mpg")})
    yield "titleset, a folder", ts({"stream": str(fx)})
    yield "titleset, an empty path", ts({"stream": ""})
    yield "titleset, no stream", ts({})
    yield "titleset, stream and parts", ts({"stream": p("s.mpg"), "parts": [p("s.mpg")]})
    yield "titleset, empty stream and parts", ts({"stream": "", "parts": [p("s.mpg")]})
    yield "titleset, no titles", ts()
    yield "titleset, 100 titles", ts(*[one] * 100)
    for vts in (0, 100, 99):
        yield f"titleset, vts {vts}", ts({"stream": p("s1.mpg")}, vts=vts)
    for name, t in (("a chapter before the start", {"chapters": [-1]}),
                    ("a chapter before the start, float", {"chapters": [0, -0.25]}),
                    ("a language of three letters", {"audio": [{"lang": "eng"}]}),
                    ("a language with a digit", {"audio": [{"lang": "e1"}]}),
                    ("an empty language", {"audio": [{"lang": ""}]}),
                    ("a quoted language", {"subpictures": [{"lang": "it's"}]}),
                    ("a non-ASCII language", {"audio": [{"lang": "\u00e9n"}]}),
                    ("content unknown", {"subpictures": [{"content": "bogus"}]}),
                    ("content every kind", {"subpictures": [{"content": "director", "lang": "ja"}]}),
                    ("no channels", {"audio": [{"channels": 0}]}),
                    ("nine channels", {"audio": [{"channels": 9}]}),
                    ("four sound streams described", {"audio": [{}] * 4}),
                    ("two subpicture streams described", {"subpictures": [{}, {}]}),
                    ("17 colours", {"palette": [[0, 0, 0]] * 17}),
                    ("a colour out of range", {"palette": [[0, 256, 0]]}),
                    ("uops out of range", {"uops": 1 << 25}),
                    ("uops negative", {"uops": -1}),
                    ("a still for a chapter not there", {"stills": {"3": 5}}),
                    ("a still of 255 s", {"stills": {"1": 255}}),
                    ("a still of 0 s", {"stills": {"1": 0}}),
                    ("a still of 2.5 s", {"stills": {"1": 2.5}}),
                    ("a still of 300.5 s", {"stills": {"1": 300.5}}),
                    ("a cell command for a chapter not there", {"cell_commands": {"9": "3001000000000000"}}),
                    ("a command of 7 bytes", {"pre": ["30010000000000"]}),
                    ("a command with spaces", {"post": ["30 01 00 00 00 00 00 00"]}),
                    ("JumpTT", {"post": ["3002000000010000"]}),
                    ("JumpSS", {"cell_commands": {"1": "3006000000010000"}}),
                    ("next_pgc out of range", {"next_pgc": 2}),
                    ("up_pgc negative", {"up_pgc": -1})):
        yield f"titleset, {name}", ts({"stream": p("s.mpg"), **t})
    yield "titleset, titles that differ in their streams", ts({"stream": p("s.mpg")}, {"stream": p("lpcm96.mpg")})
    yield "titleset, two titles, the second with fewer sound streams", ts(
        {"stream": p("s.mpg"), "audio": [{"lang": "en"}]}, {"stream": p("s.mpg"), "audio": [{"lang": "de"}]})
    yield "titleset, into a file", Case(["titleset", "spec.json", "spec.json"], spec(titles=[{"stream": p("s1.mpg")}]))
    yield "titleset, missing spec", Case(["titleset", "nothing.json", "out"])

    yield from spu_cases()
    yield from subtitle_cases(p, "s.mpg", "slow.mpg", ("nonav.mpg", "notpack.mpg", "spunopts.mpg", "backwards.mpg",
                                                       "empty.mpg", "odd.mpg"))
    yield from menu_cases(p, "s.mpg", "s3.mpg", True)

    # the command line
    yield "contract", Case(["contract"], python=[sys.executable, "-m", "vtskit"])
    yield "contract --json", Case(["contract", "--json"], python=[sys.executable, "-m", "vtskit"])
    yield "version", Case(["--version"], python=[sys.executable, "-m", "vtskit"])
    for argv in ([], ["bogus"], ["contract", "x"], ["-h"], ["--help"]):
        yield f"vtskit {argv}", Case(argv, python=[sys.executable, "-m", "vtskit"], status_only=True)
    for argv in (["scan"], ["scan", "a", "b"], ["scan", "--bogus", "a"], ["fill", "a"], ["fill", "a", "b", "--lbn", "x"],
                 ["fill", "a", "b", "--chapter"], ["titleset", "a"], ["titleset", "a", "b", "c"], ["scan", "-h"],
                 ["fill", "--help"], ["titleset", "-h"], ["subtitles", "a"], ["spu", "a", "b", "c"], ["spu", "-h"]):
        yield f"argv {' '.join(argv)}", Case(argv, status_only=True)


# -- subpicture units, subtitles, menus and a title's buttons -------------------------------

def rects_overlay(w, h, rects, code=1):
    return {"width": w, "height": h, "rects": [list(r) for r in rects], "code": code}


def pixels_overlay(w, h, f):
    return {"width": w, "height": h, "pixels": bytes(f(x, y) for y in range(h) for x in range(w)).hex()}


def spu_cases():
    pic = pixels_overlay(64, 16, lambda x, y: (x // 3 + y) % 4)
    big = pixels_overlay(720, 160, lambda x, y: (x * 7 + y * 13 + x * y) % 4)
    for name, kw in (
            ("a picture at a place, shown 2 s", {"picture": pic, "at": [100, 380], "stop": 180000,
                                                 "colours": [0, 1, 2, 3], "contrasts": [0, 15, 15, 15]}),
            ("a picture, not forced, stop as a float", {"picture": pic, "at": [0, 0], "stop": 1234.5,
                                                        "forced": False}),
            ("a picture, stop rounding to even", {"picture": pic, "at": [0, 0], "stop": 1536}),
            ("an overlay in its bounds", {"picture": rects_overlay(720, 480, [(100, 101, 300, 141), (100, 200, 300, 241)])}),
            ("an overlay of one pixel", {"picture": rects_overlay(720, 480, [(719, 479, 720, 480)])}),
            ("an overlay of runs of every length",
             {"picture": pixels_overlay(720, 9, lambda x, y: 0 if x < y * 37 % 300 else (1 + (x // (y + 3)) % 3))}),
            ("a full line to the end", {"picture": rects_overlay(400, 4, [(0, 0, 400, 4)], 3), "at": [0, 0]}),
            ("code 2 rectangles", {"picture": rects_overlay(64, 64, [(3, 3, 9, 60), (30, 1, 64, 2)], 2), "at": [10, 20]}),
            ("rectangles past the edge", {"picture": rects_overlay(64, 8, [(60, 0, 70, 4)])}),
            ("rectangles backwards and negative", {"picture": rects_overlay(64, 8, [(10, 0, 5, 4), (-4, 2, -1, 3)])}),
            ("a code of 4", {"picture": rects_overlay(64, 8, [(1, 1, 5, 4)], 4)}),
            ("a code of 300", {"picture": rects_overlay(64, 8, [(1, 1, 5, 4)], 300)}),
            ("pixels over 3", {"picture": {"width": 2, "height": 1, "pixels": "0104"}}),
            ("too few pixels", {"picture": {"width": 2, "height": 2, "pixels": "0101"}}),
            ("blank", {"picture": rects_overlay(64, 8, [])}),
            ("off the screen", {"picture": pic, "at": [980, 0]}),
            ("off the screen, negative", {"picture": pic, "at": [0, -1]}),
            ("off the screen at the bottom", {"picture": pic, "at": [0, 1009]}),
            ("at the bottom edge", {"picture": pic, "at": [960, 1008], "stop": 90000}),
            ("colours out of range", {"picture": pic, "colours": [0, 1, 2, 16]}),
            ("three contrasts", {"picture": pic, "contrasts": [0, 1, 2]}),
            ("a stop of 0", {"picture": pic, "at": [0, 0], "stop": 0}),
            ("a stop of 511 ticks", {"picture": pic, "at": [0, 0], "stop": 511}),
            ("a stop of 512 ticks", {"picture": pic, "at": [0, 0], "stop": 512}),
            ("the longest stop", {"picture": pic, "at": [0, 0], "stop": 0xFFFF * 1024}),
            ("a stop too long", {"picture": pic, "at": [0, 0], "stop": 0xFFFF * 1024 + 512}),
            ("a unit too large", {"picture": big}),
            ("a unit too large with a place", {"picture": big, "at": [0, 0], "stop": 90000}),
            ("a wide picture", {"picture": rects_overlay(5000, 2, [(4500, 0, 4600, 1)])})):
        yield f"spu, {name}", job("spu", "u.bin", decode=True, **kw)
    for name, kw in (("a unit of 1000 bytes", {"raw": 1000}),
                     ("a picture in packs", {"picture": pixels_overlay(720, 60, lambda x, y: (x * y) % 4), "at": [0, 0]}),
                     ("packs of another stream", {"raw": 5000, "packs": {"sub": 0x3F, "pts": 1 << 32, "scr": 1 << 33,
                                                                          "like": "000001ba64000400040123456ffa"}})):
        yield f"spu packs, {name}", job("spu", "u.bin", **{"packs": {}, **kw})
    # every gap at the end of the first and of a later pack: 1 to 8 bytes, none, a full pack
    for size in (1, 2, 2010, 2011, 2012, 2013, 2014, 2015, 2016, 2017, 2018, 2019, 2020, 4036, 4037, 4038,
                 4039, 4040, 4041, 4042, 4043, 4044, 6066, 6067, 6068, 6069, 53220):
        yield f"spu packs of {size} bytes", job("spu", "u.bin", raw=size, packs={"pts": 1000 + size, "scr": size})
    yield "spu, no unit", job("spu", "u.bin", raw=0, packs={})


def subtitle_cases(p, stream, slow, other):
    """Subtitles into `stream` (one with subpicture stream 1 already, if
    synthetic), `slow` (its clocks one pack apart) and `other` broken ones."""
    pic = pixels_overlay(64, 16, lambda x, y: (x + 2 * y) % 4)
    wide = pixels_overlay(700, 100, lambda x, y: (x * 3 + y * 5 + x * y) % 4)

    def cue(start, end, **kw):
        return {"start": start, "end": end, "picture": pic, "x": 100, "y": 380, **kw}

    def subs(name, streams, src=stream, **kw):
        return f"subtitles, {name}", job("subtitles", "o.mpg", stream=p(src), streams=streams, **kw)

    yield subs("one cue", {"0": [cue(0.5, 1.0)]})
    yield subs("one cue, in memory", {"0": [cue(0.5, 1.0)]}, memory=True)
    yield subs("cues out of order, two streams", {"2": [cue(0.9, 1.2, forced=True), cue(0, 0.3), cue(0.3, 0.8)],
                                                  "0": [cue(0.25, 0.5, x=5, y=7, colours=[3, 2, 1, 0],
                                                            contrasts=[15, 15, 0, 7])]})
    yield subs("cues at the same moment", {"4": [cue(0.2, 0.4)], "3": [cue(0.2, 0.4)], "5": [cue(0.2, 0.3)]})
    yield subs("a large cue", {"0": [{"start": 0.1, "end": 0.6, "picture": wide, "x": 10, "y": 300}]})
    yield subs("int times", {"0": [cue(0, 1)]})
    yield subs("a lead of 0", {"0": [cue(0.5, 1.0)]}, lead=0)
    yield subs("a lead of 2 s", {"0": [cue(0.5, 1.0)]}, lead=2)
    yield subs("a lead of 0.01", {"0": [cue(0.5, 1.0)]}, lead=0.01)
    yield subs("a negative lead", {"0": [cue(0.5, 1.0)]}, lead=-0.5)
    yield subs("keys 0 and 00", {"0": [cue(0.1, 0.2)], "00": [cue(0.3, 0.4)]})
    yield subs("a cue past the end", {"0": [cue(100, 101)]})
    yield subs("cues that overlap", {"0": [cue(0.5, 1.0), cue(0.9, 1.5)]})
    yield subs("cues that touch", {"0": [cue(0.5, 1.0), cue(1.0, 1.5)]})
    yield subs("a cue ending at its start", {"0": [cue(0.5, 0.5)]})
    yield subs("a cue before the start", {"0": [cue(-0.5, 0.5)]})
    yield subs("stream 32", {"32": [cue(0.5, 1.0)]})
    yield subs("stream -1", {"-1": [cue(0.5, 1.0)]})
    yield subs("no streams", {})
    yield subs("an empty stream", {"7": []})
    yield subs("a cue off the screen", {"0": [cue(0.5, 1.0, x=1000)]})
    yield subs("a cue shown too long", {"0": [cue(0.5, 1000.0)]})
    yield subs("bad colours", {"0": [cue(0.5, 1.0, colours=[0, 1, 2])]})
    yield subs("a title's buttons as a cue", {"6": [{"buttons": {
        "start": 0.2, "end": 0.9, "highlight": [1, 15], "select": [2, 15], "normal": [3, 8],
        "buttons": [{"rect": [100, 100, 300, 140], "command": "3003000000010000"},
                    {"rect": [100, 200, 300, 240], "command": "3001000000000000"}]}, "width": 720, "height": 480}]})
    yield subs("a title's buttons without an end", {"6": [{"buttons": {
        "start": 0.5, "end": None, "highlight": [1, 15], "select": [2, 15],
        "buttons": [{"rect": [10, 10, 30, 14], "command": "3001000000000000"}]}, "width": 720, "height": 480,
        "length": 1.25}]})
    yield subs("a title's buttons without an end or length", {"6": [{"buttons": {
        "start": 0.5, "highlight": [1, 15], "select": [2, 15],
        "buttons": [{"rect": [10, 10, 30, 14], "command": "3001000000000000"}]}, "width": 720, "height": 480}]})
    yield subs("a title's buttons, an overlay of another size", {"6": [{"buttons": {
        "start": 0.5, "end": 1, "highlight": [1, 15], "select": [2, 15], "overlay": rects_overlay(20, 20, [(1, 1, 5, 5)]),
        "buttons": [{"rect": [10, 10, 30, 14], "command": "3001000000000000"}]}, "width": 720, "height": 480}]})
    yield subs("a title's buttons, a blank overlay", {"6": [{"buttons": {
        "start": 0.5, "end": 1, "highlight": [1, 15], "select": [2, 15], "overlay": rects_overlay(720, 480, []),
        "buttons": [{"rect": [10, 10, 30, 14], "command": "3001000000000000"}]}, "width": 720, "height": 480}]})
    yield subs("a title's buttons, an overlay given", {"6": [{"buttons": {
        "start": 0, "end": 2, "highlight": [1, 15], "select": [2, 15],
        "overlay": rects_overlay(720, 480, [(5, 5, 50, 9), (600, 400, 610, 470)], 2),
        "buttons": [{"rect": [10, 10, 30, 14], "command": "3001000000000000"}]}, "width": 720, "height": 480}]})
    yield subs("clocks too close", {"0": [{"start": 0.5, "end": 1.0, "picture": wide}]}, src=slow)
    yield subs("clocks close enough", {"0": [cue(0.5, 1.0)]}, src=slow)
    for name in other:
        yield subs(f"into {name}", {"0": [cue(0.5, 1.0)]}, src=name)
    yield "subtitles, a missing stream", job("subtitles", "o.mpg", stream=p("nothing.mpg"), streams={})
    yield "subtitles, out into a missing folder", job("subtitles", "no/o.mpg", stream=p(stream), streams={})


B = "3003000000010000"          # JumpVTS_TT 1
RECTS = [(100, 100, 300, 140), (100, 200, 300, 240), (400, 100, 600, 140)]


def buttons(n=2, rects=RECTS, **kw):
    out = []
    for k in range(n):
        r = rects[k % len(rects)]
        out.append({"rect": list(r), "command": B, "up": (k + n - 1) % n + 1, "down": (k + 1) % n + 1, **kw})
    return out


def menu_cases(p, title, menu, wide):
    """Titlesets with menus and title buttons: `title` a title's stream,
    `menu` a menu's, `wide` whether the menu stream is 16:9."""
    def mts(name, menus, titles=None, **kw):
        return f"titleset menus, {name}", ts(*(titles or [{"stream": p(title)}]), menus=menus, **kw)

    m = {"stream": p(menu), "buttons": buttons(), "entry": "root"}
    yield mts("a root menu", [m])
    yield mts("a root menu, Japanese", [m], language="ja")
    yield mts("a root menu, no language", [m], language=None)
    yield mts("a root menu, a bad language", [m], language="jpn")
    yield mts("without pan-scan", [m], pan_scan=False)
    yield mts("without letterbox", [m], letterbox=False)
    yield mts("neither", [m], pan_scan=False, letterbox=False)
    yield mts("one button group (0.4.2)", [{**m, "letterbox_buttons": False}])
    yield mts("letterbox_buttons 1", [{**m, "letterbox_buttons": 1}])
    yield mts("13 buttons", [{**m, "buttons": buttons(13)}])
    yield mts("12 buttons", [{**m, "buttons": buttons(12), "first_button": 12, "button_offset": 255}])
    yield mts("18 buttons, no letterbox", [{**m, "buttons": buttons(18)}], letterbox=False)
    yield mts("36 buttons, one group", [{**m, "buttons": buttons(36), "letterbox_buttons": False}])
    yield mts("37 buttons", [{**m, "buttons": buttons(37), "letterbox_buttons": False}])
    yield mts("a normal colour", [{**m, "normal": [16, 128, 128, 9], "highlight": [200, 100, 50, 7],
                                   "select": [1, 2, 3]}])
    yield mts("an overlay", [{**m, "overlay": pixels_overlay(720, 480, lambda x, y: 1 if (x // 40 + y // 30) % 3 == 0 else 0)}])
    yield mts("an overlay of another size", [{**m, "overlay": rects_overlay(10, 10, [(1, 1, 2, 2)])}])
    yield mts("auto buttons and odd rectangles", [{**m, "buttons": [
        {"rect": [0, 0, 720, 480], "command": B, "auto": True},
        {"rect": [3, 471, 17, 480], "command": "2004000000000001", "left": 1, "right": 1},
        {"rect": [711, 1, 720, 2], "command": B}]}])
    yield mts("cells and commands", [{**m, "cells": [0, 0.5, 1.0], "pre": ["7100000400000000"],
                                      "post": ["2007000000000002"], "uops": 3, "first_button": 2}])
    for still in (1, 30, 254, 255, "infinite", 0, 256, 2.5, True, "forever", None):
        yield mts(f"still {still!r}", [{**m, "still": still}])
    for up in (0, 1, 2, -1, 3, 1.0, True):
        yield mts(f"up {up!r}", [{**m, "up": up}, {"stream": None, "pre": ["3001000000000000"]}])
    yield mts("a second menu, chapter menu", [m, {**m, "entry": "ptt", "buttons": buttons(3)}])
    yield mts("every entry", [{**m, "entry": e} for e in ("root", "subpicture", "audio", "angle", "ptt")])
    yield mts("no root: the first displaced", [{**m, "entry": "audio"}, {**m, "entry": None}])
    yield mts("no root: ptt displaced", [{**m, "entry": "ptt"}])
    yield mts("no entries", [{**m, "entry": None}, {**m, "entry": None}])
    yield mts("the title entry in a titleset", [{**m, "entry": "title"}])
    yield mts("two roots", [m, m])
    yield mts("an unknown entry", [{**m, "entry": "chapter"}])
    yield mts("commands alone", [{"stream": None, "pre": ["3003000000010000"], "entry": "root"}])
    yield mts("commands alone, a still", [{"stream": None, "pre": ["3003000000010000"], "still": 5}])
    yield mts("commands alone with buttons", [{"stream": None, "buttons": buttons(1)}])
    yield mts("commands alone and a menu", [{"stream": None, "pre": [B]}, {**m, "entry": "audio"}])
    yield mts("a menu without buttons", [{"stream": p(menu), "cells": [0, 0.4]}])
    yield mts("a JumpTT in a menu", [{**m, "post": ["3002000000010000"]}])
    yield mts("a command of 7 bytes", [{**m, "pre": ["30020000000100"]}])
    yield mts("a uops out of range", [{**m, "uops": 1 << 25}])
    yield mts("a button outside", [{**m, "buttons": [{"rect": [600, 100, 800, 140], "command": B}]}])
    yield mts("a button of 7 bytes", [{**m, "buttons": [{"rect": [600, 100, 700, 140], "command": B[:-2]}]}])
    yield mts("a button pointing nowhere", [{**m, "buttons": buttons(2, up=3)}])
    yield mts("first button 3", [{**m, "first_button": 3}])
    yield mts("a button offset of 256", [{**m, "button_offset": 256}])
    yield mts("a highlight of two numbers", [{**m, "highlight": [1, 2]}])
    yield mts("a highlight with a float", [{**m, "highlight": [1, 2, 3.0]}])
    yield mts("a selection contrast of 16", [{**m, "select": [1, 2, 3, 16]}])
    yield mts("a normal colour of five", [{**m, "normal": [1, 2, 3, 4, 5]}])
    yield mts("a colour over 255", [{**m, "highlight": [256, 2, 3]}])
    yield mts("a missing menu stream", [{**m, "stream": p("nothing.mpg")}])
    yield mts("a missing menu stream without buttons", [{"stream": p("nothing.mpg")}])
    yield mts("a menu of the other picture", [m], titles=[{"stream": p(title), "chapters": [0, 0.5]}] * 2)
    # a title's buttons
    tb = {"start": 0.2, "end": 0.8, "highlight": [1, 15], "select": [2, 15], "buttons": buttons(2)}

    def tts(name, *bs, **kw):
        return f"titleset, title buttons, {name}", ts({"stream": p(title), "buttons": list(bs), **kw})

    yield tts("one stretch", tb)
    yield tts("to the end", {**tb, "end": None})
    yield tts("two stretches", {**tb, "end": 0.5}, {**tb, "start": 0.5, "end": 1.1, "normal": [3, 9],
                                                     "first_button": 2, "button_offset": 4})
    yield tts("stretches out of order", {**tb, "start": 0.9, "end": None}, {**tb, "start": 0.1, "end": 0.6})
    yield tts("stretches that overlap", tb, {**tb, "start": 0.5, "end": 1.0})
    yield tts("a stretch after another without an end", {**tb, "end": None}, {**tb, "start": 0.9})
    yield tts("a stretch after the end", {**tb, "start": 500, "end": 501})
    yield tts("a stretch inside a VOBU", {**tb, "start": 0.2, "end": 0.25}, {**tb, "start": 0.25, "end": 0.9})
    yield tts("a stretch at 0", {**tb, "start": 0, "end": 0.3})
    yield tts("a negative start", {**tb, "start": -1})
    yield tts("an end before the start", {**tb, "end": 0.1})
    yield tts("no buttons", {**tb, "buttons": []})
    yield tts("a highlight entry of 16", {**tb, "highlight": [16, 15]})
    yield tts("a selection of three", {**tb, "select": [1, 2, 3]})
    yield tts("a normal of one", {**tb, "normal": [1]})
    yield tts("a button outside", {**tb, "buttons": [{"rect": [0, 0, 721, 10], "command": B}]})
    yield tts("with chapters and pre commands", tb, chapters=[0, 0.5], pre=["7100000400000000"])
    yield f"titleset, title buttons over parts", ts({"parts": [p(title), p(title)], "buttons": [
        {**tb, "start": 0.3, "end": None}]})
    yield f"titleset, title buttons over angles", ts({"parts": [{"angles": [p(title), p(title)]}], "buttons": [
        {**tb, "start": 0.3, "end": 1.0}]})
    yield f"titleset, title buttons and menus", ts(
        {"stream": p(title), "buttons": [tb]}, {"stream": p(title)},
        menus=[m, {**m, "entry": None, "still": "infinite", "up": 1}])


@unittest.skipUnless(CARGO, "needs cargo (the Rust toolchain)")
class TestSynthetic(Parity):
    def test_cases(self):
        with tempfile.TemporaryDirectory(prefix="vtskit-parity-fx-") as tmp:
            fx = Path(tmp)
            names = synthetic_fixtures(fx)
            n = self.run_cases(synthetic_cases(fx, names))
        self.assertGreater(n, 350)


# -- streams like oncemore's, made with ffmpeg ------------------------------------------------

def ffmpeg(*args):
    subprocess.run(["ffmpeg", "-hide_banner", "-v", "error", "-y", *args], check=True)


def encode(path, std="ntsc", seconds=6, aspect="4:3", audio=("-c:a", "ac3", "-ac", "2"), tones=1, extra=(),
           colour=None, audio_seconds=None):
    size, rate = ("720x480", "30000/1001") if std == "ntsc" else ("720x576", "25")
    inputs, maps = [], ["-map", "0:v"]
    for k in range(tones):
        inputs += ["-f", "lavfi", "-i", f"sine=f={440 + 220 * k}:d={audio_seconds or seconds}"]
        maps += ["-map", f"{k + 1}:a"]
    vf = ["-vf", f"drawbox=c={colour}:t=40"] if colour else []
    ffmpeg("-f", "lavfi", "-i", f"testsrc2=s={size}:r={rate}:d={seconds}", *inputs, *maps, *vf,
           "-target", f"{std}-dvd", "-aspect", aspect, "-b:v", "3000k", "-sc_threshold", "1000000000",
           *extra, *audio, str(path))


def ffmpeg_fixtures(fx):
    lpcm24 = ("-c:a", "pcm_dvd", "-sample_fmt", "s32", "-ar", "96000", "-ac", "2")
    lpcm16 = ("-c:a", "pcm_dvd", "-sample_fmt", "s16", "-ar", "48000", "-ac", "2")
    encode(fx / "ntsc.mpg", seconds=8)
    encode(fx / "pal.mpg", std="pal", aspect="16:9", audio=("-c:a", "mp2", "-b:a", "224k", "-ac", "2"))
    encode(fx / "lpcm24.mpg", seconds=4, audio=lpcm24)
    encode(fx / "lpcm16.mpg", seconds=4, audio=lpcm16)
    encode(fx / "two.mpg", tones=2, aspect="16:9")
    encode(fx / "bframes.mpg", seconds=4, extra=("-bf", "2"))
    encode(fx / "short.mpg", seconds=4, extra=("-g", "6"))
    encode(fx / "outlasts.mpg", seconds=3, audio_seconds=8)
    for colour in ("red", "green", "blue"):
        encode(fx / f"angle_{colour}.mpg", seconds=6, colour=colour, extra=("-g", "15"))
        encode(fx / f"open_{colour}.mpg", seconds=4, colour=colour, extra=("-g", "15", "-bf", "2"))
        encode(fx / f"closed_{colour}.mpg", seconds=4, colour=colour, extra=("-g", "15", "-bf", "2", "-flags", "+cgop"))
    encode(fx / "angle_short.mpg", seconds=4, colour="white", extra=("-g", "15"))
    # subtitles muxed by vtskit (two streams, one of them forced)
    pic = spu.Overlay(64, 16, bytes([1, 2, 3, 0]) * 256)
    cues = {0: [subtitles.Cue(0.5, 2.0, pic, 100, 380), subtitles.Cue(3.0, 5.5, pic, 120, 300)],
            2: [subtitles.Cue(1.0, 4.0, pic, 200, 60, forced=True)]}
    with Mapped(str(fx / "ntsc.mpg")) as m, open(fx / "subs.mpg", "wb") as f:
        subtitles.mux(m, cues, out=f)
    # menu backgrounds: a still second, 4:3 and 16:9
    encode(fx / "menu43.mpg", seconds=1)
    encode(fx / "menu169.mpg", seconds=1, aspect="16:9")


def ffmpeg_cases(fx):
    p = lambda name: str(fx / name)                          # noqa: E731
    plain = ("ntsc.mpg", "pal.mpg", "lpcm24.mpg", "lpcm16.mpg", "two.mpg", "bframes.mpg", "short.mpg",
             "outlasts.mpg", "subs.mpg", "open_red.mpg", "closed_red.mpg")
    for name in plain:
        yield f"scan {name}", Case(["scan", p(name)])
        yield f"fill {name}", Case(["fill", p(name), "o.vob", "--lbn", "33", "--chapter", "1.5", "--chapter", "3"])
        yield f"titleset {name}", ts({"stream": p(name), "chapters": [0, 1, 2.5, 3.3]})
    yield "scan --packs subs.mpg", Case(["scan", "--packs", p("subs.mpg")])
    yield "titleset, two sound tracks", ts({"stream": p("two.mpg"), "audio": [{"lang": "en"}, {"lang": "ja", "channels": 1}]},
                                           pan_scan=False)
    yield "titleset, subtitles", ts({"stream": p("subs.mpg"), "chapters": [0, 2, 4],
                                     "subpictures": [{"lang": "en"}, {"lang": "en", "content": "forced"}]})
    yield "titleset, LPCM and AC-3 titles", ts({"stream": p("lpcm16.mpg")}, {"stream": p("ntsc.mpg")})
    yield "titleset, NTSC and PAL", ts({"stream": p("ntsc.mpg")}, {"stream": p("pal.mpg")})
    yield "titleset, parts", ts({"parts": [p("ntsc.mpg"), p("short.mpg"), p("outlasts.mpg")],
                                 "chapters": [0, 5, 8.2, 10, 13]})
    yield "titleset, parts of other frame rates", ts({"parts": [p("ntsc.mpg"), p("pal.mpg")]})
    angles = [p("angle_red.mpg"), p("angle_green.mpg"), p("angle_blue.mpg")]
    yield "titleset, seamless angles", ts({"parts": [{"angles": angles}]})
    yield "titleset, angles with a break", ts({"parts": [{"angles": angles[:2], "seamless": False}]})
    yield "titleset, angles of two VOBUs a unit", ts({"parts": [{"angles": angles, "ilvu_vobus": 2}],
                                                      "chapters": [0, 2, 4]})
    yield "titleset, angles between parts", ts(
        {"parts": [p("short.mpg"), {"angles": angles}, p("ntsc.mpg"), {"angles": angles[1:], "seamless": False}],
         "chapters": [0, 3, 5, 9.5, 12, 15, 20]},
        {"parts": [{"angles": angles[:2], "ilvu_vobus": 3}], "chapters": [1, 2]})
    yield "titleset, angles of open GOPs", ts({"parts": [{"angles": [p("open_red.mpg"), p("open_green.mpg")]}]})
    yield "titleset, angles of closed GOPs", ts({"parts": [{"angles": [p("closed_red.mpg"), p("closed_blue.mpg")]}]})
    yield "titleset, angles that differ in length", ts({"parts": [{"angles": [angles[0], p("angle_short.mpg")]}]})
    yield "titleset, angles of B-pictures and not", ts({"parts": [{"angles": [p("open_red.mpg"), p("angle_short.mpg")]}]})
    # subtitles into real streams, menus and a title's buttons over them
    for name, case in subtitle_cases(p, "ntsc.mpg", "subs.mpg", ("pal.mpg", "two.mpg", "bframes.mpg")):
        yield f"{name} (ffmpeg)", case
    for name, case in menu_cases(p, "ntsc.mpg", "menu43.mpg", False):
        yield f"{name} (ffmpeg)", case
    m = {"stream": p("menu169.mpg"), "buttons": buttons(3), "entry": "root"}
    for name, kw in (("", {}), (", no letterbox", {"letterbox": False}), (", no pan-scan", {"pan_scan": False}),
                     (", one group", {"menus": [{**m, "letterbox_buttons": False}]})):
        yield f"titleset menus, 16:9{name} (ffmpeg)", ts({"stream": p("two.mpg")}, **{"menus": [m], **kw})
    yield "titleset menus, 16:9 menu over 4:3 titles (ffmpeg)", ts({"stream": p("ntsc.mpg")}, menus=[m])
    yield "titleset menus, PAL menu over NTSC titles (ffmpeg)", ts({"stream": p("ntsc.mpg")},
                                                                   menus=[{**m, "stream": p("pal.mpg")}])


@unittest.skipUnless(CARGO and FFMPEG, "needs cargo and ffmpeg")
class TestFfmpeg(Parity):
    def test_cases(self):
        with tempfile.TemporaryDirectory(prefix="vtskit-parity-ff-") as tmp:
            fx = Path(tmp)
            ffmpeg_fixtures(fx)
            n = self.run_cases(ffmpeg_cases(fx))
        self.assertGreater(n, 150)


if __name__ == "__main__":
    unittest.main()
