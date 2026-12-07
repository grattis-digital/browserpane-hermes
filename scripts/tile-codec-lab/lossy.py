#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""What a lossy preview of photo-like tiles would cost, for the progressive
mode design: tiles with more than 256 colours as JPEG (libjpeg-turbo through
Pillow) per tile and as one image of the whole frame, against lossless QOI of
the same tiles. Needs Pillow. Run: python3 lossy.py <png>..."""
import io
import sys
import time

from PIL import Image

TILE = 64


def jpeg(image, quality):
    out = io.BytesIO()
    image.save(out, 'JPEG', quality=quality, subsampling=2)
    return out.getvalue()


def qoi_len(tile):
    # The reference QOI encoder (with INDEX), as the CPU host's qoi crate does.
    data = tile.tobytes()
    index = [None] * 64
    previous = (0, 0, 0)
    run = 0
    size = 22
    for at in range(0, len(data), 3):
        pixel = (data[at], data[at + 1], data[at + 2])
        if pixel == previous:
            run += 1
            if run == 62:
                size += 1
                run = 0
            continue
        if run:
            size += 1
            run = 0
        slot = (pixel[0] * 3 + pixel[1] * 5 + pixel[2] * 7 + 255 * 11) % 64
        if index[slot] == pixel:
            size += 1
        else:
            index[slot] = pixel
            d = [((pixel[c] - previous[c] + 128) % 256) - 128 for c in range(3)]
            if all(-2 <= v <= 1 for v in d):
                size += 1
            elif -32 <= d[1] <= 31 and -8 <= d[0] - d[1] <= 7 and -8 <= d[2] - d[1] <= 7:
                size += 2
            else:
                size += 4
        previous = pixel
    return size + (1 if run else 0)


def study(path):
    frame = Image.open(path).convert('RGB')
    width, height = frame.size
    photo, lossless, per_tile = 0, 0, {75: 0, 85: 0}
    started = time.perf_counter()
    for y in range(0, height, TILE):
        for x in range(0, width, TILE):
            tile = frame.crop((x, y, min(x + TILE, width), min(y + TILE, height)))
            if (tile.getcolors(256) or None) is not None:
                continue
            photo += 1
            lossless += qoi_len(tile) + 22
            for quality in per_tile:
                per_tile[quality] += len(jpeg(tile, quality)) + 22
    whole = {q: len(jpeg(frame, q)) for q in (75, 85)}
    t0 = time.perf_counter()
    for _ in range(5):
        jpeg(frame, 75)
    encode_ms = (time.perf_counter() - t0) / 5 * 1000
    name = path.rsplit('/', 1)[-1]
    print(f'| {name} | {photo} | {lossless // 1000} | {per_tile[75] // 1000} | {per_tile[85] // 1000} | '
          f'{whole[75] // 1000} | {whole[85] // 1000} | {encode_ms:.1f} |')
    del started


def main():
    print('| screenshot | tiles >256 colours | their QOI KB | JPEG q75 per tile KB | q85 per tile KB | '
          'whole frame JPEG q75 KB | q85 KB | whole-frame q75 encode ms |')
    print('| --- |' + ' ---: |' * 7)
    for path in sys.argv[1:]:
        study(path)


if __name__ == '__main__':
    main()
