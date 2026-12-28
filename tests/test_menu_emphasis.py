"""Menus whose overlay uses the pixel codes 2 and 3 (Menu.emphasis): the
bytes of the unit, the highlight information and the palette, what each
pixel is drawn with beside a disc spumux and dvdauthor make from pictures
of the same buttons, and the colours libdvdnav hands a player."""

import ctypes
import os
import shutil
import struct
import subprocess
import tempfile
import unittest
import zlib

from vtskit import VtsError, menu, spu, titleset, vm, vmg
from vtskit.menu import RED, YELLOW, Button, Menu
from vtskit.titleset import Title

from .test_menu import RECTS, menu_stream
from .test_menu_still_up_wide import NTSC, dvdauthor, navs, pgcs, read, spumux, sub_streams
from .test_titleset import encode

try:
    from . import dvdnav_sim
    LIBDVDNAV = dvdnav_sim.load_library()
except Exception:  # pragma: no cover
    LIBDVDNAV = None

TOOLS_OK = bool(shutil.which("ffmpeg") and shutil.which("dvdauthor") and shutil.which("spumux"))
WHITE = (0xEB, 0x80, 0x80)
RGB = {None: (0, 0, 0), WHITE: (255, 255, 255), YELLOW: (255, 255, 0), RED: (255, 0, 0)}

# what the overlay's codes 1, 2 and 3 are drawn with (normal, selected,
# activated): a frame in every state, letters when lit, and the part of the
# frame that is there only while the button is not selected
FRAME, LETTERS, OUTER = (WHITE, RED, WHITE), (None, YELLOW, RED), (WHITE, None, None)


def code(x, y):
    for x0, y0, x1, y1 in RECTS:
        if x0 <= x < x1 and y0 <= y < y1:
            edge = min(x - x0, x1 - 1 - x, y - y0, y1 - 1 - y)
            if edge < 2:
                return 3
            if edge < 4:
                return 1
            return 2 if x // 10 % 2 and 10 <= y - y0 < 30 else 0
    return 0


PIXELS = bytes(code(x, y) for y in range(480) for x in range(720))


def png(path, state):
    """The buttons in one state as spumux takes them: an indexed PNG."""
    colours = [None] + [c[state] for c in (FRAME, LETTERS, OUTER)]

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)
    rows = b"".join(b"\0" + PIXELS[y * 720:(y + 1) * 720] for y in range(480))
    with open(path, "wb") as f:
        f.write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", 720, 480, 8, 3, 0, 0, 0))
                + chunk(b"PLTE", b"".join(bytes(RGB[c]) for c in colours))
                + chunk(b"tRNS", bytes(0 if c is None else 255 for c in colours))
                + chunk(b"IDAT", zlib.compress(rows)) + chunk(b"IEND", b""))


def lit(stream=None, first=bytes(8), second=bytes(8), **kw):
    return Menu(stream, [Button(RECTS[0], first, up=2, down=2), Button(RECTS[1], second, up=1, down=1)],
                overlay=spu.Overlay(720, 480, PIXELS), normal=FRAME[0], highlight=FRAME[1], select=FRAME[2],
                emphasis=(LETTERS, OUTER), **kw)


class TestFields(unittest.TestCase):
    def test_the_bytes(self):
        m = lit("x")
        self.assertEqual(menu.palette(m), (WHITE, RED, WHITE, YELLOW))      # no colour twice for the emphasis
        _, _, commands = spu.decode(menu.unit(m, 720, 480))
        self.assertEqual(commands[:7].hex(), "00030000" + "04f0f0")         # codes 3, 2 | 1, 0: all white; 3 and 1 show
        self.assertEqual(menu.hli(m, 0)[0x16:0x1E].hex(), "0310" + "0ff0" + "0120" + "0ff0")

    def test_no_emphasis_is_the_menu_of_1_0_0(self):
        m = Menu("x", [Button(RECTS[0], bytes(8))])
        self.assertEqual(menu.palette(m), (YELLOW, RED))
        self.assertEqual(menu.hli(m, 0)[0x16:0x1E].hex(), "000000f0" + "001000f0")
        m.normal = (*WHITE, 9)
        self.assertEqual(menu.palette(m), (WHITE, YELLOW, RED))
        self.assertEqual(menu.hli(m, 0)[0x16:0x1E].hex(), "001000f0" + "002000f0")
        self.assertEqual(spu.decode(menu.unit(m, 720, 480))[2][:7].hex(), "00030000040090")

    def test_refused(self):
        for bad in ((LETTERS, OUTER, LETTERS), ((YELLOW, RED),), ((None, (1, 2), None),), ((None, (1, 2, 3, 16), None),)):
            with self.assertRaisesRegex(VtsError, "emphasis"):
                menu.check(Menu("x", emphasis=bad), 720, 480)


def drawn(folder):
    """For each state (normal, selected, activated) the colour (Y, Cr, Cb) or
    None of every pixel of the first button and its surroundings, read from
    the root menu of a disc: the unit, the highlight information and the
    program chain's palette."""
    vob, ifo = read(os.path.join(folder, "VTS_01_0.VOB")), read(os.path.join(folder, "VTS_01_0.IFO"))
    clut = [tuple(pgcs(ifo, 0xD0)[0][0xA4 + 4 * k + 1:0xA4 + 4 * k + 4]) for k in range(16)]
    (x0, _, y0, _), pixels, commands = spu.decode(sub_streams(vob)[0x20])
    at = commands.index(b"\x03")
    unit = commands[at + 1:at + 3] + commands[at + 4:at + 6]
    h = navs(vob)[0] * 2048 + 0x2D + 0x60
    table = vob[h + 0x16:h + 0x1E]
    out = []
    for four in (unit, table[:4], table[4:]):
        v = int.from_bytes(four, "big")
        shown = [clut[v >> 16 + 4 * c & 15] if v >> 4 * c & 15 else None for c in range(4)]
        out.append({(x, y): shown[pixels.get((x, y), 0)]
                    for y in range(RECTS[0][1], RECTS[0][3]) for x in range(RECTS[0][0], RECTS[0][2])})
    return out


@unittest.skipUnless(TOOLS_OK, "needs ffmpeg, dvdauthor and spumux")
class TestAgainstDvdauthor(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.tmp = t = tempfile.mkdtemp(prefix="vtskit-emphasis-")
        stream, title = os.path.join(t, "menu.mpg"), os.path.join(t, "title.mpg")
        menu_stream(stream, seconds=2)
        encode(title, seconds=2)
        for k, name in enumerate(("image", "highlight", "select")):
            png(os.path.join(t, name + ".png"), k)
        with open(os.path.join(t, "spu.xml"), "w") as f:
            f.write('<subpictures format="NTSC"><stream><spu start="00:00:00.00" force="yes" '
                    + " ".join(f'{n}="{t}/{n}.png"' for n in ("image", "highlight", "select")) + ">"
                    + "".join(f'<button name="b{k}" x0="{a}" y0="{b}" x1="{c}" y1="{d}"/>'
                              for k, (a, b, c, d) in enumerate(RECTS, 1)) + "</spu></stream></subpictures>")
        buttons = os.path.join(t, "buttons.mpg")
        spumux(stream, buttons, 0, os.path.join(t, "spu.xml"))
        dvdauthor(os.path.join(t, "dvd.xml"), f'''<dvdauthor dest="{t}/dvd"><vmgm/>
 <titleset><menus><video format="ntsc" aspect="4:3"/><pgc entry="root"><vob file="{buttons}"/>
   <button name="b1">jump title 1;</button><button name="b2">jump title 1;</button></pgc></menus>
  <titles><video format="ntsc" aspect="4:3"/><pgc><vob file="{title}"/></pgc></titles></titleset></dvdauthor>''')
        subprocess.run(["dvdauthor", "-o", os.path.join(t, "dvd"), "-T"], check=True, capture_output=True, env=NTSC)
        cls.theirs, cls.mine = os.path.join(t, "dvd", "VIDEO_TS"), os.path.join(t, "mine")
        play = vm.jump_vts_tt(1).encode()
        ts = titleset.write(cls.mine, 1, [Title(title, post=vm.assemble([vm.call_ss_vtsm_menu(vm.MENU_ROOT)]))],
                            menus=[lit(stream, play, play, entry="root", still="infinite")])
        vmg.write(cls.mine, [ts])

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_every_pixel_in_every_state(self):
        mine = drawn(self.mine)
        kinds = [None, FRAME, LETTERS, OUTER]
        for state, seen in enumerate(mine):
            for (x, y), colour in seen.items():
                kind = kinds[code(x, y)]
                self.assertEqual(colour, kind and kind[state], (state, x, y))
        self.assertEqual(mine, drawn(self.theirs))

    @unittest.skipUnless(LIBDVDNAV, "needs libdvdnav")
    def test_the_colours_a_player_gets(self):
        with dvdnav_sim.DvdSim(self.mine, LIBDVDNAV) as d:
            d.wait_menu()
            pci = d.lib.dvdnav_get_current_nav_pci(d.h)
            for mode, palette in ((0, 0x03100FF0), (1, 0x01200FF0)):
                a = dvdnav_sim.HighlightArea()
                self.assertEqual(d.lib.dvdnav_get_highlight_area(pci, 2, mode, ctypes.byref(a)), 1)
                self.assertEqual((a.palette, a.sx, a.sy), (palette, *RECTS[1][:2]))


if __name__ == "__main__":
    unittest.main()
