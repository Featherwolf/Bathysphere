# SPDX-License-Identifier: GPL-2.0-or-later
"""Regenerate the bathys-media test fixtures (deterministic).

Run from anywhere:  python3 -I crates/bathys-media/tests/fixtures/generate.py
Needs Pillow >= 11 with WebP and AVIF support, and ffmpeg with libaom (10-bit and monochrome AVIF).
The Rust tests read the files this writes; they do not run this script. Images whose contents
the tests check are described in tests/common/mod.rs next to the expectations.
"""
import io
import os
import struct
import subprocess
import sys
import tempfile
import zlib

from PIL import Image, ImageCms

HERE = os.path.dirname(os.path.abspath(__file__))
# Strings that must never appear in any re-encoded output.
SECRET = "BATHYS-SECRET"


def path(name):
    return os.path.join(HERE, name)


def write(name, data):
    with open(path(name), "wb") as f:
        f.write(data)


def pattern(w, h, alpha=False):
    """A deterministic image with a distinct top-left quadrant marker (pure red 8x8 block)."""
    mode = "RGBA" if alpha else "RGB"
    im = Image.new(mode, (w, h))
    px = im.load()
    for y in range(h):
        for x in range(w):
            r = (x * 255) // max(1, w - 1)
            g = (y * 255) // max(1, h - 1)
            b = ((x ^ y) * 7) & 0xFF
            if x < 8 and y < 8:
                r, g, b = 255, 0, 0
            if alpha:
                a = 255 if x < w // 2 else (x * 4) & 0xFF
                px[x, y] = (r, g, b, a)
            else:
                px[x, y] = (r, g, b)
    return im


def exif_with_gps(orientation):
    ex = Image.Exif()
    ex[0x0112] = orientation
    ex[0x010F] = SECRET + "-camera-make"
    ex[0x0131] = SECRET + "-software"
    gps = ex.get_ifd(0x8825)
    gps[1] = "N"
    gps[2] = (52.0, 31.0, 7.0)
    gps[3] = "E"
    gps[4] = (13.0, 24.0, 9.0)
    return ex.tobytes()


def tiff_exif(b):
    """PNG eXIf holds the TIFF structure without JPEG's Exif\\0\\0 prefix."""
    return b[6:] if b.startswith(b"Exif\0\0") else b


def s15(v):
    return struct.pack(">i", int(round(v * 65536)))


def icc_profile(colorants, gamma=2.2, gray=False):
    """A minimal ICC v2 display profile (matrix/TRC, or gray TRC)."""
    tags = []
    desc = b"BathysTestProfile\0"
    tags.append((b"desc", b"desc\0\0\0\0" + struct.pack(">I", len(desc)) + desc + b"\0" * 12 + b"\0" * 67))
    tags.append((b"wtpt", b"XYZ \0\0\0\0" + s15(0.9642) + s15(1.0) + s15(0.8249)))
    trc = b"curv\0\0\0\0" + struct.pack(">IH", 1, int(round(gamma * 256))) + b"\0\0"
    if gray:
        tags.append((b"kTRC", trc))
    else:
        for sig, xyz in zip((b"rXYZ", b"gXYZ", b"bXYZ"), colorants):
            tags.append((sig, b"XYZ \0\0\0\0" + b"".join(s15(c) for c in xyz)))
        for sig in (b"rTRC", b"gTRC", b"bTRC"):
            tags.append((sig, trc))
    tags.append((b"cprt", b"text\0\0\0\0" + b"none\0"))
    table = b""
    body = b""
    offset = 128 + 4 + 12 * len(tags)
    for sig, data in tags:
        while len(data) % 4:
            data += b"\0"
        table += sig + struct.pack(">II", offset + len(body), len(data))
        body += data
    size = offset + len(body)
    hdr = struct.pack(">I", size) + b"none" + struct.pack(">I", 0x02100000) + b"mntr"
    hdr += (b"GRAY" if gray else b"RGB ") + b"XYZ " + b"\0" * 12 + b"acsp" + b"\0" * 24
    hdr += struct.pack(">I", 0) + s15(0.9642) + s15(1.0) + s15(0.8249) + b"\0" * 48
    assert len(hdr) == 128, len(hdr)
    return hdr + struct.pack(">I", len(tags)) + table + body


# Display P3 colorants adapted to D50 (Apple's Display P3 profile).
P3 = [(0.5151, 0.2412, -0.0011), (0.2920, 0.6922, 0.0419), (0.1571, 0.0666, 0.7841)]


def png_chunk(kind, data):
    return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)


def png_raw(w, h, color_type, rows, extra_before_idat=(), extra_after_iend=b"", bit_depth=8):
    ihdr = struct.pack(">IIBBBBB", w, h, bit_depth, color_type, 0, 0, 0)
    raw = b"".join(b"\0" + r for r in rows)
    out = b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", ihdr)
    for k, d in extra_before_idat:
        out += png_chunk(k, d)
    out += png_chunk(b"IDAT", zlib.compress(raw, 9)) + png_chunk(b"IEND", b"")
    return out + extra_after_iend


def save(im, name, fmt, **kw):
    b = io.BytesIO()
    im.save(b, fmt, **kw)
    write(name, b.getvalue())
    return b.getvalue()


def ffmpeg_avif(src_png, name, pix_fmt):
    out = path(name)
    subprocess.run(
        ["ffmpeg", "-loglevel", "error", "-y", "-i", src_png, "-c:v", "libaom-av1", "-still-picture", "1",
         "-pix_fmt", pix_fmt, "-crf", "30", "-cpu-used", "6", "-frames:v", "1", out],
        check=True,
    )


def main():
    rgb = pattern(64, 48)
    rgba = pattern(64, 48, alpha=True)

    # PNG
    save(rgb, "png_rgb.png", "PNG")
    save(rgba, "png_rgba.png", "PNG")
    save(rgb.convert("L"), "png_gray.png", "PNG")
    pal = rgb.convert("P", palette=Image.ADAPTIVE, colors=255)
    save(pal, "png_palette_trns.png", "PNG", transparency=0)
    rows16 = []
    for y in range(48):
        row = b""
        for x in range(64):
            r, g, b = rgb.getpixel((x, y))
            row += struct.pack(">HHH", r * 257, g * 257, b * 257)
        rows16.append(row)
    write("png_16bit.png", png_raw(64, 48, 2, rows16, bit_depth=16))
    # Pillow cannot write interlaced PNG: build the Adam7 passes here.
    write("png_interlaced.png", adam7_png(rgb))
    frames = [Image.new("RGB", (32, 24), c) for c in ((255, 0, 0), (0, 0, 255))]
    b = io.BytesIO()
    frames[0].save(b, "PNG", save_all=True, append_images=frames[1:], duration=100, loop=0)
    write("apng.png", b.getvalue())
    # Metadata everywhere: text chunks, eXIf with GPS and orientation 6, an sRGB iCCP, trailing HTML.
    srgb_icc = ImageCms.ImageCmsProfile(ImageCms.createProfile("sRGB")).tobytes()
    rows = [bytes(sum((list(rgb.getpixel((x, y))) for x in range(64)), [])) for y in range(48)]
    meta = [
        (b"iCCP", b"sRGB\0\0" + zlib.compress(srgb_icc)),
        (b"tEXt", b"Comment\0" + SECRET.encode() + b"-text"),
        (b"zTXt", b"Author\0\0" + zlib.compress((SECRET + "-ztxt").encode())),
        (b"iTXt", b"XML:com.adobe.xmp\0\0\0\0\0<x:xmpmeta>" + SECRET.encode() + b"-xmp</x:xmpmeta>"),
        (b"eXIf", tiff_exif(exif_with_gps(6))),
    ]
    write("png_metadata.png", png_raw(64, 48, 2, rows, meta, b"<html><script>" + SECRET.encode() + b"</script></html>"))
    # Wide-gamut PNG (P3 ICC): an in-gamut orange changes noticeably when converted to sRGB.
    orange = Image.new("RGB", (16, 16), (200, 120, 60))
    save(orange, "png_p3.png", "PNG", icc_profile=icc_profile(P3))
    # Broken ICC: ignored, pixels kept.
    save(orange, "png_bad_icc.png", "PNG", icc_profile=b"\0\0\0\x20" + b"garbage" * 10)
    # Linear gamma, no sRGB chunk.
    write("png_gamma1.png", png_raw(4, 4, 0, [bytes([64] * 4)] * 4, [(b"gAMA", struct.pack(">I", 100000))]))

    # JPEG
    save(rgb, "jpeg_baseline.jpg", "JPEG", quality=92, subsampling="4:2:0")
    save(rgb, "jpeg_progressive.jpg", "JPEG", quality=92, progressive=True)
    save(rgb.convert("L"), "jpeg_gray.jpg", "JPEG", quality=92)
    save(rgb.convert("CMYK"), "jpeg_cmyk.jpg", "JPEG", quality=92)
    save(rgb, "jpeg_444.jpg", "JPEG", quality=92, subsampling="4:4:4")
    # The EXIF GPS fixture: orientation 6 (rotate 90° clockwise), GPS, maker strings, XMP and a
    # comment, all to be stripped. 64x48 stored, 48x64 displayed.
    b = io.BytesIO()
    rgb.save(b, "JPEG", quality=92, exif=exif_with_gps(6), comment=(SECRET + "-comment").encode(),
             xmp=("<x:xmpmeta>" + SECRET + "-xmp</x:xmpmeta>").encode(), icc_profile=srgb_icc)
    write("jpeg_exif_gps.jpg", b.getvalue())
    save(orange, "jpeg_p3.jpg", "JPEG", quality=95, icc_profile=icc_profile(P3))
    save(orange, "webp_p3.webp", "WEBP", lossless=True, icc_profile=icc_profile(P3))
    save(orange.convert("L"), "png_gray_icc.png", "PNG", icc_profile=icc_profile(None, gamma=1.0, gray=True))

    # WebP
    save(rgb, "webp_lossy.webp", "WEBP", quality=90)
    save(rgba, "webp_lossless_alpha.webp", "WEBP", lossless=True)
    save(rgba, "webp_lossy_alpha.webp", "WEBP", quality=80)
    b = io.BytesIO()
    frames[0].save(b, "WEBP", save_all=True, append_images=frames[1:], duration=100, loop=0, lossless=True)
    write("webp_animated.webp", b.getvalue())
    save(rgb, "webp_exif.webp", "WEBP", quality=90, exif=exif_with_gps(6), icc_profile=srgb_icc,
         xmp=("<x:xmpmeta>" + SECRET + "-xmp</x:xmpmeta>").encode())

    # GIF
    save(pal, "gif_static.gif", "GIF")
    b = io.BytesIO()
    gframes = [f.convert("P") for f in frames]
    gframes[0].save(b, "GIF", save_all=True, append_images=gframes[1:], duration=100, loop=0)
    write("gif_animated.gif", b.getvalue())
    t = Image.new("P", (16, 16), 0)
    t.putpalette([0, 0, 0, 0, 255, 0] + [0] * 762)
    for y in range(8):
        for x in range(16):
            t.putpixel((x, y), 1)
    save(t, "gif_transparent.gif", "GIF", transparency=0)
    # GIFAR-style polyglot: a GIF with an appended ZIP and a script.
    gif = open(path("gif_static.gif"), "rb").read()
    zipped = io.BytesIO()
    import zipfile
    with zipfile.ZipFile(zipped, "w") as z:
        z.writestr("evil.class", SECRET + "-zip")
    write("polyglot_gifar.gif", gif + zipped.getvalue() + b"<script>" + SECRET.encode() + b"</script>")

    # AVIF
    save(rgb, "avif_rgb.avif", "AVIF", quality=80)
    save(rgba, "avif_alpha.avif", "AVIF", quality=80)
    save(rgb, "avif_exif.avif", "AVIF", quality=80, exif=exif_with_gps(6),
         xmp=("<x:xmpmeta>" + SECRET + "-xmp</x:xmpmeta>").encode())
    with tempfile.TemporaryDirectory() as d:
        src = os.path.join(d, "src.png")
        rgb.save(src)
        ffmpeg_avif(src, "avif_10bit.avif", "yuv420p10le")
        ffmpeg_avif(src, "avif_444.avif", "yuv444p")
        rgb.convert("L").save(src)
        ffmpeg_avif(src, "avif_gray.avif", "gray")

    # A photo-sized AVIF for the throughput measurement (tests/measure.rs).
    big = Image.merge("RGB", [
        Image.effect_mandelbrot((1920, 1080), (-2.2, -1.2, 1.0, 1.2), 60),
        Image.linear_gradient("L").resize((1920, 1080)),
        Image.radial_gradient("L").resize((1920, 1080)),
    ])
    save(big, "avif_1080p.avif", "AVIF", quality=50)

    # Polyglots and impostors
    jpg = open(path("jpeg_baseline.jpg"), "rb").read()
    # HTML in a COM segment right after SOI, and PHP after EOI.
    com = b"<html><body onload=alert(1)>" + SECRET.encode() + b"-html</body></html>"
    write("polyglot_jpeg_html.jpg", jpg[:2] + b"\xff\xfe" + struct.pack(">H", len(com) + 2) + com + jpg[2:]
          + b"<?php system($_GET['c']); /*" + SECRET.encode() + b"*/ ?>")
    png = open(path("png_rgb.png"), "rb").read()
    write("polyglot_png_zip.png", png + zipped.getvalue())
    write("impostor_html.png", b"<!DOCTYPE html><html><img src=x onerror=alert(1)>" + png)
    write("impostor_svg.png", b'<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>')
    write("impostor_bmp.jpg", b"BM" + b"\0" * 60)
    # A PNG signature followed by a JPEG: the PNG decoder must reject it.
    write("impostor_png_jpeg.png", b"\x89PNG\r\n\x1a\n" + jpg)


def adam7_png(im):
    """An 8-bit RGB Adam7-interlaced PNG of `im` (Pillow writes no interlaced PNG)."""
    w, h = im.size
    passes = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
    raw = b""
    for x0, y0, dx, dy in passes:
        xs = list(range(x0, w, dx))
        ys = list(range(y0, h, dy))
        if not xs or not ys:
            continue
        for y in ys:
            raw += b"\0" + bytes(c for x in xs for c in im.getpixel((x, y)))
    ihdr = struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 1)
    return (b"\x89PNG\r\n\x1a\n" + png_chunk(b"IHDR", ihdr) + png_chunk(b"IDAT", zlib.compress(raw, 9))
            + png_chunk(b"IEND", b""))


if __name__ == "__main__":
    sys.exit(main())
