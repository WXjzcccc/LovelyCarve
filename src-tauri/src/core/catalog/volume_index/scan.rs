//! Reads that go over a whole index rather than one listing: every row for
//! the timeline, the files a content search reads, and single nodes with the
//! id they are listed under.

use std::ops::ControlFlow;

use volume_index::{EntryKind, IndexError, Scope, TimeField, VolumeIndex};

use super::lookup::directory_row;
use super::node_at;
use super::types::{FileAlias, FileFilter, FileScope, IndexedFile, IndexedNode, IndexedRow};
use crate::core::catalog::flat_query::UNALLOCATED_SPAN_ID_PREFIXES;
use crate::core::filesystem::tree::fs_tree::FsNode;

/// Why a walk over the rows ended before the last one.
enum Halt {
    /// The visitor asked to stop.
    Stopped,
    Failed(anyhow::Error),
}

impl From<IndexError> for Halt {
    fn from(error: IndexError) -> Self {
        Self::Failed(error.into())
    }
}

impl From<anyhow::Error> for Halt {
    fn from(error: anyhow::Error) -> Self {
        Self::Failed(error)
    }
}

/// What a visitor's answer means for the walk it runs in.
fn carry_on(flow: ControlFlow<()>) -> Result<(), Halt> {
    match flow {
        ControlFlow::Continue(()) => Ok(()),
        ControlFlow::Break(()) => Err(Halt::Stopped),
    }
}

/// `Break` when the visitor stopped the walk, `Continue` when it saw every
/// row.
fn settle(walked: Result<(), Halt>) -> anyhow::Result<ControlFlow<()>> {
    match walked {
        Ok(()) => Ok(ControlFlow::Continue(())),
        Err(Halt::Stopped) => Ok(ControlFlow::Break(())),
        Err(Halt::Failed(error)) => Err(error),
    }
}

/// How many rows the index holds.
pub fn row_count(index: &VolumeIndex) -> u64 {
    u64::from(index.row_count())
}

/// Hands every row to `visit`, in row order, until it breaks.
pub fn visit_rows(
    index: &VolumeIndex,
    visit: &mut dyn FnMut(IndexedRow<'_>) -> anyhow::Result<ControlFlow<()>>,
) -> anyhow::Result<ControlFlow<()>> {
    settle(
        index.walk_paths(Scope::Volume, |row, path| -> Result<(), Halt> {
            let modified = index.timestamp(row, TimeField::Modified)?;
            carry_on(visit(IndexedRow {
                nid: index.nid(row)?,
                path,
                modified: modified.as_deref(),
                deleted: index.is_deleted(row)?,
            })?)
        }),
    )
}

/// Hands every row to `visit` in full, in row order, until it breaks: what
/// the walk recorded, for exporting an index.
pub fn visit_nodes(
    index: &VolumeIndex,
    visit: &mut dyn FnMut(IndexedNode<'_>) -> anyhow::Result<ControlFlow<()>>,
) -> anyhow::Result<ControlFlow<()>> {
    settle(
        index.walk_paths(Scope::Volume, |row, path| -> Result<(), Halt> {
            carry_on(visit(IndexedNode {
                row,
                parent: index.query_parent_id(row)?,
                path,
                node: node_at(index, row)?,
            })?)
        }),
    )
}

/// One stretch of the rows a scoped search reads.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Part {
    /// Everything below this directory row.
    Below(u32),
    /// This row alone.
    Row(u32),
}

impl Part {
    fn first_row(self) -> u32 {
        match self {
            Self::Below(row) | Self::Row(row) => row,
        }
    }
}

/// The rows `scope` names, as stretches in ascending row order that share no
/// row: a directory inside another named directory, and a file inside one,
/// is read once.
fn parts_of(index: &VolumeIndex, scope: &FileScope) -> anyhow::Result<Vec<Part>> {
    let mut directories = Vec::new();
    for nid in &scope.directories {
        directories.extend(directory_row(index, nid)?);
    }
    directories.sort_unstable();
    directories.dedup();
    let mut subtrees: Vec<(u32, u32)> = Vec::new();
    for row in directories {
        if subtrees.last().is_none_or(|&(_, end)| row >= end) {
            subtrees.push((row, index.subtree(row).end));
        }
    }
    let mut parts: Vec<Part> = subtrees.iter().map(|&(row, _)| Part::Below(row)).collect();
    let mut files = Vec::new();
    for nid in &scope.files {
        files.extend_from_slice(index.rows_by_nid(nid)?);
    }
    files.sort_unstable();
    files.dedup();
    for row in files {
        let covered = subtrees
            .partition_point(|&(start, _)| start < row)
            .checked_sub(1)
            .and_then(|at| subtrees.get(at))
            .is_some_and(|&(_, end)| row < end);
        if !covered {
            parts.push(Part::Row(row));
        }
    }
    parts.sort_unstable_by_key(|part| part.first_row());
    Ok(parts)
}

/// The rows of an index a [`FileFilter`] keeps, ascending: what the generic
/// file query (`find`) lists for it, for [`visit_files`] to take only those.
pub struct FileSelection {
    rows: Vec<u32>,
}

impl FileSelection {
    fn keeps(&self, row: u32) -> bool {
        self.rows.binary_search(&row).is_ok()
    }
}

/// The rows of `index` that `filter` keeps, by the column tests of the file
/// query.
pub fn select_files(index: &VolumeIndex, filter: &FileFilter) -> anyhow::Result<FileSelection> {
    let rows = match super::filters::from_file_filter(&filter.clone().normalized()) {
        Some(tests) => index.select(Scope::Volume, &tests)?,
        None => Vec::new(),
    };
    Ok(FileSelection { rows })
}

/// Whether `row` is one of the rows of `parts`, which are in ascending row
/// order and share no row.
fn covers(index: &VolumeIndex, parts: &[Part], row: u32) -> bool {
    let behind = parts.partition_point(|part| part.first_row() <= row);
    behind
        .checked_sub(1)
        .and_then(|at| parts.get(at))
        .is_some_and(|part| match *part {
            Part::Below(directory) => index.subtree(directory).contains(&row),
            Part::Row(only) => only == row,
        })
}

/// Calls `offer` with every row of `parts`, or of the whole index without
/// them, in row order, and the row's path within the volume.
fn walk_rows(
    index: &VolumeIndex,
    parts: Option<&[Part]>,
    offer: &mut dyn FnMut(u32, &str) -> Result<(), Halt>,
) -> anyhow::Result<ControlFlow<()>> {
    let Some(parts) = parts else {
        return settle(index.walk_paths(Scope::Volume, offer));
    };
    let mut walked = Ok(());
    for part in parts {
        walked = match *part {
            Part::Below(directory) => index.walk_paths_below(directory, &mut *offer),
            Part::Row(row) => index
                .path(row)
                .map_err(Halt::from)
                .and_then(|path| offer(row, &path)),
        };
        if walked.is_err() {
            break;
        }
    }
    settle(walked)
}

/// The file of `row` as a search reads it, at `path`. `None` for a row that
/// is none (a directory, a link, a stretch of unallocated space, which a
/// search reads through the partition) or that `selection` leaves out.
fn searched_file<'a>(
    index: &'a VolumeIndex,
    selection: Option<&FileSelection>,
    row: u32,
    path: &'a str,
) -> Result<Option<IndexedFile<'a>>, IndexError> {
    if index.kind(row)? != EntryKind::File
        || selection.is_some_and(|selection| !selection.keeps(row))
    {
        return Ok(None);
    }
    let nid = index.nid(row)?;
    if UNALLOCATED_SPAN_ID_PREFIXES
        .iter()
        .any(|prefix| nid.starts_with(prefix))
    {
        return Ok(None);
    }
    Ok(Some(IndexedFile {
        nid,
        name: index.name(row)?,
        size: index.size(row)?,
        path,
        deleted: index.is_deleted(row)?,
    }))
}

/// Hands the files of the index to `visit`, in row order, until it breaks:
/// all of them, or with a `scope` the ones it names, and with a `selection`
/// only the rows it keeps. Directories, links and the rows that stand for
/// unallocated space are left out; a search reads that space through the
/// partition.
pub fn visit_files(
    index: &VolumeIndex,
    scope: Option<&FileScope>,
    selection: Option<&FileSelection>,
    visit: &mut dyn FnMut(IndexedFile<'_>) -> anyhow::Result<ControlFlow<()>>,
) -> anyhow::Result<ControlFlow<()>> {
    let parts = scope.map(|scope| parts_of(index, scope)).transpose()?;
    walk_rows(
        index,
        parts.as_deref(),
        &mut |row, path| match searched_file(index, selection, row, path)? {
            Some(file) => carry_on(visit(file)?),
            None => Ok(()),
        },
    )
}

/// The visitor of [`visit_files_once`]: called with a file and its other
/// names, it breaks to end the walk.
pub type FileOnceVisitor<'v> =
    dyn FnMut(IndexedFile<'_>, Vec<FileAlias>) -> anyhow::Result<ControlFlow<()>> + 'v;

/// [`visit_files`] for a reader that needs the content of every file once.
/// Of the files `keep` keeps, those that carry one node id (the names of a
/// hard-linked file, which share their content) are handed over together: at
/// the first of them in row order, as that row and the other ones in row
/// order. Every other file comes with no other name.
pub fn visit_files_once(
    index: &VolumeIndex,
    scope: Option<&FileScope>,
    selection: Option<&FileSelection>,
    keep: &dyn Fn(&IndexedFile<'_>) -> bool,
    visit: &mut FileOnceVisitor<'_>,
) -> anyhow::Result<ControlFlow<()>> {
    let parts = scope.map(|scope| parts_of(index, scope)).transpose()?;
    let parts = parts.as_deref();
    walk_rows(index, parts, &mut |row, path| {
        let Some(file) = searched_file(index, selection, row, path)?.filter(keep) else {
            return Ok(());
        };
        let mut aliases: Vec<(u32, FileAlias)> = Vec::new();
        // Nearly every file has one row.
        let named = index.rows_by_nid(file.nid)?;
        let others = if named.len() > 1 { named } else { &[] };
        for &other in others {
            if other == row || parts.is_some_and(|parts| !covers(index, parts, other)) {
                continue;
            }
            let other_path = index.path(other)?;
            let Some(alias) = searched_file(index, selection, other, &other_path)?.filter(keep)
            else {
                continue;
            };
            if other < row {
                // The file was handed over with that row.
                return Ok(());
            }
            let (name, size) = (alias.name.to_string(), alias.size);
            let alias = FileAlias {
                name,
                size,
                path: other_path,
            };
            aliases.push((other, alias));
        }
        // An index keeps the rows of a node in the order the walk met them.
        aliases.sort_unstable_by_key(|&(other, _)| other);
        let aliases = aliases.into_iter().map(|(_, alias)| alias).collect();
        carry_on(visit(file, aliases)?)
    })
}

/// The node carrying `nid` and the id it is listed under: the first row the
/// walk produced when several carry it.
pub fn node_with_parent(
    index: &VolumeIndex,
    nid: &str,
) -> anyhow::Result<Option<(FsNode, String)>> {
    let Some(row) = index.row_by_nid(nid)? else {
        return Ok(None);
    };
    Ok(Some((
        node_at(index, row)?,
        index.query_parent_id(row)?.to_string(),
    )))
}
