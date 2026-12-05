//! Listing the directories of a walk before it comes to them.
//!
//! The walk takes one listing after the other and stays as it is: the rows, and
//! what a walk that is cut short leaves out, do not depend on the threads that
//! list ahead of it.

use std::collections::{BTreeMap, HashMap};

use parking_lot::{Condvar, Mutex};

use super::*;
use crate::core::evidence::image::{find_partition, Traced};
use crate::core::filesystem::volumes::lvm::LvmVolume;

/// Most threads that list directories at once.
const MAX_LISTERS: usize = 8;
/// Entries of finished listings kept for the walk before the threads wait for
/// it to take some.
const MAX_KEPT_ENTRIES: usize = 32_768;
/// Filesystem readers recurse as deep as on the command threads.
const LISTER_STACK_BYTES: usize = 16 * 1024 * 1024;

type Listing = anyhow::Result<Vec<FsNode>>;

/// Runs `walk` with the function it lists the directories of `volume_key` with.
/// It has to take the directories of a listing (the live ones) from the last to
/// the first, each followed by the ones below it.
pub(super) fn with_listings<T>(
    image: &Arc<EvidenceSession>,
    volume_key: &str,
    walk: impl FnOnce(&mut dyn FnMut(&str) -> Listing) -> T,
) -> T {
    let start = || {
        // The session keeps its volumes open, so a subtree is parsed once for
        // the whole walk instead of re-opened per directory.
        let mut session = FsSession::new(image);
        move |id: &str| session.children(id)
    };
    list_ahead(listing_threads(image, volume_key), volume_key, &start, walk)
}

/// [`with_listings`] with `threads` threads, each of which lists with what
/// `start` gives it.
fn list_ahead<L: FnMut(&str) -> Listing, T>(
    threads: usize,
    root: &str,
    start: &(impl Fn() -> L + Sync),
    walk: impl FnOnce(&mut dyn FnMut(&str) -> Listing) -> T,
) -> T {
    let mut list = start();
    if threads == 1 {
        return walk(&mut list);
    }
    let ahead = Ahead::default();
    ahead.state.lock().add(Place::default(), root);
    std::thread::scope(|scope| {
        for _ in 1..threads {
            let started = std::thread::Builder::new()
                .name("directory-lister".into())
                .stack_size(LISTER_STACK_BYTES)
                .spawn_scoped(scope, || ahead.list_directories(start()));
            if let Err(error) = started {
                // The walk lists what nobody else has.
                tracing::warn!("a thread that lists directories did not start: {error}");
                break;
            }
        }
        let _end = EndListing(&ahead);
        walk(&mut |id| ahead.take(id, &mut list))
    })
}

/// How many threads list the directories of `volume_key`.
///
/// More than one for ext and XFS volumes, and for LVM partitions whose logical
/// volumes hold no other file system: a listing reads a few metadata blocks
/// here and there and spends the rest on decoding them (in an E01 with large
/// chunks, on decompressing the chunks that hold them), and a thread opens
/// such a volume at almost no cost: ext with what the session keeps of it, XFS
/// by reading its superblock and root inode.
fn listing_threads(image: &Arc<EvidenceSession>, volume_key: &str) -> usize {
    if image.is_live() {
        return 1;
    }
    let lists_ahead = |kind| matches!(kind, PartitionKind::Ext4 | PartitionKind::Xfs);
    let listed_ahead = volume_key
        .strip_prefix("part:")
        .and_then(|number| find_partition(image, number).ok())
        .is_some_and(|partition| match partition.kind {
            // Every logical volume is walked with the partition.
            PartitionKind::Lvm => LvmVolume::open(image, partition).is_ok_and(|lvm| {
                let mut kinds = lvm.logical_volumes.iter().map(|volume| volume.kind);
                kinds.all(|kind| !holds_files(kind) || lists_ahead(kind))
            }),
            kind => lists_ahead(kind),
        });
    if listed_ahead {
        std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(MAX_LISTERS)
    } else {
        1
    }
}

/// When the walk comes to a directory, as something to sort by: its position
/// among the directories of its listing, counted from the last one, after the
/// place of the directory that was listed.
#[derive(Debug, Clone, Default, PartialEq, Eq, PartialOrd, Ord)]
struct Place(Vec<u32>);

/// What has become of a directory that was found.
enum Found {
    Waiting(Place),
    /// A thread is listing it.
    Listing,
    Listed(Traced<Listing>),
    /// The walk has its listing.
    Taken,
}

#[derive(Default)]
struct State {
    /// The directories to list, the one the walk comes to first in front.
    waiting: BTreeMap<Place, String>,
    /// Every directory found so far. One that is found again, as corrupt parent
    /// references can have it, is not listed ahead a second time.
    found: HashMap<String, Found>,
    /// Entries of the finished listings.
    kept: usize,
    over: bool,
}

impl State {
    fn add(&mut self, place: Place, id: &str) {
        if !self.found.contains_key(id) {
            self.found.insert(id.into(), Found::Waiting(place.clone()));
            self.waiting.insert(place, id.into());
        }
    }
}

#[derive(Default)]
struct Ahead {
    state: Mutex<State>,
    /// A directory can be listed, or the walk is over.
    work: Condvar,
    /// A directory has been listed.
    ready: Condvar,
}

impl Ahead {
    /// Lists directories until the walk is over.
    fn list_directories(&self, mut list: impl FnMut(&str) -> Listing) {
        // The walk would wait for a listing that never comes.
        let _end = EndOnPanic(self);
        while let Some((place, id)) = self.next() {
            let listing = Traced::of(|| list(&id));
            let mut state = self.state.lock();
            self.add_below(&mut state, &place, listing.get());
            state.kept += entries(listing.get());
            state.found.insert(id, Found::Listed(listing));
            drop(state);
            self.ready.notify_one();
        }
    }

    /// The next directory to list, or `None` when the walk is over.
    fn next(&self) -> Option<(Place, String)> {
        let mut state = self.state.lock();
        loop {
            if state.over {
                return None;
            }
            if state.kept < MAX_KEPT_ENTRIES {
                if let Some((place, id)) = state.waiting.pop_first() {
                    state.found.insert(id.clone(), Found::Listing);
                    return Some((place, id));
                }
            }
            self.work.wait(&mut state);
        }
    }

    /// The listing of directory `id` for the walk.
    fn take(&self, id: &str, list: &mut impl FnMut(&str) -> Listing) -> Listing {
        let mut state = self.state.lock();
        while let Some(found) = state.found.get_mut(id) {
            match std::mem::replace(found, Found::Taken) {
                Found::Listed(listing) => {
                    let listing = listing.into_value();
                    let was_full = state.kept >= MAX_KEPT_ENTRIES;
                    state.kept -= entries(&listing);
                    if was_full && state.kept < MAX_KEPT_ENTRIES {
                        self.work.notify_all();
                    }
                    return listing;
                }
                Found::Listing => {
                    *found = Found::Listing;
                    anyhow::ensure!(!state.over, "a thread that lists directories stopped");
                    self.ready.wait(&mut state);
                }
                Found::Waiting(place) => {
                    state.waiting.remove(&place);
                    drop(state);
                    let listing = list(id);
                    self.add_below(&mut self.state.lock(), &place, &listing);
                    return listing;
                }
                Found::Taken => break,
            }
        }
        drop(state);
        list(id)
    }

    /// Adds the directories that the listing of the one at `place` holds.
    fn add_below(&self, state: &mut State, place: &Place, listing: &Listing) {
        let Ok(children) = listing else {
            return;
        };
        let directories = children
            .iter()
            .rev()
            .filter(|child| child.kind == NodeKind::Dir && !child.deleted);
        for (position, child) in (0u32..).zip(directories) {
            let mut below = place.clone();
            below.0.push(position);
            state.add(below, &child.id);
            self.work.notify_one();
        }
    }

    fn end(&self) {
        self.state.lock().over = true;
        self.work.notify_all();
        self.ready.notify_all();
    }
}

fn entries(listing: &Listing) -> usize {
    listing.as_ref().map_or(0, Vec::len)
}

/// Ends the listing ahead when the walk is over, however it ends.
struct EndListing<'a>(&'a Ahead);

impl Drop for EndListing<'_> {
    fn drop(&mut self) {
        self.0.end();
    }
}

struct EndOnPanic<'a>(&'a Ahead);

impl Drop for EndOnPanic<'_> {
    fn drop(&mut self) {
        if std::thread::panicking() {
            self.0.end();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use super::*;
    use crate::core::filesystem::tree::fs_tree::Mactb;

    fn node(id: String, kind: NodeKind, deleted: bool) -> FsNode {
        FsNode {
            name: id.clone(),
            id,
            parent_id: None,
            kind,
            size: 0,
            deleted,
            inode: None,
            timestamps: Mactb::default(),
            link_target: None,
            has_snapshot: false,
        }
    }

    /// A made-up tree: what a directory holds follows from its id.
    fn listing(id: &str) -> Listing {
        let seed = id.bytes().fold(17usize, |hash, byte| {
            (hash * 31 + usize::from(byte)) % 1_000_003
        });
        anyhow::ensure!(seed % 23 != 0, "{id} is unreadable");
        let depth = id.matches('/').count();
        let mut entries: Vec<FsNode> = (0..seed % 9)
            .filter(|_| depth < 6)
            .map(|index| node(format!("{id}/{index}"), NodeKind::Dir, index == 5))
            .collect();
        entries.push(node(format!("{id}/file"), NodeKind::File, false));
        if seed % 7 == 0 {
            // A damaged directory that holds one above it again.
            entries.push(node("root/1".into(), NodeKind::Dir, false));
        }
        Ok(entries)
    }

    /// The ids a walk of up to `limit` directories finds, in its order.
    fn walk(limit: usize) -> impl FnOnce(&mut dyn FnMut(&str) -> Listing) -> Vec<String> {
        move |list| {
            let mut found = Vec::new();
            let mut seen = std::collections::HashSet::new();
            let mut stack = vec!["root".to_string()];
            while let Some(id) = stack.pop().filter(|_| seen.len() < limit) {
                if !seen.insert(id.clone()) {
                    continue;
                }
                match list(&id) {
                    Ok(entries) => {
                        for entry in entries {
                            if entry.kind == NodeKind::Dir && !entry.deleted {
                                stack.push(entry.id.clone());
                            }
                            found.push(entry.id);
                        }
                    }
                    Err(error) => found.push(format!("{error}")),
                }
            }
            found
        }
    }

    #[test]
    fn a_walk_finds_the_same_however_many_threads_list_ahead_of_it() {
        for limit in [1, 40, usize::MAX] {
            let expected = walk(limit)(&mut listing);
            assert!(
                limit != usize::MAX || expected.len() > 5000,
                "{}",
                expected.len()
            );
            for threads in [1, 2, 8] {
                let listed = AtomicUsize::new(0);
                let start = || {
                    |id: &str| {
                        listed.fetch_add(1, Ordering::Relaxed);
                        listing(id)
                    }
                };
                assert!(list_ahead(threads, "root", &start, walk(limit)) == expected);
                assert!(listed.into_inner() >= limit.min(40));
            }
        }
    }

    #[test]
    fn an_xfs_volume_is_listed_ahead_with_the_rows_of_one_thread() {
        use std::io::Write;
        let mut file = tempfile::NamedTempFile::new().expect("temporary image");
        file.write_all(include_bytes!(
            "../../../../../vendor/xfs-fuse/test_data/minimal-v4.bin"
        ))
        .expect("write image");
        let image = Arc::new(EvidenceSession::open(file.path()).expect("open image"));
        let partition = image
            .partitions
            .iter()
            .find(|partition| partition.kind == PartitionKind::Xfs)
            .expect("an XFS partition");
        let key = format!("part:{}", partition.id);
        let parallel = std::thread::available_parallelism()
            .map_or(1, usize::from)
            .min(MAX_LISTERS);
        assert_eq!(listing_threads(&image, &key), parallel);

        let start = || {
            let mut session = FsSession::new(&image);
            move |id: &str| session.children(id)
        };
        let alone = list_ahead(1, &key, &start, walk(usize::MAX));
        assert!(alone.len() > 2, "{alone:?}");
        assert_eq!(with_listings(&image, &key, walk(usize::MAX)), alone);
        assert_eq!(list_ahead(4, &key, &start, walk(usize::MAX)), alone);
    }

    #[test]
    fn a_listing_that_panics_ends_the_walk() {
        let start = || {
            |id: &str| {
                assert!(id.len() < 10, "made to fail");
                listing(id)
            }
        };
        let walked = std::panic::catch_unwind(|| list_ahead(4, "root", &start, walk(usize::MAX)));
        assert!(walked.is_err());
    }
}
