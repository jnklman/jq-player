#!/usr/bin/env python3
"""Builds the native frontend's fonts in this folder from pinned upstream releases.

jQ Sans is Inter with the symbols it lacks that cue titles use (box drawing such as "──", block elements, shapes,
arrows, media controls, symbols, dingbats) baked in, so every system draws them alike without font fallback (GPUI's
fallback lists don't reach bundled fonts on Windows). They come, per weight, from the first of these fonts that has
them: JetBrains Mono (its box drawing matches Inter's weights and proportions), Noto Sans Symbols (instanced at the
weight), Noto Sans Symbols 2 and Noto Sans Math (both regular only). JetBrains Mono is also bundled as it is, for
`font-mono`.

Every font loses its TrueType hinting: GPUI runs it and grid-fits sizes such as 13 px a pixel taller than the
browser draws them. The remote page (`remote/src/styles.css`) uses WOFF2 copies of these files. All sources are under the SIL Open Font License 1.1
without Reserved Font Names; jQ Sans is under it as well (jQSans-OFL.txt keeps every copyright notice).

Usage: python3 crates/jq-app/fonts/build.py (needs fontTools and Brotli: pip install fonttools brotli). Downloads into
a temporary folder, checks the files' SHA-256 and writes the fonts and licence texts next to this script, and a WOFF2
copy of each font for the remote page (`remote/src/styles.css`; the program takes the TTFs). With --woff2 it only
writes the WOFF2 copies from the TTFs that are there.
"""

import hashlib
import io
import sys
import tempfile
import urllib.request
import zipfile
from pathlib import Path

from fontTools.pens.recordingPen import DecomposingRecordingPen
from fontTools.pens.transformPen import TransformPen
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.ttLib import TTFont
from fontTools.varLib import instancer

HERE = Path(__file__).resolve().parent

GOOGLE_FONTS = "https://raw.githubusercontent.com/google/fonts/823468bd7825152bce2b8fd2cf740432ad2fce8d/ofl/"
SOURCES = {
    "inter": (
        "https://github.com/rsms/inter/releases/download/v4.1/Inter-4.1.zip",
        "9883fdd4a49d4fb66bd8177ba6625ef9a64aa45899767dde3d36aa425756b11e",
    ),
    "jetbrains": (
        "https://github.com/JetBrains/JetBrainsMono/releases/download/v2.304/JetBrainsMono-2.304.zip",
        "6f6376c6ed2960ea8a963cd7387ec9d76e3f629125bc33d1fdcd7eb7012f7bbf",
    ),
    "symbols": (
        GOOGLE_FONTS + "notosanssymbols/NotoSansSymbols%5Bwght%5D.ttf",
        "f7e7e04b4a24b6c78893d50cbfd2b2f6cae49617ab047bfef668d252adb128f7",
    ),
    "symbols2": (
        GOOGLE_FONTS + "notosanssymbols2/NotoSansSymbols2-Regular.ttf",
        "7d5fb73b7ca67a6798101741f5d280a3d016a56a197afcd4199dbb57b4b82a21",
    ),
    "math": (
        GOOGLE_FONTS + "notosansmath/NotoSansMath-Regular.ttf",
        "3f495fe933c06786e4d5f6d86b8ee70b6753a68ee3b9d87528726de0f6e2c47d",
    ),
}

# The Inter files the app uses (regular to extra bold, italics for notes) and their weights.
STYLES = {
    "Regular": 400,
    "Medium": 500,
    "SemiBold": 600,
    "Bold": 700,
    "ExtraBold": 800,
    "Italic": 400,
    "BoldItalic": 700,
}
# JetBrains Mono's weights, for itself and as the first symbol source (extra bold takes bold).
MONO_STYLES = {"Regular": 400, "Medium": 500, "SemiBold": 600, "Bold": 700}

# What jQ Sans takes from the other fonts where Inter lacks it.
RANGES = [
    (0x2190, 0x21FF),  # arrows
    (0x23E9, 0x23FA),  # media controls (⏵ ⏸ ⏹ ⏺ …)
    (0x2500, 0x259F),  # box drawing, block elements
    (0x25A0, 0x25FF),  # geometric shapes
    (0x2600, 0x26FF),  # miscellaneous symbols
    (0x2700, 0x27BF),  # dingbats
]

HINTING_TABLES = ["fpgm", "prep", "cvt ", "gasp", "hdmx", "LTSH", "VDMX"]

COPYRIGHTS = [
    "Copyright (c) 2016 The Inter Project Authors (https://github.com/rsms/inter)",
    "Copyright 2020 The JetBrains Mono Project Authors (https://github.com/JetBrains/JetBrainsMono)",
    "Copyright 2022 The Noto Project Authors (https://github.com/notofonts/symbols)",
    "Copyright 2022 The Noto Project Authors (https://github.com/notofonts/math)",
]


def fetch(key: str, folder: Path) -> bytes:
    url, digest = SOURCES[key]
    cached = folder / key
    if not cached.exists():
        with urllib.request.urlopen(url) as response:
            cached.write_bytes(response.read())
    data = cached.read_bytes()
    if hashlib.sha256(data).hexdigest() != digest:
        sys.exit(f"{url}: unexpected SHA-256")
    return data


def from_zip(archive: bytes, name: str) -> bytes:
    with zipfile.ZipFile(io.BytesIO(archive)) as opened:
        return opened.read(name)


def load(data: bytes) -> TTFont:
    # Keeps the release's timestamp, so a rebuild writes the same bytes.
    return TTFont(io.BytesIO(data), recalcTimestamp=False)


def unhinted(font: TTFont) -> TTFont:
    for tag in HINTING_TABLES:
        if tag in font:
            del font[tag]
    glyf = font["glyf"]
    for name in font.getGlyphOrder():
        glyf[name].removeHinting()
    maxp = font["maxp"]
    maxp.maxZones = 1
    for field in ("maxTwilightPoints", "maxStorage", "maxFunctionDefs", "maxInstructionDefs", "maxStackElements",
                  "maxSizeOfInstructions"):
        setattr(maxp, field, 0)
    return font


def add_glyph(target: TTFont, source: TTFont, codepoint: int) -> None:
    """Copies the glyph of `codepoint` from `source`, scaled to the target's units and decomposed."""
    name = source.getBestCmap()[codepoint]
    scale = target["head"].unitsPerEm / source["head"].unitsPerEm
    recording = DecomposingRecordingPen(source.getGlyphSet())
    source.getGlyphSet()[name].draw(recording)
    pen = TTGlyphPen(None)
    recording.replay(TransformPen(pen, (scale, 0, 0, scale, 0, 0)))
    glyph = pen.glyph()
    glyf = target["glyf"]
    new_name = f"uni{codepoint:04X}"
    while new_name in glyf:
        new_name += ".jq"
    glyf[new_name] = glyph
    glyph.recalcBounds(glyf)
    advance = round(source["hmtx"][name][0] * scale)
    target["hmtx"][new_name] = (advance, getattr(glyph, "xMin", 0))
    for table in target["cmap"].tables:
        if table.isUnicode():
            table.cmap[codepoint] = new_name


def rename(font: TTFont) -> None:
    names = font["name"]
    for record in names.names:
        if record.nameID in (1, 3, 4, 16, 17, 18, 21, 22):
            record.string = str(record).replace("Inter", "jQ Sans")
        elif record.nameID == 6:
            record.string = str(record).replace("Inter", "jQSans")
    names.removeNames(nameID=7)  # Inter's trademark notice: jQ Sans is not Inter
    names.setName("; ".join(COPYRIGHTS), 0, 3, 1, 0x409)
    names.setName(
        "jQ Player's UI font: Inter with symbols from JetBrains Mono, Noto Sans Symbols, Noto Sans Symbols 2 and "
        "Noto Sans Math.",
        10,
        3,
        1,
        0x409,
    )


def woff2_copies() -> None:
    """Writes a WOFF2 copy of every TTF here, for the remote page: the same font, a third of the size."""
    for ttf in sorted(HERE.glob("*.ttf")):
        font = TTFont(ttf)
        font.flavor = "woff2"
        font.save(ttf.with_suffix(".woff2"))
        print(f"{ttf.with_suffix('.woff2').name}: {ttf.with_suffix('.woff2').stat().st_size // 1024} KiB")


def main() -> None:
    if sys.argv[1:] == ["--woff2"]:
        woff2_copies()
        return
    with tempfile.TemporaryDirectory() as temporary:
        folder = Path(temporary)
        inter_zip = fetch("inter", folder)
        mono_zip = fetch("jetbrains", folder)
        symbols = load(fetch("symbols", folder))
        symbols2 = load(fetch("symbols2", folder))
        math = load(fetch("math", folder))

        monos = {}
        for style, weight in MONO_STYLES.items():
            data = from_zip(mono_zip, f"fonts/ttf/JetBrainsMono-{style}.ttf")
            mono = unhinted(load(data))
            mono.save(HERE / f"JetBrainsMono-{style}.ttf")
            monos[weight] = mono

        wanted = [codepoint for low, high in RANGES for codepoint in range(low, high + 1)]
        for style, weight in STYLES.items():
            font = unhinted(load(from_zip(inter_zip, f"extras/ttf/Inter-{style}.ttf")))
            mono = monos[min(weight, 700)]
            symbols_at = instancer.instantiateVariableFont(symbols, {"wght": weight}, inplace=False)
            sources = [mono, symbols_at, symbols2, math]
            inter_has = set(font.getBestCmap())
            added = 0
            for codepoint in wanted:
                if codepoint in inter_has:
                    continue
                source = next((source for source in sources if codepoint in source.getBestCmap()), None)
                if source is not None:
                    add_glyph(font, source, codepoint)
                    added += 1
            rename(font)
            font["OS/2"].recalcUnicodeRanges(font)
            font.save(HERE / f"jQSans-{style}.ttf")
            print(f"jQSans-{style}.ttf: {added} symbols added")

        body = from_zip(inter_zip, "LICENSE.txt").decode().split("\n", 1)[1]
        (HERE / "jQSans-OFL.txt").write_text("\n".join(COPYRIGHTS) + "\n" + body)
        (HERE / "JetBrainsMono-OFL.txt").write_bytes(from_zip(mono_zip, "OFL.txt"))
    woff2_copies()


if __name__ == "__main__":
    main()
