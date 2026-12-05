use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex as StdMutex;

use super::*;

/// A decode unit of four located blocks.
const UNIT: u64 = 4 * CACHE_BLOCK;

fn pass(room: usize) -> Pass {
    Pass {
        unit: UNIT,
        image_len: 64 * CACHE_BLOCK,
        room,
    }
}

/// The bytes of located block `number`.
fn block(number: u64) -> Range<u64> {
    number * CACHE_BLOCK..(number + 1) * CACHE_BLOCK
}

fn item<T>(ranges: Vec<Range<u64>>, then: T) -> ReadAheadItem<T> {
    ReadAheadItem { ranges, then }
}

/// Runs `pass` on one thread and returns its outcome and the blocks it read,
/// by number, in order. `fails` names a block whose read fails.
fn run_alone<T: Sync>(
    pass: &Pass,
    items: &[ReadAheadItem<T>],
    follow: &(dyn Fn(&T) -> Vec<Range<u64>> + Sync),
    fails: Option<u64>,
) -> (ReadAhead, Vec<u64>) {
    let reads = StdMutex::new(Vec::new());
    let outcome = pass.run(items, follow, 1, &CancellationToken::new(), &|offset| {
        let number = offset / CACHE_BLOCK;
        reads.lock().expect("reads").push(number);
        Some(number) != fails
    });
    (outcome, reads.into_inner().expect("reads"))
}

#[test]
fn a_pass_reads_every_block_once_a_unit_at_a_time_the_lowest_first() {
    let items = [
        item(vec![block(9), block(8)], ()),
        // Blocks 0 to 2, part of each at either end.
        item(vec![1000..2 * CACHE_BLOCK + 5], ()),
        item(vec![block(2)], ()),
        // Past the end of the image.
        item(vec![70 * CACHE_BLOCK..80 * CACHE_BLOCK], ()),
    ];
    let (outcome, reads) = run_alone(&pass(64), &items, &|_| Vec::new(), None);
    assert_eq!(reads, vec![0, 1, 2, 8, 9]);
    assert_eq!(
        outcome,
        ReadAhead::Done {
            blocks: 5,
            followed: 0,
            left_out: 0,
            units: 2,
            failed: 0,
        }
    );
}

#[test]
fn follow_ups_join_the_pass_once_their_item_is_in() {
    let items = [
        item(vec![block(4), block(5)], 'a'),
        item(vec![block(12)], 'b'),
        // In two units: it is followed when both are in.
        item(vec![block(0), block(14)], 'c'),
    ];
    let follow = |then: &char| match then {
        // A unit not read yet, the unit being read, one read already, and a
        // block read already.
        'a' => vec![block(13), block(6), block(1), block(5)],
        'c' => vec![block(20)],
        _ => Vec::new(),
    };
    let (outcome, reads) = run_alone(&pass(64), &items, &follow, None);
    // Unit 1 takes block 6 along; unit 0, read already, is read again next,
    // and unit 3 reads block 13 with its own.
    assert_eq!(reads, vec![0, 4, 5, 6, 1, 12, 13, 14, 20]);
    assert_eq!(
        outcome,
        ReadAhead::Done {
            blocks: 9,
            followed: 4,
            left_out: 0,
            units: 5,
            failed: 0,
        }
    );
}

#[test]
fn a_pass_reads_no_more_blocks_than_it_has_room_for() {
    let items = [item(vec![block(0), block(1), block(2), block(3)], ())];
    let (outcome, reads) = run_alone(&pass(3), &items, &|_| Vec::new(), None);
    assert_eq!(outcome, ReadAhead::TooLarge { blocks: 4, room: 3 });
    assert!(reads.is_empty());

    let items = [item(vec![block(0), block(1)], ())];
    let follow = |_: &()| vec![block(20), block(21), block(22)];
    let (outcome, reads) = run_alone(&pass(3), &items, &follow, None);
    assert_eq!(reads, vec![0, 1, 20]);
    assert_eq!(
        outcome,
        ReadAhead::Done {
            blocks: 3,
            followed: 1,
            left_out: 2,
            units: 2,
            failed: 0,
        }
    );
}

#[test]
fn a_block_that_cannot_be_read_is_left_out() {
    let items = [item(vec![block(0), block(1), block(2)], ())];
    let (outcome, reads) = run_alone(&pass(64), &items, &|_| vec![block(7)], Some(1));
    // The item is followed all the same.
    assert_eq!(reads, vec![0, 1, 2, 7]);
    assert_eq!(
        outcome,
        ReadAhead::Done {
            blocks: 4,
            followed: 1,
            left_out: 0,
            units: 2,
            failed: 1,
        }
    );
}

#[test]
fn a_cancelled_pass_stops() {
    let items: Vec<_> = (0..32)
        .map(|number| item(vec![block(number)], ()))
        .collect();
    let cancel = CancellationToken::new();
    let reads = AtomicUsize::new(0);
    let outcome = pass(64).run(&items, &|_| vec![block(40)], 4, &cancel, &|_| {
        if reads.fetch_add(1, Ordering::SeqCst) == 2 {
            cancel.cancel();
        }
        true
    });
    assert_eq!(outcome, ReadAhead::Cancelled);
    // Each thread finishes no more than the block it was reading.
    assert!(reads.into_inner() < 8);
}

#[test]
fn many_threads_read_every_block_once() {
    let mut state = 0x2545_f491_4f6c_dd1d_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        state
    };
    let items: Vec<_> = (0..200)
        .map(|index| {
            let first = next() % 60;
            let ranges = vec![block(first), block(first + next() % 4)];
            item(ranges, (index, next() % 64))
        })
        .collect();
    let follow = |&(index, target): &(usize, u64)| {
        if index % 3 == 0 {
            vec![block(target)]
        } else {
            Vec::new()
        }
    };
    let counts = StdMutex::new(HashMap::new());
    let outcome = pass(64).run(&items, &follow, 8, &CancellationToken::new(), &|offset| {
        *counts.lock().expect("counts").entry(offset).or_insert(0) += 1;
        true
    });
    let counts = counts.into_inner().expect("counts");
    assert!(counts.values().all(|&count| count == 1), "{counts:?}");
    let ReadAhead::Done { blocks, failed, .. } = outcome else {
        panic!("{outcome:?}");
    };
    assert_eq!((blocks, failed), (counts.len(), 0));
}

#[test]
fn a_pass_leaves_in_the_located_cache_the_bytes_a_read_returns() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("vendor/ewf/tests/data/ntfs_sample.E01");
    let image = DiskImage::open(&path).expect("open the E01 sample");
    let cancel = CancellationToken::new();
    // Its chunks are smaller than a located block.
    assert!(!image.reads_ahead());
    let items = [item(vec![0..3 * CACHE_BLOCK], ())];
    assert_eq!(
        image.read_ahead(&items, &|_| Vec::new(), 2, &cancel),
        ReadAhead::NotWorthwhile
    );

    assert!(image.len() >= 6 * CACHE_BLOCK);
    let cache = image
        .block_cache
        .as_ref()
        .expect("an E01 keeps a located cache");
    let pass = Pass {
        unit: 2 * CACHE_BLOCK,
        image_len: image.len(),
        room: cache.capacity(),
    };
    let outcome = pass.run(
        &items,
        &|_| vec![5 * CACHE_BLOCK..5 * CACHE_BLOCK + 1],
        2,
        &cancel,
        &|block| image.cache_block(cache, block),
    );
    assert_eq!(
        outcome,
        ReadAhead::Done {
            blocks: 4,
            followed: 1,
            left_out: 0,
            units: 3,
            failed: 0,
        }
    );
    for number in [0, 1, 2, 5] {
        assert!(cache.state.lock().get(number * CACHE_BLOCK).is_some());
    }
    let fresh = DiskImage::open(&path).expect("open the E01 sample again");
    let length = 6 * CACHE_BLOCK as usize;
    assert_eq!(
        image
            .read_range(1000, length)
            .expect("read through the cache"),
        fresh.read_range(1000, length).expect("read afresh")
    );

    let raw = tempfile::NamedTempFile::new().expect("temporary image");
    std::fs::write(raw.path(), vec![0; 1 << 20]).expect("write image");
    let raw = DiskImage::open(raw.path()).expect("open RAW image");
    assert!(!raw.reads_ahead());
    assert_eq!(
        raw.read_ahead(&items, &|_| Vec::new(), 2, &cancel),
        ReadAhead::NotWorthwhile
    );
}
