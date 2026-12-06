//! `volumes`, `ls`, `tree` and `stat`: browsing over the index-first
//! directory pages, with every entry carrying the address it can be read by.
mod table;
mod volume;

pub use table::{render_volumes, volumes};

use clap::{Args, ValueEnum};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::{
    cli::{
        browsing::{self, LastLink},
        exec::{Exec, RequestOptions},
        render,
        timezone::{self, Shape},
        types::{parse_address, Address, Parts},
        unreadable::{Unreadable, WalkPaths},
        volume_names::VolumeNames,
        workspace::{cli_path, evidence_rows, Target},
        CliError, Output,
    },
    core::{
        casework::case::SnapshotInfo,
        catalog::{
            directory_query::DirectoryQuery,
            flat_query::{FlatFileFilter, FlatSortKey},
        },
        common::ids::ImageId,
    },
};

const MAX_PAGE: usize = 5000;

#[derive(Args, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VolumesArgs {
    /// Evidence alias. Omit it to list volumes from all evidence.
    #[arg(help = "检材别名；省略时列出全部检材的卷")]
    #[arg(value_name = "别名")]
    pub alias: Option<String>,
}

#[derive(Clone, Copy, Debug, ValueEnum, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SortKey {
    Name,
    Size,
    Modified,
    Created,
    Accessed,
    Ext,
    Kind,
    Inode,
}

impl From<SortKey> for FlatSortKey {
    fn from(key: SortKey) -> Self {
        match key {
            SortKey::Name => Self::Name,
            SortKey::Size => Self::Size,
            SortKey::Modified => Self::Modified,
            SortKey::Created => Self::Created,
            SortKey::Accessed => Self::Accessed,
            SortKey::Ext => Self::Ext,
            SortKey::Kind => Self::Kind,
            SortKey::Inode => Self::Inode,
        }
    }
}

#[derive(Args, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LsArgs {
    /// Directory. `/` lists evidence and `/<alias>` lists its volumes `p<N>`.
    #[arg(help = "目录；/ 列出检材，/<别名> 列出它的卷 p<N>")]
    #[arg(value_parser = parse_address, value_name = "路径")]
    pub path: Option<Address>,
    /// Also show node IDs, inodes, and all timestamps.
    #[arg(help = "同时显示节点 ID、inode 与全部时间")]
    #[arg(short = 'l', long)]
    pub long: bool,
    /// Entries per page (1–5000).
    #[arg(help = "每页条数（1–5000）")]
    #[arg(long, default_value_t = 200)]
    pub limit: usize,
    /// The preceding page's nextCursor.
    #[arg(help = "上一页给出的 nextCursor")]
    #[arg(long, value_name = "游标")]
    pub cursor: Option<String>,
    /// Read every page.
    #[arg(help = "读取所有页")]
    #[arg(long, conflicts_with = "cursor")]
    pub all: bool,
    /// Sort key. Directories always appear before files.
    #[arg(help = "排序键（目录总在文件之前）")]
    #[arg(long, value_enum)]
    pub sort: Option<SortKey>,
    /// Sort in descending order.
    #[arg(help = "降序")]
    #[arg(long)]
    pub desc: bool,
    /// List only deleted entries.
    #[arg(help = "只列已删除的条目")]
    #[arg(long, conflicts_with = "no_deleted")]
    pub deleted: bool,
    /// Exclude deleted entries.
    #[arg(help = "不列已删除的条目")]
    #[arg(long)]
    pub no_deleted: bool,
    /// Show only files with these comma-separated extensions.
    #[arg(help = "只列这些扩展名的文件，逗号分隔")]
    #[arg(long, value_delimiter = ',', value_name = "扩展名")]
    pub ext: Vec<String>,
}

#[derive(Args, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TreeArgs {
    /// Starting directory.
    #[arg(help = "起点目录")]
    #[arg(value_parser = parse_address, value_name = "路径")]
    pub path: Address,
    /// Maximum recursion depth (1–128).
    #[arg(help = "递归深度（1–128）")]
    #[arg(long, default_value_t = 2)]
    pub depth: u32,
    /// List only entries whose names contain this text, ignoring case.
    #[arg(help = "只列名称包含此文本的条目（忽略大小写）")]
    #[arg(long, value_name = "文本")]
    pub name: Option<String>,
    /// Maximum entries to inspect (1–100000).
    #[arg(help = "最多检查的条目数（1–100000）")]
    #[arg(long, default_value_t = 10_000)]
    pub limit: usize,
}

#[derive(Args, Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StatArgs {
    /// File or directory. A final symlink is described as a link.
    #[arg(help = "文件或目录；末尾的符号链接描述链接本身")]
    #[arg(value_parser = parse_address, value_name = "路径")]
    pub path: Address,
    /// Also read content attributes: MIME type, magic bytes, entropy, and data runs.
    #[arg(help = "同时读取内容属性：MIME、魔数、熵与数据运行段")]
    #[arg(long)]
    pub content: bool,
}

fn operation(name: &'static str) -> impl Fn(crate::app::error::AppError) -> CliError {
    move |error| crate::cli::command_error(error).in_operation(name)
}

/// A node with the address it is read by.
pub fn node_value(node: &impl Serialize, address: String) -> Result<Value, CliError> {
    let mut value = serde_json::to_value(crate::cli::wire::Camel(node))?;
    if let Some(fields) = value.as_object_mut() {
        fields.insert("path".into(), json!(address));
    }
    Ok(value)
}

/// The address of a child of `parent`.
fn child_address(parent: &Target, name: &str, id: &str) -> String {
    let mut location = parent.location.clone();
    location.push((name.to_owned(), id.to_owned()));
    cli_path(&parent.evidence.alias, &location)
}

pub async fn ls(exec: &Exec, args: LsArgs, options: &RequestOptions) -> Result<Output, CliError> {
    let address = args.path.clone().unwrap_or_else(Address::root);
    if address.parts() == Parts::Root {
        return Ok(Output::json(evidence_rows(&exec.evidence().await?)));
    }
    if !(1..=MAX_PAGE).contains(&args.limit) {
        return Err(CliError::new("usage", "--limit 的范围是 1–5000"));
    }
    let target = exec.target(&address, LastLink::Follow).await?;
    let query = (args.sort.is_some()
        || args.desc
        || args.deleted
        || args.no_deleted
        || !args.ext.is_empty())
    .then(|| DirectoryQuery {
        filter: FlatFileFilter {
            deleted: if args.deleted {
                Some(true)
            } else if args.no_deleted {
                Some(false)
            } else {
                None
            },
            extensions: args
                .ext
                .iter()
                .map(|ext| ext.trim_start_matches('.').to_lowercase())
                .collect(),
            ..FlatFileFilter::default()
        },
        sort: args.sort.map(FlatSortKey::from),
        descending: args.desc,
        hide_empty_dirs: false,
    });
    let mut items = Vec::new();
    let mut cursor = args.cursor.clone();
    let (next_cursor, total, truncated) = loop {
        let page = crate::commands::filesystem::filesystem::fs_children_page(
            exec.state(),
            target.image_id().clone(),
            target.node_id().into(),
            cursor.clone(),
            Some(args.limit),
            query.clone(),
        )
        .await
        .map_err(operation("fs_children_page"))?;
        for node in &page.items {
            items.push(node_value(
                node,
                child_address(&target, &node.name, &node.id),
            )?);
        }
        if !args.all || page.next_cursor.is_none() || page.truncated {
            break (page.next_cursor, page.total, page.truncated);
        }
        cursor = page.next_cursor;
    };
    // `ls` on a file shows the file, as ls(1) does.
    if items.is_empty() && cursor.is_none() && !target.location.is_empty() {
        if let Some(node) = node_of(exec, &target).await? {
            if node["kind"] != "dir" {
                let mut value = json!({"path": target.address(), "items": [node], "nextCursor": null, "total": 1, "truncated": false});
                timezone::apply(
                    exec,
                    target.image_id(),
                    options.tz.as_deref(),
                    &mut value,
                    Shape::Page,
                )
                .await?;
                return Ok(Output::json(value));
            }
        }
    }
    // The evidence root lists volumes: each says what it is and where it lies.
    // A container lists only its free space: it says which volumes it holds.
    let holds = table::annotate_listing(
        exec,
        target.image_id(),
        &target.evidence.alias,
        target.node_id(),
        &mut items,
    )
    .await?;
    // A system's mount point reads empty on the volume that holds it.
    let mounted_here = if items.is_empty() && cursor.is_none() {
        table::mounted_here(
            exec,
            target.image_id(),
            &target.evidence.alias,
            &target.location,
        )
        .await
    } else {
        None
    };
    let mut value = json!({
        "path": target.address(),
        "items": items,
        "nextCursor": next_cursor,
        "total": total,
        "truncated": truncated,
    });
    if !holds.is_null() {
        value["holds"] = holds;
    }
    if let Some(mounted) = mounted_here {
        value["mountedHere"] = json!(mounted);
    }
    timezone::apply(
        exec,
        target.image_id(),
        options.tz.as_deref(),
        &mut value,
        Shape::Page,
    )
    .await?;
    Ok(Output::json(value))
}

/// The directory entry of the target node; `None` at the evidence root.
async fn node_of(exec: &Exec, target: &Target) -> Result<Option<Value>, CliError> {
    let mut page = |parent_id: String, cursor, page_size| {
        exec.page(target.image_id(), parent_id, cursor, page_size)
    };
    match browsing::node(&target.location, &mut page).await? {
        Some(node) => Ok(Some(node_value(&node, target.address())?)),
        None => Ok(None),
    }
}

pub async fn tree(
    exec: &Exec,
    args: TreeArgs,
    options: &RequestOptions,
) -> Result<Output, CliError> {
    if args.path.parts() == Parts::Root {
        return Err(CliError::new(
            "usage",
            "tree 需要检材内的起点，例如 /<别名> 或 /<别名>/p0",
        ));
    }
    let target = exec.target(&args.path, LastLink::Follow).await?;
    let task = exec.state.tasks.register(
        exec.task_id("tree"),
        crate::task_manager::TaskKind::FlatList,
        Some(target.image_id().clone()),
    );
    let _permit = exec
        .state
        .tasks
        .acquire_resources(&task)
        .await
        .map_err(crate::app::error::AppError::from)
        .map_err(crate::cli::command_error)?;
    let cancellation = task.token();
    let depth = args.depth.clamp(1, 128);
    let limit = args.limit.clamp(1, 100_000);
    let filter = args.name.as_ref().map(|name| name.to_lowercase());
    let mut page = |parent_id: String, cursor, page_size| {
        exec.page(target.image_id(), parent_id, cursor, page_size)
    };
    let walked = browsing::walk(
        target.node_id(),
        depth,
        limit,
        filter.as_deref(),
        &cancellation,
        &mut page,
    )
    .await?;
    task.finish(crate::task_manager::TaskOutcome::Succeeded);
    let paths = WalkPaths::below(&target);
    let mut items = Vec::new();
    for entry in walked.entries {
        let depth = entry.path.matches('/').count();
        let mut node = serde_json::to_value(crate::cli::wire::Camel(&entry.node))?;
        if let Some(fields) = node.as_object_mut() {
            fields.insert(
                "path".into(),
                json!(paths.address(&crate::cli::volume_names::listed_path(
                    &entry.path,
                    &entry.node.name
                ))),
            );
            fields.insert("depth".into(), json!(depth));
        }
        items.push(node);
    }
    let mut value =
        json!({"path": target.address(), "items": items, "truncated": walked.truncated});
    let mut missing = Unreadable::default();
    missing.add_walked(&paths, &walked.unreadable);
    missing.insert_into(&mut value);
    timezone::apply(
        exec,
        target.image_id(),
        options.tz.as_deref(),
        &mut value,
        Shape::Page,
    )
    .await?;
    Ok(Output::json(value))
}

/// Addresses for the paths indexes and searches report inside volumes:
/// `/<alias>/p<N>/…`, or `/<alias>/…` in a logical source.
pub struct VolumePaths {
    alias: String,
    names: VolumeNames,
}

impl VolumePaths {
    pub async fn new(exec: &Exec, alias: &str, image_id: &ImageId) -> Self {
        Self {
            alias: alias.to_owned(),
            names: VolumeNames::of_evidence(exec, image_id).await,
        }
    }

    pub fn alias(&self) -> &str {
        &self.alias
    }

    pub fn names(&self) -> &VolumeNames {
        &self.names
    }

    /// The address of `path` (`/…` from the root of `volume_key`, empty for
    /// the root itself).
    pub fn address(&self, volume_key: &str, path: &str) -> String {
        self.names.path_address(&self.alias, volume_key, path)
    }
}

pub async fn stat(
    exec: &Exec,
    args: StatArgs,
    options: &RequestOptions,
) -> Result<Output, CliError> {
    if args.path.parts() == Parts::Root {
        return Ok(Output::json(evidence_rows(&exec.evidence().await?)));
    }
    let target = exec.target(&args.path, LastLink::Keep).await?;
    let image = exec.image(target.image_id()).await?;
    let mut value = match node_of(exec, &target).await? {
        Some(node) => node,
        None => json!({
            "id": "",
            "name": target.evidence.alias,
            "kind": "dir",
            "size": image.len(),
            "deleted": false,
            "path": target.address(),
        }),
    };
    if let Some(fields) = value.as_object_mut() {
        fields.insert("nodeId".into(), json!(target.node_id()));
        fields.insert("evidence".into(), json!(target.evidence.alias));
        fields.insert("indexOnly".into(), json!(image.is_index_only()));
        if !target.location.is_empty() {
            let parent = &target.location[..target.location.len() - 1];
            fields.insert(
                "parent".into(),
                json!(cli_path(&target.evidence.alias, parent)),
            );
        }
    }
    if let [(_, volume)] = target.location.as_slice() {
        volume::describe(exec, target.image_id(), volume, &mut value).await?;
    }
    if args.content && !target.location.is_empty() {
        let content = crate::commands::preview::filesystem_preview::fs_stat(
            exec.state(),
            target.image_id().clone(),
            target.node_id().into(),
        )
        .await
        .map_err(operation("fs_stat"))?;
        value["content"] = serde_json::to_value(crate::cli::wire::Camel(content))?;
    }
    timezone::apply(
        exec,
        target.image_id(),
        options.tz.as_deref(),
        &mut value,
        Shape::Node,
    )
    .await?;
    Ok(Output::json(value))
}

/// Whether an index covers its volume as it is now: `ready` does; `stale`,
/// `truncated` and `partial` (directories could not be read) do not.
/// `unsaved` is a complete index whose file could not be written: it answers
/// until the case closes.
pub fn index_state(index: &SnapshotInfo) -> &'static str {
    if index.stale {
        "stale"
    } else if index.snapshot.truncated {
        "truncated"
    } else if !index.snapshot.unreadable.is_empty() {
        "partial"
    } else if index.snapshot.indexed {
        "ready"
    } else {
        "unsaved"
    }
}

fn time(item: &Value, role: &str) -> String {
    item["timestamps"][role]
        .as_str()
        .map_or_else(|| "-".to_owned(), crate::cli::output::sanitize)
}

pub fn render_ls(args: &LsArgs, value: &Value) -> String {
    let items = value["items"].as_array().map_or(&[][..], Vec::as_slice);
    if value["path"] == "/" {
        if items.is_empty() {
            return "（没有打开任何检材；用 evidence add <检材路径> 打开）\n".to_owned();
        }
        return render::table(
            items,
            &[
                ("检材", "path"),
                ("格式", "sourceFormat"),
                ("大小", "size"),
                ("检材路径", "evidencePath"),
            ],
        );
    }
    let mut header = vec!["类型".to_owned(), "大小".to_owned(), "修改时间".to_owned()];
    if args.long {
        header.extend([
            "创建时间".to_owned(),
            "访问时间".to_owned(),
            "INODE".to_owned(),
            "ID".to_owned(),
        ]);
    }
    header.push("名称".to_owned());
    let rows: Vec<Vec<String>> = items
        .iter()
        .map(|item| {
            let deleted = item["deleted"] == Value::Bool(true);
            let kind = match item["kind"].as_str() {
                Some("dir") => "目录",
                Some("file") => "文件",
                Some("symlink") => "链接",
                Some("unallocated") => "未分配",
                _ => "-",
            };
            let mut row = vec![
                if deleted {
                    format!("{kind}✗")
                } else {
                    kind.to_owned()
                },
                render::cell(&item["size"]),
                time(item, "modified"),
            ];
            if args.long {
                row.extend([
                    time(item, "created"),
                    time(item, "accessed"),
                    render::cell(&item["inode"]),
                    render::cell(&item["id"]),
                ]);
            }
            let mut name = render::cell(&item["name"]);
            if let Some(target) = item["linkTarget"].as_str() {
                name.push_str(&format!(" -> {}", crate::cli::output::sanitize(target)));
            }
            row.push(name);
            row
        })
        .collect();
    // What reads empty on its own volume, and what a container holds.
    let mut notes = String::new();
    if let Some(volume) = value["mountedHere"].as_str() {
        notes.push_str(&format!("这里是挂载点，内容在 {volume}\n"));
    }
    if let Some(held) = value["holds"].as_array().filter(|held| !held.is_empty()) {
        let held: Vec<String> = held.iter().map(render::cell).collect();
        notes.push_str(&format!("其中的卷：{}\n", held.join("、")));
    }
    if !notes.is_empty() {
        notes = crate::cli::output::paint(crate::cli::output::Role::Muted, &notes);
    }
    if rows.is_empty() {
        return format!("（{} 为空）\n{notes}", render::cell(&value["path"]));
    }
    let mut out = render::table_rows(header, rows);
    out.push_str(&render::page_footer(
        value,
        &format!("ls {}", render::cell(&value["path"])),
    ));
    out.push_str(&notes);
    out
}

/// One node: identity, size and times first, then where its times are shown
/// in, and its content properties when asked for.
pub fn render_stat(value: &Value) -> String {
    if value["items"].is_array() {
        return render::generic(value);
    }
    let kind = match value["kind"].as_str() {
        Some("dir") => "目录",
        Some("file") => "文件",
        Some("symlink") => "符号链接",
        Some("unallocated") => "未分配",
        _ => "-",
    };
    let mut rows: Vec<(&str, String)> = vec![
        ("路径", render::cell(&value["path"])),
        (
            "类型",
            if value["deleted"] == Value::Bool(true) {
                format!("{kind}（已删除）")
            } else {
                kind.to_owned()
            },
        ),
        ("大小", render::cell(&value["size"])),
    ];
    for (label, key) in [
        ("inode", "inode"),
        ("节点 ID", "nodeId"),
        ("链接目标", "linkTarget"),
    ] {
        if !value[key].is_null() && value[key] != "" {
            rows.push((label, render::cell(&value[key])));
        }
    }
    for (label, role) in [
        ("修改", "modified"),
        ("访问", "accessed"),
        ("创建", "created"),
        ("出生", "birth"),
        ("MFT 变更", "mftChanged"),
    ] {
        if let Some(time) = value["timestamps"][role].as_str() {
            rows.push((label, crate::cli::output::sanitize(time)));
        }
    }
    let zone = &value["timestampDisplay"]["timeZone"];
    if let Some(name) = zone["zone"].as_str() {
        let mut shown = name.to_owned();
        if let Some(warning) = zone["warnings"]
            .as_array()
            .and_then(|warnings| warnings.first())
        {
            shown.push_str(&format!("（{}）", render::cell(warning)));
        }
        rows.push(("时区", shown));
    }
    if let Some(fields) = value["timestampDisplay"]["unconvertedFields"].as_array() {
        if !fields.is_empty() {
            rows.push((
                "未换算",
                format!("{}（没有已知偏移，保留原值）", render::cell(&json!(fields))),
            ));
        }
    }
    let mut out = render::fields(&rows, "");
    out.push_str(&volume::render(value));
    if value["content"].is_object() {
        out.push('\n');
        out.push_str(&render::outline(&json!({"content": value["content"]})));
    }
    out
}

pub fn render_tree(value: &Value) -> String {
    let mut lines = vec![render::cell(&value["path"])];
    for item in value["items"].as_array().map_or(&[][..], Vec::as_slice) {
        let depth = item["depth"].as_u64().unwrap_or(1) as usize;
        let mut name = render::cell(&item["name"]);
        if item["kind"] == "dir" {
            name.push('/');
        }
        if item["deleted"] == Value::Bool(true) {
            name.push_str(" ✗");
        }
        lines.push(format!("{}{name}", "  ".repeat(depth.max(1))));
    }
    let mut out = lines.join("\n") + "\n";
    out.push_str(&render::page_footer(value, "tree"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{
        casework::case::SnapshotRef, filesystem::tree::unreadable::UnreadableDirectories,
    };

    #[test]
    fn index_rows_say_whether_they_can_be_used() {
        let state = |indexed: bool, stale: bool, truncated: bool, unreadable: u64| {
            index_state(&SnapshotInfo {
                snapshot: SnapshotRef {
                    image_id: "image-1".into(),
                    volume_key: "part:0".into(),
                    entry_count: 1,
                    truncated,
                    built_at: String::new(),
                    source_volume_size: 512,
                    indexed,
                    unreadable: UnreadableDirectories {
                        count: unreadable,
                        directories: Vec::new(),
                    },
                },
                stale,
            })
        };
        assert_eq!(state(true, false, false, 0), "ready");
        assert_eq!(state(true, true, false, 1), "stale");
        assert_eq!(state(true, false, true, 1), "truncated");
        assert_eq!(state(true, false, false, 1), "partial");
        assert_eq!(state(false, false, false, 0), "unsaved");
    }
}
