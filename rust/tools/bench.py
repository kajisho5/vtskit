"""Time the Python and the Rust implementations on the same title.

    python rust/tools/bench.py [--minutes 4] [--runs 5] [STREAM]

Without STREAM, a title of the given length is encoded with ffmpeg as
oncemore encodes one (NTSC, 4:3, AC-3, ffmpeg -target ntsc-dvd), and a
one-second menu background beside it. Each stage runs `--runs` times,
Python (tests/parity_cli.py) and Rust (rust/target/release/vtskit) in
turn, and is measured in CPU seconds (user and system time of the child
process):

* `scan`: reading the program stream;
* `fill`: its navigation packs filled, in memory;
* `subtitles`: two subtitle streams, a cue every 4 seconds, muxed in;
* `titleset`: a titleset of the subtitled title, a chapter every 30
  seconds, buttons over its first minute, and a root menu of six buttons:
  the VOBs mapped, filled and written, the menu VOB and the IFO;
* `disc`: the same titleset and a title menu in the video manager, the
  whole VIDEO_TS (vtskit.vmg), then its chapters read back;
* `ifo`: the chapters read back from that VIDEO_TS's IFOs;
* `compile`: the disc's commands in dvdauthor's language (vtskit.lang:
  the menus' buttons, a title's commands, the pads between titlesets);
* `plan`: the bitrate plan of a programme of the title's length.

The outputs (files and standard output) are checked to be the same bytes."""

import argparse
import json
import os
import platform
import resource
import shutil
import statistics
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def machine():
    cpu = platform.processor() or "?"
    try:
        for line in open("/proc/cpuinfo"):
            if line.startswith("model name"):
                cpu = line.split(":", 1)[1].strip()
                break
    except OSError:
        pass
    return f"{platform.system()} {platform.machine()}, {os.cpu_count()} CPUs, {cpu}, Python {platform.python_version()}"


def cpu_seconds(cmd, cwd):
    """The CPU seconds (user + system) the command used, and its output."""
    before = resource.getrusage(resource.RUSAGE_CHILDREN)
    out = subprocess.run(cmd, cwd=cwd, check=True, stdout=subprocess.PIPE,
                         env={**os.environ, "PYTHONPATH": str(ROOT)}).stdout
    after = resource.getrusage(resource.RUSAGE_CHILDREN)
    return (after.ru_utime - before.ru_utime) + (after.ru_stime - before.ru_stime), out


def encode(path, seconds, rate="6000k"):
    subprocess.run(["ffmpeg", "-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i",
                    f"testsrc2=s=720x480:r=30000/1001:d={seconds}", "-f", "lavfi", "-i",
                    f"sine=f=440:d={seconds}", "-target", "ntsc-dvd", "-aspect", "4:3", "-b:v", rate,
                    "-c:a", "ac3", "-ac", "2", str(path)], check=True)


def line_of_text(k):
    """An overlay like a line of subtitle text: letters of three strokes."""
    rects = []
    for n in range(18 + k % 6):
        x = 4 + n * 16
        rects += [[x, 4, x + 3, 44], [x, 4, x + 12, 8], [x + (n * 5) % 9, 22, x + 12, 26]]
    return {"width": 400, "height": 48, "rects": rects, "code": 1 + k % 3}


def specs(stream, menu, seconds, subbed):
    cues = {
        "0": [{"start": t + 0.5, "end": t + 3.0, "picture": line_of_text(t), "x": 160, "y": 400}
              for t in range(0, seconds - 4, 4)],
        "1": [{"start": t + 1.0, "end": t + 3.5, "picture": line_of_text(t + 1), "x": 160, "y": 40,
               "colours": [0, 3, 2, 1], "contrasts": [0, 15, 8, 15]} for t in range(0, seconds - 4, 4)]}
    rects = [[100 + 260 * (k % 2), 120 + 100 * (k // 2), 340 + 260 * (k % 2), 180 + 100 * (k // 2)] for k in range(6)]
    buttons = [{"rect": r, "command": "3003000000010000", "up": (k + 4) % 6 + 1, "down": (k + 2) % 6 + 1,
                "left": (k ^ 1) + 1, "right": (k ^ 1) + 1} for k, r in enumerate(rects)]
    title = {"stream": subbed, "chapters": list(range(0, seconds, 30)), "audio": [{"lang": "en"}],
             "subpictures": [{"lang": "en"}, {"lang": "ja"}],
             "buttons": [{"start": 0, "end": 60, "highlight": [1, 15], "select": [2, 15], "buttons": [{**buttons[0], "up": 2, "down": 2, "left": 0, "right": 0},
                                     {**buttons[2], "up": 1, "down": 1, "left": 0, "right": 0}]}]}
    ts = {"titles": [title], "menus": [{"stream": menu, "buttons": buttons, "entry": "root",
                                        "highlight": [200, 100, 50, 7], "select": [100, 200, 50, 15]}]}
    disc = {"titlesets": [ts], "menus": [{**ts["menus"][0], "entry": "title"}], "language": "en"}
    return {"stream": stream, "streams": cues}, ts, disc


def navigation():
    """A disc's commands in dvdauthor's language: three titlesets' menus and
    titles, the video manager's menu, and the pads between them."""
    titles = [[v, t, 4 * (v - 1) + t] for v in (1, 2, 3) for t in (1, 2, 3, 4)]
    sets = {str(v): {"count": 3, "entries": {"root": 1, "ptt": 2, "audio": 3}} for v in (1, 2, 3)}
    jobs = []
    for v in (1, 2, 3):
        for t in range(1, 5):
            buttons = [f"jump title {t} chapter {c};" for c in range(1, 13)]
            buttons += [f"g{c} = {c}; audio = {c % 8}; subtitle = {64 + c}; jump titleset {v % 3 + 1} title {t} "
                        f"chapter {c};" for c in range(1, 7)]
            jobs.append({"buttons": buttons, "post": "jump menu 1;", "domain": "vtsm", "vts": v})
            jobs.append({"text": "if (g1 == 1 or g2 > 3) { g3 += 1; jump title 1; } else if (g4 != s8) "
                                 "{ button = 2048; call menu entry audio resume 2; } exit;", "domain": "vts", "vts": v})
    jobs.append({"buttons": [f"jump title {n} chapter {n % 5 + 1};" for n in range(1, 13)], "post": "",
                 "domain": "vmgm"})
    jobs += [{"vmgm_pads": True}] + [{"vts_pad": v} for v in (1, 2, 3)]
    return {"disc": {"titles": titles, "vmgm": {"count": 1, "entries": {"title": 1}}, "titlesets": sets},
            "jobs": jobs * 20}


def programme(seconds):
    """Plans of a programme of 98 sessions over the title's length."""
    starts = sorted({k * seconds // 98 for k in range(98)})
    lines = "\n".join(f"{t // 3600}:{t // 60 % 60:02d}:{t % 60:02d} Session {n}" for n, t in enumerate(starts, 1))
    return {"jobs": [{"chapters": lines, "duration": seconds, "disc": d, "audio_tracks": k}
                     for d in ("auto", "dvd5", "dvd9") for k in (1, 2, 3)] * 20}


def same(a, b):
    if a.is_dir():
        assert sorted(os.listdir(a)) == sorted(os.listdir(b))
        for f in os.listdir(a):
            assert (a / f).read_bytes() == (b / f).read_bytes(), f
    else:
        assert a.read_bytes() == b.read_bytes(), a.name


def remove(p):
    if p.is_dir():
        shutil.rmtree(p)
    elif p.exists():
        p.unlink()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("stream", nargs="?")
    ap.add_argument("--minutes", type=float, default=4)
    ap.add_argument("--runs", type=int, default=5)
    args = ap.parse_args()
    subprocess.run(["cargo", "build", "--release", "--quiet", "--manifest-path", str(ROOT / "rust" / "Cargo.toml")],
                   check=True)
    rust = [str(ROOT / "rust" / "target" / "release" / "vtskit")]
    python = [sys.executable, str(ROOT / "tests" / "parity_cli.py")]
    tmp = Path(tempfile.mkdtemp(prefix="vtskit-bench-"))
    try:
        seconds = int(args.minutes * 60)
        stream = os.path.abspath(args.stream) if args.stream else str(tmp / "title.mpg")
        if not args.stream:
            encode(stream, seconds)
        menu = tmp / "menu.mpg"
        encode(menu, 1, "3000k")
        subbed = tmp / "subbed.mpg"
        subs, ts, disc = specs(stream, str(menu), seconds, str(subbed))
        (tmp / "subs.json").write_text(json.dumps(subs))
        (tmp / "ts.json").write_text(json.dumps(ts))
        (tmp / "disc.json").write_text(json.dumps(disc))
        (tmp / "nav.json").write_text(json.dumps(navigation()))
        (tmp / "plan.json").write_text(json.dumps(programme(seconds)))
        # the subtitled title the titleset stage reads, and the disc the ifo stage reads
        for argv in (["subtitles", "subs.json", str(subbed)], ["vmg", "disc.json", "VIDEO_TS"]):
            subprocess.run(python + argv, cwd=tmp, check=True, stdout=subprocess.DEVNULL,
                           env={**os.environ, "PYTHONPATH": str(ROOT)})
        size = os.path.getsize(stream)
        print(f"machine: {machine()}")
        print(f"stream: {size / 2**20:.0f} MiB ({size // 2048} packs), {sum(map(len, subs['streams'].values()))} "
              f"cues, {args.runs} runs each, CPU seconds\n")
        jobs = {"scan": ["scan", stream],
                "fill": ["fill", stream, "OUT"],
                "subtitles": ["subtitles", "subs.json", "OUT"],
                "titleset": ["titleset", "ts.json", "OUT"],
                "disc": ["vmg", "disc.json", "OUT"],
                "ifo": ["ifo", "VIDEO_TS"],
                "compile": ["compile", "nav.json"],
                "plan": ["plan", "plan.json"]}
        print(f"{'stage':10} {'python median':>14} {'min':>8} {'rust median':>12} {'min':>8} {'speed-up':>9}")
        for name, argv in jobs.items():
            times = {"python": [], "rust": []}
            printed = {}
            for _ in range(args.runs):
                for impl, cmd in (("python", python), ("rust", rust)):
                    out = tmp / f"{impl}.out"
                    remove(out)
                    t, printed[impl] = cpu_seconds(cmd + [a.replace("OUT", str(out)) for a in argv], tmp)
                    times[impl].append(t)
            assert printed["python"] == printed["rust"], name
            if "OUT" in argv:
                same(tmp / "python.out", tmp / "rust.out")
            p, r = statistics.median(times["python"]), statistics.median(times["rust"])
            print(f"{name:10} {p:13.2f}s {min(times['python']):7.2f}s {r:11.2f}s {min(times['rust']):7.2f}s "
                  f"{p / r:8.1f}x")
            for impl in ("python", "rust"):
                remove(tmp / f"{impl}.out")
    finally:
        shutil.rmtree(tmp)


if __name__ == "__main__":
    main()
