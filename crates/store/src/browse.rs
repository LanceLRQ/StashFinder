use crate::search::{decode_name, decode_time, decode_time_value, extension};
use anyhow::{Context, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension, functions::FunctionFlags, params};
use stashfinder_core::{
    PAGE_BUDGET,
    browse::*,
    index::SearchRow,
    search::{FileFilter, Record},
};
use std::{collections::HashSet, path::Path};

pub(crate) fn filter_clause(
    db: &Connection,
    rule: Option<&FileFilter>,
    parent: &str,
) -> Result<&'static str> {
    let Some(rule) = rule else {
        return Ok("");
    };
    let filter = rule.compile()?;
    let use_video = filter.uses_video()
        && db.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))? >= 6;
    let needs_name = !rule.extensions.is_empty()
        || !rule.video_extensions.is_empty()
        || !rule.expression.is_empty();
    let parent = parent.to_owned();
    let folded_parent = parent.to_lowercase();
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    db.create_scalar_function("sf_matches", 6, flags, move |ctx| {
        let sql_error =
            |e: anyhow::Error| rusqlite::Error::UserFunctionError(e.into_boxed_dyn_error());
        let name = if needs_name {
            decode_name(ctx.get_raw(0).as_blob()?).map_err(sql_error)?
        } else {
            String::new()
        };
        let kind: String = ctx.get(1)?;
        filter
            .matches_record(
                &Record {
                    analysed_video: ctx.get::<Option<i64>>(5)?.map(|v| match v {
                        0 => Some(false),
                        1 => Some(true),
                        _ => None,
                    }),
                    name: &name,
                    folded_name: &name.to_lowercase(),
                    parent: &parent,
                    folded_parent: &folded_parent,
                    kind: &kind,
                    size: ctx.get::<Option<i64>>(2)?.map(|size| size as u64),
                    created: decode_time_value(ctx.get::<Option<Vec<u8>>>(3)?.as_deref())
                        .map_err(sql_error)?,
                    modified: decode_time_value(ctx.get::<Option<Vec<u8>>>(4)?.as_deref())
                        .map_err(sql_error)?,
                },
                &[],
            )
            .map_err(sql_error)
    })?;
    Ok(if use_video {
        " AND sf_matches(p.name,o.kind,o.size,o.created,o.modified,(SELECT CASE WHEN o.video_current IS NULL OR video IS NULL THEN -1 ELSE video END FROM video_analysis WHERE generation=p.generation AND object=p.object))"
    } else {
        " AND sf_matches(p.name,o.kind,o.size,o.created,o.modified,NULL)"
    })
}

/// Read only the local catalog. One SQLite snapshot covers the version, ancestors and children.
pub fn read(path: &Path, request: &DirectoryRequest) -> Result<DirectoryPage> {
    read_with_sync(path, request, None)
}

pub fn read_with_sync(
    path: &Path,
    request: &DirectoryRequest,
    syncing_generation: Option<i64>,
) -> Result<DirectoryPage> {
    ensure!(
        request.generation.is_some() == request.revision.is_some(),
        "目录分页版本不完整"
    );
    ensure!(
        request.offset == 0 || request.revision.is_some(),
        "目录分页缺少版本"
    );
    let mut db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let flags = FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC;
    db.create_scalar_function("sf_name", 1, flags, |ctx| {
        let name: Vec<u8> = ctx.get(0)?;
        decode_name(&name)
            .map(|s| s.to_lowercase())
            .map_err(|e| rusqlite::Error::UserFunctionError(e.into_boxed_dyn_error()))
    })?;
    db.create_scalar_function("sf_extension", 1, flags, |ctx| {
        let name: Vec<u8> = ctx.get(0)?;
        decode_name(&name)
            .map(|s| extension(&s).to_lowercase())
            .map_err(|e| rusqlite::Error::UserFunctionError(e.into_boxed_dyn_error()))
    })?;
    db.create_scalar_function("sf_time_key", 1, flags, |ctx| {
        let time: Option<Vec<u8>> = ctx.get(0)?;
        Ok(time.map(|mut bytes| {
            bytes.reverse();
            bytes
        }))
    })?;
    let tx = db.transaction()?;
    let schema: i64 = tx.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(matches!(schema, 3..=7), "目录库需要升级，请等待服务初始化");
    let manifest: String =
        tx.query_row("SELECT value FROM manifest WHERE id=1", [], |r| r.get(0))?;
    let manifest: serde_json::Value = serde_json::from_str(&manifest)?;
    ensure!(
        manifest["filesystem_id"].as_str() == Some(&request.filesystem_id)
            && manifest["partition_id"].as_str() == Some(&request.partition_id),
        "目录库归属不一致"
    );
    let active: Option<i64> = tx.query_row(
        "SELECT active_generation FROM index_state WHERE id=1",
        [],
        |r| r.get(0),
    )?;
    let latest: Option<i64> = tx.query_row("SELECT max(id) FROM generations", [], |r| r.get(0))?;
    let generation = active.or(latest).context("尚无目录索引")?;
    let (revision, phase, completed): (i64, String, Option<i64>) = tx.query_row(
        "SELECT revision,phase,completed FROM generations WHERE id=?1",
        [generation],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )?;
    ensure!(active.is_some() || phase == "failed", "目录索引尚未完成");
    ensure!(
        request
            .generation
            .as_ref()
            .is_none_or(|g| g == &generation.to_string())
            && request
                .revision
                .as_ref()
                .is_none_or(|r| r == &revision.to_string()),
        "目录索引已更新，请刷新"
    );
    let location = match &request.parent {
        Some(id) => id.clone(),
        None => tx
            .query_row(
                "SELECT id FROM paths WHERE generation=?1 AND parent IS NULL",
                [generation],
                |r| r.get(0),
            )
            .optional()?
            .with_context(|| {
                if active.is_none() {
                    "尚无目录索引"
                } else {
                    "目录根节点缺失"
                }
            })?,
    };
    let mut ancestors = Vec::new();
    let mut next = Some(location.clone());
    let mut seen = HashSet::new();
    while let Some(id) = next {
        ensure!(seen.insert(id.clone()), "目录父链存在循环");
        let (name, parent, kind): (Vec<u8>,Option<Vec<u8>>,String) = tx.query_row("SELECT p.name,p.parent,o.kind FROM paths p JOIN objects o ON o.generation=p.generation AND o.id=p.object WHERE p.generation=?1 AND p.id=?2", params![generation,id],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?.context("目录已不存在，请返回上级目录")?;
        ensure!(kind == "folder", "所选条目不是目录");
        ancestors.push(Ancestor {
            entry: id,
            location_prefix: None,
            name: decode_name(&name)?,
        });
        next = parent;
    }
    ancestors.reverse();
    let prefix = ancestors
        .iter()
        .skip(1)
        .map(|a| a.name.as_str())
        .collect::<Vec<_>>()
        .join("\\");
    let filter_clause = filter_clause(&tx, request.filter.as_deref(), &prefix)?;
    let children = format!(
        "FROM paths p JOIN objects o ON o.generation=p.generation AND o.id=p.object WHERE p.generation=?1 AND p.parent=?2 AND (?3=0 OR o.kind='folder'){filter_clause}"
    );
    let mut page = DirectoryPage {
        total: usize::try_from(tx.query_row(
            &format!("SELECT count(*) {children}"),
            params![generation, location, request.folders_only],
            |r| r.get::<_, i64>(0),
        )?)?,
        filesystem_id: request.filesystem_id.clone(),
        generation: generation.to_string(),
        revision: revision.to_string(),
        location: location.clone(),
        ancestors,
        entries: Vec::new(),
        next: None,
        partial: active.is_none(),
        indexed_at: completed.map(u64::try_from).transpose()?,
        needs_validation: latest != Some(generation)
            || !(phase == "ready" || phase == "syncing" && syncing_generation == Some(generation)),
    };
    let mut bytes = if page.ancestors.iter().map(|a| a.entry.len()).sum::<usize>() >= PAGE_BUDGET {
        PAGE_BUDGET
    } else {
        serde_json::to_vec(&page)?.len()
    };
    let field = match request.sort.field {
        DirectorySortField::Name | DirectorySortField::Path => "sf_name(p.name)",
        DirectorySortField::Size => "o.size IS NULL, o.size",
        DirectorySortField::Extension | DirectorySortField::Type => {
            "CASE WHEN o.kind = 'file' THEN sf_extension(p.name) ELSE '' END"
        }
        DirectorySortField::Created => "o.created IS NULL, sf_time_key(o.created)",
        DirectorySortField::Modified => "o.modified IS NULL, sf_time_key(o.modified)",
        DirectorySortField::Attributes => "o.attributes",
    };
    let direction = if request.sort.descending {
        "DESC"
    } else {
        "ASC"
    };
    let version = if schema >= 7 {
        "o.content_version"
    } else {
        "NULL"
    };
    let mut statement=tx.prepare(&format!("SELECT p.id,p.object,p.name,o.kind,o.size,o.created,o.modified,o.attributes,{version} {children} ORDER BY o.kind DESC,{field} {direction},p.id LIMIT 101 OFFSET ?4"))?;
    let mut rows = statement.query(params![
        generation,
        location,
        request.folders_only,
        request.offset
    ])?;
    while let Some(row) = rows.next()? {
        let name = decode_name(&row.get::<_, Vec<u8>>(2)?)?;
        let entry = SearchRow {
            entry: row.get(0)?,
            parent: location.clone(),
            object: row.get(1)?,
            path: if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}\\{name}")
            },
            name,
            kind: row.get(3)?,
            size: row.get::<_, Option<i64>>(4)?.map(|s| s.to_string()),
            created: decode_time(row.get(5)?)?,
            modified: decode_time(row.get(6)?)?,
            attributes: row.get(7)?,
            content_version: row.get::<_, Option<i64>>(8)?.map(|v| v.to_string()),
        };
        let size = serde_json::to_vec(&entry)?.len() + 1;
        if page.entries.len() == 100
            || (!page.entries.is_empty() && bytes + size >= PAGE_BUDGET - 256)
        {
            page.next = Some(request.offset + page.entries.len() as u32);
            break;
        }
        bytes += size;
        page.entries.push(entry);
    }
    Ok(page)
}
