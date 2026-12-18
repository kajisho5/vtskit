"""What vtskit reads from a program stream and writes for it, held to the
bytes of 0.7.0: a synthetic stream, made here byte by byte, whose video
packets are cut at awkward places (inside start codes, packets of one to
nine bytes, two packets in a pack), with AC-3, LPCM, MPEG sound and a
subpicture stream, is scanned, muxed with a subtitle and written as a
titleset, with and without packs of padding alone. Every result must hash
to what 0.7.0 gave (0.7.1 reads the packs a block at a time and skips the
slices' start codes in C; nothing it reads or writes may change).

The stream needs no tool, so the test runs everywhere."""

import hashlib
import os
import tempfile
import unittest

from vtskit import nav, ps, spu, subtitles, titleset
from vtskit.subtitles import Cue
from vtskit.titleset import Audio, Title

# sha256 of each result under vtskit 0.7.0
EXPECTED = {
    "scan":
        "fb603c03046b58a949900ee3ead112679256428ca858e8e2571323f1e6d6b7b5",
    "scan_padded":
        "9d8edc9de1e6c98f1a9bd27765112795c9c873dbff04385e45ec67ac6fa10f79",
    "packs":
        "b70cde96ee9820d3121941032d05d5435f80b004f40c26987df32a88a7807b4e",
    "fill":
        "d0a4ac05a69b934c3eb2ed33f8d60d65add90a69d88d7eea14b292abc859c4dc",
    "mux":
        "d1b672d596332982a732503135cb92513bd4956cff07c602821bc5a904b30426",
    "VTS_01_0.IFO":
        "0bdc791b695d0c0747a4964abc18ac0b130340710549dc92d264eb6e33bc6195",
    "VTS_01_1.VOB":
        "7d8c7ceeeadd1e880abf25d98687683a2a11f1ce21080682aee86ec2accc5b87",
    "padded VTS_01_0.IFO":
        "75a0e7cd9e5c6ead237b954716320034e7c53d5f65c9675642a4f209eeed2260",
    "padded VTS_01_1.VOB":
        "ba07f06386c37e1c64b29291d93d8edc50b903e96068194084efecfb22688e63",
}


class _Bytes:
    """A fixed sequence of bytes, none of them zero (an LCG: the test
    must not depend on the random module's algorithm)."""

    def __init__(self, seed):
        self.x = seed

    def take(self, n):
        out = bytearray()
        for _ in range(n):
            self.x = (self.x * 1103515245 + 12345) & 0x7FFFFFFF
            out.append((self.x >> 16) & 0xFF or 0x80)
        return bytes(out)


def _pack_header(scr, stuffing=0):
    return bytes((0, 0, 1, 0xBA,
                  0x44 | ((scr >> 30) & 7) << 3 | ((scr >> 28) & 3),
                  (scr >> 20) & 0xFF,
                  ((scr >> 15) & 0x1F) << 3 | 0x04 | ((scr >> 13) & 3),
                  (scr >> 5) & 0xFF,
                  (scr & 0x1F) << 3 | 0x04,
                  0x01, 0x01, 0x89, 0xC3, 0xF8 | stuffing)) + b"\xff" * stuffing


def _pts(t):
    return bytes((0x21 | ((t >> 29) & 0x0E), (t >> 22) & 0xFF, ((t >> 14) & 0xFE) | 1,
                  (t >> 7) & 0xFF, ((t << 1) & 0xFE) | 1))


def _pes(sid, payload, pts=None):
    head = bytes((0x81, 0x80, 5)) + _pts(pts) if pts is not None else bytes((0x81, 0, 0))
    return bytes((0, 0, 1, sid)) + (len(head) + len(payload)).to_bytes(2, "big") + head + payload


def _pack(scr, packets):
    """A pack of the packets, filled to 2048 bytes with stuffing or a
    padding packet."""
    body = b"".join(packets)
    room = ps.SECTOR - 14 - len(body)
    if room < 0:
        raise ValueError("the packets do not fit")
    if room <= 7:
        return _pack_header(scr, room) + body
    return _pack_header(scr) + body + b"\x00\x00\x01\xbe" + (room - 6).to_bytes(2, "big") + \
        b"\xff" * (room - 6)


def _nav_pack(scr):
    system = b"\x00\x00\x01\xbb\x00\x12" + bytes(range(1, 19))
    pci = b"\x00\x00\x01\xbf\x03\xd4\x00" + bytes(0x3D3)
    dsi = b"\x00\x00\x01\xbf\x03\xfa\x01" + bytes(0x3F9)
    p = _pack_header(scr) + system + pci + dsi
    assert len(p) == ps.SECTOR
    return p


FRAME = 3003
# the coded order of a group of pictures: (type, temporal_reference, repeat_first_field)
GOP = [(1, 2, 0), (3, 0, 0), (3, 1, 1), (2, 5, 0), (3, 3, 0), (3, 4, 1)]
# video packet sizes, cycled: a pack's worth, and one to nine bytes
SIZES = [2000, 1, 3, 2, 700, 9, 8, 4, 1500, 2007, 13, 2, 5, 1024, 6, 7, 1900, 333, 1, 1]


def _video_es(gops, rnd):
    """The video elementary stream of each group of pictures, and where
    each picture's start code is in it, with its PTS."""
    out = []
    for g in range(gops):
        es = bytearray()
        es += b"\x00\x00\x01\xb3" + bytes((0x2D, 0x01, 0xE0, 0x34, 0xFF, 0xFF, 0xE0, 0x18))
        es += b"\x00\x00\x01\xb5" + bytes((0x14, 0x8A, 0x00, 0x01, 0x00, 0x00))
        es += b"\x00\x00\x01\xb8" + bytes((0x00, 0x08, 0x40 if g % 2 else 0x00, 0x00))
        pictures = []
        for n, (kind, tr, rff) in enumerate(GOP):
            pictures.append((len(es), 90000 + (g * len(GOP) + tr) * FRAME))
            es += b"\x00\x00\x01\x00" + bytes((tr >> 2, (tr & 3) << 6 | kind << 3, 0xFF, 0xF8))
            es += b"\x00\x00\x01\xb5" + bytes((0x8F, 0xFF, 0xF3, 0x80 | (2 if rff else 0), 0x80))
            for s in range(1, 4 + (n % 3)):
                es += b"\x00\x00\x01" + bytes((s,)) + rnd.take(150 + 97 * ((g + n + s) % 7))
        if g == gops - 1:
            es += b"\x00\x00\x01\xb7"
        out.append((bytes(es), pictures))
    return out


def _spu_unit():
    pixels = bytes((0x11, 0x22, 0x33, 0x44)) * 500
    off1 = 4 + len(pixels)
    off2 = off1 + 6
    unit = bytearray()
    unit += (off2 + 6).to_bytes(2, "big") + off1.to_bytes(2, "big") + pixels
    unit += (0).to_bytes(2, "big") + off2.to_bytes(2, "big") + b"\x01\xff"
    unit += (200).to_bytes(2, "big") + off2.to_bytes(2, "big") + b"\x02\xff"
    return bytes(unit)


def stream(gops=12, padding=False):
    """The synthetic stream: a navigation pack before every group of
    pictures, then its video cut by SIZES, sound packs between."""
    rnd = _Bytes(7)
    packs = []
    scr = 0

    def add(packets):
        nonlocal scr
        packs.append(_pack(scr, packets))
        scr += 900

    sizes = iter(SIZES * 1000)
    audio_at = 0
    for g, (es, pictures) in enumerate(_video_es(gops, rnd)):
        packs.append(_nav_pack(scr))
        scr += 900
        at = 0
        while at < len(es):
            size = min(next(sizes), len(es) - at)
            starting = [pts for start, pts in pictures if at <= start < at + size]
            # a stamped packet: the first picture that starts in it (every
            # fourth left without, timed from its group's order)
            pts = starting[0] if starting and len(packs) % 4 else None
            payload = es[at:at + min(size, 2025 if pts is None else 2020)]
            at += len(payload)
            video = _pes(0xE0, payload, pts)
            extra = []
            if len(video) < 900:                    # two packets in a pack
                extra = [_pes(0xBD, b"\x80\x01\x00\x01" + rnd.take(60), 90000 + audio_at * 2880)]
                audio_at += 1
            add([video] + extra)
            if len(packs) % 5 == 0:
                add([_pes(0xBD, b"\x80\x02\x00\x01" + rnd.take(1200), 90000 + audio_at * 2880)])
                audio_at += 2
                add([_pes(0xBD, b"\xa0\x05\x00\x01\x00\x01\x80" + rnd.take(1000),
                          90000 + audio_at * 1000 if len(packs) % 3 else None)])
                add([_pes(0xC0, b"\xff\xfd\xc4\x00" + rnd.take(700) if len(packs) < 40 else rnd.take(700),
                          90000 + audio_at * 2160 if len(packs) % 2 else None)])
            if padding and len(packs) % 23 == 0:
                packs.append(_pack(scr, []))        # a pack of padding alone
                scr += 900
        if g == 2:                                  # a subpicture unit over two packs
            unit = b"\x21" + _spu_unit()
            add([_pes(0xBD, unit[:1500], 90000 + 2 * len(GOP) * FRAME)])
            add([_pes(0xBD, b"\x21" + unit[1500:])])
    return b"".join(packs)


def sha(b):
    return hashlib.sha256(b).hexdigest()


def scanned(st):
    """A stream's scan as text."""
    lines = [f"sectors {st.sectors} frame {st.frame} sequence {st.sequence}",
             f"navs {st.navs}", f"lpcm {sorted((k, sorted(v)) for k, v in st.lpcm.items())}",
             f"mpeg {st.mpeg_audio}", f"subpictures {st.subpictures}",
             f"audio {st.audio}", f"end {st.end} video_end {st.video_end}"]
    lines += [f"{p.type} {p.start} {p.end} {p.pts} {p.fields} {p.order} {p.closed}"
              for p in st.pictures]
    return "\n".join(lines).encode()


def packs_text(packs):
    return "\n".join(f"{p.sector} {p.scr} {p.nav} " +
                     " ".join(f"{e.sid},{e.sub},{e.pts},{e.start},{e.end},{e.frames},{e.lpcm}"
                              for e in p.pes) for p in packs).encode()


def results():
    """{name: sha256} of everything the test holds."""
    out = {}
    data = stream()
    padded = stream(padding=True)
    st = ps.scan(data)
    out["scan"] = sha(scanned(st))
    out["scan_padded"] = sha(scanned(ps.scan(ps.drop_padding(padded))))
    out["packs"] = sha(packs_text(ps.read_packs(data)))
    vob = bytearray(data)
    vs = nav.vobus(st)
    nav.fill(vob, [(1, 1, 0, len(vs) // 2), (1, 2, len(vs) // 2 + 1, len(vs) - 1)], 100, stream=st)
    out["fill"] = sha(bytes(vob))
    with tempfile.TemporaryDirectory() as tmp:
        src = os.path.join(tmp, "title.mpg")
        with open(src, "wb") as f:
            f.write(data)
        muxed = os.path.join(tmp, "muxed.mpg")
        cue = Cue(0.5, 1.5, spu.Overlay(16, 4, bytes([1, 2, 3, 0]) * 16), 100, 400)
        with ps.Mapped(src) as m, open(muxed, "wb") as f:
            subtitles.mux(m, {0: [cue]}, out=f)
        with open(muxed, "rb") as f:
            out["mux"] = sha(f.read())
        padded_src = os.path.join(tmp, "padded.mpg")
        with open(padded_src, "wb") as f:
            f.write(padded)
        for name, path in (("", muxed), ("padded ", padded_src)):
            folder = os.path.join(tmp, name.strip() or "plain")
            os.makedirs(folder)
            titleset.write(folder, 1, [Title(path, (0, 1.0), (Audio("en"), Audio("ja"), Audio()))])
            for f_name in ("VTS_01_0.IFO", "VTS_01_1.VOB"):
                with open(os.path.join(folder, f_name), "rb") as f:
                    out[name + f_name] = sha(f.read())
    return out


class TestIdentity(unittest.TestCase):
    def test_bytes_of_0_7_0(self):
        got = results()
        for name, want in EXPECTED.items():
            with self.subTest(name):
                self.assertEqual(got[name], want)

    def test_scan_keeps_the_packs(self):
        """scan(data, packs) appends what read_packs returns, in the same
        pass (subtitles.mux reads the stream once)."""
        data = stream(gops=3)
        packs = []
        self.assertEqual(scanned(ps.scan(data, packs)), scanned(ps.scan(data)))
        self.assertEqual(packs_text(packs), packs_text(ps.read_packs(data)))

    def test_mapped_write_is_the_patched_stream(self):
        """Mapped.write copies the stretches between patches from the map
        and the patches as patched: the same bytes as a slice, for any
        range, touching patches included."""
        data = stream(gops=2)
        with tempfile.TemporaryDirectory() as tmp:
            path = os.path.join(tmp, "s.mpg")
            with open(path, "wb") as f:
                f.write(data)
            with ps.Mapped(path) as m:
                for at, size in ((0, 5), (5, 40), (2048 + 0x2D, 0x3D3), (2048 + 0x407, 0x3F9),
                                 (len(data) - 7, 7), (9000, 1)):
                    m[at:at + size] = bytes((at + k) % 251 for k in range(size))
                for start, stop, block in ((0, None, 1 << 23), (3, 50, 2048), (2048 + 0x30, 9001, 4096),
                                           (2048 + 0x400, 2048 + 0x408, 1), (100, 100, 2048)):
                    with self.subTest(start=start, stop=stop):
                        out = os.path.join(tmp, "out")
                        with open(out, "wb") as f:
                            m.write(f, start, stop, block)
                        with open(out, "rb") as f:
                            self.assertEqual(f.read(), m[start:stop])


if __name__ == "__main__":
    for k, v in results().items():
        print(f'    "{k}": "{v}",')
