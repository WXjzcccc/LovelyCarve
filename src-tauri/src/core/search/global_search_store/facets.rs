//! The hit counts of a search by pattern, source kind, encoding and volume,
//! read from the small columns of its chunks without decoding a context.

use std::collections::{HashMap, HashSet};

use case_columns::hits::SourceText;

use super::chunks::SearchChunks;
use super::*;

/// Counts by one value, in first-seen order.
#[derive(Default)]
struct Tally {
    ids: HashMap<String, usize>,
    counts: Vec<(String, u64)>,
}

impl Tally {
    fn add(&mut self, value: &str) {
        let next = self.counts.len();
        let index = *self.ids.entry(value.to_string()).or_insert(next);
        if index == next {
            self.counts.push((value.to_string(), 0));
        }
        self.counts[index].1 += 1;
    }

    /// Most hits first, then by value.
    fn into_facets(self) -> Vec<GlobalSearchValueFacet> {
        let mut facets: Vec<GlobalSearchValueFacet> = self
            .counts
            .into_iter()
            .map(|(value, hits)| GlobalSearchValueFacet { value, hits })
            .collect();
        facets.sort_by(|left, right| {
            right
                .hits
                .cmp(&left.hits)
                .then_with(|| left.value.cmp(&right.value))
        });
        facets
    }
}

/// The hit counts of search `search_id`: per pattern its stored hits and the
/// files they are in, and the hits per source kind, encoding and volume. An
/// evidence never searched has none.
pub fn facets(
    case_dir: &Path,
    image_id: &str,
    search_id: &str,
) -> anyhow::Result<GlobalSearchFacets> {
    let mut facets = GlobalSearchFacets {
        search_id: search_id.to_string(),
        ..GlobalSearchFacets::default()
    };
    let Some(conn) = open_reader(case_dir, image_id)? else {
        return Ok(facets);
    };
    let search = SearchChunks::open(&conn, case_dir, image_id, search_id)?;
    drop(conn);
    // Patterns by (text, kind) and nodes by id, shared by every chunk.
    let mut pattern_ids: HashMap<(String, String), usize> = HashMap::new();
    let mut patterns: Vec<GlobalSearchPatternFacet> = Vec::new();
    let mut node_ids: HashMap<String, u32> = HashMap::new();
    let mut pattern_files: HashSet<(usize, u32)> = HashSet::new();
    let (mut kinds, mut encodings, mut volumes) =
        (Tally::default(), Tally::default(), Tally::default());
    for chunk in &search.chunks {
        let view = chunk.view();
        let chunk_patterns = (0..view.pattern_count())
            .map(|id| {
                let (pattern, kind) = view.pattern(id)?;
                let key = (pattern.to_string(), kind.to_string());
                let next = patterns.len();
                let index = *pattern_ids.entry(key).or_insert(next);
                if index == next {
                    patterns.push(GlobalSearchPatternFacet {
                        pattern: pattern.to_string(),
                        pattern_kind: kind.to_string(),
                        hits: 0,
                        files: 0,
                    });
                }
                Ok(index)
            })
            .collect::<anyhow::Result<Vec<usize>>>()?;
        let chunk_sources = (0..view.source_count())
            .map(|source| {
                let node = view.source_text(source, SourceText::NodeId)?;
                let next = node_ids.len() as u32;
                let node = *node_ids.entry(node.to_string()).or_insert(next);
                Ok((
                    node,
                    view.source_text(source, SourceText::SourceKind)?,
                    view.source_text(source, SourceText::VolumeKey)?,
                ))
            })
            .collect::<anyhow::Result<Vec<(u32, &str, &str)>>>()?;
        let chunk_encodings = (0..view.encoding_count())
            .map(|id| Ok(view.encoding(id)?))
            .collect::<anyhow::Result<Vec<&str>>>()?;
        for row in 0..view.row_count() {
            let pattern = *chunk_patterns
                .get(view.pattern_of(row)? as usize)
                .context("hit pattern out of range")?;
            let (node, kind, volume) = *chunk_sources
                .get(view.source_of(row)? as usize)
                .context("hit source out of range")?;
            let encoding = chunk_encodings
                .get(view.encoding_of(row)? as usize)
                .context("hit encoding out of range")?;
            patterns[pattern].hits += 1;
            if pattern_files.insert((pattern, node)) {
                patterns[pattern].files += 1;
            }
            kinds.add(kind);
            encodings.add(encoding);
            volumes.add(volume);
            facets.total += 1;
        }
    }
    facets.patterns = patterns;
    facets.source_kinds = kinds.into_facets();
    facets.encodings = encodings.into_facets();
    facets.volumes = volumes.into_facets();
    Ok(facets)
}
