"""Builds the KikuLink icon from app/resources/icon-source.png and writes
app/resources/app.ico, the window's app-icon.png (About, the setup),
menu-bar.png and menu-bar@2x.png (the menu bar on macOS) and the icons of
the Linux package (packaging/linux/icons).

    python app/resources/make_icon.py        (needs Pillow)

tools/update-icon.ps1 does the same job in PowerShell (no Pillow) and
also replaces icon-source.png from a new artwork file, uploads the
website icons to the Supabase kikulink-icon bucket, and can refresh
the Explorer icon cache: prefer it for a rebrand. The 16/20px redraws
below describe the current artwork
(dark navy-to-purple tile, chrome rim, crystal Bluetooth rune);
update them together with the tile colors when the artwork's motif
changes.

24 px and up are downscales of the artwork. Its faceted rune becomes
a small bright blob at 16 and 20 px, the tray at 100 % and 125 %
scaling, so those two are redrawn: the same tile with the rune in
thick strokes (16 px is drawn pixel by pixel, a smooth shape is mush
at that size). At 150 % and up Windows takes 24 px or more, the artwork.
"""
import io
import struct
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

ROOT = Path(__file__).resolve().parents[2]
SOURCE = ROOT / "app/resources/icon-source.png"
SIZES = [16, 20, 24, 32, 40, 48, 64, 256]
REDRAWN = (16, 20)
SS = 8  # supersampling
# Linux: the usual sizes of the hicolor theme, named after the app's identifier
HICOLOR_SIZES = [16, 24, 32, 48, 64, 128, 256, 512]
HICOLOR_NAME = "io.github.themehackers.kikulink.png"

# Taken from the artwork (its dark navy-to-purple tile, chrome rim,
# crystal Bluetooth rune)
TILE_LEFT = (0x22, 0x2E, 0x66)
TILE_RIGHT = (0x46, 0x24, 0x7C)
RIM_LEFT = (0xAE, 0xB9, 0xCC)
RIM_RIGHT = (0xE3, 0xE9, 0xF2)
CRYSTAL = (0x67, 0xE8, 0xF9, 255)
CRYSTAL_LIGHT = (0xCF, 0xF6, 0xFF, 255)
WHITE = (0xF0, 0xF9, 0xFF, 255)


def tile(size: int) -> Image.Image:
    n = size * SS
    rim = max(1.0, size * 0.04) * SS

    def gradient(left: tuple, right: tuple) -> Image.Image:
        img = Image.new("RGBA", (n, n))
        gd = ImageDraw.Draw(img)
        for x in range(n):
            t = x / (n - 1)
            gd.line([(x, 0), (x, n)], fill=tuple(round(a + (b - a) * t) for a, b in zip(left, right)) + (255,))
        return img

    mask = Image.new("L", (n, n), 0)
    ImageDraw.Draw(mask).rounded_rectangle([0, 0, n - 1, n - 1], radius=0.2 * n, fill=255)
    img = Image.new("RGBA", (n, n), (0, 0, 0, 0))
    img.paste(gradient(RIM_LEFT, RIM_RIGHT), (0, 0), mask)
    mask = Image.new("L", (n, n), 0)
    ImageDraw.Draw(mask).rounded_rectangle([rim, rim, n - 1 - rim, n - 1 - rim], radius=0.2 * n - rim, fill=255)
    img.paste(gradient(TILE_LEFT, TILE_RIGHT), (0, 0), mask)
    return img


def render_small(size: int) -> Image.Image:
    n = size * SS
    u = lambda v: v * n  # noqa: E731  unit -> pixels
    img = tile(size)
    d = ImageDraw.Draw(img)
    stroke = round(max(1.5 / size, 0.09) * n)

    # The crystal Bluetooth rune as thick strokes (the artwork's motif):
    # spine, the two right-hand bows and the two left arms
    def line(points):
        d.line([(u(x), u(y)) for x, y in points], fill=CRYSTAL, width=stroke, joint="curve")

    line([(0.50, 0.22), (0.50, 0.78)])
    line([(0.50, 0.22), (0.73, 0.37), (0.50, 0.50)])
    line([(0.50, 0.50), (0.73, 0.63), (0.50, 0.78)])
    line([(0.50, 0.50), (0.31, 0.33)])
    line([(0.50, 0.50), (0.31, 0.67)])
    # the lit facet along the spine's upper half
    d.line([(u(0.50), u(0.27)), (u(0.50), u(0.50))], fill=CRYSTAL_LIGHT, width=max(1, stroke // 2))
    return img.resize((size, size), Image.LANCZOS)


# 16 px: drawn pixel by pixel, a smooth shape is mush at that size.
# C = crystal, W = white (arcs and wave bars)
PIXELS_16 = """
................
.......CC.......
.......CCCC.....
..C....CC.CC....
...CC..CC..CC...
.....CCCCCCC....
......CCCC......
.......CC.......
.......CC.......
......CCCC......
.....CCCCCCC....
...CC..CC..CC...
..C....CC.CC....
.......CCCC.....
.......CC.......
................
"""
PIXEL_COLOURS = {"C": CRYSTAL, "W": WHITE}


def render16() -> Image.Image:
    img = tile(16).resize((16, 16), Image.LANCZOS)
    rows = PIXELS_16.strip("\n").splitlines()
    for y, row in enumerate(rows):
        for x, c in enumerate(row):
            if c in PIXEL_COLOURS:
                img.putpixel((x, y), PIXEL_COLOURS[c])
    return img


def load_source() -> Image.Image:
    img = Image.open(SOURCE).convert("RGBA")
    # The tile's alpha sits around 252: make it opaque, keep the soft edge
    img.putalpha(img.getchannel("A").point(lambda v: 255 if v >= 240 else v))
    return img


def render(size: int, source: Image.Image) -> Image.Image:
    if size == 16:
        return render16()
    if size in REDRAWN:
        return render_small(size)
    img = source.resize((size, size), Image.LANCZOS)
    return img if size >= 256 else img.filter(ImageFilter.UnsharpMask(radius=0.8, percent=60, threshold=0))


def png_bytes(im: Image.Image) -> bytes:
    buf = io.BytesIO()
    im.save(buf, "PNG", optimize=True)
    return buf.getvalue()


def write_ico(path: Path, images: dict[int, Image.Image]) -> None:
    blobs = [(s, png_bytes(images[s])) for s in SIZES]
    out = bytearray(struct.pack("<HHH", 0, 1, len(blobs)))
    off = 6 + 16 * len(blobs)
    for s, blob in blobs:
        dim = 0 if s >= 256 else s
        out += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(blob), off)
        off += len(blob)
    for _, blob in blobs:
        out += blob
    path.write_bytes(bytes(out))


def main() -> None:
    source = load_source()
    images = {s: render(s, source) for s in SIZES}
    write_ico(ROOT / "app/resources/app.ico", images)
    images[256].save(ROOT / "app/src/ui/resources/app-icon.png", optimize=True)
    for scale, name in ((1, "menu-bar.png"), (2, "menu-bar@2x.png")):
        render_menu_bar(scale).save(ROOT / "app/src/ui/resources" / name, optimize=True)
    for size in HICOLOR_SIZES:
        folder = ROOT / f"packaging/linux/icons/hicolor/{size}x{size}/apps"
        folder.mkdir(parents=True, exist_ok=True)
        render(size, source).save(folder / HICOLOR_NAME, optimize=True)


if __name__ == "__main__":
    main()
