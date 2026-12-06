//! End-to-end global-search benchmark. Create a case for a real image and publish its volume
//! indexes. Cache the indexes in the working directory for later runs. Call
//! `core::search::global_search::run_global_search` directly to use the same engine path as
//! `global_search_start`: resolve the scope, scan in the worker pool, collect hit context, persist
//! results, and run CalcHash. Print a summary and elapsed times.
//!
//! Usage:
//!
//! ```text
//! just run-example-fast bench_global_search <image> <work_dir> [options]
//! --keys a,b           Comma-separated keywords (default: password)
//! --regex R            Regular expression (repeatable)
//! --hex H              Hex pattern (repeatable)
//! --codepages A,B      Encodings (UI defaults: UTF-8, GBK, UTF-16LE, UTF-16BE)
//! --match-case         Match case
//! --per-file-cap N     Max hits per file (default: 100)
//! --global-cap N       Max total hits (default: 200000)
//! --stop-after-first   Stop after the first hit in each file
//! --calc-hash          Add MD5 and SHA-256 for sources with hits
//! --no-deleted         Exclude deleted files
//! --partitions K,L     Restrict the scan to these volume keys
//! --repeat N           Number of runs (default: 1)
//!   --workers N          scan workers (default: one per logical core)
//!   --readers N          reads to keep in flight (default: the engine's target);
//!                        equal to --workers, every worker scans all the time
//! --rebuild            Discard cached indexes and rebuild them
//!   --explain            time the listing of scannable files, print its first rows and sum up
//!                        what a whole-volume search reads (the other names of hard-linked
//!                        files, deleted files, named data streams, sizes, the largest sources)
//! --check-context      Read back each hit after scanning and compare the reconstructed context
//!                      with the saved context. Decode the hit interval and verify the pattern
//!                      matches at the recorded byte offset.
//! --result-digest      Print the canonical SHA-256 of all results, ignoring scheduling-dependent
//!                      hit_seq. This lets us compare hits, encodings, context, and per-file counts.
//!                      `digest0` leaves out the match positions, as builds before them wrote.
//!   --dump-hits FILE     write one sorted line per result (path, offset, length, encoding,
//!                        pattern, hit count, size, context digest, node id) for a text diff
//!                        of two runs whose digests differ
//! --time-queries N     Time what the results page asks of a finished search, N times each:
//!                      pages (sorted, filtered, the files view, the last page), facets and a
//!                      full export
//!   --query-keyword K    keyword of the filtered page (default: the first pattern)
//! --verify N           Sample N files plus every file at least 128 MiB. Compare SHA-256 from
//!                      full streaming, chunked read_file_range, and odd-sized stream_file_range
//!                      reads to verify that random and streaming reads produce the same bytes.
//!                        The in-place reader (`with_range_reader`, reading into a
//!                        buffer that still holds stale bytes) is compared as a
//!                        fourth path.
//!   --verify-max-mib N   leave files larger than N MiB out of `--verify`
//! ```

use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::Mutex;
use std::time::Instant;

use anyhow::Context;
use lovelycarve_lib::core::casework::case::{
    self, CaseState, CreateCaseOptions, EvidenceRef, VolumePublish,
};
use lovelycarve_lib::core::casework::case_ledger_volumes::{
    self, IndexedVolume, VolumePublication,
};
use lovelycarve_lib::core::catalog::snapshot::volume_snapshot::{
    logical_volume_partition, DEFAULT_MAX_SNAPSHOT_ENTRIES,
};
use lovelycarve_lib::core::catalog::volume_index::{self, IndexSource};
use lovelycarve_lib::core::filesystem::evidence_session::EvidenceSession;
use lovelycarve_lib::core::filesystem::fs_all::FsAll;
use lovelycarve_lib::core::filesystem::tree::fs_tree::FsSession;
use lovelycarve_lib::core::search::global_search::{
    self, GlobalSearchOptions, GlobalSearchParams, GlobalSearchScope, ScanTuning,
};
use lovelycarve_lib::core::search::global_search_store::{self, GlobalSearchHit};
use lovelycarve_lib::core::search::keyword::keyword_pattern::{
    normalize_patterns, PatternKind, SearchPattern,
};
use lovelycarve_lib::core::search::keyword::keyword_search::{describe_issues, MatcherSet};
use lovelycarve_lib::core::{casework::case_ledger, casework::case_paths};
use tokio_util::sync::CancellationToken;

/// Use a fixed evidence ID independent of the runtime image handle, so repeat runs can reuse
/// indexes.
const BENCH_IMAGE_ID: &str = "bench";

struct Args {
    image: String,
    work_dir: PathBuf,
    keys: Vec<String>,
    regexes: Vec<String>,
    hexes: Vec<String>,
    codepages: Vec<String>,
    match_case: bool,
    per_file_cap: u32,
    global_cap: u32,
    stop_after_first: bool,
    calc_hash: bool,
    search_deleted: bool,
    partitions: Vec<String>,
    repeat: usize,
    rebuild: bool,
    explain: bool,
    verify: usize,
    check_context: bool,
    result_digest: bool,
    dump_hits: Option<PathBuf>,
    workers: Option<usize>,
    readers: Option<usize>,
    verify_max_bytes: u64,
    time_queries: usize,
    query_keyword: Option<String>,
}

fn split_list(value: &str) -> Vec<String> {
    value
        .split(',')
        .map(str::trim)
        .filter(|item| !item.is_empty())
        .map(str::to_string)
        .collect()
}

fn parse_args() -> anyhow::Result<Args> {
    let mut raw = std::env::args().skip(1);
    let usage = "usage: bench_global_search <image> <work_dir> [options]";
    let image = raw.next().context(usage)?;
    let work_dir = PathBuf::from(raw.next().context(usage)?);
    let mut args = Args {
        image,
        work_dir,
        keys: Vec::new(),
        regexes: Vec::new(),
        hexes: Vec::new(),
        codepages: split_list("UTF-8,GBK,UTF-16LE,UTF-16BE"),
        match_case: false,
        per_file_cap: 100,
        global_cap: 200_000,
        stop_after_first: false,
        calc_hash: false,
        search_deleted: true,
        partitions: Vec::new(),
        repeat: 1,
        rebuild: false,
        explain: false,
        verify: 0,
        check_context: false,
        result_digest: false,
        dump_hits: None,
        workers: None,
        readers: None,
        verify_max_bytes: u64::MAX,
        time_queries: 0,
        query_keyword: None,
    };
    while let Some(flag) = raw.next() {
        let mut value = |name: &str| raw.next().with_context(|| format!("{name} needs a value"));
        match flag.as_str() {
            "--keys" => args.keys = split_list(&value("--keys")?),
            "--regex" => args.regexes.push(value("--regex")?),
            "--hex" => args.hexes.push(value("--hex")?),
            "--time-queries" => args.time_queries = value("--time-queries")?.parse()?,
            "--query-keyword" => args.query_keyword = Some(value("--query-keyword")?),
            "--codepages" => args.codepages = split_list(&value("--codepages")?),
            "--match-case" => args.match_case = true,
            "--per-file-cap" => args.per_file_cap = value("--per-file-cap")?.parse()?,
            "--global-cap" => args.global_cap = value("--global-cap")?.parse()?,
            "--stop-after-first" => args.stop_after_first = true,
            "--calc-hash" => args.calc_hash = true,
            "--no-deleted" => args.search_deleted = false,
            "--partitions" => args.partitions = split_list(&value("--partitions")?),
            "--repeat" => args.repeat = value("--repeat")?.parse::<usize>()?.max(1),
            "--rebuild" => args.rebuild = true,
            "--explain" => args.explain = true,
            "--verify" => args.verify = value("--verify")?.parse()?,
            "--check-context" => args.check_context = true,
            "--result-digest" => args.result_digest = true,
            "--dump-hits" => args.dump_hits = Some(PathBuf::from(value("--dump-hits")?)),
            "--workers" => args.workers = Some(value("--workers")?.parse()?),
            "--readers" => args.readers = Some(value("--readers")?.parse()?),
            "--verify-max-mib" => {
                let mib: u64 = value("--verify-max-mib")?.parse()?;
                args.verify_max_bytes = mib.saturating_mul(1024 * 1024);
            }
            other => anyhow::bail!("unknown option {other}\n{usage}"),
        }
    }
    if args.keys.is_empty() && args.regexes.is_empty() && args.hexes.is_empty() {
        args.keys.push("password".to_string());
    }
    Ok(args)
}

/// Open or create the benchmark case and register the image as evidence.
fn open_bench_case(case_dir: &Path, image: &EvidenceSession) -> anyhow::Result<CaseState> {
    let mut case = if case_paths::ledger_path(case_dir).is_file() {
        case::open_case(case_dir)?
    } else {
        case::create_case(
            case_dir,
            CreateCaseOptions {
                name: "bench_global_search".to_string(),
                ..CreateCaseOptions::default()
            },
        )?
    };
    let info = image.info();
    case.register_evidence(&EvidenceRef {
        image_id: BENCH_IMAGE_ID.to_string(),
        path: info.path,
        source_format: info.source_format,
        size_bytes: info.size_bytes,
        added_at: case_ledger::now(),
        platform: None,
        manual_platform: None,
        evidence_type: None,
        parent_image_id: None,
    })?;
    Ok(case)
}

/// Snapshot and index every volume a case indexes and publish them through the
/// case; existing indexes are reused unless `rebuild`. A logical volume is in
/// its partition's index, so it gets none of its own.
fn ensure_index(
    image: &Arc<EvidenceSession>,
    case: &mut CaseState,
    rebuild: bool,
) -> anyhow::Result<()> {
    // Earlier builds of this benchmark also indexed logical volumes on their
    // own, so each search read their files twice.
    let doubled: Vec<String> = case
        .volumes()
        .iter()
        .filter(|record| {
            record.image_id == BENCH_IMAGE_ID
                && logical_volume_partition(&record.volume_key).is_some()
        })
        .map(|record| record.volume_key.clone())
        .collect();
    for volume_key in doubled {
        println!("index:   drop {volume_key} (its partition's index holds it)");
        case.drop_volume(BENCH_IMAGE_ID, &volume_key)?;
    }
    let existing = case_ledger_volumes::indexed_volumes(&case.dir, BENCH_IMAGE_ID)?;
    if !existing.is_empty() && !rebuild {
        println!("index:   reuse {} volumes", existing.len());
        return Ok(());
    }
    let cancel = CancellationToken::new();
    let fingerprint = image.evidence_fingerprint();
    for entry in FsAll::for_image(image).entries() {
        if let Some(partition) = logical_volume_partition(&entry.volume_key) {
            println!(
                "index:   {} ({:?}) is in the index of {partition}",
                entry.volume_key, entry.kind
            );
            continue;
        }
        let started = Instant::now();
        let built_at = case_ledger::now();
        let walked = match volume_index::walk_volume_index(
            image,
            &IndexSource {
                image_id: BENCH_IMAGE_ID,
                volume_key: &entry.volume_key,
                vol_id: entry.vol_id,
                built_at: &built_at,
                fingerprint: &fingerprint,
                truncated: false,
            },
            DEFAULT_MAX_SNAPSHOT_ENTRIES,
            &cancel,
            &mut |_| {},
            &mut |_| {},
        ) {
            Ok(walked) => walked,
            Err(err) => {
                println!(
                    "index:   skip {} ({:?}): {err:#}",
                    entry.volume_key, entry.kind
                );
                continue;
            }
        };
        let staged = volume_index::staged_index_path(&case.staging_dir(), &entry.volume_key);
        volume_index::write_verified(&walked.built, &staged)?;
        let published = case.publish_volume(
            &staged,
            VolumePublication {
                image_id: BENCH_IMAGE_ID.to_string(),
                volume_key: entry.volume_key.clone(),
                vol_id: entry.vol_id,
                source_size: walked.source_volume_size,
                fingerprint: fingerprint.clone(),
                index_file: String::new(),
                built_at,
                entry_count: walked.entry_count,
                truncated: walked.truncated,
            },
        )?;
        if published == VolumePublish::Discarded {
            println!("index:   {} superseded", entry.volume_key);
            continue;
        }
        println!(
            "index:   {} ({:?}) {} rows in {:.1}s",
            entry.volume_key,
            entry.kind,
            walked.entry_count,
            started.elapsed().as_secs_f64()
        );
    }
    Ok(())
}

/// Rows and their bytes.
#[derive(Default, Clone, Copy)]
struct Tally {
    rows: u64,
    bytes: u64,
}

impl Tally {
    fn add(&mut self, size: u64) {
        self.rows += 1;
        self.bytes += size;
    }
}

impl std::fmt::Display for Tally {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "{} rows, {:.2} GiB",
            self.rows,
            self.bytes as f64 / 1_073_741_824.0
        )
    }
}

/// Times the listing of each volume's scannable files (what the engine's
/// `resolve_sources` reads), prints its first rows (the order of the rows
/// decides how local the reads of a scan are) and sums up what a search of
/// the whole volume reads: the rows that name a node an earlier row named
/// (the other names of a hard-linked file), deleted files, named data
/// streams, the sizes and the largest sources.
fn explain_sources(volumes: &[IndexedVolume]) -> anyhow::Result<()> {
    const SIZE_CLASSES: [(&str, u64); 5] = [
        ("under 1 KiB", 1 << 10),
        ("under 64 KiB", 64 << 10),
        ("under 1 MiB", 1 << 20),
        ("under 32 MiB", 32 << 20),
        ("32 MiB and more", u64::MAX),
    ];
    let wof_stream = format!(":{}", hex::encode("WofCompressedData"));
    for volume in volumes {
        let index = volume_index::open(&volume.index)?;
        let started = Instant::now();
        let mut first: Vec<(String, String)> = Vec::new();
        let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut largest: Vec<(u64, String, String)> = Vec::new();
        let (mut all, mut repeated, mut deleted) =
            (Tally::default(), Tally::default(), Tally::default());
        let (mut streams, mut wof_streams, mut wof_repeated) =
            (Tally::default(), Tally::default(), Tally::default());
        let mut classes = [Tally::default(); SIZE_CLASSES.len()];
        // The visitor never breaks, so every file is seen.
        let _complete = volume_index::visit_files(&index, None, None, &mut |file| {
            if first.len() < 8 {
                first.push((file.nid.to_string(), file.path.to_string()));
            }
            all.add(file.size);
            let named_before = !seen.insert(file.nid.to_string());
            if named_before {
                repeated.add(file.size);
            }
            if file.deleted {
                deleted.add(file.size);
            }
            if file.nid.starts_with("ntfs-ads:") {
                streams.add(file.size);
                if file.nid.ends_with(&wof_stream) {
                    wof_streams.add(file.size);
                    if named_before {
                        wof_repeated.add(file.size);
                    }
                }
            }
            let class = SIZE_CLASSES
                .iter()
                .position(|&(_, below)| file.size < below)
                .unwrap_or(SIZE_CLASSES.len() - 1);
            classes[class].add(file.size);
            if largest.len() < 8 || largest.last().is_some_and(|last| file.size > last.0) {
                largest.push((file.size, file.nid.to_string(), file.path.to_string()));
                largest.sort_by(|left, right| right.0.cmp(&left.0));
                largest.truncate(8);
            }
            Ok(ControlFlow::Continue(()))
        })?;
        println!(
            "explain: {} {all} in {:.2}s",
            volume.volume_key,
            started.elapsed().as_secs_f64()
        );
        println!("  node ids named before:  {repeated}");
        println!("  deleted:                {deleted}");
        println!(
            "  named data streams:     {streams} (WofCompressedData: {wof_streams}, of them \
             named before: {wof_repeated})"
        );
        for ((label, _), tally) in SIZE_CLASSES.iter().zip(&classes) {
            println!("  {label:<22}  {tally}");
        }
        println!("  largest:");
        for (size, nid, path) in &largest {
            println!(
                "    {:>10.1} MiB  {nid}  {path}",
                *size as f64 / 1_048_576.0
            );
        }
        println!("  first rows:");
        for (nid, path) in &first {
            println!("    {nid}  {path}");
        }
    }
    Ok(())
}

/// The SHA-256 of one file through each read path: streamed whole,
/// `read_file_range` in 1 MiB pieces, `stream_file_range` in odd pieces
/// (3 MiB + 17 bytes) from start to end, and the in-place reader
/// (`with_range_reader`) in pieces of 1 MiB + 13 bytes into a buffer filled
/// with 0xA5 beforehand, so a hole the reader fails to zero shows up. A node
/// without an in-place reader repeats the first digest as the fourth.
fn ranged_read_digests(
    session: &mut FsSession<'_>,
    node_id: &str,
    size: u64,
) -> anyhow::Result<[String; 4]> {
    use sha2::Digest as _;
    let mut streamed = sha2::Sha256::new();
    session.stream_file(node_id, 4 * 1024 * 1024, |chunk| {
        streamed.update(chunk);
        Ok(())
    })?;
    let mut ranged = sha2::Sha256::new();
    let mut offset = 0u64;
    while offset < size {
        let bytes = session.read_file_range(node_id, offset, 1024 * 1024)?;
        if bytes.is_empty() {
            break;
        }
        offset += bytes.len() as u64;
        ranged.update(&bytes);
    }
    let mut odd = sha2::Sha256::new();
    session.stream_file_range(node_id, 0, size, 3 * 1024 * 1024 + 17, |chunk| {
        odd.update(chunk);
        Ok(())
    })?;
    let streamed = hex::encode(streamed.finalize());
    let mut buffer = vec![0xA5u8; 1024 * 1024 + 13];
    let in_place = session.with_range_reader(node_id, |read_at| -> anyhow::Result<String> {
        let mut digest = sha2::Sha256::new();
        let mut offset = 0u64;
        loop {
            buffer.fill(0xA5);
            let read = read_at(offset, &mut buffer)?;
            digest.update(&buffer[..read]);
            offset += read as u64;
            if read < buffer.len() {
                return Ok(hex::encode(digest.finalize()));
            }
        }
    })?;
    let in_place = match in_place {
        Some(digest) => digest?,
        None => streamed.clone(),
    };
    Ok([
        streamed,
        hex::encode(ranged.finalize()),
        hex::encode(odd.finalize()),
        in_place,
    ])
}

fn verify_ranged_reads(
    image: &Arc<EvidenceSession>,
    volumes: &[IndexedVolume],
    sample: usize,
    max_bytes: u64,
) -> anyhow::Result<()> {
    let mut files: Vec<(String, String, u64)> = Vec::new();
    for volume in volumes {
        let index = volume_index::open(&volume.index)?;
        // The visitor never breaks, so every file is seen.
        let _complete = volume_index::visit_files(&index, None, None, &mut |file| {
            if file.size > 0 {
                files.push((file.nid.to_string(), file.path.to_string(), file.size));
            }
            Ok(ControlFlow::Continue(()))
        })?;
    }
    let stride = (files.len() / sample.max(1)).max(1);
    let picked: Vec<&(String, String, u64)> = files
        .iter()
        .enumerate()
        .filter(|(index, (_, _, size))| {
            *size <= max_bytes && (index % stride == 0 || *size >= 128 * 1024 * 1024)
        })
        .map(|(_, file)| file)
        .collect();
    println!("verify:  {} of {} files", picked.len(), files.len());
    let started = Instant::now();
    let mut session = FsSession::new(image);
    let mut mismatches = 0usize;
    let mut failures = 0usize;
    let mut bytes = 0u64;
    for (node_id, path, size) in picked {
        match ranged_read_digests(&mut session, node_id, *size) {
            Ok([streamed, ranged, odd, in_place]) => {
                bytes += size;
                if streamed != ranged || streamed != odd || streamed != in_place {
                    mismatches += 1;
                    println!("  MISMATCH {node_id} {path} ({size} bytes)");
                }
            }
            Err(err) => {
                failures += 1;
                println!("  read failed {node_id} {path}: {err:#}");
            }
        }
    }
    println!(
        "verify:  {:.2} GiB compared in {:.1}s, {mismatches} mismatches, {failures} read failures",
        bytes as f64 / 1_073_741_824.0,
        started.elapsed().as_secs_f64()
    );
    if mismatches > 0 {
        anyhow::bail!("{mismatches} files differ between streamed and ranged reads");
    }
    Ok(())
}

/// Read back and decode each hit window, starting 64 bytes before the hit and reading `len + 192`
/// bytes. The stored context should be a prefix of the decoded text. Context is capped by line
/// count, so truncation ends at a newline.
fn check_contexts(
    image: &Arc<EvidenceSession>,
    case_dir: &Path,
    search_id: &str,
) -> anyhow::Result<()> {
    use lovelycarve_lib::core::search::global_search_store::{
        GlobalSearchDistinct, GlobalSearchPageQuery,
    };
    use lovelycarve_lib::core::search::keyword::keyword_search::SearchEncoding;
    let started = Instant::now();
    let mut session = FsSession::new(image);
    let mut after_seq: Option<u64> = None;
    let mut checked = 0u64;
    let mut mismatches = 0u64;
    let mut full_match: std::collections::HashMap<String, Option<regex::Regex>> =
        std::collections::HashMap::new();
    loop {
        let page = global_search_store::page(
            case_dir,
            BENCH_IMAGE_ID,
            &GlobalSearchPageQuery {
                search_id: search_id.to_string(),
                skip: 0,
                limit: 2000,
                keyword: None,
                distinct: GlobalSearchDistinct::None,
                after_seq,
                filter: Default::default(),
                sort: Default::default(),
            },
        )?;
        let Some(last) = page.items.last() else {
            break;
        };
        after_seq = Some(last.hit_seq);
        for hit in &page.items {
            let start = hit.file_offset.saturating_sub(64);
            let raw = session.read_file_range(&hit.node_id, start, hit.match_len as usize + 192)?;
            let encoding = SearchEncoding::from_label(&hit.encoding)
                .with_context(|| format!("unknown encoding {}", hit.encoding))?;
            let decoded = encoding.decode_to_string(&raw);
            let consistent = decoded.starts_with(&hit.context_full)
                && (decoded.len() == hit.context_full.len()
                    || decoded[hit.context_full.len()..].starts_with('\n'));
            // Decode the hit bytes using the recorded encoding. They should equal the keyword with
            // case ignored, or match the regex over the entire interval.
            let matched_start = (hit.file_offset - start) as usize;
            let matched = raw
                .get(matched_start..matched_start + hit.match_len as usize)
                .map(|bytes| encoding.decode_to_string(bytes))
                .is_some_and(|text| match hit.pattern_kind.as_str() {
                    "regex" => full_match
                        .entry(hit.pattern.clone())
                        .or_insert_with(|| {
                            regex::Regex::new(&format!("(?i)(?s)^(?:{})$", hit.pattern)).ok()
                        })
                        .as_ref()
                        .is_some_and(|re| re.is_match(&text)),
                    _ => text.to_lowercase() == hit.pattern.to_lowercase(),
                });
            if !matched {
                mismatches += 1;
                if mismatches <= 5 {
                    println!(
                        "  OFFSET MISMATCH {} @{:#x} len {} ({}): {:?}",
                        hit.file_path, hit.file_offset, hit.match_len, hit.encoding, hit.pattern
                    );
                }
            }
            if !consistent {
                mismatches += 1;
                if mismatches <= 5 {
                    println!(
                        "  CONTEXT MISMATCH {} @{:#x}: stored {:?} vs reread {:?}",
                        hit.file_path, hit.file_offset, hit.context_full, decoded
                    );
                }
            }
            checked += 1;
        }
    }
    println!(
        "context: {checked} records re-read in {:.1}s, {mismatches} mismatches",
        started.elapsed().as_secs_f64()
    );
    if mismatches > 0 {
        anyhow::bail!("{mismatches} stored contexts differ from re-read bytes");
    }
    Ok(())
}

/// Every stored record of a search, in the order the store pages them.
fn stored_records(case_dir: &Path, search_id: &str) -> anyhow::Result<Vec<GlobalSearchHit>> {
    use global_search_store::{GlobalSearchDistinct, GlobalSearchPageQuery};
    let mut records = Vec::new();
    let mut after_seq = None;
    loop {
        let page = global_search_store::page(
            case_dir,
            BENCH_IMAGE_ID,
            &GlobalSearchPageQuery {
                search_id: search_id.to_string(),
                skip: 0,
                limit: 2000,
                keyword: None,
                distinct: GlobalSearchDistinct::None,
                after_seq,
                filter: Default::default(),
                sort: Default::default(),
            },
        )?;
        let Some(last) = page.items.last() else {
            return Ok(records);
        };
        after_seq = Some(last.hit_seq);
        records.extend(page.items);
    }
}

/// Writes one line per record, sorted, for comparing two runs with a text
/// diff: path, offset, length, encoding, pattern, the file's hit count and
/// size and a digest of the context, and last the node id, so that runs over
/// indexes that name the nodes differently compare without it.
fn dump_hits(stored: &[GlobalSearchHit], path: &Path) -> anyhow::Result<()> {
    use sha2::Digest as _;
    let mut lines: Vec<String> = stored
        .iter()
        .map(|hit| {
            let context = hex::encode(&sha2::Sha256::digest(hit.context_full.as_bytes())[..6]);
            format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\t{}\t{context}\t{}",
                hit.file_path,
                hit.file_offset,
                hit.match_len,
                hit.encoding,
                hit.pattern_kind,
                hit.pattern,
                hit.match_count,
                hit.file_size,
                hit.node_id
            )
        })
        .collect();
    lines.sort();
    std::fs::write(path, lines.join("\n") + "\n")
        .with_context(|| format!("write {}", path.display()))
}

fn result_digest(stored: &[GlobalSearchHit]) -> anyhow::Result<()> {
    use sha2::Digest as _;

    let mut records = Vec::new();
    let mut base_records = Vec::new();
    for record in stored {
        let mut record = record.clone();
        record.hit_seq = 0;
        records.push(serde_json::to_vec(&record)?);
        // Builds before match positions serialized the rest alike.
        record.match_start = None;
        record.match_chars = None;
        base_records.push(serde_json::to_vec(&record)?);
    }
    let digest = |records: &mut Vec<Vec<u8>>| {
        records.sort();
        let mut hash = sha2::Sha256::new();
        for record in records.iter() {
            hash.update((record.len() as u64).to_le_bytes());
            hash.update(record);
        }
        hex::encode(hash.finalize())
    };
    println!(
        "digest:  {} records {}",
        records.len(),
        digest(&mut records)
    );
    println!(
        "digest0: {} records {}",
        base_records.len(),
        digest(&mut base_records)
    );
    Ok(())
}

/// Times one query `rounds` times: the fastest and the median run, in milliseconds, and what the
/// last run returned.
fn time_query<T>(
    label: &str,
    rounds: usize,
    mut query: impl FnMut() -> anyhow::Result<T>,
    describe: impl Fn(&T) -> String,
) -> anyhow::Result<()> {
    let mut times = Vec::with_capacity(rounds);
    let mut last = None;
    for _ in 0..rounds {
        let started = Instant::now();
        let result = query()?;
        times.push(started.elapsed().as_secs_f64() * 1000.0);
        last = Some(result);
    }
    times.sort_by(f64::total_cmp);
    let median = times[times.len() / 2];
    let shown = last.as_ref().map(&describe).unwrap_or_default();
    println!(
        "query:   {label:<28} min {:>8.2} ms  median {median:>8.2} ms  {shown}",
        times[0]
    );
    Ok(())
}

/// What the results page asks of a finished search: the first page, the counts by pattern,
/// pages sorted each way, the files view, filtered pages, the last page and a full export.
fn time_queries(
    case_dir: &Path,
    search_id: &str,
    rounds: usize,
    keyword: &str,
) -> anyhow::Result<()> {
    use global_search_store::{
        GlobalSearchDistinct, GlobalSearchHitFilter, GlobalSearchHitSort, GlobalSearchPage,
        GlobalSearchPageQuery, GlobalSearchPatternRef, GlobalSearchSortKey,
    };
    let base = GlobalSearchPageQuery {
        search_id: search_id.to_string(),
        skip: 0,
        limit: 200,
        keyword: None,
        distinct: GlobalSearchDistinct::None,
        after_seq: None,
        filter: GlobalSearchHitFilter::default(),
        sort: GlobalSearchHitSort::default(),
    };
    let sorted = |key: GlobalSearchSortKey, desc: bool| GlobalSearchHitSort {
        key: Some(key),
        desc,
    };
    let rows = |page: &GlobalSearchPage| format!("{} rows of {}", page.items.len(), page.total);
    let page = |query: GlobalSearchPageQuery| {
        move || global_search_store::page(case_dir, BENCH_IMAGE_ID, &query)
    };
    let facets = global_search_store::facets(case_dir, BENCH_IMAGE_ID, search_id)?;
    let total = facets.total;
    let first_pattern = facets.patterns.first().map(|facet| GlobalSearchPatternRef {
        pattern: facet.pattern.clone(),
        pattern_kind: facet.pattern_kind.clone(),
    });
    time_query("page", rounds, page(base.clone()), rows)?;
    time_query(
        "facets",
        rounds,
        || global_search_store::facets(case_dir, BENCH_IMAGE_ID, search_id),
        |facets| {
            format!(
                "{} hits, {} patterns, {} volumes",
                facets.total,
                facets.patterns.len(),
                facets.volumes.len()
            )
        },
    )?;
    for (label, key, desc) in [
        ("sort name", GlobalSearchSortKey::Name, false),
        ("sort path desc", GlobalSearchSortKey::Path, true),
        ("sort offset", GlobalSearchSortKey::Offset, false),
    ] {
        let query = GlobalSearchPageQuery {
            sort: sorted(key, desc),
            ..base.clone()
        };
        time_query(label, rounds, page(query), rows)?;
    }
    let last = GlobalSearchPageQuery {
        skip: total.saturating_sub(200),
        sort: sorted(GlobalSearchSortKey::Path, false),
        ..base.clone()
    };
    time_query("last page, sort path", rounds, page(last), rows)?;
    let files = GlobalSearchPageQuery {
        distinct: GlobalSearchDistinct::File,
        ..base.clone()
    };
    time_query("files view", rounds, page(files.clone()), rows)?;
    let busiest = GlobalSearchPageQuery {
        sort: sorted(GlobalSearchSortKey::MatchCount, true),
        ..files
    };
    time_query("files view, sort hits", rounds, page(busiest), rows)?;
    if let Some(pattern) = first_pattern {
        let filtered = GlobalSearchPageQuery {
            filter: GlobalSearchHitFilter {
                patterns: vec![pattern],
                ..GlobalSearchHitFilter::default()
            },
            ..base.clone()
        };
        time_query("pattern filter", rounds, page(filtered), rows)?;
    }
    let keyword_page = GlobalSearchPageQuery {
        keyword: Some(keyword.to_string()),
        ..base.clone()
    };
    time_query("keyword filter", rounds, page(keyword_page), rows)?;
    let export = GlobalSearchPageQuery {
        limit: u64::MAX,
        sort: sorted(GlobalSearchSortKey::Path, false),
        ..base
    };
    time_query(
        "export, sort path",
        rounds,
        || {
            let mut bytes = 0usize;
            let count =
                global_search_store::export_rows(case_dir, BENCH_IMAGE_ID, &export, |hit| {
                    bytes += hit.context_full.len();
                    Ok(())
                })?;
            Ok((count, bytes))
        },
        |(count, bytes)| format!("{count} rows, {bytes} context bytes"),
    )?;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .init();
    let args = parse_args()?;
    let case_dir = args.work_dir.join("case");

    // The snapshot header stores the image ID and imports verify it against the index source. A
    // fixed ID lets repeat runs reuse the index.
    let image = Arc::new(EvidenceSession::open_with_id(
        BENCH_IMAGE_ID.to_string(),
        &args.image,
    )?);
    println!(
        "image:   {} ({:?}, {} bytes)",
        args.image,
        image.info().source_format,
        image.info().size_bytes
    );
    let mut case = open_bench_case(&case_dir, &image)?;
    ensure_index(&image, &mut case, args.rebuild)?;
    let volumes = case_ledger_volumes::indexed_volumes(&case_dir, BENCH_IMAGE_ID)?;
    if args.explain {
        explain_sources(&volumes)?;
    }
    if args.verify > 0 {
        return verify_ranged_reads(&image, &volumes, args.verify, args.verify_max_bytes);
    }

    let options = GlobalSearchOptions {
        patterns: args
            .hexes
            .iter()
            .map(|text| SearchPattern::new(PatternKind::Hex, text.as_str()))
            .collect(),
        keys: args.keys.clone(),
        regexes: args.regexes.clone(),
        codepages: args.codepages.clone(),
        match_case: args.match_case,
        search_deleted: args.search_deleted,
        search_empty_space: false,
        calc_hash: args.calc_hash,
        scope: GlobalSearchScope {
            partitions: args.partitions.clone(),
            tags: Vec::new(),
            ..GlobalSearchScope::default()
        },
        per_file_cap: args.per_file_cap,
        stop_after_first: args.stop_after_first,
        global_cap: args.global_cap,
    };
    let encodings = global_search::resolve_encodings(&options.codepages)?;
    let patterns = normalize_patterns(&options.patterns, &options.keys, &options.regexes);
    let matchers = MatcherSet::build_patterns(&patterns, args.match_case, &encodings)
        .map_err(|issues| anyhow::anyhow!(describe_issues(&patterns, &issues)))?;
    println!(
        "search:  keys={:?} regexes={:?} hexes={:?} codepages={:?} match_case={} per_file_cap={} global_cap={} calc_hash={}",
        args.keys,
        args.regexes,
        args.hexes,
        args.codepages,
        args.match_case,
        args.per_file_cap,
        args.global_cap,
        args.calc_hash
    );

    for run in 0..args.repeat {
        let search_id = format!("bench-{}-{run}", std::process::id());
        let cancel = CancellationToken::new();
        let started = Instant::now();
        let last_report = Mutex::new(Instant::now());
        let on_progress = |progress: &global_search::ScanProgress| {
            let Ok(mut last) = last_report.lock() else {
                return;
            };
            if last.elapsed().as_secs_f64() >= 5.0 {
                *last = Instant::now();
                eprintln!(
                    "  .. {:>6.1}s {}/{} files, {} hits in {} files, {} MiB",
                    started.elapsed().as_secs_f64(),
                    progress.files_done,
                    progress.files_total,
                    progress.hits,
                    progress.matched_files,
                    progress.bytes >> 20
                );
            }
        };
        let params = GlobalSearchParams {
            image: &image,
            case_dir: &case_dir,
            image_id: BENCH_IMAGE_ID,
            search_id: &search_id,
            options: &options,
            patterns: &patterns,
            matchers: &matchers,
            cancel_flag: &cancel,
            on_progress: &on_progress,
            tuning: ScanTuning {
                workers: args.workers,
                readers: args.readers,
            },
        };
        let summary = global_search::run_global_search(&params)?;
        let elapsed = started.elapsed();
        println!(
            "run {run}: {:.2}s status={} files={}/{} matched_files={} matches={} records={} read_errors={} truncated={} read={} MiB",
            elapsed.as_secs_f64(),
            summary.status,
            summary.files_scanned,
            summary.files_total,
            summary.matched_file_count,
            summary.total_matches,
            summary.record_count,
            summary.read_errors,
            summary.truncated,
            summary.bytes_scanned >> 20
        );
        if args.check_context {
            check_contexts(&image, &case_dir, &search_id)?;
        }
        if args.result_digest || args.dump_hits.is_some() {
            let stored = stored_records(&case_dir, &search_id)?;
            if args.result_digest {
                result_digest(&stored)?;
            }
            if let Some(path) = &args.dump_hits {
                dump_hits(&stored, path)?;
            }
        }
        if args.time_queries > 0 {
            let keyword = args
                .query_keyword
                .clone()
                .or_else(|| patterns.first().map(|pattern| pattern.text.clone()))
                .unwrap_or_default();
            time_queries(&case_dir, &search_id, args.time_queries, &keyword)?;
        }
        global_search_store::delete(&case_dir, BENCH_IMAGE_ID, &search_id)?;
    }
    Ok(())
}
