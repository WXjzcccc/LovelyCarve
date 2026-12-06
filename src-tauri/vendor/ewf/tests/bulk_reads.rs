//! Large reads must agree with the cached serial path, including unaligned
//! ranges, segment boundaries, final chunks and EWF2 compression; a
//! sequential scan must decode each large chunk once, and small reads must
//! not decode a large chunk again that a bulk read kept.
use std::io::Write;
use std::ops::Range;
use std::path::Path;

use ewf::EwfReader;
use flate2::{write::ZlibEncoder, Compression};
use md5::{Digest, Md5};
use std::sync::{
    atomic::{AtomicU64, AtomicUsize, Ordering},
    Arc, Mutex, PoisonError,
};

struct TracedSource {
    bytes: Vec<u8>,
    reads: AtomicUsize,
    last_offset: AtomicU64,
    fail_offset: AtomicU64,
}

impl ewf::SegmentBacking for TracedSource {
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
        self.reads.fetch_add(1, Ordering::Relaxed);
        self.last_offset.store(offset, Ordering::Relaxed);
        // Bulk reads fetch several stored chunks at once, so fail every read
        // that covers the poisoned offset, not only one that starts there.
        let fail = self.fail_offset.load(Ordering::Relaxed);
        if (offset..offset.saturating_add(buffer.len() as u64)).contains(&fail) {
            return Err(std::io::Error::other("injected source failure"));
        }
        let start = offset.min(self.bytes.len() as u64) as usize;
        let count = buffer.len().min(self.bytes.len() - start);
        buffer[..count].copy_from_slice(&self.bytes[start..start + count]);
        Ok(count)
    }
    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }
}

#[test]
fn bulk_reads_preserve_hot_cache_and_propagate_worker_failures(
) -> Result<(), Box<dyn std::error::Error>> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/ntfs_sample.E01");
    let source = Arc::new(TracedSource {
        bytes: std::fs::read(path)?,
        reads: AtomicUsize::new(0),
        last_offset: AtomicU64::new(0),
        fail_offset: AtomicU64::new(u64::MAX),
    });
    let reader =
        EwfReader::open_from_sources(vec![ewf::SegmentSource::from_backing(source.clone())])?;
    let mut hot = [0; 4096];
    reader.read_at(&mut hot, 0)?;
    let mut bulk = vec![0; 5 * 1024 * 1024];
    reader.read_at(&mut bulk, 0)?;
    source.reads.store(0, Ordering::Relaxed);
    let mut again = [0; 4096];
    reader.read_at(&mut again, 0)?;
    assert_eq!(again, hot);
    assert_eq!(
        source.reads.load(Ordering::Relaxed),
        0,
        "bulk scan evicted hot metadata"
    );

    // Locate a stored chunk through a real positioned read. The bulk path must
    // revalidate source bytes even if that chunk already exists in the LRU.
    reader.read_at(&mut again, 33 * reader.chunk_size())?;
    source.fail_offset.store(
        source.last_offset.load(Ordering::Relaxed),
        Ordering::Relaxed,
    );
    assert!(
        reader.read_at(&mut bulk, 0).is_err(),
        "worker I/O failure was swallowed"
    );
    assert_eq!(reader.read_at(&mut again, 0)?, again.len());
    assert_eq!(again, hot);
    Ok(())
}

#[test]
fn bulk_reads_match_serial_bytes_and_acquisition_hashes() -> Result<(), Box<dyn std::error::Error>>
{
    bulk_reads_match_serial_bytes()?;
    // With as many bulk reads in progress as the pool has threads, a bulk
    // read decodes on the calling thread instead of handing spans to the
    // pool: the bytes, counts and hashes are the same. Only this test crowds
    // the counter, so the pass above ran through the pool.
    let _crowd: Vec<_> = (0..rayon::current_num_threads())
        .map(|_| ewf::hold_bulk_read())
        .collect();
    bulk_reads_match_serial_bytes()
}

fn bulk_reads_match_serial_bytes() -> Result<(), Box<dyn std::error::Error>> {
    for name in [
        "ntfs_sample.E01",
        "multiseg_v1.E01",
        "ewfacquire_clean.E01",
        "zeros_128s.Ex01",
        "zeros_128s_compressed.Ex01",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/data")
            .join(name);
        for lazy in [false, true] {
            let reader = if lazy {
                EwfReader::open_lazy(&path)?
            } else {
                EwfReader::open(&path)?
            };
            let size = reader.total_size() as usize;
            let mut expected = vec![0; size];
            // Below the bulk threshold: exercises the original serial path.
            for (index, destination) in expected.chunks_mut(65521).enumerate() {
                assert_eq!(
                    reader.read_at(destination, (index * 65521) as u64)?,
                    destination.len()
                );
            }
            if let Some(stored) = reader.stored_hashes().md5 {
                assert_eq!(<[u8; 16]>::from(Md5::digest(&expected)), stored, "{name}");
            }
            for offset in [0, 1, 32767, 32768, size.saturating_sub(513), size, size + 1] {
                let mut output = vec![0xa5; 1024 * 1024 + 17];
                let count = reader.read_at(&mut output, offset as u64)?;
                let count_expected = output.len().min(size.saturating_sub(offset));
                assert_eq!(count, count_expected, "{name} lazy={lazy} offset={offset}");
                if count > 0 {
                    assert_eq!(&output[..count], &expected[offset..offset + count]);
                }
                assert!(output[count..].iter().all(|byte| *byte == 0xa5));
            }
            let mut digest = Md5::new();
            let mut offset = 0;
            let mut buffer = vec![0; 3 * 1024 * 1024 + 71];
            while offset < size {
                let count = reader.read_at(&mut buffer, offset as u64)?;
                assert!(count > 0);
                digest.update(&buffer[..count]);
                offset += count;
            }
            assert_eq!(digest.finalize()[..], Md5::digest(&expected)[..]);
        }
    }
    Ok(())
}

const MIB: usize = 1024 * 1024;

/// 2 MiB chunks: EnCase's "4096 sectors per chunk".
const LARGE_CHUNK_SECTORS: u32 = 4096;
const LARGE_CHUNK: usize = LARGE_CHUNK_SECTORS as usize * 512;

/// A segment in memory that logs every positioned read and fails the reads
/// that cover `fail_offset`.
struct LoggedSource {
    bytes: Vec<u8>,
    reads: Mutex<Vec<Range<u64>>>,
    fail_offset: AtomicU64,
}

impl LoggedSource {
    fn new(bytes: Vec<u8>) -> Arc<Self> {
        Arc::new(Self {
            bytes,
            reads: Mutex::new(Vec::new()),
            fail_offset: AtomicU64::new(u64::MAX),
        })
    }

    /// For each of `offsets`, how many reads since the last call covered it.
    fn take_reads_of(&self, offsets: &[u64]) -> Vec<usize> {
        let reads = std::mem::take(&mut *self.reads.lock().unwrap_or_else(PoisonError::into_inner));
        offsets
            .iter()
            .map(|offset| reads.iter().filter(|read| read.contains(offset)).count())
            .collect()
    }
}

impl ewf::SegmentBacking for LoggedSource {
    fn read_at(&self, buffer: &mut [u8], offset: u64) -> std::io::Result<usize> {
        let range = offset..offset.saturating_add(buffer.len() as u64);
        let fail = range.contains(&self.fail_offset.load(Ordering::Relaxed));
        self.reads
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(range);
        if fail {
            return Err(std::io::Error::other("injected source failure"));
        }
        let start = offset.min(self.bytes.len() as u64) as usize;
        let count = buffer.len().min(self.bytes.len() - start);
        buffer[..count].copy_from_slice(&self.bytes[start..start + count]);
        Ok(count)
    }

    fn len(&self) -> u64 {
        self.bytes.len() as u64
    }
}

/// Media bytes that compress, but not to nothing: pseudo-random bytes in
/// every other 4 KiB block.
fn media(len: usize) -> Vec<u8> {
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut bytes = vec![0u8; len];
    for block in bytes.chunks_mut(8192) {
        let random = block.len().min(4096);
        for byte in &mut block[..random] {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            *byte = state as u8;
        }
    }
    bytes
}

/// A one-segment EnCase 6 image and where it stores its chunks.
struct Synthetic {
    bytes: Vec<u8>,
    /// File offset of every chunk's stored bytes.
    chunk_offsets: Vec<u64>,
}

/// Serialize `media` (whole sectors) as an EnCase 6 image with the sections
/// volume, sectors, table, table2 and done, in chunks of `sectors_per_chunk`
/// sectors; the last chunk is partial when `media` ends inside it. Chunks are
/// zlib streams, except the `raw` ones, stored with their Adler-32 trailer,
/// which is wrong for `corrupt`.
fn encase_image(
    media: &[u8],
    sectors_per_chunk: u32,
    raw: &[usize],
    corrupt: Option<usize>,
) -> Result<Synthetic, Box<dyn std::error::Error>> {
    let mut stored = Vec::new();
    for (index, data) in media.chunks(sectors_per_chunk as usize * 512).enumerate() {
        if raw.contains(&index) {
            let checksum = adler2::adler32_slice(data) ^ u32::from(corrupt == Some(index));
            let mut bytes = data.to_vec();
            bytes.extend_from_slice(&checksum.to_le_bytes());
            stored.push((false, bytes));
        } else {
            let mut encoder = ZlibEncoder::new(Vec::new(), Compression::fast());
            encoder.write_all(data)?;
            stored.push((true, encoder.finish()?));
        }
    }
    let chunk_count = u32::try_from(stored.len())?;
    let mut volume = [0u8; 1052];
    volume[0] = 1;
    volume[4..8].copy_from_slice(&chunk_count.to_le_bytes());
    volume[8..12].copy_from_slice(&sectors_per_chunk.to_le_bytes());
    volume[12..16].copy_from_slice(&512u32.to_le_bytes());
    volume[16..24].copy_from_slice(&(media.len() as u64 / 512).to_le_bytes());
    volume[52] = 1;
    let checksum = adler2::adler32_slice(&volume[..1048]);
    volume[1048..1052].copy_from_slice(&checksum.to_le_bytes());
    // The sectors data follows the file header, the volume section and the
    // sectors descriptor.
    let data_offset =
        (ewf::FILE_HEADER_SIZE + 2 * ewf::SECTION_DESCRIPTOR_SIZE + volume.len()) as u64;
    let mut table = vec![0u8; 24];
    table[..4].copy_from_slice(&chunk_count.to_le_bytes());
    table[8..16].copy_from_slice(&data_offset.to_le_bytes());
    let checksum = adler2::adler32_slice(&table[..20]);
    table[20..24].copy_from_slice(&checksum.to_le_bytes());
    let mut sectors = Vec::new();
    let mut chunk_offsets = Vec::new();
    for (compressed, chunk) in &stored {
        let relative = u32::try_from(sectors.len())?;
        let flag = if *compressed { 0x8000_0000 } else { 0 };
        table.extend_from_slice(&(relative | flag).to_le_bytes());
        chunk_offsets.push(data_offset + u64::from(relative));
        sectors.extend_from_slice(chunk);
    }
    let checksum = adler2::adler32_slice(&table[24..]);
    table.extend_from_slice(&checksum.to_le_bytes());

    // File header: signature, fields start, segment number 1, fields end.
    let mut bytes = ewf::EVF_SIGNATURE.to_vec();
    bytes.extend_from_slice(&[1, 1, 0, 0, 0]);
    for (kind, body) in [
        ("volume", &volume[..]),
        ("sectors", &sectors[..]),
        ("table", &table[..]),
        ("table2", &table[..]),
        ("done", &[][..]),
    ] {
        let start = bytes.len() as u64;
        let size = (ewf::SECTION_DESCRIPTOR_SIZE + body.len()) as u64;
        let next = if kind == "done" { start } else { start + size };
        let mut descriptor = [0u8; ewf::SECTION_DESCRIPTOR_SIZE];
        descriptor[..kind.len()].copy_from_slice(kind.as_bytes());
        descriptor[16..24].copy_from_slice(&next.to_le_bytes());
        descriptor[24..32].copy_from_slice(&size.to_le_bytes());
        let checksum = adler2::adler32_slice(&descriptor[..72]);
        descriptor[72..76].copy_from_slice(&checksum.to_le_bytes());
        bytes.extend_from_slice(&descriptor);
        bytes.extend_from_slice(body);
    }
    Ok(Synthetic {
        bytes,
        chunk_offsets,
    })
}

/// Open `image` from memory and clear the reads opening it made.
fn open_logged(
    image: &Synthetic,
) -> Result<(Arc<LoggedSource>, EwfReader), Box<dyn std::error::Error>> {
    let source = LoggedSource::new(image.bytes.clone());
    let reader =
        EwfReader::open_from_sources(vec![ewf::SegmentSource::from_backing(source.clone())])?;
    source.take_reads_of(&[]);
    Ok((source, reader))
}

/// Four whole 2 MiB chunks and a partial fifth one; chunk 2 is stored raw.
fn large_chunk_media() -> Vec<u8> {
    media(4 * LARGE_CHUNK + MIB + 3 * 512)
}

#[test]
fn sequential_bulk_reads_decode_each_large_chunk_once() -> Result<(), Box<dyn std::error::Error>> {
    let media = large_chunk_media();
    let image = encase_image(&media, LARGE_CHUNK_SECTORS, &[2], None)?;
    assert_eq!(image.chunk_offsets.len(), 5);
    // Reads within a chunk, reads that drift across chunk boundaries, and
    // reads longer than a chunk that start and end inside one.
    for (start, read_len) in [
        (0, MIB),
        (4097, MIB + 17),
        (LARGE_CHUNK - 512, 3 * MIB + 71),
    ] {
        let (source, reader) = open_logged(&image)?;
        assert_eq!(reader.chunk_size(), LARGE_CHUNK as u64);
        let mut buffer = vec![0; read_len];
        let mut offset = start;
        while offset < media.len() {
            let count = reader.read_at(&mut buffer, offset as u64)?;
            assert_eq!(count, read_len.min(media.len() - offset));
            assert!(
                buffer[..count] == media[offset..offset + count],
                "start={start} read_len={read_len} offset={offset}"
            );
            offset += count;
        }
        let expected: Vec<usize> = (1..=image.chunk_offsets.len())
            .map(|end| usize::from(end * LARGE_CHUNK > start))
            .collect();
        assert_eq!(
            source.take_reads_of(&image.chunk_offsets),
            expected,
            "start={start} read_len={read_len}"
        );
    }
    Ok(())
}

#[test]
fn kept_large_chunks_never_hide_a_failing_chunk() -> Result<(), Box<dyn std::error::Error>> {
    let media = large_chunk_media();
    let covers = |offset: usize, length: usize, chunk: usize| {
        offset < (chunk + 1) * LARGE_CHUNK && offset + length > chunk * LARGE_CHUNK
    };

    // A raw chunk with a wrong Adler-32 trailer fails every read that covers
    // it, in part or whole, with the error a small read of it reports.
    let image = encase_image(&media, LARGE_CHUNK_SECTORS, &[2], Some(2))?;
    let (_, reader) = open_logged(&image)?;
    let small = reader
        .read_at(&mut [0; 4096], 2 * LARGE_CHUNK as u64 + 512)
        .map_err(|error| error.to_string());
    assert!(
        small
            .as_ref()
            .is_err_and(|error| error.contains("checksum")),
        "{small:?}"
    );
    for read_len in [MIB, 3 * MIB] {
        let mut buffer = vec![0; read_len];
        for offset in (0..media.len()).step_by(MIB / 2) {
            let result = reader.read_at(&mut buffer, offset as u64);
            if covers(offset, read_len, 2) {
                let error = result.map_err(|error| error.to_string());
                assert_eq!(
                    error.as_ref().err(),
                    small.as_ref().err(),
                    "offset={offset}"
                );
            } else {
                let count = result?;
                assert!(buffer[..count] == media[offset..offset + count]);
            }
        }
    }

    // An I/O failure in a chunk's stored bytes fails every read that covers
    // the chunk, the second time round too: a failed chunk is never kept.
    let image = encase_image(&media, LARGE_CHUNK_SECTORS, &[2], None)?;
    let (source, reader) = open_logged(&image)?;
    source
        .fail_offset
        .store(image.chunk_offsets[3], Ordering::Relaxed);
    let mut buffer = vec![0; MIB];
    for _ in 0..2 {
        for offset in (0..media.len()).step_by(MIB / 2) {
            let result = reader.read_at(&mut buffer, offset as u64);
            if covers(offset, MIB, 3) {
                assert!(result.is_err(), "offset={offset}");
            } else {
                let count = result?;
                assert!(buffer[..count] == media[offset..offset + count]);
            }
        }
    }
    source.fail_offset.store(u64::MAX, Ordering::Relaxed);
    let offset = 3 * LARGE_CHUNK + MIB / 2;
    assert_eq!(reader.read_at(&mut buffer, offset as u64)?, MIB);
    assert!(buffer[..] == media[offset..offset + MIB]);
    Ok(())
}

#[test]
fn bulk_reads_of_large_chunks_leave_the_chunk_lru_alone() -> Result<(), Box<dyn std::error::Error>>
{
    let media = large_chunk_media();
    let image = encase_image(&media, LARGE_CHUNK_SECTORS, &[2], None)?;
    let (source, reader) = open_logged(&image)?;
    let mut hot = [0; 4096];
    reader.read_at(&mut hot, 512)?;
    source.take_reads_of(&[]);
    let mut buffer = vec![0; MIB];
    let mut offset = 0;
    while offset < media.len() {
        offset += reader.read_at(&mut buffer, offset as u64)?;
    }
    // Chunk 0 is in the LRU, and the scan still reads it from the source.
    let chunks = image.chunk_offsets.len();
    assert_eq!(source.take_reads_of(&image.chunk_offsets), vec![1; chunks]);
    assert_eq!(reader.read_at(&mut hot, 512)?, hot.len());
    assert!(hot[..] == media[512..512 + hot.len()]);
    assert_eq!(source.take_reads_of(&image.chunk_offsets), vec![0; chunks]);
    Ok(())
}

#[test]
fn small_reads_take_large_chunks_from_the_kept_pages() -> Result<(), Box<dyn std::error::Error>> {
    let media = large_chunk_media();
    let image = encase_image(&media, LARGE_CHUNK_SECTORS, &[2], None)?;
    let (source, reader) = open_logged(&image)?;
    let read_small = |offset: usize| -> Result<(), Box<dyn std::error::Error>> {
        let mut small = [0; 4096];
        assert_eq!(reader.read_at(&mut small, offset as u64)?, small.len());
        assert!(
            small[..] == media[offset..offset + small.len()],
            "offset={offset}"
        );
        Ok(())
    };
    // A bulk read from inside chunk 0 to inside chunk 2 (stored raw) keeps
    // both chunks' pages and decodes chunk 1 into the caller's buffer.
    reader.read_at(&mut vec![0; 2 * LARGE_CHUNK], MIB as u64)?;
    source.take_reads_of(&[]);
    // Small reads take the kept pages, also outside the bytes the bulk read
    // returned, and decode only chunk 1.
    for offset in [
        512,
        MIB + 512,
        LARGE_CHUNK + 4096,
        2 * LARGE_CHUNK + 512,
        2 * LARGE_CHUNK + MIB + 512,
    ] {
        read_small(offset)?;
    }
    assert_eq!(
        source.take_reads_of(&image.chunk_offsets),
        vec![0, 1, 0, 0, 0]
    );
    // The pages entered the chunk LRU, as the decodes they spared would have,
    // so they outlast the kept pages, which the next two bulk reads take over.
    reader.read_at(&mut vec![0; MIB], (3 * LARGE_CHUNK + MIB) as u64)?;
    reader.read_at(&mut vec![0; MIB], (4 * LARGE_CHUNK) as u64)?;
    assert_eq!(
        source.take_reads_of(&image.chunk_offsets),
        vec![0, 0, 0, 1, 1]
    );
    read_small(512)?;
    read_small(2 * LARGE_CHUNK + 512)?;
    assert_eq!(source.take_reads_of(&image.chunk_offsets), vec![0; 5]);
    Ok(())
}

#[test]
fn threads_missing_one_chunk_decode_it_once() -> Result<(), Box<dyn std::error::Error>> {
    // Threads sharing one reader start in the same large chunk at once: one
    // of them decodes it, the others wait for that decode.
    let media = large_chunk_media();
    let image = encase_image(&media, LARGE_CHUNK_SECTORS, &[2], None)?;
    let (source, reader) = open_logged(&image)?;
    let threads = 8;
    let start = std::sync::Barrier::new(threads);
    std::thread::scope(|scope| {
        for thread in 0..threads {
            let (reader, media, start) = (&reader, &media, &start);
            scope.spawn(move || {
                let offset = LARGE_CHUNK + thread * 64 * 1024 + 512;
                let mut small = vec![0; 64 * 1024];
                start.wait();
                assert_eq!(
                    reader.read_at(&mut small, offset as u64).unwrap(),
                    small.len()
                );
                assert!(
                    small[..] == media[offset..offset + small.len()],
                    "offset={offset}"
                );
            });
        }
    });
    assert_eq!(
        source.take_reads_of(&image.chunk_offsets),
        vec![0, 1, 0, 0, 0]
    );
    Ok(())
}

#[test]
fn a_held_cache_capacity_keeps_more_chunks_until_dropped() -> Result<(), Box<dyn std::error::Error>>
{
    let media = large_chunk_media();
    let image = encase_image(&media, LARGE_CHUNK_SECTORS, &[2], None)?;
    let source = LoggedSource::new(image.bytes.clone());
    // A reader that keeps two decoded chunks.
    let reader =
        EwfReader::open_sources_lazy(vec![ewf::SegmentSource::from_backing(source.clone())], 2, 8)?;
    let read_chunk = |chunk: usize| -> Result<(), Box<dyn std::error::Error>> {
        let offset = chunk * LARGE_CHUNK + 512;
        let mut small = [0; 4096];
        assert_eq!(reader.read_at(&mut small, offset as u64)?, small.len());
        assert!(
            small[..] == media[offset..offset + small.len()],
            "offset={offset}"
        );
        Ok(())
    };
    let chunks = image.chunk_offsets.len();
    source.take_reads_of(&[]);
    let hold = reader.hold_cache_capacity(chunks);
    for _ in 0..2 {
        for chunk in 0..chunks {
            read_chunk(chunk)?;
        }
    }
    assert_eq!(source.take_reads_of(&image.chunk_offsets), vec![1; chunks]);
    drop(hold);
    // Back at two chunks: the two read last stay, the others are decoded
    // again.
    read_chunk(3)?;
    read_chunk(4)?;
    read_chunk(0)?;
    assert_eq!(
        source.take_reads_of(&image.chunk_offsets),
        vec![1, 0, 0, 0, 0]
    );
    Ok(())
}

#[test]
fn small_chunks_are_decoded_again_by_the_next_bulk_read() -> Result<(), Box<dyn std::error::Error>>
{
    // A 32 KiB chunk two 1 MiB reads share is not kept: decoding it again
    // costs a thirty-second of the read.
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/ntfs_sample.E01");
    let source = LoggedSource::new(std::fs::read(path)?);
    let reader =
        EwfReader::open_from_sources(vec![ewf::SegmentSource::from_backing(source.clone())])?;
    assert_eq!(reader.chunk_size(), 32768);
    let (shared, ..) = reader.debug_chunk(MIB / 32768)?;
    source.take_reads_of(&[]);
    let mut buffer = vec![0; MIB + 17];
    reader.read_at(&mut buffer, 0)?;
    reader.read_at(&mut buffer, (MIB + 17) as u64)?;
    assert_eq!(source.take_reads_of(&[shared]), vec![2]);
    Ok(())
}
