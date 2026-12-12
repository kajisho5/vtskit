"""Still menus (Menu.still), the Return key (Menu.up) and 16:9 menus with
letterboxed highlights: the bytes checked against dvdauthor's where it
writes the same thing (a `<vob pause>`, a 16:9 menu with a stream of
buttons for the letterboxed picture), the rest against the descriptions,
and the discs played with libdvdnav. A menu that sets none of the new
fields is written as 0.4.2 wrote it."""

import os
import shutil
import struct
import subprocess
import tempfile
import unittest

from vtskit import VtsError, menu, spu, titleset, vm, vmg
from vtskit.menu import Button, Menu
from vtskit.titleset import Title

from .test_menu import RECTS, png
from .test_titleset import encode

try:
    from . import dvdnav_sim
    LIBDVDNAV = dvdnav_sim.load_library()
except Exception:  # pragma: no cover
    LIBDVDNAV = None

TOOLS_OK = bool(shutil.which("ffmpeg") and shutil.which("dvdauthor") and shutil.which("spumux"))
HL = vm.assemble([vm.set_hl_btnn(1024)])        # dvdauthor's pre for a menu with buttons
NTSC = {**os.environ, "VIDEO_FORMAT": "NTSC"}


def read(path):
    with open(path, "rb") as f:
        return f.read()


def menu_lu(data, ptr):
    """The menu language unit of an IFO (its PGCI_UT from the first unit)."""
    o = struct.unpack_from(">I", data, ptr)[0] * 2048
    lu = o + struct.unpack_from(">I", data, o + 12)[0]
    end = lu + struct.unpack_from(">I", data, lu + 4)[0] + 1
    return data[lu:end]


def pgcs(data, ptr):
    """[program chain bytes from its start] of the IFO's menu unit."""
    unit = menu_lu(data, ptr)
    return [unit[struct.unpack_from(">I", unit, 12 + 8 * k)[0]:]
            for k in range(struct.unpack_from(">H", unit, 0)[0])]


def cells(pgc):
    """The cell playback entries (24 bytes each) of a program chain."""
    o = struct.unpack_from(">H", pgc, 0xE8)[0]
    return [pgc[o + 24 * k:o + 24 * k + 24] for k in range(pgc[3])]


def navs(vob):
    return [s for s in range(len(vob) // 2048) if vob[s * 2048 + 0x26:s * 2048 + 0x2A] == b"\x00\x00\x01\xbf"]


def sub_streams(vob):
    """{sub-stream: its payload} of private stream 1's subpicture packs."""
    out = {}
    for i in range(len(vob) // 2048):
        p = vob[i * 2048:(i + 1) * 2048]
        o = 14 + (p[13] & 7)
        while o + 6 <= 2048 and p[o:o + 3] == b"\0\0\1":
            n = int.from_bytes(p[o + 4:o + 6], "big")
            if p[o + 3] == 0xBD:
                h = p[o + 8]
                s = p[o + 9 + h]
                if 0x20 <= s < 0x40:
                    out[s] = out.get(s, b"") + p[o + 10 + h:o + 6 + n]
            o += 6 + n
    return out


def spumux(src, dst, stream, xml):
    with open(src, "rb") as i, open(dst, "wb") as o:
        subprocess.run(["spumux", "-s", str(stream), xml], stdin=i, stdout=o, check=True,
                       stderr=subprocess.DEVNULL, env=NTSC)


def spu_xml(path, folder, rects, tag):
    png(os.path.join(folder, f"hl{tag}.png"), 720, 480, rects, (255, 255, 0))
    png(os.path.join(folder, f"sel{tag}.png"), 720, 480, rects, (255, 0, 0))
    (a, b) = rects
    with open(path, "w") as f:
        f.write(f'<subpictures format="NTSC"><stream><spu start="00:00:00.00" force="yes" '
                f'highlight="{folder}/hl{tag}.png" select="{folder}/sel{tag}.png">'
                f'<button name="b1" x0="{a[0]}" y0="{a[1]}" x1="{a[2]}" y1="{a[3]}" up="b2" down="b2" left="b1" right="b1"/>'
                f'<button name="b2" x0="{b[0]}" y0="{b[1]}" x1="{b[2]}" y1="{b[3]}" up="b1" down="b1" left="b2" right="b2"/>'
                '</spu></stream></subpictures>')


def dvdauthor(xml_path, body):
    with open(xml_path, "w") as f:
        f.write(body)
    subprocess.run(["dvdauthor", "-x", xml_path], check=True, capture_output=True, env=NTSC)


def two_buttons(first, second):
    return [Button(RECTS[0], first, up=2, down=2), Button(RECTS[1], second, up=1, down=1)]


class TestFields(unittest.TestCase):
    def test_still_time(self):
        self.assertEqual(menu.still_time(Menu("x")), 0)
        self.assertEqual(menu.still_time(Menu("x", still=5)), 5)
        self.assertEqual(menu.still_time(Menu("x", still=255)), 0xFF)
        self.assertEqual(menu.still_time(Menu("x", still="infinite")), 0xFF)
        for bad in (0, 256, -1, 2.5, "forever", True):
            with self.assertRaisesRegex(VtsError, "still"):
                menu.check(Menu("x", still=bad), 720, 480)
        with self.assertRaisesRegex(VtsError, "up"):
            menu.check(Menu("x", up=-1), 720, 480)

    def test_up_in_the_domain(self):
        ok = [Menu(None, pre=vm.assemble([vm.link_pgcn(2)]), up=2), Menu(None, up=1)]
        _, _, pgci_ut, *_ = titleset.menu_domain(ok, "en", frame=3003, video=b"\x40\x00")
        lu = pgci_ut[16:]
        heads = [lu[struct.unpack_from(">I", lu, 12 + 8 * k)[0]:] for k in range(2)]
        self.assertEqual([struct.unpack_from(">HHH", h, 0x9C) for h in heads], [(0, 0, 2), (0, 0, 1)])
        with self.assertRaisesRegex(VtsError, "up 3"):
            titleset.menu_domain([Menu(None, up=3), Menu(None)], "en", frame=3003, video=b"\x40\x00")

    def test_letterbox_geometry(self):
        # three quarters of the lines, a band of an eighth above (60 of 480, 72 of 576)
        self.assertEqual(menu.letterbox_rect((100, 100, 300, 140), 480), (100, 135, 300, 165))
        self.assertEqual(menu.letterbox_rect((0, 0, 720, 480), 480), (0, 60, 720, 420))
        self.assertEqual(menu.letterbox_rect((0, 0, 720, 576), 576), (0, 72, 720, 504))
        self.assertEqual(menu.letterbox_rect((0, 3, 10, 4), 480), (0, 63, 10, 64))     # a line at least
        # the squeezed overlay keeps the lines the squeezed rectangles hold
        o = spu.Overlay.from_rects(720, 480, RECTS)
        self.assertEqual(menu.letterbox_overlay(o).pixels, spu.Overlay.from_rects(
            720, 480, [menu.letterbox_rect(r, 480) for r in RECTS]).pixels)

    def test_groups(self):
        m = Menu("x", two_buttons(bytes(8), bytes(8)))
        self.assertEqual(menu.groups(False, True, True), ())
        self.assertEqual(menu.groups(True, True, True), (1, 2, 4))
        self.assertEqual(menu.groups(True, True, False), (1, 2))
        self.assertEqual(menu.groups(True, False, True), (1, 4))
        self.assertEqual(menu.groups(True, False, False), ())
        h = menu.hli(m, 0, (1, 2, 4), 480)
        self.assertEqual(struct.unpack_from(">H", h, 0x0E)[0], 0x3124)
        slot = [h[0x2E + 18 * k:0x2E + 18 * k + 18] for k in range(36)]
        self.assertEqual(slot[12][6:], slot[0][6:])                  # numbered within the group
        self.assertEqual(slot[24], slot[0])                          # pan-scan: the wide buttons
        self.assertEqual(slot[12][3:6], bytes((0x08, 0x70, 0xA5)))   # y 135 to 165
        self.assertEqual(menu.hli(m, 0), menu.hli(m, 0, ()))        # 4:3: one normal group
        self.assertEqual(struct.unpack_from(">H", menu.hli(m, 0), 0x0E)[0], 0x1000)
        with self.assertRaisesRegex(VtsError, "at most 12"):
            menu.hli(Menu("x", [Button(RECTS[0], bytes(8))] * 13), 0, (1, 2, 4), 480)


@unittest.skipUnless(TOOLS_OK, "needs ffmpeg, dvdauthor and spumux")
class TestStillsAgainstDvdauthor(unittest.TestCase):
    """Menus that hold their last picture, for ever or for 5 s, beside
    dvdauthor's `<vob pause>` and `<cell pause>`: the menu tables of both
    IFOs are dvdauthor's byte for byte."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = t = tempfile.mkdtemp(prefix="vtskit-still-")
        cls.menu_mpg, cls.a = os.path.join(t, "menu.mpg"), os.path.join(t, "a.mpg")
        encode(cls.menu_mpg, seconds=4)
        encode(cls.a, seconds=3)
        spu_xml(os.path.join(t, "spu.xml"), t, RECTS, "")
        buttons = os.path.join(t, "buttons.mpg")
        spumux(cls.menu_mpg, buttons, 0, os.path.join(t, "spu.xml"))
        b = '<button name="b1">jump title 1;</button><button name="b2">jump menu 2;</button>'
        vb = '<button name="b1">jump title 1;</button><button name="b2">jump menu 1;</button>'
        dvdauthor(os.path.join(t, "dvd.xml"), f'''<dvdauthor dest="{t}/dvd">
 <vmgm><menus><video format="ntsc" aspect="4:3"/>
   <pgc entry="title"><vob file="{buttons}" pause="inf"/>{vb}</pgc>
   <pgc><vob file="{buttons}" pause="3"/>{vb}<post>jump menu 1;</post></pgc></menus></vmgm>
 <titleset><menus><video format="ntsc" aspect="4:3"/>
   <pgc entry="root"><vob file="{buttons}"><cell start="0" end="2"/><cell start="2" pause="5"/></vob>{b}
     <post>jump cell 2;</post></pgc>
   <pgc><vob file="{buttons}" pause="inf"/>{b}</pgc></menus>
  <titles><video format="ntsc" aspect="4:3"/><audio lang="en"/><pgc><vob file="{cls.a}"/>
   <post>call menu entry root;</post></pgc></titles></titleset>
</dvdauthor>''')
        cls.theirs = os.path.join(t, "dvd", "VIDEO_TS")
        cls.mine = os.path.join(t, "mine")
        title1, to2 = vm.jump_vts_tt(1).encode(), vm.link_pgcn(2).encode()
        ts = titleset.write(cls.mine, 1, [Title(cls.a, audio=(titleset.Audio("en", 2),),
                                                post=vm.assemble([vm.call_ss_vtsm_menu(vm.MENU_ROOT)]))], menus=[
            Menu(cls.menu_mpg, two_buttons(title1, to2), cells=(0, 2), pre=HL,
                 post=vm.assemble([vm.link_cn(2)]), entry="root", still=5),
            Menu(cls.menu_mpg, two_buttons(title1, to2), pre=HL, still="infinite")])
        to1 = vm.jump_ss_vmgm_pgc(1)            # dvdauthor's "jump menu 1" in the VMG
        vmg.write(cls.mine, [ts], menus=[
            Menu(cls.menu_mpg, two_buttons(vm.jump_tt(1).encode(), to1.encode()), pre=HL, entry="title",
                 still=255),
            Menu(cls.menu_mpg, two_buttons(vm.jump_tt(1).encode(), to1.encode()), pre=HL, still=3,
                 post=vm.assemble([to1]))])

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_menu_tables_as_dvdauthor(self):
        for name, ptr in (("VTS_01_0.IFO", 0xD0), ("VIDEO_TS.IFO", 0xC8)):
            a, b = read(os.path.join(self.mine, name)), read(os.path.join(self.theirs, name))
            self.assertEqual(menu_lu(a, ptr), menu_lu(b, ptr), name)
        # the still is the last cell's third byte; the seamless flag stays
        vts = pgcs(read(os.path.join(self.mine, "VTS_01_0.IFO")), 0xD0)
        self.assertEqual([c[:4].hex() for c in cells(vts[0])], ["02000000", "08000500"])
        self.assertEqual(cells(vts[1])[0][2], 0xFF)
        self.assertEqual(vts[0][0xA2:0xA4], b"\0\0")                  # not the program chain's

    @unittest.skipUnless(LIBDVDNAV, "needs libdvdnav")
    def test_held_with_buttons(self):
        with dvdnav_sim.DvdSim(self.mine, LIBDVDNAV) as d:
            d.skip_stills = False
            d.wait_menu()                                             # the title menu: held for ever
            d.run_until(lambda e: e == dvdnav_sim.EV_STILL_FRAME, 200_000)
            self.assertEqual(d.stills[-1][0::3], ("vmgm", 255))
            held = len(d.stills)
            for _ in range(200):                                      # it does not go on by itself
                d.step()
            self.assertEqual(d.stills[held - 1:], [d.stills[-1]] * (len(d.stills) - held + 1))
            self.assertEqual(d.button_count(), 2)
            d.activate(1)                                             # its buttons answer
            self.assertEqual(d.wait_title(), (1, 1))
            self.assertEqual(d.play_to_end_of_title()[0], "menu")     # dvdauthor's call: the root menu
            self.assertEqual(d.domain(), "vtsm")
            d.activate(2)                                             # the second menu: held for ever
            self.assertEqual(d.wait_menu(), 2)
            d.run_until(lambda e: e == dvdnav_sim.EV_STILL_FRAME, 200_000)
            self.assertEqual(d.stills[-1], ("vtsm", 2, 1, 255))

    @unittest.skipUnless(LIBDVDNAV, "needs libdvdnav")
    def test_timed_still(self):
        with dvdnav_sim.DvdSim(self.mine, LIBDVDNAV) as d:
            d.wait_menu()
            d.activate(1)
            d.wait_title()
            d.play_to_end_of_title()                                  # the root menu
            d.run_until(lambda e: e == dvdnav_sim.EV_STILL_FRAME, 200_000)
            self.assertEqual(d.stills[-1], ("vtsm", 1, 2, 5))         # its last cell, 5 s


@unittest.skipUnless(TOOLS_OK, "needs ffmpeg, dvdauthor and spumux")
class TestReturnKey(unittest.TestCase):
    """GoUp PGCN (dvdinfo pgc.html); dvdauthor writes none, so the check is
    libdvdnav's Return key."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = t = tempfile.mkdtemp(prefix="vtskit-up-")
        mpg, a = os.path.join(t, "menu.mpg"), os.path.join(t, "a.mpg")
        encode(mpg, seconds=3)
        encode(a, seconds=3)
        cls.mine = os.path.join(t, "mine")
        title1 = vm.jump_vts_tt(1).encode()
        loop = vm.assemble([vm.link_cn(1)])
        ts = titleset.write(cls.mine, 1, [Title(a)], menus=[
            Menu(mpg, two_buttons(title1, vm.link_pgcn(2).encode()), post=loop, entry="root"),
            Menu(mpg, two_buttons(title1, vm.link_pgcn(3).encode()), post=loop, up=1),
            Menu(mpg, [Button(RECTS[0], title1)], post=loop, up=2)])
        vmg.write(cls.mine, [ts], menus=[
            Menu(mpg, two_buttons(vm.jump_tt(1).encode(), vm.link_pgcn(2).encode()), post=loop, entry="title"),
            Menu(mpg, [Button(RECTS[0], vm.jump_tt(1).encode())], post=loop, up=1, still="infinite")])

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_goup_field(self):
        vts = pgcs(read(os.path.join(self.mine, "VTS_01_0.IFO")), 0xD0)
        self.assertEqual([struct.unpack_from(">HHH", p, 0x9C) for p in vts[:3]],
                         [(0, 0, 0), (0, 0, 1), (0, 0, 2)])
        vmgm = pgcs(read(os.path.join(self.mine, "VIDEO_TS.IFO")), 0xC8)
        self.assertEqual([struct.unpack_from(">HHH", p, 0x9C) for p in vmgm], [(0, 0, 0), (0, 0, 1)])

    @unittest.skipUnless(LIBDVDNAV, "needs libdvdnav")
    def test_return_key(self):
        # (libdvdnav reports no program chain number in the VMG: its menus
        # are told apart by their buttons)
        with dvdnav_sim.DvdSim(self.mine, LIBDVDNAV) as d:
            d.wait_menu()
            d.activate(2)                                             # the VMG's second menu, held
            d.wait_menu()
            self.assertEqual((d.domain(), d.button_count()), ("vmgm", 1))
            self.assertTrue(d.go_up())                                # Return: the title menu
            d.wait_menu()
            self.assertEqual((d.domain(), d.button_count()), ("vmgm", 2))
            d.activate(1)
            d.wait_title()
            d.menu_key()                                              # the root menu
            self.assertEqual(d.wait_menu(), 1)
            d.activate(2)
            self.assertEqual(d.wait_menu(), 2)
            d.activate(2)
            self.assertEqual(d.wait_menu(), 3)
            self.assertTrue(d.go_up())
            self.assertEqual(d.wait_menu(), 2)
            self.assertTrue(d.go_up())
            self.assertEqual(d.wait_menu(), 1)


@unittest.skipUnless(TOOLS_OK, "needs ffmpeg, dvdauthor and spumux")
class TestWideAgainstDvdauthor(unittest.TestCase):
    """A 16:9 menu with buttons beside dvdauthor's given spumux's buttons
    for the wide picture (stream 0) and the letterboxed one (stream 1, the
    rectangles squeezed into the letterbox band), shown every way, without
    pan-scan and without letterbox: the highlight information of every
    navigation pack and the menu tables are dvdauthor's."""

    WAYS = (("all", "", True, True), ("nops", 'widescreen="nopanscan"', False, True),
            ("nolb", 'widescreen="noletterbox"', True, False))

    @classmethod
    def setUpClass(cls):
        cls.tmp = t = tempfile.mkdtemp(prefix="vtskit-wide-")
        cls.menu_mpg, cls.a = os.path.join(t, "menu.mpg"), os.path.join(t, "a.mpg")
        encode(cls.menu_mpg, seconds=4, aspect="16:9")
        encode(cls.a, seconds=3, aspect="16:9")
        spu_xml(os.path.join(t, "wide.xml"), t, RECTS, "w")
        cls.lb_rects = [menu.letterbox_rect(r, 480) for r in RECTS]
        spu_xml(os.path.join(t, "lb.xml"), t, cls.lb_rects, "l")
        wide = os.path.join(t, "wide.mpg")
        spumux(cls.menu_mpg, wide, 0, os.path.join(t, "wide.xml"))
        both = os.path.join(t, "both.mpg")
        spumux(wide, both, 1, os.path.join(t, "lb.xml"))
        cls.discs = {}
        for name, attrs, pan_scan, letterbox in cls.WAYS:
            streams = ('<subpicture><stream id="0" mode="widescreen"/><stream id="1" mode="letterbox"/>'
                       '</subpicture>') if letterbox else ""
            dvdauthor(os.path.join(t, f"{name}.xml"), f'''<dvdauthor dest="{t}/{name}">
 <vmgm><menus><video format="ntsc" aspect="16:9" {attrs}/>{streams}
   <pgc entry="title"><vob file="{both if letterbox else wide}"/>
     <button name="b1">jump title 1;</button><button name="b2">jump title 1;</button><post>jump cell 1;</post></pgc></menus></vmgm>
 <titleset><menus><video format="ntsc" aspect="16:9" {attrs}/>{streams}
   <pgc entry="root"><vob file="{both if letterbox else wide}"/>
     <button name="b1">jump title 1;</button><button name="b2">jump title 1;</button><post>jump cell 1;</post></pgc></menus>
  <titles><video format="ntsc" aspect="16:9" {attrs}/><pgc><vob file="{cls.a}"/></pgc></titles></titleset>
</dvdauthor>''')
            mine = os.path.join(t, f"mine-{name}")
            loop = vm.assemble([vm.link_cn(1)])
            ts = titleset.write(mine, 1, [Title(cls.a)], pan_scan=pan_scan, letterbox=letterbox, menus=[
                Menu(cls.menu_mpg, two_buttons(vm.jump_vts_tt(1).encode(), vm.jump_vts_tt(1).encode()),
                     pre=HL, post=loop, entry="root")])
            vmg.write(mine, [ts], pan_scan=pan_scan, letterbox=letterbox, menus=[
                Menu(cls.menu_mpg, two_buttons(vm.jump_tt(1).encode(), vm.jump_tt(1).encode()),
                     pre=HL, post=loop, entry="title")])
            cls.discs[name] = (mine, os.path.join(t, name, "VIDEO_TS"))

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_highlight_as_dvdauthor(self):
        for name, (mine, theirs) in self.discs.items():
            for vob in ("VTS_01_0.VOB", "VIDEO_TS.VOB"):
                a, b = read(os.path.join(mine, vob)), read(os.path.join(theirs, vob))
                self.assertEqual(navs(a), navs(b), (name, vob))
                for s in navs(a):
                    o = s * 2048 + 0x2D
                    self.assertEqual(a[o + 0x60:o + 0x316], b[o + 0x60:o + 0x316], f"{name} {vob} HLI at {s}")
                    self.assertEqual(a[o:o + 0x18], b[o:o + 0x18], f"{name} {vob} PCI_GI at {s}")
        a = read(os.path.join(self.discs["all"][0], "VTS_01_0.VOB"))
        self.assertEqual(struct.unpack_from(">H", a, 0x2D + 0x6E)[0], 0x3124)  # wide, letterbox, pan-scan

    def test_menu_tables_as_dvdauthor(self):
        for name, (mine, theirs) in self.discs.items():
            for ifo, ptr in (("VTS_01_0.IFO", 0xD0), ("VIDEO_TS.IFO", 0xC8)):
                a, b = read(os.path.join(mine, ifo)), read(os.path.join(theirs, ifo))
                self.assertEqual(menu_lu(a, ptr), menu_lu(b, ptr), (name, ifo))
                self.assertEqual(a[0x100:0x15C], b[0x100:0x15C], f"{name} {ifo}: menu attributes")
        p = pgcs(read(os.path.join(self.discs["all"][0], "VTS_01_0.IFO")), 0xD0)[0]
        self.assertEqual(p[0x1C:0x24].hex(), "8000010000000000")      # letterbox: stream 1

    def test_letterbox_overlay(self):
        # the second stream is the overlay squeezed into the letterbox band
        for name, (mine, _) in self.discs.items():
            subs = sub_streams(read(os.path.join(mine, "VTS_01_0.VOB")))
            letterbox = {n: lb for n, _, _, lb in self.WAYS}[name]
            self.assertEqual(sorted(subs), [0x20, 0x21] if letterbox else [0x20], name)
            if letterbox:
                _, pixels, _ = spu.decode(subs[0x21])
                lit = {k for k, v in pixels.items() if v}
                want = {(x, y) for x0, y0, x1, y1 in self.lb_rects for x in range(x0, x1) for y in range(y0, y1)}
                self.assertEqual(lit, want)

    @unittest.skipUnless(LIBDVDNAV, "needs libdvdnav")
    def test_buttons_under_libdvdnav(self):
        # (libdvdnav draws the wide group: a player on a 16:9 set)
        with dvdnav_sim.DvdSim(self.discs["all"][0], LIBDVDNAV) as d:
            d.wait_menu()
            self.assertEqual((d.domain(), d.button_count()), ("vmgm", 2))
            self.assertEqual([d.highlight_area(n) for n in (1, 2)], list(RECTS))
            self.assertEqual(d.move("down"), 2)
            d.activate()
            self.assertEqual(d.wait_title(), (1, 1))
            d.menu_key()
            self.assertEqual(d.wait_menu(), 1)
            self.assertEqual((d.domain(), d.button_count()), ("vtsm", 2))


@unittest.skipUnless(shutil.which("ffmpeg"), "needs ffmpeg")
class TestUnchanged(unittest.TestCase):
    """A menu that sets none of the new fields is written as 0.4.2 wrote it
    (checked byte for byte against 0.4.2 when this was made): one
    subpicture stream, one button group of the normal type for a 4:3 menu,
    no Return target, no still; and setting a field changes only its own
    bytes."""

    @classmethod
    def setUpClass(cls):
        cls.tmp = t = tempfile.mkdtemp(prefix="vtskit-same-")
        cls.mpg, cls.a = os.path.join(t, "menu.mpg"), os.path.join(t, "a.mpg")
        encode(cls.mpg, seconds=3)
        encode(cls.a, seconds=2)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def disc(self, name, **new):
        folder = os.path.join(self.tmp, name)
        m = Menu(self.mpg, two_buttons(vm.jump_vts_tt(1).encode(), vm.link_pgcn(2).encode()),
                 cells=(0, 1.5), post=vm.assemble([vm.link_cn(2)]), entry="root", **new)
        ts = titleset.write(folder, 1, [Title(self.a)], menus=[m, Menu(self.mpg), Menu(None)])
        vmg.write(folder, [ts])
        return read(os.path.join(folder, "VTS_01_0.IFO")), read(os.path.join(folder, "VTS_01_0.VOB"))

    def test_as_before(self):
        ifo, vob = self.disc("plain")
        self.assertEqual(sorted(sub_streams(vob)), [0x20])
        for s in navs(vob):
            mode = struct.unpack_from(">H", vob, s * 2048 + 0x2D + 0x6E)[0]
            self.assertIn(mode, (0x1000, 0))                          # (the buttonless menu: none)
        for p in pgcs(ifo, 0xD0):
            self.assertEqual(p[0x9C:0xA4], bytes(8))
            self.assertEqual([c[2] for c in cells(p)], [0] * p[3])
        self.assertEqual(self.disc("explicit", still=None, up=0), (ifo, vob))
        # a still and a Return target change their bytes alone
        ifo2, vob2 = self.disc("both", still="infinite", up=2)
        self.assertEqual(vob2, vob)
        diff = [i for i, (x, y) in enumerate(zip(ifo, ifo2)) if x != y]
        lu = struct.unpack_from(">I", ifo, 0xD0)[0] * 2048 + 16
        first = lu + struct.unpack_from(">I", ifo, lu + 12)[0]
        last_cell = first + struct.unpack_from(">H", ifo, first + 0xE8)[0] + 24 + 2
        self.assertEqual(diff, [first + 0xA1, last_cell])           # GoUp PGCN's low byte, the still

@unittest.skipUnless(TOOLS_OK, "needs ffmpeg, dvdauthor and spumux")
class TestSingleGroup(unittest.TestCase):
    """A 16:9 menu opted out of the letterbox and pan-scan buttons
    (`letterbox_buttons=False`) is written as 0.4.2 wrote it: one button
    group of the normal type, up to 36 buttons, no letterbox stream, the
    program chain's entry naming the wide stream for every display
    (checked byte for byte against 0.4.2, a 24-button menu every way of
    showing it, when this was made). Beside a menu with letterbox buttons,
    each program chain names its own streams, as dvdauthor does given a
    domain with a letterbox stream and a menu whose VOB has none."""

    RECTS24 = [(40 + 170 * (k % 4), 40 + 60 * (k // 4), 200 + 170 * (k % 4), 80 + 60 * (k // 4))
               for k in range(24)]

    @classmethod
    def setUpClass(cls):
        cls.tmp = t = tempfile.mkdtemp(prefix="vtskit-single-")
        cls.menu_mpg, cls.a = os.path.join(t, "menu.mpg"), os.path.join(t, "a.mpg")
        encode(cls.menu_mpg, seconds=3, aspect="16:9")
        encode(cls.a, seconds=2, aspect="16:9")
        loop = vm.assemble([vm.link_cn(1)])
        title1 = vm.jump_vts_tt(1).encode()
        many = [Button(r, title1) for r in cls.RECTS24]
        # a mixed domain: the root menu with letterbox buttons, a second of
        # 24 buttons in one group; the VMG's title menu in one group alone
        cls.mixed = os.path.join(t, "mixed")
        ts = titleset.write(cls.mixed, 1, [Title(cls.a)], menus=[
            Menu(cls.menu_mpg, two_buttons(title1, vm.link_pgcn(2).encode()), pre=HL, post=loop, entry="root"),
            Menu(cls.menu_mpg, many, post=loop, letterbox_buttons=False)])
        vmg.write(cls.mixed, [ts], menus=[
            Menu(cls.menu_mpg, two_buttons(vm.jump_tt(1).encode(), vm.jump_tt(1).encode()), pre=HL,
                 post=loop, entry="title", letterbox_buttons=False)])
        # dvdauthor: the same domain, the second menu's VOB with spumux's
        # wide stream only
        spu_xml(os.path.join(t, "wide.xml"), t, RECTS, "w")
        spu_xml(os.path.join(t, "lb.xml"), t, [menu.letterbox_rect(r, 480) for r in RECTS], "l")
        wide, both = os.path.join(t, "wide.mpg"), os.path.join(t, "both.mpg")
        spumux(cls.menu_mpg, wide, 0, os.path.join(t, "wide.xml"))
        spumux(wide, both, 1, os.path.join(t, "lb.xml"))
        b = '<button name="b1">jump title 1;</button><button name="b2">jump menu 2;</button>'
        dvdauthor(os.path.join(t, "dvd.xml"), f'''<dvdauthor dest="{t}/dvd"><vmgm/>
 <titleset><menus><video format="ntsc" aspect="16:9"/>
   <subpicture><stream id="0" mode="widescreen"/><stream id="1" mode="letterbox"/></subpicture>
   <pgc entry="root"><vob file="{both}"/>{b}<post>jump cell 1;</post></pgc>
   <pgc><vob file="{wide}"/>{b}<post>jump cell 1;</post></pgc></menus>
  <titles><video format="ntsc" aspect="16:9"/><pgc><vob file="{cls.a}"/></pgc></titles></titleset>
</dvdauthor>''')
        cls.theirs = os.path.join(t, "dvd", "VIDEO_TS")

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_one_group(self):
        ifo, vob = (read(os.path.join(self.mixed, n)) for n in ("VTS_01_0.IFO", "VTS_01_0.VOB"))
        root, second = pgcs(ifo, 0xD0)[:2]
        self.assertEqual(root[0x1C:0x24].hex(), "8000010000000000")    # names the letterbox stream
        self.assertEqual(second[0x1C:0x24].hex(), "8000000000000000")  # 0.4.2's: the wide stream
        self.assertEqual(struct.unpack_from(">H", ifo, 0x154)[0], 1)    # one subpicture stream counted
        # the second menu's VOB: one stream, one normal group of 24 buttons
        start = struct.unpack_from(">I", cells(second)[0], 8)[0]
        end = struct.unpack_from(">I", cells(second)[0], 20)[0]
        part = vob[start * 2048:(end + 1) * 2048]
        self.assertEqual(sorted(sub_streams(part)), [0x20])
        self.assertEqual(sorted(sub_streams(vob[:start * 2048])), [0x20, 0x21])
        for s in navs(part):
            o = s * 2048 + 0x2D + 0x60
            self.assertEqual(struct.unpack_from(">HBB", part, o + 0x0E), (0x1000, 0, 24))
        vmg_ifo, vmg_vob = (read(os.path.join(self.mixed, n)) for n in ("VIDEO_TS.IFO", "VIDEO_TS.VOB"))
        self.assertEqual(pgcs(vmg_ifo, 0xC8)[0][0x1C:0x24].hex(), "8000000000000000")
        self.assertEqual(sorted(sub_streams(vmg_vob)), [0x20])
        self.assertEqual(struct.unpack_from(">H", vmg_vob, 0x2D + 0x6E)[0], 0x1000)

    def test_entries_as_dvdauthor(self):
        mine, theirs = (pgcs(read(os.path.join(f, "VTS_01_0.IFO")), 0xD0)[:2] for f in (self.mixed, self.theirs))
        self.assertEqual([p[0x1C:0x24] for p in mine], [p[0x1C:0x24] for p in theirs])
        a, b = (read(os.path.join(f, "VTS_01_0.IFO")) for f in (self.mixed, self.theirs))
        self.assertEqual(a[0x100:0x15C], b[0x100:0x15C])               # the menu attributes

    def test_limits(self):
        thirty_six = [Button((10 * k, 0, 10 * k + 8, 8), bytes(8)) for k in range(36)]
        menu.check(Menu("x", thirty_six, letterbox_buttons=False), 720, 480)
        with self.assertRaisesRegex(VtsError, "at most 36"):
            menu.check(Menu("x", thirty_six + thirty_six[:1], letterbox_buttons=False), 720, 480)
        with self.assertRaisesRegex(VtsError, "letterbox_buttons"):
            menu.check(Menu("x", letterbox_buttons=None), 720, 480)
        self.assertTrue(Menu("x").letterbox_buttons)                    # the default: 0.5.0's groups

    @unittest.skipUnless(LIBDVDNAV, "needs libdvdnav")
    def test_mixed_domain_plays(self):
        with dvdnav_sim.DvdSim(self.mixed, LIBDVDNAV) as d:
            d.wait_menu()
            self.assertEqual((d.domain(), d.button_count()), ("vmgm", 2))
            d.activate(1)
            self.assertEqual(d.wait_title(), (1, 1))
            d.menu_key()
            self.assertEqual(d.wait_menu(), 1)
            self.assertEqual(d.button_count(), 2)
            self.assertEqual([d.highlight_area(n) for n in (1, 2)], list(RECTS))
            d.activate(2)                                               # the one-group menu
            self.assertEqual(d.wait_menu(), 2)
            self.assertEqual(d.button_count(), 24)
            self.assertEqual(d.highlight_area(24), self.RECTS24[23])
            d.activate(24)
            self.assertEqual(d.wait_title(), (1, 1))


if __name__ == "__main__":
    unittest.main()
