//! Pages, counts and exports of a search's hits, read from its chunks in
//! sequence order.
//!
//! The meaning is the reference SQL's: `after_seq` keeps hits after the
//! cursor; the filter keeps hits whose pattern, node, source kind, encoding
//! and volume are in its lists; a keyword keeps hits whose lowercased context
//! preview, file name, file path or pattern contains the lowercased keyword;
//! deduplication then keeps the first hit per file `node_id`, per MD5 or per
//! SHA-256 (falling back to the node id for sources without that digest);
//! `total` counts what is kept. A sort key orders the kept hits, equal keys in
//! scan order.
//! A source's digest is the one stored for it when that is not empty, else the
//! one its hits were written with, as the former in-place update left them.

use std::collections::{HashMap, HashSet};

use case_columns::hits::{HitReader, SourceText};
use case_columns::{HitView, TextMatcher};
use rayon::prelude::*;

use super::chunks::{hit_at, Digests, SearchChunks};
use super::*;
use crate::core::search::global_search_scan::preview_of;

/// A keyword filter.
struct Keyword {
    /// The keyword, lowercased.
    needle: String,
    /// The same, for texts that are ASCII; `None` when the keyword is not.
    ascii: Option<TextMatcher>,
    /// Whether the keyword has a character of the " / " that joins the lines
    /// of a preview.
    crosses_lines: bool,
}

impl Keyword {
    fn of(keyword: Option<&str>) -> Option<Self> {
        let needle = keyword
            .map(str::trim)
            .filter(|keyword| !keyword.is_empty())?
            .to_lowercase();
        let ascii = needle
            .is_ascii()
            .then(|| TextMatcher::new(&needle))
            .flatten();
        Some(Self {
            crosses_lines: needle.contains([' ', '/']),
            needle,
            ascii,
        })
    }

    /// Whether the lowercased `text` contains the keyword. An ASCII text
    /// lowercases to its ASCII folding, so it needs no copy.
    fn matches(&self, text: &str) -> bool {
        if text.is_ascii() {
            self.ascii
                .as_ref()
                .is_some_and(|matcher| matcher.contains(text.as_bytes()))
        } else {
            text.to_lowercase().contains(&self.needle)
        }
    }

    /// Whether the preview that `context` gives contains the keyword.
    ///
    /// The preview is made of cut lines of the context joined by " / ", so a
    /// context without the keyword gives a preview without it, unless the
    /// keyword crosses a join. Only other contexts need their preview.
    fn matches_preview_of(&self, context: &str) -> bool {
        if context.is_ascii() {
            let Some(matcher) = &self.ascii else {
                return false;
            };
            let may_cross = self.crosses_lines && context.contains('\n');
            if !may_cross && !matcher.contains(context.as_bytes()) {
                return false;
            }
        }
        self.matches(&preview_of(context))
    }
}

/// One of the digests of a source.
#[derive(Clone, Copy)]
enum Digest {
    Md5,
    Sha256,
}

/// The `digest` of source `source` (node `node`) of a chunk: the one stored for
/// the node when it is not empty, else the one its hits were written with.
fn source_digest<'a>(
    chunk: &HitView<'a>,
    source: u32,
    node: &str,
    digests: &'a Digests,
    digest: Digest,
) -> anyhow::Result<&'a str> {
    let stored = digests.get(node).map(|(md5, sha256)| match digest {
        Digest::Md5 => md5.as_str(),
        Digest::Sha256 => sha256.as_str(),
    });
    if let Some(stored) = stored.filter(|stored| !stored.is_empty()) {
        return Ok(stored);
    }
    let field = match digest {
        Digest::Md5 => SourceText::Md5,
        Digest::Sha256 => SourceText::Sha256,
    };
    Ok(chunk.source_text(source, field)?)
}

/// The group of a source under digest deduplication: its digest, or its own
/// node id when it has none. Node ids never start with a digest prefix.
fn digest_group(prefix: &str, digest: &str, node: &str) -> String {
    if digest.is_empty() {
        node.to_string()
    } else {
        format!("{prefix}:{digest}")
    }
}

/// What a query keeps, in sequence order.
enum Kept {
    /// Every hit from these rows on, one start per chunk.
    Tail(Vec<u32>),
    /// These (chunk, row) pairs.
    Rows(Vec<(u32, u32)>),
}

fn first_rows(search: &SearchChunks, after_seq: Option<u64>) -> Vec<u32> {
    search
        .chunks
        .iter()
        .map(|chunk| after_seq.map_or(0, |seq| chunk.first_after(seq)))
        .collect()
}

/// The deduplication key of each source of a chunk, as ids shared by all
/// chunks.
fn source_keys(
    chunk: &HitView<'_>,
    distinct: GlobalSearchDistinct,
    digests: &Digests,
    ids: &mut HashMap<String, u32>,
) -> anyhow::Result<Vec<u32>> {
    (0..chunk.source_count())
        .map(|source| {
            let node = chunk.source_text(source, SourceText::NodeId)?;
            let key = match distinct {
                GlobalSearchDistinct::Md5 => digest_group(
                    "md5",
                    source_digest(chunk, source, node, digests, Digest::Md5)?,
                    node,
                ),
                GlobalSearchDistinct::Sha256 => digest_group(
                    "sha",
                    source_digest(chunk, source, node, digests, Digest::Sha256)?,
                    node,
                ),
                GlobalSearchDistinct::None | GlobalSearchDistinct::File => node.to_string(),
            };
            let next = ids.len() as u32;
            Ok(*ids.entry(key).or_insert(next))
        })
        .collect()
}

/// The rows of a chunk from `start` on whose preview, file name, file path or
/// pattern contains the keyword.
fn matching_rows(chunk: &HitView<'_>, start: u32, keyword: &Keyword) -> anyhow::Result<Vec<u32>> {
    let sources = (0..chunk.source_count())
        .into_par_iter()
        .with_min_len(4096)
        .map(|source| {
            Ok(
                keyword.matches(chunk.source_text(source, SourceText::FileName)?)
                    || keyword.matches(chunk.source_text(source, SourceText::FilePath)?),
            )
        })
        .collect::<anyhow::Result<Vec<bool>>>()?;
    let patterns = (0..chunk.pattern_count())
        .map(|pattern| Ok(keyword.matches(chunk.pattern(pattern)?.0)))
        .collect::<anyhow::Result<Vec<bool>>>()?;
    let rows = chunk.scan(start..chunk.row_count(), |reader, rows| {
        let mut matched = Vec::new();
        for row in rows {
            let source = chunk.source_of(row)?;
            let keeps = sources.get(source as usize).copied().unwrap_or(false)
                || patterns
                    .get(chunk.pattern_of(row)? as usize)
                    .copied()
                    .unwrap_or(false)
                || match chunk.preview(row)? {
                    Some(preview) => keyword.matches(preview),
                    None => keyword.matches_preview_of(reader.context(row)?),
                };
            if keeps {
                matched.push(row);
            }
        }
        Ok::<_, anyhow::Error>(matched)
    })?;
    Ok(rows.concat())
}

/// Which pattern, source and encoding ids of one chunk a filter keeps;
/// `None` where it keeps every id.
struct ChunkFilter {
    patterns: Option<Vec<bool>>,
    sources: Option<Vec<bool>>,
    encodings: Option<Vec<bool>>,
}

/// Whether `value` is in `list`; an empty list holds everything.
fn listed(list: &[String], value: &str) -> bool {
    list.is_empty() || list.iter().any(|item| item == value)
}

impl ChunkFilter {
    fn of(chunk: &HitView<'_>, filter: &GlobalSearchHitFilter) -> anyhow::Result<Self> {
        let patterns = if filter.patterns.is_empty() {
            None
        } else {
            Some(
                (0..chunk.pattern_count())
                    .map(|id| {
                        let (pattern, kind) = chunk.pattern(id)?;
                        Ok(filter
                            .patterns
                            .iter()
                            .any(|wanted| wanted.pattern == pattern && wanted.pattern_kind == kind))
                    })
                    .collect::<anyhow::Result<Vec<bool>>>()?,
            )
        };
        let sources = if filter.nodes.is_empty()
            && filter.source_kinds.is_empty()
            && filter.volumes.is_empty()
        {
            None
        } else {
            Some(
                (0..chunk.source_count())
                    .map(|source| {
                        Ok(listed(
                            &filter.nodes,
                            chunk.source_text(source, SourceText::NodeId)?,
                        ) && listed(
                            &filter.source_kinds,
                            chunk.source_text(source, SourceText::SourceKind)?,
                        ) && listed(
                            &filter.volumes,
                            chunk.source_text(source, SourceText::VolumeKey)?,
                        ))
                    })
                    .collect::<anyhow::Result<Vec<bool>>>()?,
            )
        };
        let encodings = if filter.encodings.is_empty() {
            None
        } else {
            Some(
                (0..chunk.encoding_count())
                    .map(|id| Ok(listed(&filter.encodings, chunk.encoding(id)?)))
                    .collect::<anyhow::Result<Vec<bool>>>()?,
            )
        };
        Ok(Self {
            patterns,
            sources,
            encodings,
        })
    }

    fn keeps(&self, chunk: &HitView<'_>, row: u32) -> anyhow::Result<bool> {
        let kept = |ids: &Option<Vec<bool>>, id: u32| {
            ids.as_ref()
                .is_none_or(|ids| ids.get(id as usize).copied().unwrap_or(false))
        };
        Ok(kept(&self.patterns, chunk.pattern_of(row)?)
            && kept(&self.sources, chunk.source_of(row)?)
            && kept(&self.encodings, chunk.encoding_of(row)?))
    }
}

fn select(search: &SearchChunks, query: &GlobalSearchPageQuery) -> anyhow::Result<Kept> {
    let starts = first_rows(search, query.after_seq);
    let keyword = Keyword::of(query.keyword.as_deref());
    if keyword.is_none() && query.distinct == GlobalSearchDistinct::None && query.filter.is_empty()
    {
        return Ok(Kept::Tail(starts));
    }
    let mut key_ids: HashMap<String, u32> = HashMap::new();
    let mut seen: Vec<bool> = Vec::new();
    let mut kept = Vec::new();
    for (index, chunk) in search.chunks.iter().enumerate() {
        let chunk = chunk.view();
        let start = starts[index];
        let keys = match query.distinct {
            GlobalSearchDistinct::None => Vec::new(),
            distinct => source_keys(&chunk, distinct, &search.digests, &mut key_ids)?,
        };
        seen.resize(key_ids.len(), false);
        let filter = match query.filter.is_empty() {
            true => None,
            false => Some(ChunkFilter::of(&chunk, &query.filter)?),
        };
        // Deduplication keeps the first hit of a group, so it takes the rows in order.
        let mut keep = |row: u32| -> anyhow::Result<()> {
            if let Some(filter) = &filter {
                if !filter.keeps(&chunk, row)? {
                    return Ok(());
                }
            }
            let key = match keys.is_empty() {
                true => None,
                false => keys.get(chunk.source_of(row)? as usize),
            };
            if key.is_some_and(|&key| std::mem::replace(&mut seen[key as usize], true)) {
                return Ok(());
            }
            kept.push((index as u32, row));
            Ok(())
        };
        match &keyword {
            Some(keyword) => {
                for row in matching_rows(&chunk, start, keyword)? {
                    keep(row)?;
                }
            }
            None => {
                for row in start..chunk.row_count() {
                    keep(row)?;
                }
            }
        }
    }
    Ok(Kept::Rows(kept))
}

/// What a kept hit sorts by.
#[derive(PartialEq, Eq, PartialOrd, Ord)]
enum SortValue {
    Text(String, u64),
    Number(u64),
}

/// The kept hits in the order `sort` asks for; equal keys keep their scan order.
fn sorted(search: &SearchChunks, kept: Kept, sort: GlobalSearchHitSort) -> anyhow::Result<Kept> {
    let Some(key) = sort.key else {
        return Ok(kept);
    };
    let rows = match kept {
        Kept::Rows(rows) => rows,
        tail @ Kept::Tail(_) => tail.window(search, 0, u64::MAX),
    };
    let views: Vec<HitView<'_>> = search.chunks.iter().map(|chunk| chunk.view()).collect();
    // The lowercased names or paths of the sources, per chunk, made once.
    let mut texts: Vec<Option<Vec<String>>> = vec![None; views.len()];
    let mut keyed = Vec::with_capacity(rows.len());
    for (chunk, row) in rows {
        let view = views.get(chunk as usize).context("hit chunk vanished")?;
        let value = match key {
            GlobalSearchSortKey::Offset => SortValue::Number(view.file_offset(row)?),
            GlobalSearchSortKey::MatchCount => SortValue::Number(view.match_count(row)?),
            GlobalSearchSortKey::Name | GlobalSearchSortKey::Path => {
                let field = match key {
                    GlobalSearchSortKey::Name => SourceText::FileName,
                    _ => SourceText::FilePath,
                };
                let slot = &mut texts[chunk as usize];
                if slot.is_none() {
                    *slot = Some(
                        (0..view.source_count())
                            .map(|source| Ok(view.source_text(source, field)?.to_lowercase()))
                            .collect::<anyhow::Result<Vec<String>>>()?,
                    );
                }
                let text = slot
                    .as_ref()
                    .and_then(|texts| texts.get(view.source_of(row).ok()? as usize))
                    .cloned()
                    .unwrap_or_default();
                let offset = match key {
                    GlobalSearchSortKey::Path => view.file_offset(row)?,
                    _ => 0,
                };
                SortValue::Text(text, offset)
            }
        };
        keyed.push((value, (chunk, row)));
    }
    if sort.desc {
        keyed.sort_by(|left, right| right.0.cmp(&left.0));
    } else {
        keyed.sort_by(|left, right| left.0.cmp(&right.0));
    }
    Ok(Kept::Rows(
        keyed.into_iter().map(|(_, position)| position).collect(),
    ))
}

impl Kept {
    fn total(&self, search: &SearchChunks) -> u64 {
        match self {
            Self::Tail(starts) => search
                .chunks
                .iter()
                .zip(starts)
                .map(|(chunk, start)| u64::from(chunk.row_count().saturating_sub(*start)))
                .sum(),
            Self::Rows(rows) => rows.len() as u64,
        }
    }

    /// Kept positions `skip .. skip + limit`, as (chunk, row).
    fn window(&self, search: &SearchChunks, skip: u64, limit: u64) -> Vec<(u32, u32)> {
        match self {
            Self::Rows(rows) => {
                let start = usize::try_from(skip).unwrap_or(usize::MAX);
                let take = usize::try_from(limit).unwrap_or(usize::MAX);
                rows.iter().skip(start).take(take).copied().collect()
            }
            Self::Tail(starts) => {
                let mut window = Vec::new();
                let mut skip = skip;
                let mut left = limit;
                for (index, (chunk, start)) in search.chunks.iter().zip(starts).enumerate() {
                    if left == 0 {
                        break;
                    }
                    let available = u64::from(chunk.row_count().saturating_sub(*start));
                    if skip >= available {
                        skip -= available;
                        continue;
                    }
                    let first = u64::from(*start) + skip;
                    let count = (available - skip).min(left);
                    window.extend((first..first + count).map(|row| (index as u32, row as u32)));
                    left -= count;
                    skip = 0;
                }
                window
            }
        }
    }
}

/// The hit at (chunk, row), its chunk's reader in `readers`.
fn hit_of(
    readers: &mut [HitReader<'_>],
    digests: &Digests,
    (chunk, row): (u32, u32),
) -> anyhow::Result<GlobalSearchHit> {
    let reader = readers
        .get_mut(chunk as usize)
        .context("hit chunk vanished")?;
    hit_at(reader, row, digests)
}

/// A reader of every chunk of a search.
fn readers(search: &SearchChunks) -> Vec<HitReader<'_>> {
    search
        .chunks
        .iter()
        .map(|chunk| chunk.view().reader())
        .collect()
}

/// The node ids of the files a search hit that have no MD5 yet, once each, in the order of their
/// first hit. Unallocated space and partition gaps are left out: they are regions, not files, and
/// can be far larger than any file. Returns nothing when the evidence was never searched.
pub fn unhashed_file_sources(
    case_dir: &Path,
    image_id: &str,
    search_id: &str,
) -> anyhow::Result<Vec<String>> {
    let Some(conn) = open_reader(case_dir, image_id)? else {
        return Ok(Vec::new());
    };
    let search = SearchChunks::open(&conn, case_dir, image_id, search_id)?;
    drop(conn);
    let mut seen: HashSet<&str> = HashSet::new();
    let mut unhashed = Vec::new();
    for chunk in &search.chunks {
        let view = chunk.view();
        let mut visited = vec![false; view.source_count() as usize];
        for row in 0..view.row_count() {
            let source = view.source_of(row)?;
            let Some(visited) = visited.get_mut(source as usize) else {
                continue;
            };
            if std::mem::replace(visited, true) {
                continue;
            }
            let node = view.source_text(source, SourceText::NodeId)?;
            if !seen.insert(node) {
                continue;
            }
            if view.source_text(source, SourceText::SourceKind)? == "file"
                && source_digest(&view, source, node, &search.digests, Digest::Md5)?.is_empty()
            {
                unhashed.push(node.to_string());
            }
        }
    }
    Ok(unhashed)
}

/// Read one hit page and the count under the same criteria.
pub fn page(
    case_dir: &Path,
    image_id: &str,
    query: &GlobalSearchPageQuery,
) -> anyhow::Result<GlobalSearchPage> {
    let empty = || GlobalSearchPage {
        search_id: query.search_id.clone(),
        items: Vec::new(),
        total: 0,
    };
    let Some(conn) = open_reader(case_dir, image_id)? else {
        return Ok(empty());
    };
    let search = SearchChunks::open(&conn, case_dir, image_id, &query.search_id)?;
    drop(conn);
    let kept = sorted(&search, select(&search, query)?, query.sort)?;
    let mut readers = readers(&search);
    let items = kept
        .window(&search, query.skip, query.limit)
        .into_iter()
        .map(|position| hit_of(&mut readers, &search.digests, position))
        .collect::<anyhow::Result<_>>()?;
    Ok(GlobalSearchPage {
        search_id: query.search_id.clone(),
        items,
        total: kept.total(&search),
    })
}

/// Stream all export rows with the same filters and deduplication as the table. Call `sink` per row
/// to bound memory.
pub fn export_rows(
    case_dir: &Path,
    image_id: &str,
    query: &GlobalSearchPageQuery,
    mut sink: impl FnMut(GlobalSearchHit) -> anyhow::Result<()>,
) -> anyhow::Result<u64> {
    let Some(conn) = open_reader(case_dir, image_id)? else {
        return Ok(0);
    };
    let search = SearchChunks::open(&conn, case_dir, image_id, &query.search_id)?;
    drop(conn);
    let kept = sorted(&search, select(&search, query)?, query.sort)?;
    let mut readers = readers(&search);
    let mut count = 0u64;
    for position in kept.window(&search, 0, u64::MAX) {
        sink(hit_of(&mut readers, &search.digests, position)?)?;
        count += 1;
    }
    Ok(count)
}
