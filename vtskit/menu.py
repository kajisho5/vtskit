"""Menus: a program chain of a menu domain with its buttons.

A menu is a VOB like a title's, with a subpicture overlay (vtskit.spu)
drawn where the buttons light up, and the highlight information (HLI) of
every navigation pack's PCI (https://dvdnav.mplayerhq.hu/dvdinfo/pci_pkt.html)
saying where each button is, which button each arrow key leads to, and the
command a button runs. The colours come from the program chain's palette:
entry 0 is the highlight (a button selected), entry 1 the selection (a
button activated), as dvdauthor and spumux arrange them; the overlay is
invisible until a button is selected. A menu may instead show its buttons
in a `normal` colour all the time (spumux's `image`): then the palette is
normal, highlight, selection, and the overlay draws palette 0.

An overlay may use the pixel codes 2 and 3 as well, each with its own
colours (`emphasis`): a button's letters in one colour inside a frame in
another, or a part of the frame that is there in one state only, so that it
is thinner selected than not. A pixel's code says which of the four entries
of each state's colours it takes: the unit's own (dvdinfo spu.html, SET_COLOR
and SET_CONTR) while the button is not selected, and the two halves of its
colour table (pci_pkt.html, SL_COLI) while it is selected and activated.
Their colours follow the others in the palette; a menu without `emphasis` is
written as it was before 1.1.0.

A menu without a stream is a program chain of commands alone (its `pre`
runs and leaves), as dvdauthor writes a `<pgc>` without a `<vob>`.

A title may carry buttons too, over a stretch of it (TitleButtons): their
overlay is a forced subpicture shown for the stretch (`TitleButtons.cue`,
added to the title's stream with vtskit.subtitles.mux), and the HLI is in
the navigation packs of the VOBUs that play during the stretch, with the
stretch's start and end as its start time (hli_s_ptm), end time (hli_e_ptm)
and the end of the user's selection (btn_sl_e_ptm: "ignore user after
this", dvdinfo); the other VOBUs have none (hli_ss 0: "no highlight
information for this VOBU"). dvdauthor gives a title's buttons the whole
title instead: the HLI in every VOBU, from the first picture, never ending,
which is what a stretch without an end writes.

From dvdauthor's output: the HLI is repeated whole in every VOBU
(HLI_SS 1), its start time is the menu's first picture, its end times are
0xFFFFFFFF (never), the buttons form one group of the normal kind, every
button uses colour table 1, and in that table only the pattern code (1) is
coloured: palette 0 and opaque when selected, palette 1 and opaque when
activated.

A menu may hold its last picture instead of ending (`still`): the still
time of its last cell, the third byte of the cell's playback information
(dvdinfo pgc.html, "cell still time"), which is where dvdauthor writes
`<vob pause="...">` (255: until the viewer acts); its buttons stay active
meanwhile. The program chain's own still time (dvdinfo: byte 0xA2 of the
program chain) is not used: dvdauthor writes `<pgc pause>` at 0xA3, which
dvdinfo calls the playback mode, so the two sources disagree there. A menu
may name the menu the Return key leads to (`up`), as the program chain's
"goup PGCN" (dvdinfo pgc.html); dvdauthor writes none.

A 16:9 menu with buttons is shown wide on a 16:9 set, and letterboxed or
panned and scanned on a 4:3 one. dvdinfo's btn_md says the buttons come in
up to three groups, each of a type "(normal, lb, p/s)"; the rest is from
dvdauthor's output for a 16:9 menu: one group for every way of showing the
picture the video attributes permit, wide (type 1), letterbox (2) and
pan-scan (4), in that order; the 36 button slots shared equally among them
(12 each for three groups, 18 for two), each group's buttons numbered from
1 within it; a group's buttons from the subpicture stream made for it, the
wide stream's where there is none. vtskit writes a second subpicture
stream for the letterboxed picture (sub-stream 0x21): the overlay squeezed
into the band a 4:3 set shows (the middle three quarters of the lines),
and the letterbox group's buttons squeezed the same way; the program
chain's subpicture entry names it for letterbox (`80 00 01 00`, as
dvdauthor writes it given a stream of mode "letterbox"). The pan-scan
group repeats the wide buttons, as dvdauthor writes it without a pan-scan
stream. A 4:3 menu keeps one group of the normal type, and so does a
16:9 menu with `letterbox_buttons` False (as 0.4.2 wrote every menu: up
to 36 buttons, no letterbox stream, its program chain's subpicture entry
naming the wide stream for every display); dvdauthor writes no such 16:9
menu, but given a 16:9 menu whose VOB has no letterbox stream in a domain
that declares one, it names none in that program chain's entry
(`80 00 00 00`), as vtskit does.
"""

import struct
from dataclasses import dataclass, field

from . import spu, subtitles
from .errors import VtsError

YELLOW, RED = (0xD2, 0x92, 0x10), (0x52, 0xF0, 0x5A)      # Y, Cr, Cb


@dataclass
class Button:
    """A button: its rectangle (x0, y0, x1, y1 in the picture, x1 and y1 the
    last column and line + 1), the command it runs (8 bytes), the buttons
    (numbers, from 1) the arrow keys lead to (default: itself), and whether
    it runs as soon as it is selected (`auto`)."""
    rect: tuple
    command: bytes
    up: int = 0
    down: int = 0
    left: int = 0
    right: int = 0
    auto: bool = False


@dataclass
class Menu:
    """A menu: its program stream (ffmpeg -f dvd, no subpictures), its
    buttons, the overlay of pixel codes lighting up the buttons (code 1
    where a button shows when selected; by default the buttons' rectangles),
    the highlight and selection colours (Y, Cr, Cb, and a contrast 0-15,
    15 if left out), the colour the buttons show in otherwise (None: they
    show nothing), the colours of the overlay's pixel codes 2 and 3
    (`emphasis`: for code 2, then for code 3, its (normal, highlight,
    selection) colours as above, None in a state it does not show in),
    where its cells start (seconds, as a title's chapters; a
    loop point), its commands, and which remote key it answers (`entry`:
    "title" in the VMG; "root", "subpicture", "audio", "angle" or "ptt" in
    a titleset; None for a menu reached by commands). `stream` None: a
    program chain of commands only, without pictures or buttons."""
    stream: str | None
    buttons: list = field(default_factory=list)
    overlay: object = None
    highlight: tuple = YELLOW
    select: tuple = RED
    normal: tuple | None = None
    cells: tuple = (0.0,)
    pre: tuple = ()
    post: tuple = ()                # none: Exit, as dvdauthor writes a menu without post commands
    entry: str | None = None
    first_button: int = 0          # the button selected when the menu shows (0: the player's choice)
    button_offset: int = 0         # added to a number key's digit to pick a button
    uops: int = 0                  # user operations the menu forbids (bit n: vtskit.vm.UOP_*)
    still: int | str | None = None  # hold the last picture: seconds 1-254, or 255 / "infinite"; None: no still
    up: int = 0                    # the menu (number in its domain, from 1) the Return key leads to; 0: none
    letterbox_buttons: bool = True  # False: a 16:9 menu keeps one normal button group and no letterbox stream (0.4.2)
    emphasis: tuple = ()           # the colours of the overlay's codes 2 and 3: (normal, highlight, selection) each


@dataclass
class TitleButtons:
    """Buttons over a stretch of a title: from `start` to `end` (seconds
    from the title's first picture; `end` None: to the end, the buttons
    never taken off), the buttons, the entries of the title's palette
    (0-15) and contrasts (0-15) drawing a button selected (`highlight`) and
    activated (`select`) as (entry, contrast), the entry and contrast the
    buttons show in otherwise (`normal`; None: nothing), the overlay (code
    1 where a button lights up; by default the buttons' rectangles), the
    button selected when they show (0: the player's choice) and the number
    added to a number key's digit."""
    start: float
    end: float | None
    buttons: list
    highlight: tuple
    select: tuple
    normal: tuple | None = None
    overlay: object = None
    first_button: int = 0
    button_offset: int = 0

    def cue(self, width, height, length=None):
        """The overlay as a subtitle cue for vtskit.subtitles.mux: forced
        (shown with subtitles off), from `start` to `end` (or `length`
        seconds, the title's, for buttons without an end), transparent or
        in the normal colour."""
        end = self.end if self.end is not None else length
        if end is None:
            raise VtsError("buttons without an end: give the title's length")
        o = self.overlay if self.overlay is not None else \
            spu.Overlay.from_rects(width, height, [b.rect for b in self.buttons])
        if (o.width, o.height) != (width, height):
            raise VtsError("the overlay is not the picture's size")
        box = o.bounds()
        if box is None:
            raise VtsError("the overlay is blank")
        x0, y0, x1, y1 = box
        crop = b"".join(o.pixels[y * width + x0:y * width + x1 + 1] for y in range(y0, y1 + 1))
        entry, contrast = self.normal if self.normal is not None else (0, 0)
        return subtitles.Cue(self.start, end, spu.Overlay(x1 - x0 + 1, y1 - y0 + 1, crop), x0, y0,
                             colours=(0, entry, 0, 0), contrasts=(0, contrast, 0, 0), forced=True)

    def hli(self, s_ptm, e_ptm):
        """The highlight information shown from `s_ptm` to `e_ptm` (the
        stretch's start and end in the VOB's time)."""
        return _hli(self.buttons, s_ptm, e_ptm, self.button_offset, self.first_button,
                    [self.highlight], [self.select])


def check_title_buttons(tb, width, height, what):
    """Refuse buttons a title cannot carry."""
    for name, pair in (("highlight", tb.highlight), ("selection", tb.select), ("normal", tb.normal)):
        if pair is None and name == "normal":
            continue
        if len(pair) != 2 or not all(isinstance(v, int) and 0 <= v <= 15 for v in pair):
            raise VtsError(f"{what}: the {name} is (palette entry 0-15, contrast 0-15)")
    if tb.start < 0 or tb.end is not None and tb.end <= tb.start:
        raise VtsError(f"{what}: buttons from {tb.start} to {tb.end} s")
    if not tb.buttons:
        raise VtsError(f"{what}: no buttons")
    _check_buttons(tb.buttons, tb.first_button, tb.button_offset, width, height)


ENTRY_TYPES = {"title": 2, "root": 3, "subpicture": 4, "audio": 5, "angle": 6, "ptt": 7}
ENTRY_FLAGS = {"title": 0x80, "root": 0x80, "subpicture": 0x40, "audio": 0x20, "angle": 0x10, "ptt": 0x08}


def _colour(c, what):
    """(Y, Cr, Cb), contrast of a colour given as 3 or 4 numbers."""
    if len(c) not in (3, 4) or not all(isinstance(v, int) for v in c):
        raise VtsError(f"the {what} colour is (Y, Cr, Cb) or (Y, Cr, Cb, contrast)")
    contrast = c[3] if len(c) == 4 else 15
    if not 0 <= contrast <= 15:
        raise VtsError(f"the {what} colour's contrast is 0 to 15")
    return tuple(c[:3]), contrast


def check(menu, width, height):
    if menu.stream is None and menu.buttons:
        raise VtsError("a menu without a stream has no buttons")
    if len(menu.buttons) > 36:
        raise VtsError(f"{len(menu.buttons)} buttons (a menu has at most 36)")
    _colour(menu.highlight, "highlight")
    _colour(menu.select, "selection")
    if menu.normal is not None:
        _colour(menu.normal, "normal")
    _drawn(menu)
    if menu.entry is not None and menu.entry not in ENTRY_TYPES:
        raise VtsError(f"{menu.entry!r} is not a menu entry kind")
    still_time(menu)
    if not isinstance(menu.letterbox_buttons, bool):
        raise VtsError("letterbox_buttons is True or False")
    if not isinstance(menu.up, int) or menu.up < 0:
        raise VtsError(f"up {menu.up!r}: a menu's number in its domain, or 0 for none")
    _check_buttons(menu.buttons, menu.first_button, menu.button_offset, width, height)


def _check_buttons(buttons, first_button, button_offset, width, height):
    if len(buttons) > 36:
        raise VtsError(f"{len(buttons)} buttons (at most 36)")
    for n, b in enumerate(buttons, 1):
        x0, y0, x1, y1 = b.rect
        if not (0 <= x0 < x1 <= width and 0 <= y0 < y1 <= height):
            raise VtsError(f"button {n}: {b.rect} is not inside {width}x{height}")
        if len(b.command) != 8:
            raise VtsError(f"button {n}: a command is 8 bytes")
        for k in (b.up, b.down, b.left, b.right):
            if not 0 <= k <= len(buttons):
                raise VtsError(f"button {n} points at button {k}, which is not there")
    if not 0 <= first_button <= len(buttons):
        raise VtsError(f"first button {first_button}: there are {len(buttons)}")
    if not 0 <= button_offset <= 255:
        raise VtsError("the button offset is 0 to 255")


def still_time(menu):
    """The still time of the menu's last cell: 0 (none), 1-254 seconds, or
    255 (until the viewer acts)."""
    s = menu.still
    if s is None:
        return 0
    if s == "infinite":
        return 0xFF
    if isinstance(s, bool) or not isinstance(s, int) or not 1 <= s <= 255:
        raise VtsError(f"a menu still of {s!r}: 1 to 254 seconds, or 255 / \"infinite\"")
    return s


GROUP_WIDE, GROUP_LETTERBOX, GROUP_PAN_SCAN = 1, 2, 4      # btn_md group types (dvdauthor's)


def groups(wide, letterbox, pan_scan):
    """The button groups' types: none for a 4:3 menu (one group of the
    normal type), else wide and each other display the attributes permit.
    (A 16:9 picture forbidden both letterbox and pan-scan is not something
    dvdauthor writes; it keeps the one normal group.)"""
    if not wide or not (letterbox or pan_scan):
        return ()
    return (GROUP_WIDE,) + ((GROUP_LETTERBOX,) if letterbox else ()) + ((GROUP_PAN_SCAN,) if pan_scan else ())


def _letterbox_line(y, height):
    """The first line of the letterboxed picture at or below line `y` of
    the full one: a 16:9 picture letterboxed on a 4:3 set takes three
    quarters of the lines, with a band of an eighth above and below."""
    return height // 8 + -(-3 * y // 4)


def letterbox_rect(rect, height):
    """A button's rectangle on the letterboxed picture (at least a line)."""
    x0, y0, x1, y1 = rect
    a, b = _letterbox_line(y0, height), _letterbox_line(y1, height)
    return (x0, a, x1, max(b, a + 1))


def letterbox_overlay(o):
    """An overlay squeezed into the letterbox band: line j of the band
    shows line 4j/3 of the picture (the lines `letterbox_rect` keeps)."""
    w, h = o.width, o.height
    top, lines = h // 8, h - 2 * (h // 8)
    pixels = bytearray(w * h)
    for j in range(lines):
        src = 4 * j // 3
        if src < h:
            pixels[(top + j) * w:(top + j + 1) * w] = o.pixels[src * w:(src + 1) * w]
    return spu.Overlay(w, h, bytes(pixels))


def overlay(menu, width, height):
    """The menu's overlay: as given, or its buttons' rectangles."""
    if menu.overlay is not None:
        if (menu.overlay.width, menu.overlay.height) != (width, height):
            raise VtsError("the overlay is not the picture's size")
        return menu.overlay
    return spu.Overlay.from_rects(width, height, [b.rect for b in menu.buttons])


def _drawn(menu):
    """The palette's colours, and what the overlay's codes 1, 2 and 3 are
    drawn with, a (palette entry, contrast) each, while a button is not
    selected, selected, and activated."""
    if len(menu.emphasis) > 2 or any(len(c) != 3 for c in menu.emphasis):
        raise VtsError("the emphasis is up to two of (normal, highlight, selection)")
    given = [None if menu.normal is None else _colour(menu.normal, "normal"),
             _colour(menu.highlight, "highlight"), _colour(menu.select, "selection")]
    colours, states = [], []
    for c in given:
        states.append([(0, 0) if c is None else (len(colours), c[1])])
        if c is not None:
            colours.append(c[0])
    for code in menu.emphasis:
        for state, c in zip(states, code):
            if c is None:
                state.append((0, 0))
                continue
            colour, contrast = _colour(c, "emphasis")
            if colour not in colours:
                colours.append(colour)
            state.append((colours.index(colour), contrast))
    return colours, states


def palette(menu):
    """The program chain's colours: the normal colour if any, then the
    highlight and the selection, then those of the emphasis that are not
    there yet; none for a menu without buttons."""
    return tuple(_drawn(menu)[0]) if menu.buttons else ()


def unit(menu, width, height, letterbox=False):
    """The menu's subpicture unit: the overlay, shown in the normal colours
    or not at all; `letterbox`: squeezed for the letterboxed picture."""
    o = overlay(menu, width, height)
    if letterbox:
        o = letterbox_overlay(o) if menu.overlay is not None else spu.Overlay.from_rects(
            width, height, [letterbox_rect(b.rect, height) for b in menu.buttons])
    entries, contrasts = _codes(_drawn(menu)[1][0])
    return spu.encode(o, colours=entries, contrasts=contrasts)


def _codes(drawn):
    """The palette entries and the contrasts of the four pixel codes: the
    background shows nothing, nor does a code that is not in `drawn`."""
    four = [(0, 0), *drawn] + [(0, 0)] * (3 - len(drawn))
    return tuple(e for e, _ in four), tuple(c for _, c in four)


def hli(menu, s_ptm, kinds=(), height=None):
    """The highlight information of the menu's navigation packs (the PCI
    from 0x60 to 0x316), shown from `s_ptm`, the menu's first picture;
    `kinds`: the button groups of a 16:9 menu (`groups`), `height` its
    picture's lines."""
    _, selected, activated = _drawn(menu)[1]
    return _hli(menu.buttons, s_ptm, 0xFFFFFFFF, menu.button_offset, menu.first_button,
                selected, activated, kinds, height)


def _hli(buttons, s_ptm, e_ptm, button_offset, first_button, selected, activated, kinds=(), height=None):
    """The highlight information (PCI 0x60 to 0x316): the buttons, shown
    from `s_ptm` to `e_ptm` (hli_s_ptm, hli_e_ptm; the user's selection
    ends with them, btn_sl_e_ptm), the overlay's codes from 1 on drawn
    `selected` and `activated` with a (palette entry, contrast) each. `kinds`: the types of the button groups (none: one group of
    the normal type), each with the buttons in its share of the slots, the
    letterbox group's squeezed into the letterbox band of `height` lines."""
    out = bytearray(0x316 - 0x60)
    if not buttons:
        return bytes(out)
    mode = 0x1000
    if kinds:
        per = 36 // len(kinds)
        if len(buttons) > per:
            raise VtsError(f"{len(buttons)} buttons: a 16:9 menu shown {len(kinds)} ways has at most {per}")
        mode = len(kinds) << 12
        for g, kind in enumerate(kinds):
            mode |= kind << (8 - 4 * g)
    struct.pack_into(">HIIIHBBBBBB", out, 0, 1, s_ptm, e_ptm, e_ptm, mode,
                     button_offset, len(buttons), len(buttons), 0, first_button, 0)
    # colour table 1: selected, then activated, the palette entries of the
    # codes 3, 2, 1 and 0 and their contrasts
    out[0x16:0x1E] = bytes(v[k + 1] << 4 | v[k] for state in (selected, activated)
                           for v in _codes(state) for k in (2, 0))
    for g, kind in enumerate(kinds or (None,)):
        rects = [b.rect if kind != GROUP_LETTERBOX else letterbox_rect(b.rect, height) for b in buttons]
        _buttons(out, 0x2E + 18 * g * (36 // len(kinds or (None,))), buttons, rects)
    return bytes(out)


def _buttons(out, at, buttons, rects):
    """A group's button entries (BTN_IT) from `at`: each button's colour
    table, rectangle, auto action, neighbours (numbered within the group)
    and command."""
    for n, (b, (x0, y0, x1, y1)) in enumerate(zip(buttons, rects)):
        e = at + 18 * n
        out[e] = 1 << 6 | x0 >> 4
        out[e + 1] = (x0 & 0xF) << 4 | x1 >> 8
        out[e + 2] = x1 & 0xFF
        out[e + 3] = (0x40 if b.auto else 0) | y0 >> 4      # auto action mode 01
        out[e + 4] = (y0 & 0xF) << 4 | y1 >> 8
        out[e + 5] = y1 & 0xFF
        out[e + 6:e + 10] = bytes(k or n + 1 for k in (b.up, b.down, b.left, b.right))
        out[e + 10:e + 18] = b.command
