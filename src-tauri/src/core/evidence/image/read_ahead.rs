//! Reading byte ranges into the located block cache ahead of a walk.
//!
//! A walk reads the metadata of a volume in the order of its directories.
//! Where a miss of the located cache decodes far more than the block it fills
//! (an E01 acquired with chunks of several megabytes), that order decodes a
//! chunk again whenever the walk comes back to it after the reader dropped it.
//! Reading the blocks first, in image order and a decode unit at a time per
//! thread, decodes every unit once and leaves the blocks in the cache, where
//! the walk then finds them. What the walk reads is the same either way: the
//! cache is filled by the same read as a miss fills it.
//!
//! What the walk reads next often follows from what was just read: the
//! blocks of a directory from its inode. An item names such a follow-up, which
//! runs as soon as the item's blocks are in and adds the blocks it names to the
//! same pass: a unit not read yet takes them along, one read already is read
//! again next, while the reader most likely still holds it decoded.
use std::collections::{BTreeMap, HashMap, HashSet};
use std::ops::Range;
use std::time::Duration;

use tokio_util::sync::CancellationToken;

use super::*;

/// The part of the located cache, in eighths, that a read ahead may fill:
/// the walk after it still reads a few blocks of its own.
const READ_AHEAD_EIGHTHS: usize = 7;
/// How long a thread with nothing to read waits before it looks at the token
/// again.
const IDLE_WAIT: Duration = Duration::from_millis(20);

/// Bytes to read ahead, and what to read once they are in: when every block
/// of `ranges` has been read, the follow-up of [`DiskImage::read_ahead`] gets
/// `then` and names more ranges.
#[derive(Debug, Clone)]
pub struct ReadAheadItem<T> {
    pub ranges: Vec<Range<u64>>,
    pub then: T,
}

/// What [`DiskImage::read_ahead`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReadAhead {
    /// A miss decodes about what it fills, or the source keeps no located
    /// cache: there is nothing to save.
    NotWorthwhile,
    /// The items' blocks would fill more of the located cache than `room`
    /// blocks; nothing was read.
    TooLarge { blocks: usize, room: usize },
    Done {
        /// Located blocks read, follow-ups' included.
        blocks: usize,
        /// Blocks that follow-ups named.
        followed: usize,
        /// Blocks of follow-ups left out because the cache had no room.
        left_out: usize,
        /// Times a decode unit was read.
        units: usize,
        /// Blocks that could not be read; the walk meets the same error.
        failed: usize,
    },
    /// The token was cancelled before every block was read.
    Cancelled,
}

impl DiskImage {
    /// Whether [`Self::read_ahead`] can save decoding here: a miss of the
    /// located cache decodes more than the block it fills, as in an E01 whose
    /// chunks are larger than a cache block.
    pub fn reads_ahead(&self) -> bool {
        self.read_ahead_cache().is_some()
    }

    /// The located cache and the bytes a miss of it decodes, where that is
    /// more than a cache block.
    fn read_ahead_cache(&self) -> Option<(&SharedBlockCache, u64)> {
        let cache = self.block_cache.as_ref()?;
        let unit = self
            .source
            .decode_unit()
            .filter(|unit| *unit > CACHE_BLOCK)?;
        Some((cache, unit))
    }

    /// Reads the located blocks of `items` into the cache on up to `threads`
    /// threads, each taking the blocks of one decode unit at a time, the
    /// lowest first, so that every unit is decoded once. When all blocks of an
    /// item are in, `follow` names more ranges for its `then`, which join the
    /// pass. Does nothing where [`Self::reads_ahead`] is false or the items'
    /// blocks would fill more than seven eighths of the cache; follow-ups stop
    /// adding blocks at that size. A block that cannot be read is left out,
    /// and the spans the backend fabricates are recorded as a read records them.
    pub fn read_ahead<T: Sync>(
        &self,
        items: &[ReadAheadItem<T>],
        follow: &(dyn Fn(&T) -> Vec<Range<u64>> + Sync),
        threads: usize,
        cancel: &CancellationToken,
    ) -> ReadAhead {
        let Some((cache, unit)) = self.read_ahead_cache() else {
            return ReadAhead::NotWorthwhile;
        };
        let pass = Pass {
            unit,
            image_len: self.len(),
            room: cache.capacity() / 8 * READ_AHEAD_EIGHTHS,
        };
        pass.run(items, follow, threads, cancel, &|block| {
            self.cache_block(cache, block)
        })
    }

    /// Reads located block `block` into `cache` as a miss does. False when the
    /// source cannot read it.
    fn cache_block(&self, cache: &SharedBlockCache, block: u64) -> bool {
        match cache.get_or_insert_with(block, || self.fetch_block(block)) {
            Ok((_, faults)) => {
                self.record_faults(faults);
                true
            }
            Err(error) => {
                tracing::debug!("reading block {block} ahead failed: {error:#}");
                false
            }
        }
    }
}

/// One read ahead: how blocks group into decode units, and how many it may read.
struct Pass {
    /// Bytes a miss decodes at once.
    unit: u64,
    image_len: u64,
    /// Most blocks to read.
    room: usize,
}

/// What a read ahead has still to do, shared by its threads.
#[derive(Default)]
struct Schedule {
    /// Blocks still to read by decode unit, the lowest unit first.
    pending: BTreeMap<u64, Vec<u64>>,
    /// Every block read or to be read.
    scheduled: HashSet<u64>,
    /// The items whose blocks lie in a unit not read yet.
    waiting: HashMap<u64, Vec<usize>>,
    /// The units each item still waits for.
    remaining: Vec<usize>,
    /// The units a thread is reading. It also reads the blocks added to its
    /// unit meanwhile, so that no other thread decodes the unit at the same
    /// time; its follow-ups may add blocks to other units.
    reading: HashSet<u64>,
    units: usize,
    followed: usize,
    left_out: usize,
    failed: usize,
}

impl Schedule {
    fn add(&mut self, block: u64, unit: u64) {
        if self.scheduled.insert(block) {
            self.pending.entry(block / unit).or_default().push(block);
        }
    }
}

impl Pass {
    fn run<T: Sync>(
        &self,
        items: &[ReadAheadItem<T>],
        follow: &(dyn Fn(&T) -> Vec<Range<u64>> + Sync),
        threads: usize,
        cancel: &CancellationToken,
        read_block: &(dyn Fn(u64) -> bool + Sync),
    ) -> ReadAhead {
        let mut schedule = Schedule::default();
        for (index, item) in items.iter().enumerate() {
            let blocks = self.blocks(&item.ranges);
            let mut units: Vec<u64> = blocks.iter().map(|block| block / self.unit).collect();
            units.dedup();
            for &unit in &units {
                schedule.waiting.entry(unit).or_default().push(index);
            }
            schedule.remaining.push(units.len());
            for block in blocks {
                schedule.add(block, self.unit);
            }
        }
        if schedule.scheduled.len() > self.room {
            return ReadAhead::TooLarge {
                blocks: schedule.scheduled.len(),
                room: self.room,
            };
        }
        let threads = threads.clamp(1, schedule.pending.len().max(1));
        let schedule = FairMutex::new(schedule);
        let changed = Condvar::new();
        let work = || self.work(items, follow, cancel, read_block, &schedule, &changed);
        std::thread::scope(|scope| {
            for _ in 1..threads {
                let started = std::thread::Builder::new()
                    .name("read-ahead".into())
                    .spawn_scoped(scope, work);
                if let Err(error) = started {
                    // This thread reads what nobody else does.
                    tracing::warn!("a thread that reads ahead did not start: {error}");
                    break;
                }
            }
            work();
        });
        if cancel.is_cancelled() {
            return ReadAhead::Cancelled;
        }
        let schedule = schedule.into_inner();
        ReadAhead::Done {
            blocks: schedule.scheduled.len(),
            followed: schedule.followed,
            left_out: schedule.left_out,
            units: schedule.units,
            failed: schedule.failed,
        }
    }

    /// Reads units until none is left and no other thread can add one.
    fn work<T: Sync>(
        &self,
        items: &[ReadAheadItem<T>],
        follow: &(dyn Fn(&T) -> Vec<Range<u64>> + Sync),
        cancel: &CancellationToken,
        read_block: &(dyn Fn(u64) -> bool + Sync),
        schedule: &FairMutex<Schedule>,
        changed: &Condvar,
    ) {
        let mut state = schedule.lock();
        while !cancel.is_cancelled() {
            // The lowest unit with blocks to read that no other thread reads.
            let Some(unit) = state
                .pending
                .keys()
                .copied()
                .find(|unit| !state.reading.contains(unit))
            else {
                if state.reading.is_empty() {
                    break;
                }
                changed.wait_for(&mut state, IDLE_WAIT);
                continue;
            };
            state.reading.insert(unit);
            state.units += 1;
            while let Some(mut blocks) = state.pending.remove(&unit) {
                let completes = state.waiting.remove(&unit).unwrap_or_default();
                drop(state);

                blocks.sort_unstable();
                let mut failed = 0;
                for block in blocks {
                    if cancel.is_cancelled() {
                        break;
                    }
                    if !read_block(block) {
                        failed += 1;
                    }
                }
                state = schedule.lock();
                state.failed += failed;
                let mut finished = Vec::new();
                for item in completes {
                    if let Some(remaining) = state.remaining.get_mut(item) {
                        *remaining -= 1;
                        if *remaining == 0 {
                            finished.push(item);
                        }
                    }
                }
                if finished.is_empty() {
                    continue;
                }
                drop(state);

                let found: Vec<Range<u64>> = finished
                    .into_iter()
                    .filter_map(|item| items.get(item))
                    .flat_map(|item| follow(&item.then))
                    .collect();
                let found = self.blocks(&found);
                state = schedule.lock();
                for block in found {
                    if state.scheduled.contains(&block) {
                        continue;
                    }
                    if state.scheduled.len() >= self.room {
                        state.left_out += 1;
                        continue;
                    }
                    state.followed += 1;
                    state.add(block, self.unit);
                }
                changed.notify_all();
            }
            state.reading.remove(&unit);
            changed.notify_all();
        }
        drop(state);
        changed.notify_all();
    }

    /// The located blocks that hold `ranges`, by their offsets: in order, each
    /// once, none at or past the end of the image.
    fn blocks(&self, ranges: &[Range<u64>]) -> Vec<u64> {
        let mut blocks = Vec::new();
        for range in ranges {
            let end = range.end.min(self.image_len);
            if range.start >= end {
                continue;
            }
            let mut block = range.start - range.start % CACHE_BLOCK;
            while block < end {
                blocks.push(block);
                block += CACHE_BLOCK;
            }
        }
        blocks.sort_unstable();
        blocks.dedup();
        blocks
    }
}

#[cfg(test)]
#[path = "read_ahead_tests.rs"]
mod tests;
