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
(vtskit.nav) and writing a titleset without menus or title buttons
(vtskit.titleset: titles of several parts, chapters, angle blocks seamless
or not, commands, stills, palettes, the streams' attributes and every
refusal on the way).

The inputs: a synthetic stream made byte by byte (tests/test_ps_identity:
video packets cut inside start codes, AC-3, LPCM, MPEG sound, a
subpicture unit over two packs, packs of padding alone), broken copies of
it, and, where ffmpeg is installed, streams like oncemore's (NTSC and PAL,
4:3 and 16:9, AC-3, MPEG and LPCM sound of 24 bits at 96 kHz, two sound
tracks, B-pictures, short GOPs, sound that outlasts the picture, subtitles
muxed by vtskit, angles with open and closed GOPs).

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
    for name, data in files.items():
        (fx / name).write_bytes(data)
    return sorted(files)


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

    # the command line
    yield "contract", Case(["contract"], python=[sys.executable, "-m", "vtskit"])
    yield "contract --json", Case(["contract", "--json"], python=[sys.executable, "-m", "vtskit"])
    yield "version", Case(["--version"], python=[sys.executable, "-m", "vtskit"])
    for argv in ([], ["bogus"], ["contract", "x"], ["-h"], ["--help"]):
        yield f"vtskit {argv}", Case(argv, python=[sys.executable, "-m", "vtskit"], status_only=True)
    for argv in (["scan"], ["scan", "a", "b"], ["scan", "--bogus", "a"], ["fill", "a"], ["fill", "a", "b", "--lbn", "x"],
                 ["fill", "a", "b", "--chapter"], ["titleset", "a"], ["titleset", "a", "b", "c"], ["scan", "-h"],
                 ["fill", "--help"], ["titleset", "-h"]):
        yield f"argv {' '.join(argv)}", Case(argv, status_only=True)


@unittest.skipUnless(CARGO, "needs cargo (the Rust toolchain)")
class TestSynthetic(Parity):
    def test_cases(self):
        with tempfile.TemporaryDirectory(prefix="vtskit-parity-fx-") as tmp:
            fx = Path(tmp)
            names = synthetic_fixtures(fx)
            n = self.run_cases(synthetic_cases(fx, names))
        self.assertGreater(n, 150)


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


@unittest.skipUnless(CARGO and FFMPEG, "needs cargo and ffmpeg")
class TestFfmpeg(Parity):
    def test_cases(self):
        with tempfile.TemporaryDirectory(prefix="vtskit-parity-ff-") as tmp:
            fx = Path(tmp)
            ffmpeg_fixtures(fx)
            n = self.run_cases(ffmpeg_cases(fx))
        self.assertGreater(n, 40)


if __name__ == "__main__":
    unittest.main()
