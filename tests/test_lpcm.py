"""LPCM of 24 bits and of 96 kHz (vtskit 0.6.0): the IFO's audio attributes
take the quantization and sample rate from the stream's LPCM packets, as
dvdauthor writes them, where 0.5.1 wrote 16 bits at 48 kHz for every LPCM
stream. The title is checked byte for byte against dvdauthor's and played
with libdvdnav."""

import os
import shutil
import tempfile
import unittest

from vtskit import VtsError, ps, titleset
from vtskit.titleset import Audio, Title

from .test_titleset import LIBDVDNAV, TOOLS_OK, author, encode, read

try:
    from . import dvdnav_sim
except Exception:  # pragma: no cover
    dvdnav_sim = None


def pcm_dvd(bits, rate=48000):
    """ffmpeg's options for stereo LPCM of `bits` (16 or 24) at `rate`:
    pcm_dvd makes 24 bits from s32 samples."""
    return ("-c:a", "pcm_dvd", "-sample_fmt", "s32" if bits == 24 else "s16",
            "-ar", str(rate), "-ac", "2")


@unittest.skipUnless(TOOLS_OK, "needs ffmpeg and dvdauthor")
class TestLpcmAgainstDvdauthor(unittest.TestCase):
    def setUp(self):
        self.tmp = tempfile.mkdtemp(prefix="vtskit-lpcm-")
        self.addCleanup(shutil.rmtree, self.tmp, True)

    def build(self, audio):
        """(dvdauthor's VIDEO_TS, vtskit's titleset folder, its Titleset)
        for one title of the LPCM ffmpeg makes with options `audio`, the
        IFOs and VOBs checked to be the same byte for byte."""
        mpg = os.path.join(self.tmp, "a.mpg")
        encode(mpg, seconds=6, audio=audio)
        theirs = author(self.tmp, "ntsc", "", '<audio lang="en"/>', [(mpg, "0,3")])
        mine = os.path.join(self.tmp, "mine")
        ts = titleset.write(mine, 1, [Title(mpg, (0, 3), (Audio("en", 2),))])
        a = read(os.path.join(mine, "VTS_01_0.IFO"))
        b = read(os.path.join(theirs, "VTS_01_0.IFO"))
        self.assertEqual(a[0x204:0x206].hex(), b[0x204:0x206].hex(), "audio attributes")
        self.assertEqual(a, b)
        for name in ts.files:
            if name.endswith(".VOB"):
                self.assertEqual(read(os.path.join(mine, name)), read(os.path.join(theirs, name)), name)
        return theirs, mine, ts

    def test_24_bits_48khz(self):
        # LPCM (4) with a language; 24 bits (2 << 6), 48 kHz (0), stereo (1)
        _, mine, ts = self.build(pcm_dvd(24))
        self.assertEqual(read(os.path.join(mine, "VTS_01_0.IFO"))[0x204:0x206], bytes((0x84, 0x81)))
        self.assertEqual(ts.attributes[0x104:0x106], bytes((0x84, 0x81)))    # as the VMG copies them

    def test_24_bits_96khz(self):
        # 96 kHz: 1 << 4
        _, mine, _ = self.build(pcm_dvd(24, 96000))
        self.assertEqual(read(os.path.join(mine, "VTS_01_0.IFO"))[0x204:0x206], bytes((0x84, 0x91)))

    def test_16_bits_48khz_unchanged(self):
        # the byte 0.5.1 wrote for every LPCM stream, for 16-bit LPCM in
        # oncemore's frames of 80 samples
        _, mine, _ = self.build(("-c:a", "pcm_s16be", "-ac", "2", "-af", "asetnsamples=n=80"))
        self.assertEqual(read(os.path.join(mine, "VTS_01_0.IFO"))[0x204:0x206], bytes((0x84, 0x01)))

    @unittest.skipUnless(LIBDVDNAV, "needs libdvdnav")
    def test_24_bits_under_libdvdnav(self):
        # dvdauthor's VMG with vtskit's titleset: libdvdnav reports the
        # stream as stereo LPCM, and the attributes dvdnav_get_audio_attr
        # gives for it are those it gives for dvdauthor's own disc (the
        # structure is compared whole, not interpreted)
        theirs, mine, ts = self.build(pcm_dvd(24))
        disc = os.path.join(self.tmp, "disc", "VIDEO_TS")
        shutil.copytree(theirs, disc)
        for name in ts.files:
            shutil.copy(os.path.join(mine, name), os.path.join(disc, name))
        seen = {}
        for name, folder in (("mine", disc), ("theirs", theirs)):
            with dvdnav_sim.DvdSim(folder, LIBDVDNAV) as d:
                self.assertEqual(d.wait_title(), (1, 1))
                self.assertEqual(d.audio_format(0), dvdnav_sim.AUDIO_LPCM)
                self.assertEqual(d.audio_channels(0), 2)
                self.assertEqual(d.audio_lang(0), "en")
                seen[name] = d.audio_attr(0)
        self.assertEqual(seen["mine"], seen["theirs"])


class TestLpcmFormat(unittest.TestCase):
    class Stream:
        def __init__(self, lpcm):
            self.audio = {(0xBD, 0xA0): []}
            self.lpcm = lpcm

    def test_format_byte(self):
        # dvdinfo lpcm.html: quantisation, sample frequency, reserved, channels - 1
        self.assertEqual(ps.lpcm_format(0x01), (16, 48000, 2))
        self.assertEqual(ps.lpcm_format(0x45), (20, 48000, 6))
        self.assertEqual(ps.lpcm_format(0x81), (24, 48000, 2))
        self.assertEqual(ps.lpcm_format(0x90), (24, 96000, 1))
        for reserved in (0xC1, 0x21, 0x31):
            with self.assertRaisesRegex(VtsError, "reserved"):
                ps.lpcm_format(reserved)

    def test_attribute_bytes(self):
        for fmt, second in ((0x01, 0x01), (0x41, 0x41), (0x81, 0x81), (0x91, 0x91), (0x11, 0x11),
                            (0x8F, 0x81)):        # the reserved bit and the packets' channels are not taken
            n, attrs = titleset._audio_attributes(self.Stream({0xA0: {fmt}}), (Audio("en", 2),))
            self.assertEqual((n, attrs[:2]), (1, bytes((0x84, second))), hex(fmt))

    def test_refused(self):
        with self.assertRaisesRegex(VtsError, "changes its format"):
            titleset._audio_attributes(self.Stream({0xA0: {0x01, 0x81}}), ())
        with self.assertRaisesRegex(VtsError, "reserved"):
            titleset._audio_attributes(self.Stream({0xA0: {0xC1}}), ())


if __name__ == "__main__":
    unittest.main()
