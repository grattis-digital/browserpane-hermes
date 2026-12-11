#!/usr/bin/env python3
# SPDX-License-Identifier: AGPL-3.0-only
"""Tables from tile-codec-lab output: bytes by content class and method,
and single-thread encode/decode time on the machine that ran the study.

  summarize.py full.jsonl [delta.jsonl]
  summarize.py --groups groups.jsonl group-cost.jsonl"""
import json
import sys
from collections import defaultdict

CLASSES = [
    ('text', ('text-wikipedia', 'text-hn')),
    ('photo', ('photo-commons', 'pilot-gallery')),
    ('mixed', ('mixed-bbc', 'pilot-article')),
    ('code', ('code-github', 'code-dark')),
    ('map', ('map-osm',)),
]
METHODS = [
    'cpu-qoi', 'gpu-qoi', 'zstd1-tile', 'zstd1-tile+zstd1', 'cpu-pal16', 'gpu-pal16', 'gpu-dedup',
    'cpu-qoi+lz4', 'cpu-qoi+zstd1', 'cpu-qoi+zstd3', 'cpu-qoi+deflate1', 'cpu-qoi+deflate6',
    'gpu-qoi+lz4', 'gpu-qoi+zstd1', 'gpu-qoi+zstd3', 'gpu-qoi+deflate1', 'gpu-qoi+deflate6',
    'gpu-pal16+zstd1', 'gpu-pal16-dedup+zstd1', 'cpu-pal16+zstd1', 'paeth+zstd1', 'paeth+deflate6',
    'cpu-qoi-128', 'cpu-qoi-256',
]


def load(path):
    with open(path, encoding='utf-8') as source:
        return [json.loads(line) for line in source if line.strip()]


def group(rows, size):
    out = defaultdict(list)
    for row in rows:
        if f"{row['width']}x{row['height']}" != size:
            continue
        for name, prefixes in CLASSES:
            if row['name'].startswith(prefixes):
                out[name].append(row)
    return out


def bytes_table(rows, size):
    classes = group(rows, size)
    names = [name for name, _ in CLASSES]
    print(f'\n### {size}: mean framed bytes per full frame (KB), and relative to cpu-qoi\n')
    print('| method | ' + ' | '.join(f'{n} ({len(classes[n])})' for n in names) + ' |')
    print('| --- |' + ' ---: |' * len(names))
    for method in METHODS:
        cells = []
        for name in names:
            group_rows = classes[name]
            mean = sum(r[f'{method}.bytes'] for r in group_rows) / len(group_rows)
            base = sum(r['cpu-qoi.bytes'] for r in group_rows) / len(group_rows)
            cells.append(f'{mean / 1000:.0f} ({mean / base:.2f})')
        print(f'| {method} | ' + ' | '.join(cells) + ' |')


def census_table(rows, size):
    classes = group(rows, size)
    print(f'\n### {size}: tiles by colour count and share of QOI bytes in photo-like tiles\n')
    print('| class | flat | 2 | 3-4 | 5-16 | 17-256 | >256 | photo-like | photo share of cpu-qoi | duplicates |')
    print('| --- |' + ' ---: |' * 9)
    for name, _ in CLASSES:
        group_rows = classes[name]
        n = len(group_rows)
        mean = lambda key: sum(r[key] for r in group_rows) / n
        share = mean('photo.cpu-qoi') / (mean('photo.cpu-qoi') + mean('other.cpu-qoi'))
        cells = [f"{mean(f'tiles.{b}'):.0f}" for b in ('flat', 'c2', 'c4', 'c16', 'c256', 'many')]
        print(f'| {name} | ' + ' | '.join(cells) + f" | {mean('tiles.photo'):.0f} | {share:.2f} | {mean('gpu-dedup.duplicates'):.1f} |")


def time_table(rows, size):
    picked = [r for r in rows if f"{r['width']}x{r['height']}" == size]
    print(f'\n### {size}: mean single-thread time per full frame on the study machine (ms)\n')
    print('| stage | encode | decode |')
    print('| --- | ---: | ---: |')
    for method in ('cpu-qoi', 'zstd1-tile', 'cpu-pal16', 'paeth'):
        print(f"| {method} tile encoder | {sum(r[f'{method}.encode_us'] for r in picked) / len(picked) / 1000:.2f} | |")
    for base in ('cpu-qoi', 'gpu-qoi', 'zstd1-tile', 'gpu-pal16'):
        for codec in ('lz4', 'zstd1', 'zstd3', 'deflate1', 'deflate6'):
            key = f'{base}+{codec}'
            print(f"| {key} batch | {sum(r[f'{key}.compress_us'] for r in picked) / len(picked) / 1000:.2f} | "
                  f"{sum(r[f'{key}.decompress_us'] for r in picked) / len(picked) / 1000:.2f} |")


def delta_table(rows):
    print('\n### Small changes: framed bytes of the batch\n')
    keys = ['cpu-qoi', 'gpu-qoi', 'xor-cpu-qoi', 'xor-gpu-qoi', 'xor-zstd1', 'rect-cpu-qoi', 'rect-gpu-qoi', 'rect-pal-or-qoi']
    print('| change | tiles | ' + ' | '.join(keys) + ' |')
    print('| --- | ---: |' + ' ---: |' * len(keys))
    for row in rows:
        print(f"| {row['name']} | {row['changed_tiles']} | " + ' | '.join(str(row[f'{k}.bytes']) for k in keys) + ' |')


POLICIES = ('none', 'all', 'dense-out')


def groups_table(host_rows, viewer_rows, size, kind):
    """Per class: framed KB, host and viewer milliseconds per full frame for
    each group setting, means over the class's screenshots."""
    viewer = {(r['name'], r['kind'], r['policy']): r for r in viewer_rows}
    classes = group(host_rows, size)
    print(f'\n### {size}, {kind.upper()} QOI: mean per full frame (KB, ms on the study machine)\n')
    print('| class | setting | KB | of none | host group ms | viewer expand ms | viewer QOI ms | groups |')
    print('| --- | --- | ---: | ---: | ---: | ---: | ---: | ---: |')
    for name, _ in CLASSES:
        rows = classes[name]
        if not rows:
            continue
        base = sum(r[f'{kind}.none.bytes'] for r in rows) / len(rows)
        for policy in POLICIES:
            key = f'{kind}.{policy}'
            cost = [viewer[(r['name'], kind, policy)] for r in rows]
            mean = lambda values: sum(values) / len(rows)
            kb = mean(r[f'{key}.bytes'] for r in rows)
            print(f"| {name} ({len(rows)}) | {policy} | {kb / 1000:.0f} | {kb / base:.2f} "
                  f"| {mean(r[f'{key}.host_us'] for r in rows) / 1000:.2f} "
                  f"| {mean(c['expand_ms'] for c in cost):.2f} | {mean(c['qoi_ms'] for c in cost):.2f} "
                  f"| {mean(r[f'{key}.groups'] for r in rows):.1f} |")


def main():
    if sys.argv[1] == '--groups':
        host_rows, viewer_rows = load(sys.argv[2]), load(sys.argv[3])
        for size in ('1280x720', '1920x1080'):
            for kind in ('gpu', 'cpu'):
                groups_table(host_rows, viewer_rows, size, kind)
        return
    full = load(sys.argv[1])
    for size in ('1280x720', '1920x1080'):
        census_table(full, size)
        bytes_table(full, size)
        time_table(full, size)
    if len(sys.argv) > 2:
        delta_table(load(sys.argv[2]))


if __name__ == '__main__':
    main()
