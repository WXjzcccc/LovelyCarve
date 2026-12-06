//! `search`: the searches `grep` saved in the case — history, hits, CSV
//! export and removal.
use clap::{Args, Subcommand, ValueEnum};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    cli::{
        exec::Exec,
        render,
        types::{parse_host_path, HostPath},
        unreadable::Unreadable,
        volume_names::VolumeNames,
        workspace::Evidence,
        CliError, Output,
    },
    core::casework::case_ledger_volumes::IndexGaps,
};

#[derive(Args, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchArgs {
    #[command(subcommand)]
    pub command: Option<SearchCommand>,
}

#[derive(Subcommand, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SearchCommand {
    /// List searches saved in the case. This is the default.
    #[command(about = "列出案件中保存的搜索（默认）")]
    Ls(SearchList),
    /// Page through a search's hits.
    #[command(about = "分页读取一次搜索的命中")]
    Hits(SearchHits),
    /// Export hits to CSV.
    #[command(about = "把命中导出为 CSV")]
    Export(SearchExport),
    /// Compute the MD5 of the hit files that have none, for `--distinct md5`.
    #[command(about = "计算命中文件的 MD5，供 --distinct md5 去重")]
    Hash(SearchId),
    /// Delete a search and all its hits.
    #[command(about = "删除一次搜索及其命中")]
    Rm(SearchId),
    /// List the search presets, built-in and the user's, for `grep --preset`.
    #[command(about = "列出搜索预设（内置与自己的），供 grep --preset 使用")]
    Presets,
}

#[derive(Clone, Copy, Debug, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Distinct {
    File,
    Md5,
    Sha256,
}

impl Distinct {
    fn as_str(self) -> &'static str {
        match self {
            Self::File => "file",
            Self::Md5 => "md5",
            Self::Sha256 => "sha256",
        }
    }
}

#[derive(Args, Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchList {
    /// Evidence alias. Defaults to all evidence.
    #[arg(help = "检材别名；默认全部检材")]
    #[arg(long, value_name = "别名")]
    pub evidence: Option<String>,
    /// Maximum searches to list per evidence item.
    #[arg(help = "每份检材最多列出的条数")]
    #[arg(long, default_value_t = 100)]
    pub limit: u32,
}

#[derive(Args, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchHits {
    /// Search ID returned by `grep` as searchId.
    #[arg(help = "搜索 ID（grep 输出的 searchId）")]
    #[arg(value_name = "搜索ID")]
    pub search_id: String,
    /// Evidence alias. Omit it if there is only one evidence item.
    #[arg(help = "检材别名；只有一份检材时可省略")]
    #[arg(long, value_name = "别名")]
    pub evidence: Option<String>,
    /// Hits to skip.
    #[arg(help = "跳过的命中数")]
    #[arg(long, default_value_t = 0)]
    pub offset: u64,
    /// Hits per page.
    #[arg(help = "每页命中数")]
    #[arg(long, default_value_t = 200)]
    pub limit: u64,
    /// Show hits whose path or context contains this text.
    #[arg(help = "只看路径或上下文包含此文本的命中")]
    #[arg(long, value_name = "文本")]
    pub keyword: Option<String>,
    /// Deduplicate by file, MD5 or SHA-256.
    #[arg(help = "按文件、MD5 或 SHA-256 去重")]
    #[arg(long, value_enum)]
    pub distinct: Option<Distinct>,
    /// Show the hits of these patterns only, as the search lists them; repeatable.
    #[arg(help = "只看这些模式的命中（与搜索记录中的写法相同），可重复")]
    #[arg(long, value_name = "模式")]
    #[serde(default)]
    pub pattern: Vec<String>,
}

#[derive(Args, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchExport {
    /// Search ID.
    #[arg(help = "搜索 ID")]
    #[arg(value_name = "搜索ID")]
    pub search_id: String,
    /// Output CSV file, which must not exist yet.
    #[arg(help = "输出的 CSV 文件（必须不存在）")]
    #[arg(short = 'o', long, value_parser = parse_host_path, value_name = "文件")]
    pub output: HostPath,
    /// Evidence alias. Omit it if there is only one evidence item.
    #[arg(help = "检材别名；只有一份检材时可省略")]
    #[arg(long, value_name = "别名")]
    pub evidence: Option<String>,
    /// Export only hits whose path or context contains this text.
    #[arg(help = "只导出路径或上下文包含此文本的命中")]
    #[arg(long, value_name = "文本")]
    pub keyword: Option<String>,
    /// Deduplicate by file, MD5 or SHA-256.
    #[arg(help = "按文件、MD5 或 SHA-256 去重")]
    #[arg(long, value_enum)]
    pub distinct: Option<Distinct>,
    /// Export the hits of these patterns only; repeatable.
    #[arg(help = "只导出这些模式的命中，可重复")]
    #[arg(long, value_name = "模式")]
    #[serde(default)]
    pub pattern: Vec<String>,
}

/// A hit filter that keeps the hits of `patterns`, whatever their kind.
fn pattern_filter(
    patterns: &[String],
) -> Option<crate::core::search::global_search_store::GlobalSearchHitFilter> {
    use crate::core::search::global_search_store::{GlobalSearchHitFilter, GlobalSearchPatternRef};
    if patterns.is_empty() {
        return None;
    }
    let patterns = patterns
        .iter()
        .flat_map(|pattern| {
            ["keyword", "regex", "hex"].map(|kind| GlobalSearchPatternRef {
                pattern: pattern.clone(),
                pattern_kind: kind.to_owned(),
            })
        })
        .collect();
    Some(GlobalSearchHitFilter {
        patterns,
        ..GlobalSearchHitFilter::default()
    })
}

#[derive(Args, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SearchId {
    /// Search ID.
    #[arg(help = "搜索 ID")]
    #[arg(value_name = "搜索ID")]
    pub search_id: String,
    /// Evidence alias. Omit it if there is only one evidence item.
    #[arg(help = "检材别名；只有一份检材时可省略")]
    #[arg(long, value_name = "别名")]
    pub evidence: Option<String>,
}

pub fn path(args: &SearchArgs) -> &'static str {
    match &args.command {
        None | Some(SearchCommand::Ls(_)) => "search ls",
        Some(SearchCommand::Hits(_)) => "search hits",
        Some(SearchCommand::Export(_)) => "search export",
        Some(SearchCommand::Hash(_)) => "search hash",
        Some(SearchCommand::Rm(_)) => "search rm",
        Some(SearchCommand::Presets) => "search presets",
    }
}

fn operation(name: &'static str) -> impl Fn(crate::app::error::AppError) -> CliError {
    move |error| crate::cli::command_error(error).in_operation(name)
}

async fn chosen(exec: &Exec, alias: Option<&str>) -> Result<Vec<Evidence>, CliError> {
    match alias {
        Some(alias) => Ok(vec![exec.resolve(alias.trim_start_matches('/')).await?]),
        None => {
            let mut items = Vec::new();
            for item in exec.evidence().await? {
                items.push(exec.resolve(&item.alias).await?);
            }
            Ok(items)
        }
    }
}

pub async fn run(exec: &Exec, args: SearchArgs) -> Result<Output, CliError> {
    match args
        .command
        .unwrap_or(SearchCommand::Ls(SearchList::default()))
    {
        SearchCommand::Ls(list) => {
            let mut items = Vec::new();
            for evidence in chosen(exec, list.evidence.as_deref()).await? {
                let names = VolumeNames::of_evidence(exec, &evidence.image_id).await;
                let history = crate::commands::search::global_search::global_search_history_list(
                    exec.state(),
                    evidence.image_id.clone(),
                    Some(list.limit.max(1)),
                )
                .await
                .map_err(operation("global_search_history_list"))?;
                for mut meta in history {
                    let gaps = IndexGaps {
                        unindexed: std::mem::take(&mut meta.unindexed),
                        ..IndexGaps::default()
                    };
                    let patterns: Vec<&str> = meta
                        .patterns
                        .iter()
                        .map(|pattern| pattern.display())
                        .collect();
                    let pattern_text = patterns.join("  ");
                    let mut value = serde_json::to_value(crate::cli::wire::Camel(meta))?;
                    value["evidence"] = json!(evidence.alias);
                    value["patternText"] = json!(pattern_text);
                    let mut missing = Unreadable::default();
                    missing.add_gaps(&evidence.alias, &names, &gaps);
                    missing.insert_into(&mut value);
                    items.push(value);
                }
            }
            Ok(Output::json(json!({ "items": items })))
        }
        SearchCommand::Hits(hits) => {
            let evidence = exec.resolve_default(hits.evidence.as_deref()).await?;
            let page = crate::commands::search::global_search::global_search_hits_page(
                exec.state(),
                evidence.image_id.clone(),
                hits.search_id,
                Some(hits.offset),
                Some(hits.limit.clamp(1, 10_000)),
                hits.keyword,
                hits.distinct.map(|distinct| distinct.as_str().to_owned()),
                None,
                pattern_filter(&hits.pattern),
                None,
            )
            .await
            .map_err(operation("global_search_hits_page"))?;
            let paths =
                super::browse::VolumePaths::new(exec, &evidence.alias, &evidence.image_id).await;
            let total = page.total;
            let mut items: Vec<Value> = Vec::with_capacity(page.items.len());
            for hit in page.items {
                items.push(json!({
                    "path": super::find::hit_address(&paths, &hit.volume_key, &hit.file_path, &hit.file_name, &hit.node_id),
                    "offset": hit.file_offset,
                    "length": hit.match_len,
                    "encoding": hit.encoding,
                    "pattern": hit.pattern,
                    "kind": hit.pattern_kind,
                    "context": hit.context_preview,
                    "matchCount": hit.match_count,
                    "sourceKind": hit.source_kind,
                    "md5": hit.md5,
                    "sha256": hit.sha256,
                    "id": hit.node_id,
                    "seq": hit.hit_seq,
                }));
            }
            let next = hits.offset + items.len() as u64;
            Ok(Output::json(json!({
                "items": items,
                "total": total,
                "nextOffset": (next < total).then_some(next),
            })))
        }
        SearchCommand::Export(export) => {
            if export.output.as_path().exists() {
                return Err(CliError::new(
                    "alreadyExists",
                    format!("{} 已存在：导出从不覆盖已有文件", export.output.text()),
                ));
            }
            let evidence = exec.resolve_default(export.evidence.as_deref()).await?;
            crate::cli::json_output(
                crate::commands::search::global_search::global_search_export(
                    exec.state(),
                    evidence.image_id,
                    export.search_id,
                    export.output.text(),
                    export.keyword,
                    export.distinct.map(|distinct| distinct.as_str().to_owned()),
                    pattern_filter(&export.pattern),
                    None,
                )
                .await
                .map_err(operation("global_search_export"))?,
            )
        }
        SearchCommand::Hash(id) => {
            let evidence = exec.resolve_default(id.evidence.as_deref()).await?;
            let summary = crate::commands::search::global_search::global_search_hash(
                exec.state(),
                evidence.image_id,
                id.search_id,
            )
            .await
            .map_err(operation("global_search_hash"))?;
            Ok(Output::json(serde_json::to_value(
                crate::cli::wire::Camel(summary),
            )?))
        }
        SearchCommand::Rm(id) => {
            let evidence = exec.resolve_default(id.evidence.as_deref()).await?;
            let removed = crate::commands::search::global_search::global_search_history_delete(
                exec.state(),
                evidence.image_id,
                id.search_id.clone(),
            )
            .await
            .map_err(operation("global_search_history_delete"))?;
            if !removed {
                return Err(CliError::new(
                    "notFound",
                    format!("找不到搜索：{}", id.search_id),
                ));
            }
            Ok(Output::json(
                json!({"searchId": id.search_id, "removed": true}),
            ))
        }
        SearchCommand::Presets => {
            let presets = crate::core::search::presets::list(exec.host.app_data_dir())?;
            let items: Vec<Value> = presets
                .into_iter()
                .map(|preset| {
                    let text = preset
                        .patterns
                        .iter()
                        .map(|pattern| pattern.text.as_str())
                        .collect::<Vec<_>>()
                        .join("  ");
                    json!({
                        "id": preset.id,
                        "name": preset.name,
                        "group": preset.group,
                        "builtin": preset.builtin,
                        "patterns": preset.patterns,
                        "patternText": text,
                    })
                })
                .collect();
            Ok(Output::json(json!({ "items": items })))
        }
    }
}

pub fn render(args: &SearchArgs, value: &Value) -> Option<String> {
    let items = value["items"].as_array().map_or(&[][..], Vec::as_slice);
    match &args.command {
        None | Some(SearchCommand::Ls(_)) => Some(render::table(
            items,
            &[
                ("搜索ID", "searchId"),
                ("检材", "evidence"),
                ("状态", "status"),
                ("模式", "patternText"),
                ("命中", "totalMatches"),
            ],
        )),
        Some(SearchCommand::Presets) => Some(render::table(
            items,
            &[
                ("标识", "id"),
                ("名称", "name"),
                ("分组", "group"),
                ("模式", "patternText"),
            ],
        )),
        Some(SearchCommand::Hits(_)) => {
            let mut out = String::new();
            for item in items {
                out.push_str(&format!(
                    "{}:{}: {}\n",
                    render::cell(&item["path"]),
                    render::cell(&item["offset"]),
                    render::cell(&item["context"]).replace('\n', " ")
                ));
            }
            if let Some(next) = value["nextOffset"].as_u64() {
                out.push_str(&crate::cli::output::paint(
                    crate::cli::output::Role::Muted,
                    &format!(
                        "… 共 {} 条：用 --offset {next} 继续\n",
                        render::cell(&value["total"])
                    ),
                ));
            }
            Some(out)
        }
        _ => None,
    }
}
