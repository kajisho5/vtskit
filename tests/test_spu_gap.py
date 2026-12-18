"""A subpicture unit whose last piece leaves 1 to 5 bytes free in its pack
(vtskit.spu.packs, through vtskit.subtitles.mux and vtskit.spu.insert):
too few for a padding packet, so the gap goes into the packet's PES header
as stuffing bytes, as spumux does. Before 0.7.2 such a unit (2014 to 2018
bytes, 4038 to 4042, ...) raised: struct.error from subtitles.mux,
VtsError from spu.insert. The sizes around the gap are packed as before,
each pack 2048 bytes and the unit whole; a title and menus carrying such
units are played with libdvdnav and the units read back from the blocks it
delivers, and the title is authored by dvdauthor from the same stream."""

import os
import shutil
import struct
import subprocess
import tempfile
import unittest

from vtskit import ps, spu, subtitles, titleset, vm, vmg
from vtskit.menu import Button, Menu
from vtskit.subtitles import Cue
from vtskit.titleset import Audio, Subpicture, Title

from .test_ps_identity import stream
from .test_titleset import encode, read

try:
    from . import dvdnav_sim
    LIBDVDNAV = dvdnav_sim.load_library()
except Exception:  # pragma: no cover
    LIBDVDNAV = None

FFMPEG_OK = bool(shutil.which("ffmpeg"))
DVDAUTHOR_OK = bool(shutil.which("dvdauthor"))

# a unit's first packet carries 2019 bytes of it, a later one 2024: these
# sizes leave 6 to 0 bytes free in the last pack of one, two and three
GAP_SIZES = list(range(2013, 2020)) + list(range(4037, 4044)) + list(range(6061, 6068))
W = 700


def picture(rows, k):
    """`rows` lines of codes 1 and 2 by turns, then a line of `k` of them."""
    line = bytes(1 + x % 2 for x in range(W))
    return spu.Overlay(W, rows + 1, line * rows + line[:k] + bytes(W - k))


def find(n, size):
    """The (rows, k) whose picture `size` makes n bytes (a line of the
    picture is about 350 bytes, two more of its last line's pixels one)."""
    rows = (n - 36) // 350
    lo, hi = 0, W
    while lo < hi:
        m = (lo + hi) // 2
        if size(picture(rows, m)) < n:
            lo = m + 1
        else:
            hi = m
    if size(picture(rows, lo)) != n:
        raise AssertionError(f"no picture makes a unit of {n} bytes")
    return picture(rows, lo)


def cue(n, start=0.5):
    pic = find(n, lambda p: len(subtitles.unit(Cue(start, start + 1, p, 10, 10))))
    return Cue(start, start + 1, pic, 10, 10)


def menu_overlay(n):
    """A 720x480 menu overlay whose unit (spu.encode, as titleset writes a
    menu's) is n bytes."""
    def place(p):
        o = bytearray(720 * 480)
        for y in range(p.height):
            o[(10 + y) * 720 + 10:(10 + y) * 720 + 10 + W] = p.pixels[y * W:(y + 1) * W]
        return spu.Overlay(720, 480, bytes(o))
    return place(find(n, lambda p: len(spu.encode(place(p)))))


def packets(pack):
    """[(stream id, PES header data, payload)] of a 2048-byte pack; fails
    unless its packets fill it exactly."""
    assert len(pack) == ps.SECTOR and pack[:4] == b"\x00\x00\x01\xba", "not a pack"
    o = 14 + (pack[13] & 7)
    out = []
    while o < ps.SECTOR:
        assert pack[o:o + 3] == b"\x00\x00\x01", f"no packet at {o}"
        sid, length = pack[o + 3], struct.unpack_from(">H", pack, o + 4)[0]
        end = o + 6 + length
        assert end <= ps.SECTOR, f"a packet of {length} bytes at {o} runs past the pack"
        if sid in (0xBD, 0xE0) or 0xC0 <= sid <= 0xDF:
            hl = pack[o + 8]
            out.append((sid, bytes(pack[o + 6:o + 9 + hl]), bytes(pack[o + 9 + hl:end])))
        else:
            out.append((sid, b"", bytes(pack[o + 6:end])))
        o = end
    assert o == ps.SECTOR
    return out


def units(blocks):
    """{sub-stream: [unit]} of the subpicture units in a run of packs, each
    from its first (stamped) packet to the length its header gives."""
    found, cur = {}, {}
    for pack in blocks:
        for sid, header, payload in packets(pack):
            if sid != 0xBD or not 0x20 <= payload[0] < 0x40:
                continue
            sub, data = payload[0], payload[1:]
            if header[1] & 0x80:                           # a PTS: a unit starts
                cur[sub] = bytearray()
            if sub in cur:
                cur[sub] += data
                if len(cur[sub]) >= struct.unpack_from(">H", cur[sub])[0]:
                    found.setdefault(sub, []).append(bytes(cur.pop(sub)))
    return found


def npacks(n):
    return 1 + max(0, -(-(n - 2019) // 2024))


def sectors(data):
    return [bytes(data[s * ps.SECTOR:(s + 1) * ps.SECTOR]) for s in range(len(data) // ps.SECTOR)]


class TestPacks(unittest.TestCase):
    def check(self, out, before, unit, sub, extra):
        self.assertEqual(len(out) % ps.SECTOR, 0)
        self.assertEqual(len(out) - len(before), extra * ps.SECTOR)
        for pack in sectors(out):
            packets(pack)                                  # every pack 2048 bytes, filled exactly
        want = units(sectors(before))                     # (the stream's own unit, 0x21)
        self.assertNotIn(sub, want)
        want[sub] = [unit]
        self.assertEqual(units(sectors(out)), want)
        ps.scan(bytes(out))                                # and vtskit reads it again

    def test_packs(self):
        like = stream()[:14]
        for n in range(1, 6200):
            unit = bytes((i * 7 + 3) & 0xFF for i in range(n))
            out, scr = spu.packs(unit, 90000, 0x20, 100, like)
            self.assertEqual(scr, 100 + len(out))
            self.assertEqual(len(out), npacks(n), n)
            got = b""
            for pack in out:
                (sid, header, payload), *rest = packets(pack)
                got += payload[1:]
                gap = (ps.SECTOR - 14 - 6 - 3 - (5 if pack is out[0] else 0) - 1) - (len(payload) - 1)
                if 0 < gap < 6:                            # stuffed: no padding packet
                    self.assertEqual(rest, [])
                    self.assertEqual(header[-gap:], b"\xff" * gap)
                    self.assertEqual(header[2], gap + (5 if pack is out[0] else 0))
                else:
                    self.assertEqual([r[0] for r in rest], [0xBE] if gap else [])
            self.assertEqual(got, unit, n)

    def test_mux(self):
        data = stream()
        for n in GAP_SIZES:
            with self.subTest(n=n):
                c = cue(n)
                unit = subtitles.unit(c)
                self.assertEqual(len(unit), n)
                self.check(subtitles.mux(data, {3: [c]}), data, unit, 0x23, npacks(n))

    def test_insert(self):
        data = stream()
        for n in GAP_SIZES:
            with self.subTest(n=n):
                unit = subtitles.unit(cue(n))
                self.check(spu.insert(data, unit, 90000, sub=0x22, after=1), data, unit, 0x22, npacks(n))

    def test_the_gap_stuffed_as_spumux_does(self):
        # spumux's second pack for a unit of 4038 bytes: 81 00 02 ff ff
        # (here the first carries 2019 bytes, so this is a unit of 4041)
        out, _ = spu.packs(bytes(4041), 0, 0x20, 0, stream()[:14])
        self.assertEqual(out[1][14:27].hex(), "000001bd07ec810002ffff2000")
        out, _ = spu.packs(bytes(2016), 0x123456, 0x20, 0, stream()[:14])
        self.assertEqual(out[0][14:23].hex(), "000001bd07ec818008")
        self.assertEqual(out[0][28:32].hex(), "ffffff20")


@unittest.skipUnless(FFMPEG_OK and LIBDVDNAV, "needs ffmpeg and libdvdnav")
class TestPlayed(unittest.TestCase):
    """A title with a subtitle stream for each size, and menus whose overlays
    are such units, played with libdvdnav."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = t = tempfile.mkdtemp(prefix="vtskit-spugap-")
        cls.plain = os.path.join(t, "plain.mpg")
        encode(cls.plain, seconds=4)
        cls.cues = {s: [cue(n, 0.4 + 0.1 * s)] for s, n in enumerate(GAP_SIZES)}
        cls.mpg = os.path.join(t, "subs.mpg")
        with open(cls.mpg, "wb") as f:
            f.write(subtitles.mux(read(cls.plain), cls.cues))
        cls.subs = tuple(Subpicture("en") for _ in GAP_SIZES)
        cls.menu_sizes = (2016, 4040, 6064)
        cls.disc = os.path.join(t, "disc")
        menus = [Menu(cls.plain, [Button((600, 400, 700, 440), vm.link_pgcn(k + 2).encode()
                                         if k < 2 else vm.jump_vts_tt(1).encode())],
                      overlay=menu_overlay(n), entry="root" if k == 0 else None, still="infinite")
                 for k, n in enumerate(cls.menu_sizes)]
        ts = titleset.write(cls.disc, 1, [Title(cls.mpg, (0,), (Audio("en", 2),), cls.subs)], menus=menus)
        vmg.write(cls.disc, [ts])

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def play(self, d, want):
        """The units in the blocks libdvdnav delivers, until `want` of them."""
        blocks = []
        for _ in range(200_000):
            if d.step() == dvdnav_sim.EV_BLOCK_OK:
                block = d.buf.raw[:ps.SECTOR]
                if b"\x00\x00\x01\xbd" in block:
                    blocks.append(block)
                    got = units(blocks)
                    if sum(len(v) for v in got.values()) >= want:
                        return got
        self.fail(f"{want} units not played")

    def test_menus_and_title(self):
        with dvdnav_sim.DvdSim(self.disc, LIBDVDNAV) as d:
            d.skip_stills = False                          # (each menu holds until its button)
            for k, n in enumerate(self.menu_sizes):
                self.assertEqual(d.wait_menu(), k + 1)
                self.assertEqual(self.play(d, 1), {0x20: [spu.encode(menu_overlay(n))]})
                d.activate(1)
            self.assertEqual(d.wait_title(), (1, 1))
            got = self.play(d, len(GAP_SIZES))
        self.assertEqual(got, {0x20 + s: [subtitles.unit(c[0])] for s, c in self.cues.items()})

    @unittest.skipUnless(DVDAUTHOR_OK, "needs dvdauthor")
    def test_title_as_dvdauthor(self):
        # dvdauthor reads the stuffed packets as vtskit does: for a title
        # with one subtitle of each size, the same VOB (its navigation
        # packs pointing at the unit) and the same IFO
        t = self.tmp
        plain = read(self.plain)
        for n in GAP_SIZES:
            with self.subTest(n=n):
                mpg = os.path.join(t, f"one-{n}.mpg")
                with open(mpg, "wb") as f:
                    f.write(subtitles.mux(plain, {0: [cue(n, 1.0)]}))
                out = os.path.join(t, f"theirs-{n}")
                with open(out + ".xml", "w") as f:
                    f.write(f'<dvdauthor dest="{out}"><vmgm/><titleset><titles><video format="ntsc" aspect="4:3"/>'
                            '<audio format="ac3" channels="2" lang="en"/><subpicture lang="en"/>'
                            f'<pgc><vob file="{mpg}" chapters="0"/></pgc></titles></titleset></dvdauthor>')
                subprocess.run(["dvdauthor", "-x", out + ".xml"], check=True, capture_output=True,
                               env={**os.environ, "VIDEO_FORMAT": "NTSC"})
                mine = os.path.join(t, f"mine-{n}")
                titleset.write(mine, 1, [Title(mpg, (0,), (Audio("en", 2),), (Subpicture("en"),), palette=())])
                a, b = read(os.path.join(mine, "VTS_01_1.VOB")), read(os.path.join(out, "VIDEO_TS", "VTS_01_1.VOB"))
                # (but the first navigation pack's SP_SYNCA of stream 0, DSI
                # 0x1A2: dvdauthor 0.7.2 writes it as 0x7FFFFFFF on some runs
                # and as a forward address on others, for the same stream,
                # whatever the unit's size; observed, 2000 bytes as well)
                at = 0x407 + 0x1A2
                self.assertEqual(len(a), len(b))
                self.assertEqual(a[:at] + a[at + 4:], b[:at] + b[at + 4:])
                a, b = read(os.path.join(mine, "VTS_01_0.IFO")), read(os.path.join(out, "VIDEO_TS", "VTS_01_0.IFO"))
                self.assertEqual(len(a), len(b))
                # (dvdauthor's palette without spumux's colour list: whatever it is, the rest the same)
                pgc = struct.unpack_from(">I", a, 0xCC)[0] * 2048 + 16
                self.assertEqual(a[:pgc + 0xA4], b[:pgc + 0xA4])
                self.assertEqual(a[pgc + 0xE4:], b[pgc + 0xE4:])

if __name__ == "__main__":
    unittest.main()
