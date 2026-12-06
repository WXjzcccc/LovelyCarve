//! Building hit records and trimming their contexts.

use crate::core::filesystem::tree::fs_tree::FsSession;
use crate::core::search::global_search_store::GlobalSearchHit;
use crate::core::search::keyword::keyword_pattern::{PatternKind, SearchPattern};
use crate::core::search::keyword::keyword_search::{hex_pairs, SearchEncoding};

use super::window::{context_span, FileHit};
use super::{ScanPool, ScanSource};

/// Limits of the context preview and of the full context.
pub(super) const CONTEXT_PREVIEW_CHARS: usize = 180;
pub(super) const CONTEXT_FULL_CHARS: usize = 2048;
pub(super) const CONTEXT_FULL_LINES: usize = 24;
/// Bytes of a raw hit's context shown before the hit in its preview.
const RAW_PREVIEW_BEFORE: usize = 16;

/// Build the stored records of a source's hits: the records of the source
/// itself, then the same ones for each of its other names. A hit whose
/// leading context the scan window did not hold (a very long regex hit) is
/// read back here.
pub(super) fn build_records(
    session: &mut FsSession<'_>,
    pool: &ScanPool<'_>,
    source: &ScanSource,
    hits: Vec<FileHit>,
    match_count: u64,
) -> Vec<GlobalSearchHit> {
    let mut records: Vec<GlobalSearchHit> = hits
        .into_iter()
        .map(|mut hit| {
            let raw = match hit.context.take() {
                Some(bytes) => bytes,
                None => {
                    let (start, end) = context_span(hit.absolute, hit.len);
                    match session.read_file_range(source.read_id(), start, (end - start) as usize) {
                        Ok(bytes) => bytes,
                        Err(err) => {
                            tracing::debug!(
                                "global_search context read failed node={}: {err:#}",
                                source.node_id
                            );
                            Vec::new()
                        }
                    }
                }
            };
            build_hit_record(source, &hit, &raw, pool.patterns, match_count)
        })
        .collect();
    let own = records.len();
    records.reserve(own * source.other_names.len());
    for other in &source.other_names {
        let copies = records.len();
        records.extend_from_within(..own);
        for record in &mut records[copies..] {
            record.file_path = shown_path(&source.volume_key, &other.path);
            record.file_name.clone_from(&other.name);
            record.file_size = other.size_bytes;
        }
    }
    records
}

/// The path a hit shows: the path within the volume behind the volume's key,
/// or the name of a source that lies in no volume.
fn shown_path(volume_key: &str, path: &str) -> String {
    if volume_key.is_empty() {
        path.to_string()
    } else {
        format!("{volume_key}:{path}")
    }
}

/// Build one hit record; `raw` holds the bytes of [`context_span`].
fn build_hit_record(
    source: &ScanSource,
    hit: &FileHit,
    raw: &[u8],
    patterns: &[SearchPattern],
    match_count: u64,
) -> GlobalSearchHit {
    let (pattern, kind) = patterns
        .get(hit.pattern_index)
        .map_or((String::new(), PatternKind::Text), |pattern| {
            (pattern.text.clone(), pattern.kind)
        });
    let (context_start, _) = context_span(hit.absolute, hit.len);
    let before = usize::try_from(hit.absolute - context_start).unwrap_or(usize::MAX);
    // A hex pattern's hit and a hit without an encoding show bytes.
    let (context_preview, context_full, span) =
        if hit.encoding == SearchEncoding::Raw || kind == PatternKind::Hex {
            raw_contexts(raw, before, hit.len)
        } else {
            let decoded = hit.encoding.decode_to_string(raw);
            let full = context_full(&decoded, CONTEXT_FULL_CHARS, CONTEXT_FULL_LINES);
            let span = text_span(hit.encoding, raw, before, hit.len, full.chars().count());
            (
                collapse_newlines(&decoded, CONTEXT_PREVIEW_CHARS),
                full,
                span,
            )
        };
    GlobalSearchHit {
        hit_seq: 0,
        node_id: source.node_id.clone(),
        volume_key: source.volume_key.clone(),
        file_path: shown_path(&source.volume_key, &source.path),
        file_name: source.name.clone(),
        file_size: source.size_bytes,
        file_offset: hit.absolute,
        match_len: hit.len as u64,
        encoding: hit.encoding.label().to_string(),
        pattern,
        pattern_kind: kind.hit_kind().to_string(),
        match_count,
        context_preview,
        context_full,
        md5: String::new(),
        sha256: String::new(),
        source_kind: source.source_kind.to_string(),
        match_start: span.map(|(start, _)| start),
        match_chars: span.map(|(_, chars)| chars),
    }
}

/// The preview and full context of a hit without a text encoding, as hex
/// pairs, and where the hit's `len` bytes lie in the full context: the hit
/// begins `before` bytes into `raw`. The preview starts a few bytes before the
/// hit; both are cut to their character limits.
fn raw_contexts(raw: &[u8], before: usize, len: usize) -> (String, String, Option<(u64, u64)>) {
    // Three characters per byte (two digits and a space).
    let preview_bytes = (CONTEXT_PREVIEW_CHARS + 1) / 3;
    let full_bytes = ((CONTEXT_FULL_CHARS + 1) / 3).min(raw.len());
    let preview_start = before.saturating_sub(RAW_PREVIEW_BEFORE).min(raw.len());
    let preview_end = (preview_start + preview_bytes).min(raw.len());
    let shown = full_bytes.saturating_sub(before).min(len);
    let span = (shown > 0).then(|| ((before * 3) as u64, (shown * 3 - 1) as u64));
    (
        hex_pairs(&raw[preview_start..preview_end]),
        hex_pairs(&raw[..full_bytes]),
        span,
    )
}

/// Where a text hit lies in its full context of `shown` characters: the
/// characters `raw[..before]` decodes to, and those of the hit's `len` bytes,
/// cut to what is shown. `None` when the hit starts past the shown context.
fn text_span(
    encoding: SearchEncoding,
    raw: &[u8],
    before: usize,
    len: usize,
    shown: usize,
) -> Option<(u64, u64)> {
    let before = before.min(raw.len());
    let end = before.saturating_add(len).min(raw.len());
    let start = encoding.decode_to_string(&raw[..before]).chars().count();
    let chars = encoding.decode_to_string(&raw[before..end]).chars().count();
    let chars = chars.min(shown.saturating_sub(start));
    (chars > 0).then_some((start as u64, chars as u64))
}

/// The preview a hit's context gives: what the store derives when a hit's
/// stored preview equals it.
pub(crate) fn preview_of(context: &str) -> String {
    collapse_newlines(context, CONTEXT_PREVIEW_CHARS)
}

/// Replace `\r\n` / `\n` with " / " and cut to `cap` characters.
pub(super) fn collapse_newlines(text: &str, cap: usize) -> String {
    let mut out = String::with_capacity(text.len().min(cap.saturating_mul(4)));
    let mut emitted = 0usize;
    let mut first = true;
    for line in text.split('\n') {
        let line = line.trim_suffix('\r');
        if !first {
            if emitted + 3 >= cap {
                break;
            }
            out.push_str(" / ");
            emitted += 3;
        }
        first = false;
        let take = cap.saturating_sub(emitted);
        // The first `take` characters; an ASCII line needs no character walk.
        let (clipped, chars) = if line.is_ascii() {
            let end = take.min(line.len());
            (&line[..end], end)
        } else {
            match line.char_indices().nth(take) {
                Some((end, _)) => (&line[..end], take),
                None => (line, line.chars().count()),
            }
        };
        emitted += chars;
        out.push_str(clipped);
        if emitted >= cap {
            break;
        }
    }
    out
}

/// Keep the line breaks and cut to `cap_chars` characters or about
/// `cap_lines` lines.
pub(super) fn context_full(text: &str, cap_chars: usize, cap_lines: usize) -> String {
    let mut out = String::with_capacity(cap_chars.min(text.len()));
    let mut lines = 0usize;
    for (chars, ch) in text.chars().enumerate() {
        if ch == '\n' {
            lines += 1;
            if lines >= cap_lines {
                break;
            }
        }
        if chars >= cap_chars {
            break;
        }
        out.push(ch);
    }
    out
}
