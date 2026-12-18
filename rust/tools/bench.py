"""Time the Python and the Rust implementations on the same title.

    python rust/tools/bench.py [--minutes 4] [--runs 5] [STREAM]

Without STREAM, a title of the given length is encoded with ffmpeg as
oncemore encodes one (NTSC, 4:3, AC-3, ffmpeg -target ntsc-dvd). Each
command runs `--runs` times, Python (tests/parity_cli.py) and Rust
(rust/target/release/vtskit) in turn: `scan` (reading the program stream),
`fill` (its navigation packs filled, in memory) and `titleset` (a titleset
of one title with a chapter every 30 seconds: the VOB mapped, filled and
written, and the IFO). The outputs are checked to be the same bytes."""

import argparse
import json
import os
import platform
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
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


def timed(cmd, cwd):
    t = time.perf_counter()
    subprocess.run(cmd, cwd=cwd, check=True, stdout=subprocess.DEVNULL,
                   env={**os.environ, "PYTHONPATH": str(ROOT)})
    return time.perf_counter() - t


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
        stream = args.stream
        if not stream:
            stream = str(tmp / "title.mpg")
            seconds = int(args.minutes * 60)
            subprocess.run(["ffmpeg", "-hide_banner", "-v", "error", "-y", "-f", "lavfi", "-i",
                            f"testsrc2=s=720x480:r=30000/1001:d={seconds}", "-f", "lavfi", "-i",
                            f"sine=f=440:d={seconds}", "-target", "ntsc-dvd", "-aspect", "4:3", "-b:v", "6000k",
                            "-c:a", "ac3", "-ac", "2", stream], check=True)
        size = os.path.getsize(stream)
        (tmp / "spec.json").write_text(json.dumps(
            {"titles": [{"stream": os.path.abspath(stream), "chapters": list(range(0, int(args.minutes * 60), 30)),
                         "audio": [{"lang": "en"}]}]}))
        print(f"machine: {machine()}")
        print(f"stream: {size / 2**20:.0f} MiB ({size // 2048} packs), {args.runs} runs each\n")
        jobs = {"scan": ["scan", os.path.abspath(stream)],
                "fill": ["fill", os.path.abspath(stream), "OUT"],
                "titleset": ["titleset", "spec.json", "OUT"]}
        print(f"{'command':10} {'python median':>14} {'min':>8} {'rust median':>12} {'min':>8} {'speed-up':>9}")
        for name, argv in jobs.items():
            times = {"python": [], "rust": []}
            for _ in range(args.runs):
                for impl, cmd in (("python", python), ("rust", rust)):
                    out = f"{impl}.out"
                    times[impl].append(timed(cmd + [a.replace("OUT", out) for a in argv], tmp))
            if name == "fill":
                assert (tmp / "python.out").read_bytes() == (tmp / "rust.out").read_bytes()
            if name == "titleset":
                for f in os.listdir(tmp / "python.out"):
                    assert (tmp / "python.out" / f).read_bytes() == (tmp / "rust.out" / f).read_bytes(), f
            p, r = statistics.median(times["python"]), statistics.median(times["rust"])
            print(f"{name:10} {p:13.2f}s {min(times['python']):7.2f}s {r:11.2f}s {min(times['rust']):7.2f}s "
                  f"{p / r:8.1f}x")
            for impl in ("python", "rust"):
                out = tmp / f"{impl}.out"
                if out.is_dir():
                    shutil.rmtree(out)
                elif out.exists():
                    out.unlink()
    finally:
        shutil.rmtree(tmp)


if __name__ == "__main__":
    main()
