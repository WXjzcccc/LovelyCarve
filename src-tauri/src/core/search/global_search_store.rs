//! Persistent storage for global search.
//!
//! Each search is a task row in `global_search_history`. Its hits are
//! immutable columnar chunks (`case_columns::hits`) under
//! `evidence/<uid>/search/`, named in `global_search_chunk` in sequence
//! order. The digests a hash pass stores for the files (CalcHash, and the MD5
//! pass of hash deduplication) collect in `global_search_digest` and move into
//! the chunk when the search or the pass ends. What belongs to a file is stored
//! once per chunk, not once per hit, and nothing is stored twice for
//! case-insensitive matching.
//!
//! - **Task history.** Insert the row as `running` at startup and change it to its terminal state
//!   at completion. Deleting the task deletes the search, its chunks and digests.
//! - **Writing.** [`HitWriter`] collects the hits of a running search and writes them as a chunk
//!   on its first append, then at most once a second, and when flushed or dropped: written through
//!   `staging/`, checked, moved into place and named in one transaction. A chunk that fails to be
//!   named is removed and its hits stay buffered, so a retry writes them again; hits already
//!   accepted are not taken twice (hit sequence numbers ascend). [`finish`] merges the chunks of a
//!   finished search, and the digests stored for its files, into one; [`fold_digests`] does it again
//!   after the MD5 pass.
//! - **Reading.** Pages, counts and exports read the chunks in sequence order: `after_seq` selects
//!   hits after that cursor, the keyword filter compares lowercased context preview, file name,
//!   path and pattern, and deduplication keeps the first hit per file `node_id`, per MD5 or per
//!   SHA-256 (a hit whose source has no such digest stays in its file's group).
//! - **Hit file digests.** CalcHash stores MD5 and SHA-256 after the scan; the MD5 pass of hash
//!   deduplication stores the MD5 of the hit files that have none yet
//!   ([`unhashed_file_sources`]). An empty digest leaves the stored one.
//!
//! Every search of an evidence item writes this item's `search.db`; searches on separate evidence
//! do not queue for the same write lock. Removing the evidence deletes its directory. Task listing,
//! paging, and export do not create a database or write unconditionally. Return empty results when
//! the database is absent, and wait only briefly for the write lock when repairing orphaned running
//! rows.

mod chunks;
mod facets;
mod lifecycle;
mod query;

pub use facets::facets;
pub use lifecycle::{
    append_hits, create_running, delete, finish, fold_digests, history_get, history_list,
    set_pinned, set_source_hashes,
};
pub use query::{export_rows, page, unhashed_file_sources};

use std::collections::HashSet;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::Context;
use rusqlite::{Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use crate::core::casework::case_paths::{self, EvidenceDb};
use crate::core::casework::evidence_db::{self, StoreSchema};
use crate::core::common::error::Failure;
use crate::core::common::ids::VolumeKey;
use crate::core::search::keyword::keyword_pattern::SearchPattern;

/// Maximum retained searches per image. Delete older tasks beyond this limit.
pub const HISTORY_MAX_PER_IMAGE: usize = 20;

/// Failure reason for converting orphaned `running` rows to `failed`.
const ORPHANED_ERROR: &str = "应用重启导致搜索中断";

/// A running search's hits become a chunk at most this often.
const CHUNK_INTERVAL: Duration = Duration::from_secs(1);
/// Hits buffered before a chunk is written regardless of the interval.
const CHUNK_MAX_HITS: usize = 50_000;

/// `search.db` schema.
const SCHEMA: StoreSchema = StoreSchema {
    db: EvidenceDb::Search,
    // ASCII "LCSR".
    application_id: 0x4C43_5352,
    version: 3,
    ddl: r#"
        CREATE TABLE global_search_history (
            search_id TEXT PRIMARY KEY,
            keywords_json TEXT NOT NULL DEFAULT '[]',
            regexes_json TEXT NOT NULL DEFAULT '[]',
            codepages_json TEXT NOT NULL DEFAULT '[]',
            match_case INTEGER NOT NULL DEFAULT 0,
            search_deleted INTEGER NOT NULL DEFAULT 1,
            search_empty_space INTEGER NOT NULL DEFAULT 0,
            calc_hash INTEGER NOT NULL DEFAULT 0,
            scope_json TEXT NOT NULL DEFAULT '{}',
            -- The rest of the query, to run the search again as it was (`StoredQuery`).
            query_json TEXT NOT NULL DEFAULT '{}',
            -- Equal for searches of the same query: a search that runs through replaces the
            -- finished, unpinned searches of its key.
            query_key TEXT NOT NULL DEFAULT '',
            -- A pinned search is kept whatever the number of searches.
            pinned INTEGER NOT NULL DEFAULT 0,
            status TEXT NOT NULL DEFAULT 'running',
            error TEXT,
            started_ms INTEGER NOT NULL,
            finished_ms INTEGER,
            files_total INTEGER NOT NULL DEFAULT 0,
            files_scanned INTEGER NOT NULL DEFAULT 0,
            matched_file_count INTEGER NOT NULL DEFAULT 0,
            total_matches INTEGER NOT NULL DEFAULT 0,
            record_count INTEGER NOT NULL DEFAULT 0,
            read_errors INTEGER NOT NULL DEFAULT 0,
            truncated INTEGER NOT NULL DEFAULT 0,
            bytes_scanned INTEGER NOT NULL DEFAULT 0
        );
        CREATE INDEX global_search_history_by_start ON global_search_history (started_ms DESC);

        CREATE TABLE global_search_chunk (
            search_id TEXT NOT NULL,
            chunk INTEGER NOT NULL,
            -- The chunk file in the evidence's search directory.
            file TEXT NOT NULL,
            first_seq INTEGER NOT NULL,
            last_seq INTEGER NOT NULL,
            rows INTEGER NOT NULL,
            PRIMARY KEY (search_id, chunk)
        ) WITHOUT ROWID;

        CREATE TABLE global_search_digest (
            search_id TEXT NOT NULL,
            node_id TEXT NOT NULL,
            md5 TEXT NOT NULL,
            sha256 TEXT NOT NULL,
            PRIMARY KEY (search_id, node_id)
        ) WITHOUT ROWID;
    "#,
    // Only short search transactions write here, so normal contention should clear before the
    // timeout.
    busy_timeout: Duration::from_secs(60),
};

/// Maximum write-lock wait for repairing orphans. If it expires, present the search as interrupted
/// in the current list and retry persistence on a later poll.
const ORPHAN_FIX_BUSY_WAIT: Duration = Duration::from_millis(250);

// ── Snake-case wire types shared with src/lib/ipc/search.ts ──

/// One hit row. `hit_seq` is the increasing sequence within a search and serves as its incremental
/// cursor.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GlobalSearchHit {
    pub hit_seq: u64,
    pub node_id: String,
    pub volume_key: String,
    pub file_path: String,
    pub file_name: String,
    pub file_size: u64,
    /// Hit byte offset in the source file or unallocated node.
    pub file_offset: u64,
    pub match_len: u64,
    pub encoding: String,
    pub pattern: String,
    /// `keyword` | `regex`。
    pub pattern_kind: String,
    /// Total hits in the source, even if displayed hits reach the per-file cap.
    pub match_count: u64,
    pub context_preview: String,
    pub context_full: String,
    pub md5: String,
    pub sha256: String,
    /// `file` | `unallocated` | `diskgap`。
    pub source_kind: String,
    /// Where the match lies in `context_full`: its first character and its length in characters
    /// (Unicode scalar values). `None` for hits stored before positions were kept, or when the
    /// match lies past the stored context.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_start: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub match_chars: Option<u64>,
}

/// Search metadata used by the history list and task tree.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GlobalSearchMeta {
    pub search_id: String,
    pub image_id: String,
    pub keywords: Vec<String>,
    pub regexes: Vec<String>,
    pub codepages: Vec<String>,
    pub match_case: bool,
    pub search_deleted: bool,
    pub search_empty_space: bool,
    pub calc_hash: bool,
    /// Raw partition, tag, or tree-node scope JSON for display.
    pub scope_json: String,
    /// `running` | `success` | `cancelled` | `failed`。
    pub status: String,
    pub error: Option<String>,
    pub started_ms: i64,
    pub finished_ms: Option<i64>,
    pub files_total: u64,
    pub files_scanned: u64,
    pub matched_file_count: u64,
    pub total_matches: u64,
    pub record_count: u64,
    pub read_errors: u64,
    pub truncated: bool,
    /// The volumes in scope that had no complete index. Stored with the scope.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub unindexed: Vec<VolumeKey>,
    /// Every pattern of the search, in order.
    #[serde(default)]
    pub patterns: Vec<SearchPattern>,
    /// Hits kept per file and in all, and whether a file keeps its first hit only.
    pub per_file_cap: u32,
    pub global_cap: u32,
    pub stop_after_first: bool,
    /// How the tree-node scope is shown, in the order of its nodes.
    #[serde(default)]
    pub tree_paths: Vec<String>,
    /// The file conditions of the scope.
    #[serde(default)]
    pub file_conditions: GlobalSearchFileConditions,
    /// Equal for searches of the same query: patterns, encodings, options, scope and limits. A
    /// search that runs through replaces the finished, unpinned searches of its key; an empty key
    /// replaces none.
    #[serde(default)]
    pub query_key: String,
    /// A pinned search is kept whatever the number of searches, and a later run of its query does
    /// not replace it.
    pub pinned: bool,
    /// Bytes the search read from its sources; 0 while it runs.
    pub bytes_scanned: u64,
}

/// The file conditions of a search's scope.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalSearchFileConditions {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name_glob: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub extensions: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_size: Option<u64>,
}

/// What a search record keeps in `query_json`, beyond its other columns, so the search can run
/// again as it was.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct StoredQuery {
    patterns: Vec<SearchPattern>,
    per_file_cap: u32,
    global_cap: u32,
    stop_after_first: bool,
    tree_paths: Vec<String>,
    files: GlobalSearchFileConditions,
}

impl StoredQuery {
    fn of(meta: &GlobalSearchMeta) -> Self {
        Self {
            patterns: meta.patterns.clone(),
            per_file_cap: meta.per_file_cap,
            global_cap: meta.global_cap,
            stop_after_first: meta.stop_after_first,
            tree_paths: meta.tree_paths.clone(),
            files: meta.file_conditions.clone(),
        }
    }
}

/// Deduplication key for hit paging.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum GlobalSearchDistinct {
    #[default]
    None,
    /// Keep the first hit per file `node_id`.
    File,
    /// Keep the first hit per MD5 and fall back to file-based deduplication for unhashed rows.
    Md5,
    /// Keep the first hit per SHA-256 and fall back to file-based deduplication for unhashed rows.
    Sha256,
}

impl GlobalSearchDistinct {
    pub fn parse(value: Option<&str>) -> anyhow::Result<Self> {
        match value.unwrap_or("none") {
            "none" | "" => Ok(Self::None),
            "file" => Ok(Self::File),
            "md5" => Ok(Self::Md5),
            "sha256" => Ok(Self::Sha256),
            other => anyhow::bail!(Failure::invalid_input(format!("未知去重模式：{other}"))),
        }
    }
}

/// Hit-page query. `after_seq` and `skip` can be combined. Incremental polling uses `skip=0`.
#[derive(Debug, Clone)]
pub struct GlobalSearchPageQuery {
    pub search_id: String,
    pub skip: u64,
    pub limit: u64,
    pub keyword: Option<String>,
    pub distinct: GlobalSearchDistinct,
    pub after_seq: Option<u64>,
    pub filter: GlobalSearchHitFilter,
    pub sort: GlobalSearchHitSort,
}

/// Narrows pages and exports. Each list keeps the hits with one of its values; an empty list keeps
/// every hit. The lists hold together: a hit must pass each of them.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalSearchHitFilter {
    /// Patterns by text and kind (`keyword` | `regex` | `hex`).
    #[serde(default)]
    pub patterns: Vec<GlobalSearchPatternRef>,
    /// File node ids.
    #[serde(default)]
    pub nodes: Vec<String>,
    /// `file` | `unallocated` | `diskgap`.
    #[serde(default)]
    pub source_kinds: Vec<String>,
    /// Encoding labels; the empty label is raw bytes.
    #[serde(default)]
    pub encodings: Vec<String>,
    /// Volume keys; the empty key is a partition gap.
    #[serde(default)]
    pub volumes: Vec<String>,
}

impl GlobalSearchHitFilter {
    pub fn is_empty(&self) -> bool {
        self.patterns.is_empty()
            && self.nodes.is_empty()
            && self.source_kinds.is_empty()
            && self.encodings.is_empty()
            && self.volumes.is_empty()
    }
}

/// A pattern as hits name it.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct GlobalSearchPatternRef {
    pub pattern: String,
    pub pattern_kind: String,
}

/// The order of pages and exports: scan order unless a key is given. Hits with equal keys stay
/// in scan order, in either direction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GlobalSearchHitSort {
    #[serde(default)]
    pub key: Option<GlobalSearchSortKey>,
    #[serde(default)]
    pub desc: bool,
}

/// What hits sort by.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GlobalSearchSortKey {
    /// The file name, without case.
    Name,
    /// The path, without case, then the offset.
    Path,
    Offset,
    /// The hits of the hit's source.
    MatchCount,
}

/// The hit counts of a search by pattern, source kind, encoding and volume.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GlobalSearchFacets {
    pub search_id: String,
    pub total: u64,
    /// Every pattern with stored hits, with them and the files they are in.
    pub patterns: Vec<GlobalSearchPatternFacet>,
    pub source_kinds: Vec<GlobalSearchValueFacet>,
    pub encodings: Vec<GlobalSearchValueFacet>,
    pub volumes: Vec<GlobalSearchValueFacet>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GlobalSearchPatternFacet {
    pub pattern: String,
    pub pattern_kind: String,
    pub hits: u64,
    pub files: u64,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct GlobalSearchValueFacet {
    pub value: String,
    pub hits: u64,
}

/// `total` is the number of matching rows after filtering and deduplication, independent of page
/// size. The frontend uses it to display and track completion.
#[derive(Debug, Clone, Serialize)]
pub struct GlobalSearchPage {
    pub search_id: String,
    pub items: Vec<GlobalSearchHit>,
    pub total: u64,
}

// ── Connections and schema ──

/// Open the evidence item's `search.db` for writing, creating it if needed.
fn open_store(case_dir: &Path, image_id: &str) -> anyhow::Result<Connection> {
    evidence_db::open_writer(case_dir, image_id, &SCHEMA)
}

/// Connect to an existing database without creating it or running DDL. Return `None` if the
/// evidence has never been searched.
fn open_existing(
    case_dir: &Path,
    image_id: &str,
    busy_timeout: Duration,
) -> anyhow::Result<Option<Connection>> {
    evidence_db::open_existing(case_dir, image_id, &SCHEMA, busy_timeout)
}

/// Reader connection for task listing, hit paging, and export.
fn open_reader(case_dir: &Path, image_id: &str) -> anyhow::Result<Option<Connection>> {
    evidence_db::open_reader(case_dir, image_id, &SCHEMA)
}

const META_COLUMNS: &str = "search_id, keywords_json, regexes_json, codepages_json,
    match_case, search_deleted, search_empty_space, calc_hash,
    json_remove(scope_json, '$.unindexed'),
    status, error, started_ms, finished_ms,
    files_total, files_scanned, matched_file_count, total_matches,
    record_count, read_errors, truncated,
    COALESCE(json_extract(scope_json, '$.unindexed'), '[]'),
    query_json, query_key, pinned, bytes_scanned";

// ── Hit persistence ──

/// Collects the hits of one running search and writes them as chunks (see the module
/// documentation). Keep one writer for the whole scan.
pub struct HitWriter {
    conn: Connection,
    case_dir: std::path::PathBuf,
    image_id: String,
    search_id: String,
    /// Accepted hits not in a chunk yet.
    pending: Vec<GlobalSearchHit>,
    /// The highest sequence number accepted.
    last_seq: Option<u64>,
    /// When the last chunk was named; `None` before the first.
    last_chunk: Option<Instant>,
}

impl HitWriter {
    pub fn open(case_dir: &Path, image_id: &str, search_id: &str) -> anyhow::Result<Self> {
        let conn = open_store(case_dir, image_id)?;
        let last_seq: Option<i64> = conn
            .query_row(
                "SELECT MAX(last_seq) FROM global_search_chunk WHERE search_id = ?1",
                [search_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();
        Ok(Self {
            conn,
            case_dir: case_dir.to_path_buf(),
            image_id: image_id.to_string(),
            search_id: search_id.to_string(),
            pending: Vec::new(),
            last_seq: last_seq.map(from_sqlite),
            last_chunk: None,
        })
    }

    /// Accepts the hits with a sequence number above every hit accepted before (a retried batch is
    /// taken once) and writes the buffer as a chunk when one is due. An error leaves the hits
    /// buffered, for the next call or [`Self::flush`] to write.
    pub fn append(&mut self, hits: &[GlobalSearchHit]) -> anyhow::Result<()> {
        for hit in hits {
            if self.last_seq.is_none_or(|last| hit.hit_seq > last) {
                self.last_seq = Some(hit.hit_seq);
                self.pending.push(hit.clone());
            }
        }
        let due = self.pending.len() >= CHUNK_MAX_HITS
            || self
                .last_chunk
                .is_none_or(|last| last.elapsed() >= CHUNK_INTERVAL);
        if due {
            self.flush()?;
        }
        Ok(())
    }

    /// Hits accepted but not stored yet.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Writes the buffered hits as a chunk now.
    pub fn flush(&mut self) -> anyhow::Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        chunks::publish_chunk(
            &self.conn,
            &self.case_dir,
            &self.image_id,
            &self.search_id,
            &self.pending,
        )?;
        self.pending.clear();
        self.last_chunk = Some(Instant::now());
        Ok(())
    }

    /// Stores the MD5 and SHA-256 of each source in one transaction. Each tuple is
    /// `(node_id, md5, sha256)`; an empty digest leaves the stored one, so the MD5 pass keeps a
    /// SHA-256 that CalcHash stored. The whole batch rolls back on failure, and a retry stores
    /// the same values. Nothing is stored for a search without hits: it was deleted meanwhile.
    pub fn set_source_hashes(&mut self, hashes: &[(String, String, String)]) -> anyhow::Result<()> {
        if hashes.is_empty() {
            return Ok(());
        }
        self.flush()?;
        let tx = evidence_db::write_transaction(&self.conn)?;
        let has_hits: bool = tx.query_row(
            "SELECT EXISTS (SELECT 1 FROM global_search_chunk WHERE search_id = ?1)",
            [&self.search_id],
            |row| row.get(0),
        )?;
        if !has_hits {
            return Ok(());
        }
        {
            let mut stmt = tx.prepare_cached(
                "INSERT INTO global_search_digest (search_id, node_id, md5, sha256)
                 VALUES (?1, ?2, ?3, ?4)
                 ON CONFLICT (search_id, node_id) DO UPDATE SET
                     md5 = CASE WHEN excluded.md5 = '' THEN md5 ELSE excluded.md5 END,
                     sha256 = CASE WHEN excluded.sha256 = '' THEN sha256 ELSE excluded.sha256 END",
            )?;
            for (node_id, md5, sha256) in hashes {
                stmt.execute(rusqlite::params![self.search_id, node_id, md5, sha256])
                    .with_context(|| "store hit source hashes")?;
            }
        }
        tx.commit()?;
        Ok(())
    }
}

impl Drop for HitWriter {
    /// Writes what is still buffered. The scan flushes explicitly to see errors; this only keeps a
    /// writer dropped on another path from losing hits.
    fn drop(&mut self) {
        if let Err(error) = self.flush() {
            tracing::warn!(
                "global search {}: {} hits not stored: {error:#}",
                self.search_id,
                self.pending.len()
            );
        }
    }
}

#[cfg(test)]
impl HitWriter {
    /// Simulate persistence failure by putting this connection in `query_only` mode.
    pub(crate) fn set_read_only(&self, read_only: bool) {
        self.conn
            .pragma_update(None, "query_only", read_only)
            .expect("toggle query_only");
    }
}

// ── Row mapping ──

fn meta_from_row(row: &rusqlite::Row<'_>, image_id: &str) -> rusqlite::Result<GlobalSearchMeta> {
    let query: StoredQuery = decode_json_column(row.get::<_, String>(21)?, 21, "query")?;
    Ok(GlobalSearchMeta {
        search_id: row.get(0)?,
        image_id: image_id.to_string(),
        keywords: decode_json_column(row.get::<_, String>(1)?, 1, "keywords")?,
        regexes: decode_json_column(row.get::<_, String>(2)?, 2, "regexes")?,
        codepages: decode_json_column(row.get::<_, String>(3)?, 3, "codepages")?,
        match_case: row.get(4)?,
        search_deleted: row.get(5)?,
        search_empty_space: row.get(6)?,
        calc_hash: row.get(7)?,
        scope_json: row.get(8)?,
        status: row.get(9)?,
        error: row.get(10)?,
        started_ms: row.get(11)?,
        finished_ms: row.get(12)?,
        files_total: from_sqlite(row.get(13)?),
        files_scanned: from_sqlite(row.get(14)?),
        matched_file_count: from_sqlite(row.get(15)?),
        total_matches: from_sqlite(row.get(16)?),
        record_count: from_sqlite(row.get(17)?),
        read_errors: from_sqlite(row.get(18)?),
        truncated: row.get(19)?,
        unindexed: decode_json_column(row.get::<_, String>(20)?, 20, "unindexed volumes")?,
        patterns: query.patterns,
        per_file_cap: query.per_file_cap,
        global_cap: query.global_cap,
        stop_after_first: query.stop_after_first,
        tree_paths: query.tree_paths,
        file_conditions: query.files,
        query_key: row.get(22)?,
        pinned: row.get(23)?,
        bytes_scanned: from_sqlite(row.get(24)?),
    })
}

fn decode_json_column<T: serde::de::DeserializeOwned>(
    value: String,
    index: usize,
    label: &str,
) -> rusqlite::Result<T> {
    serde_json::from_str(&value).map_err(|error| {
        rusqlite::Error::FromSqlConversionFailure(
            index,
            rusqlite::types::Type::Text,
            Box::new(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("decode global search {label}: {error}"),
            )),
        )
    })
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| i64::try_from(duration.as_millis()).unwrap_or(i64::MAX))
        .unwrap_or(0)
}

fn to_sqlite(value: u64) -> i64 {
    value.min(i64::MAX as u64) as i64
}

fn from_sqlite(value: i64) -> u64 {
    value.max(0) as u64
}

/// Cleans up an evidence's search results when its case opens: a `search.db` this build cannot
/// read is dropped with its chunks (search results are derived: the searches can run again), a
/// search with a chunk that is missing or unreadable is deleted, and chunk files the manifest does
/// not name are deleted. Failures are logged.
pub fn heal(case_dir: &Path, image_id: &str) {
    let path = case_paths::evidence_db_path(case_dir, image_id, EvidenceDb::Search);
    let directory = case_paths::search_dir(case_dir, image_id);
    let damaged = match open_reader(case_dir, image_id) {
        Ok(Some(conn)) => chunks::unreadable_searches(&conn, &directory).unwrap_or_default(),
        Ok(None) | Err(_) => Vec::new(),
    };
    for search_id in &damaged {
        tracing::info!(
            "global search: dropping search {search_id} of {image_id}: a hit chunk is unreadable"
        );
        match delete(case_dir, image_id, search_id) {
            Ok(_) => {}
            Err(error) => tracing::warn!("global search: drop search {search_id}: {error:#}"),
        }
    }
    let named = match open_reader(case_dir, image_id) {
        Ok(Some(conn)) => chunks::named_files(&conn),
        Ok(None) => Ok(Vec::new()),
        Err(error) => Err(error),
    };
    let named = match named {
        Ok(named) => named,
        Err(error) => {
            tracing::info!("global search: dropping unreadable results of {image_id}: {error:#}");
            if let Err(error) = case_paths::remove_database_files(&path) {
                tracing::warn!("global search: remove {}: {error}", path.display());
            }
            Vec::new()
        }
    };
    chunks::sweep(&directory, &named);
}

/// Test fixtures shared by search storage and engine tests.
#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::core::search::keyword::keyword_pattern::PatternKind;

    pub(crate) fn sample_meta(search_id: &str, status: &str) -> GlobalSearchMeta {
        GlobalSearchMeta {
            search_id: search_id.to_string(),
            image_id: "image-1".to_string(),
            keywords: vec!["password".to_string()],
            regexes: vec![r"\d{4}".to_string()],
            codepages: vec!["UTF-8".to_string(), "GBK".to_string()],
            match_case: false,
            search_deleted: true,
            search_empty_space: false,
            calc_hash: false,
            scope_json: "{}".to_string(),
            status: status.to_string(),
            error: None,
            started_ms: 1000,
            finished_ms: None,
            files_total: 10,
            files_scanned: 0,
            matched_file_count: 0,
            total_matches: 0,
            record_count: 0,
            read_errors: 0,
            truncated: false,
            unindexed: Vec::new(),
            patterns: vec![
                SearchPattern::new(PatternKind::Text, "password"),
                SearchPattern::new(PatternKind::Regex, r"\d{4}"),
            ],
            per_file_cap: 100,
            global_cap: 200_000,
            stop_after_first: false,
            tree_paths: Vec::new(),
            file_conditions: GlobalSearchFileConditions::default(),
            query_key: String::new(),
            pinned: false,
            bytes_scanned: 0,
        }
    }

    pub(crate) fn sample_hit(seq: u64, node: &str, context: &str) -> GlobalSearchHit {
        GlobalSearchHit {
            hit_seq: seq,
            node_id: node.to_string(),
            volume_key: "part:0".to_string(),
            file_path: format!("part:0:/etc/{node}"),
            file_name: node.to_string(),
            file_size: 128,
            file_offset: seq * 10,
            match_len: 8,
            encoding: "ASCII".to_string(),
            pattern: "password".to_string(),
            pattern_kind: "keyword".to_string(),
            match_count: 3,
            context_preview: context.to_string(),
            context_full: context.to_string(),
            md5: String::new(),
            sha256: String::new(),
            source_kind: "file".to_string(),
            match_start: Some(4),
            match_chars: Some(8),
        }
    }

    pub(crate) fn page_query(search_id: &str) -> GlobalSearchPageQuery {
        GlobalSearchPageQuery {
            search_id: search_id.to_string(),
            skip: 0,
            limit: 100,
            keyword: None,
            distinct: GlobalSearchDistinct::None,
            after_seq: None,
            filter: GlobalSearchHitFilter::default(),
            sort: GlobalSearchHitSort::default(),
        }
    }
}

#[cfg(test)]
mod reference_tests;
#[cfg(test)]
mod tests;
