"""Replay a read trace through the image block cache and an EWF-style chunk cache.

The trace is what `DiskImage::fill_from_source` was asked to read on the cached
route, one record per read: little-endian u64 offset, u32 length (see
docs/PERFORMANCE.md for the temporary hook that writes it). The script counts
how many chunks a reader would decode for each combination of block-cache size
and chunk-cache size, and the fewest any chunk cache of that size could manage
(Belady's optimal eviction). Calibrate against a measured run first: the
current sizes must give the decode count that run reported.

With --prefetch, the located blocks of the ranges in a file of the same
format (for example the inode chunks of a volume), or with `all` those of
every read in the trace, are read first, once each and in image order, as a
pass ahead of the walk would read them; the decodes of that pass and of the
walk after it are counted apart (`prefetch+walk`).

    python scripts/simulate-read-cache.py <trace> [--chunk BYTES]
        [--located MIB,...] [--chunks N,...] [--prefetch FILE|all]
"""

import argparse
import heapq
import struct
from collections import OrderedDict

# DiskImage: 64 KiB located blocks; reads of a whole block or more bypass them.
BLOCK = 64 * 1024
BLOCK_BYPASS = BLOCK
# EWF: reads of at least 1 MiB decode without the chunk cache.
CHUNK_BYPASS = 1024 * 1024


def load(path):
    data = open(path, "rb").read()
    return [struct.unpack_from("<QI", data, at) for at in range(0, len(data) - 11, 12)]


class Clock:
    """The located block cache: clock (second chance) eviction."""

    def __init__(self, slots):
        self.slots = [None] * slots  # [block, referenced]
        self.where = {}
        self.hand = 0

    def get(self, block):
        at = self.where.get(block)
        if at is None:
            return False
        self.slots[at][1] = True
        return True

    def insert(self, block):
        while True:
            at = self.hand
            self.hand = (at + 1) % len(self.slots)
            slot = self.slots[at]
            if slot is not None and slot[1]:
                slot[1] = False
                continue
            if slot is not None:
                del self.where[slot[0]]
            self.slots[at] = [block, False]
            self.where[block] = at
            return


class Lru:
    """The decoded-chunk cache: least recently used eviction."""

    def __init__(self, size):
        self.size = size
        self.items = OrderedDict()

    def get(self, chunk):
        if chunk in self.items:
            self.items.move_to_end(chunk)
            return True
        return False

    def insert(self, chunk):
        self.items[chunk] = True
        if len(self.items) > self.size:
            self.items.popitem(last=False)


def simulate(trace, block_slots, chunk_slots, chunk_size, prefetch=()):
    """Chunk decodes, and the chunk requests that reached the chunk cache.

    The located blocks in `prefetch` are read first; the decodes of that pass
    are returned as well (the first count includes them)."""
    located = Clock(block_slots) if block_slots else None
    chunks = Lru(chunk_slots)
    decodes = 0
    requests = []

    def read_chunks(offset, length):
        nonlocal decodes
        first = offset // chunk_size
        last = (offset + length - 1) // chunk_size
        if length >= CHUNK_BYPASS:
            decodes += last - first + 1
            return
        for chunk in range(first, last + 1):
            requests.append(chunk)
            if not chunks.get(chunk):
                decodes += 1
                chunks.insert(chunk)

    def read_block(block):
        if not located.get(block):
            read_chunks(block, BLOCK)
            located.insert(block)

    if located is not None:
        for block in prefetch:
            read_block(block)
    prefetched = decodes
    for offset, length in trace:
        if length == 0:
            continue
        if located is None or length >= BLOCK_BYPASS:
            read_chunks(offset, length)
            continue
        block = offset - offset % BLOCK
        while block < offset + length:
            read_block(block)
            block += BLOCK
    return decodes, requests, prefetched


def blocks_of(ranges):
    """The located blocks that `(offset, length)` ranges touch, in image order."""
    blocks = set()
    for offset, length in ranges:
        block = offset - offset % BLOCK
        while block < offset + length:
            blocks.add(block)
            block += BLOCK
    return sorted(blocks)


def belady(requests, size):
    """Decodes of a chunk cache of `size` that always evicts the chunk needed last."""
    next_use = [0] * len(requests)
    seen = {}
    for index in range(len(requests) - 1, -1, -1):
        next_use[index] = seen.get(requests[index], 1 << 62)
        seen[requests[index]] = index
    cached = {}
    heap = []
    misses = 0
    for index, chunk in enumerate(requests):
        if chunk not in cached:
            misses += 1
            if len(cached) >= size:
                while True:
                    negative, victim = heapq.heappop(heap)
                    if cached.get(victim) == -negative:
                        del cached[victim]
                        break
        cached[chunk] = next_use[index]
        heapq.heappush(heap, (-next_use[index], chunk))
    return misses


def numbers(text):
    return [int(value) for value in text.split(",") if value]


def main():
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("trace")
    parser.add_argument("--chunk", type=int, default=16 * 1024 * 1024, help="bytes a miss decodes")
    parser.add_argument("--located", type=numbers, default=[2, 32, 64, 128, 256, 512], help="block cache MiB")
    parser.add_argument("--chunks", type=numbers, default=[8, 16, 32, 64, 128], help="chunk cache entries")
    parser.add_argument("--prefetch", help="file of ranges whose blocks are read first, or all")
    options = parser.parse_args()

    trace = load(options.trace)
    blocks = {offset // BLOCK for offset, length in trace if length < BLOCK_BYPASS}
    chunks = {offset // options.chunk for offset, _ in trace}
    print(
        f"reads={len(trace)} distinct blocks={len(blocks)} ({len(blocks) * 64 / 1024:.0f} MiB) "
        f"distinct chunks={len(chunks)}"
    )
    prefetch = ()
    if options.prefetch == "all":
        prefetch = blocks_of((offset, length) for offset, length in trace if 0 < length < BLOCK_BYPASS)
    elif options.prefetch:
        prefetch = blocks_of(load(options.prefetch))
    if prefetch:
        print(
            f"prefetch: {len(prefetch)} blocks ({len(prefetch) * 64 / 1024:.0f} MiB) in "
            f"{len({block // options.chunk for block in prefetch})} chunks, read first in image order"
        )
    for located_mib in options.located:
        row = []
        for size in options.chunks:
            decodes, _, prefetched = simulate(
                trace, located_mib * 1024 * 1024 // BLOCK, size, options.chunk, prefetch
            )
            row.append(f"{size}:{prefetched}+{decodes - prefetched}" if prefetch else f"{size}:{decodes}")
        print(f"block cache {located_mib:>5} MiB  decodes by chunk-cache size  " + " ".join(row))
    for located_mib in (options.located[0], options.located[-1]):
        _, requests, _ = simulate(
            trace, located_mib * 1024 * 1024 // BLOCK, max(options.chunks), options.chunk, prefetch
        )
        best = " ".join(f"{size}:{belady(requests, size)}" for size in options.chunks)
        print(f"fewest possible, block cache {located_mib} MiB  {best}")


main()
