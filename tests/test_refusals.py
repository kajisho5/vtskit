"""Wrong input refused with a VtsError (0.7.3), where it used to raise
another exception or give wrong output without a word: `||` and `&&` in
dvdauthor's language, a word where it takes a number, a jump through a
pad to a chapter over 255, a titleset IFO cut short or pointing past its
own program chain, a programme too short or too long to plan, and a
subpicture off the screen or of a code that is no pixel. Valid input
gives what it gave before."""

import os
import struct
import tempfile
import unittest

from vtskit import VtsError, ifo, lang, plan, spu, vmg

from . import parity_cli
from .test_ps_identity import stream


class TestLang(unittest.TestCase):
    def setUp(self):
        self.disc = lang.Disc({(1, 1): 1, (2, 1): 2}, lang.Menus(1, {"title": 1}),
                              {1: lang.Menus(1, {"root": 1}), 2: lang.Menus(2, {"root": 1, "ptt": 2})})

    def test_or_and_as_symbols(self):
        for words, symbols in (("g1 == 1 or g2 == 2", "g1 == 1 || g2 == 2"),
                               ("g1 == 1 and g2 == 2", "g1 == 1 && g2 == 2"),
                               ("g1 == 1 or g2 == 2 or g3 > 4", "g1 == 1||g2 == 2||g3 > 4")):
            want = self.disc.compile(f"if ({words}) jump title 1;", "vtsm", 1)
            self.assertEqual(self.disc.compile(f"if ({symbols}) jump title 1;", "vtsm", 1), want)
        self.assertEqual(lang.tokens("g1|=2;a||b&&c&d"),
                         ["g1", "|=", 2, ";", "a", "||", "b", "&&", "c", "&", "d"])

    def test_a_word_for_a_number(self):
        with self.assertRaisesRegex(VtsError, "random takes a number"):
            self.disc.compile("g1 = random(g2);", "vts", 1)
        with self.assertRaisesRegex(VtsError, "the cell to resume at is a number"):
            self.disc.compile("call menu resume x;", "vts", 1)
        # numbers as before
        self.assertEqual(self.disc.compile("g1 = random(6);", "vts", 1)[0].hex(), "7800000100060000")
        self.assertEqual(self.disc.compile("call menu resume 3;", "vts", 1)[0].hex(), "3008000003830000")

    def test_pad_chapters_up_to_255(self):
        # GPRM 15 carries the chapter in its low byte: 300 would read as title 2, chapter 44
        for text, domain, vts in (("jump title 2 chapter 300;", "vmgm", 0),
                                  ("jump titleset 2 title 1 chapter 256;", "vtsm", 1),
                                  ("jump titleset 2 title 1 chapter 1000;", "vts", 1)):
            with self.assertRaisesRegex(VtsError, "chapters 1 to 255", msg=text):
                self.disc.compile(text, domain, vts)
        self.assertEqual(self.disc.compile("jump title 2 chapter 255;", "vmgm")[0].hex(), "7100000f81ff0000")
        self.disc.compile("jump titleset 2 title 1 chapter 255;", "vtsm", 1)
        self.assertEqual(self.disc.vmgm_targets, [(2, 1, 255)])
        # a jump within the titleset takes any chapter JumpVTS_PTT holds
        self.disc.compile("jump title 1 chapter 300;", "vtsm", 1)


class TestIfo(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        with tempfile.TemporaryDirectory() as tmp:
            src = os.path.join(tmp, "s.mpg")
            with open(src, "wb") as f:
                f.write(stream())
            out = os.path.join(tmp, "VIDEO_TS")
            sets = [parity_cli._titleset({"titles": [{"stream": src, "chapters": [0, 0.5]}]}, out)]
            vmg.write(out, sets)
            cls.files = ifo.read_folder(out)
        vts = cls.files["VTS_01_0.IFO"]
        ptt = struct.unpack_from(">I", vts, 0xC8)[0] * 2048
        pgcit = struct.unpack_from(">I", vts, 0xCC)[0] * 2048
        cls.first = ptt + struct.unpack_from(">I", vts, ptt + 8)[0]
        cls.pgc = pgcit + struct.unpack_from(">I", vts, pgcit + 12)[0]

    def changed(self, offset, fmt, value):
        b = bytearray(self.files["VTS_01_0.IFO"])
        struct.pack_into(fmt, b, offset, value)
        return {**self.files, "VTS_01_0.IFO": bytes(b)}

    def test_valid(self):
        self.assertEqual([c[2:] for c in ifo.chapters(self.files)], [(1, 38), (2, 203)])

    def test_titleset_ifo_cut_short(self):
        for n in (0, 12, 0xC7):
            files = {**self.files, "VTS_01_0.IFO": self.files["VTS_01_0.IFO"][:n]}
            with self.assertRaisesRegex(VtsError, "where the title VOBs start in VTS_01_0.IFO", msg=n):
                ifo.vts_bases(files)

    def test_program_past_the_map(self):
        programs = self.files["VTS_01_0.IFO"][self.pgc + 2]
        with self.assertRaisesRegex(VtsError, f"points at program {programs + 1} of program chain 1, which has"):
            ifo.chapter_cells(self.changed(self.first + 2, ">H", programs + 1)["VTS_01_0.IFO"])

    def test_cell_0_and_past_the_cells(self):
        entry = self.pgc + struct.unpack_from(">H", self.files["VTS_01_0.IFO"], self.pgc + 0xE6)[0]
        cells = self.files["VTS_01_0.IFO"][self.pgc + 3]
        for cell in (0, cells + 1):
            with self.assertRaisesRegex(VtsError, f"enters cell {cell}, which has {cells}"):
                ifo.chapter_cells(self.changed(entry, ">B", cell)["VTS_01_0.IFO"])


class TestPlan(unittest.TestCase):
    def test_lengths_beyond_a_float(self):
        for d in (1e-320, 5e-324, 1e-300, 1.7e308, 10 ** 400):
            with self.assertRaisesRegex(VtsError, "cannot be planned|beyond a float", msg=d):
                plan.plan([], d)
        self.assertTrue(plan.plan([], 1e300).disc)        # long, but within a float: planned as before
        self.assertEqual(plan.plan([], 1e-290).video_bitrate, plan.plan([], 1).video_bitrate)

    def test_options_not_finite(self):
        for kw in ({"reserve": float("nan")}, {"floor": float("nan")}, {"subtitles": float("nan")},
                   {"audio": float("inf")}, {"margin": float("nan")}, {"audio": 10 ** 400},
                   {"audio": 1e308, "audio_tracks": 10}):
            with self.assertRaises(VtsError, msg=str(kw)):
                plan.plan([], 7200, **kw)

    def test_times_beyond_a_float(self):
        with self.assertRaisesRegex(VtsError, "not a time"):
            plan.parse_time("9" * 400 + ":00:00")
        for chapters in ([10 ** 400], [(10 ** 400, "x")], "9" * 400 + ":00:00 x"):
            with self.assertRaises(VtsError):
                plan.plan(chapters, 7200)
        self.assertEqual(plan.parse_time("100:00:00"), 360000.0)


class TestSpu(unittest.TestCase):
    def test_codes_of_from_rects(self):
        for code in (-1, 4, 256):
            with self.assertRaisesRegex(VtsError, "a subpicture pixel is 0 to 3", msg=code):
                spu.Overlay.from_rects(4, 4, [], code)
        self.assertEqual(spu.Overlay.from_rects(2, 1, [(1, 0, 2, 1)], 3).pixels, b"\0\3")

    def test_bounds_off_the_screen(self):
        # pixels out to x = 1500 or y = 1100 do not fit the unit's 10-bit display area
        for w, h, rect in ((2000, 10, (1400, 2, 1501, 4)), (10, 1200, (2, 1000, 4, 1101))):
            with self.assertRaisesRegex(VtsError, "is off the screen"):
                spu.encode(spu.Overlay.from_rects(w, h, [rect]))
        # a large picture whose pixels lie on the screen is encoded as before
        unit = spu.encode(spu.Overlay.from_rects(2000, 10, [(700, 2, 720, 4)]))
        self.assertEqual(spu.decode(unit)[0], (700, 719, 2, 3))     # x0, x1, y0, y1


if __name__ == "__main__":
    unittest.main()
