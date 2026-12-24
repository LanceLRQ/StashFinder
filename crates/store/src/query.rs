use super::{CachedKind, SearchIndex, extension};
#[cfg(feature = "query-bench")]
pub fn synthetic_sources(count: usize) -> Vec<Source> {
    (0..12)
        .map(|part| {
            let start = count * part / 12;
            synthetic_range(start, count * (part + 1) / 12 - start)
        })
        .collect()
}
#[cfg(any(test, feature = "query-bench"))]
pub(super) fn synthetic_range(start: usize, count: usize) -> Source {
    use super::{CachedEntry, CachedRow};
    let entries = (start..start + count)
        .map(|i| {
            let name = if i == 1 {
                "rare-00000001.mkv".into()
            } else {
                format!(
                    "file-{}{:06}.mkv",
                    if i % 2 == 0 { "" } else { "照片-" },
                    i % 100000
                )
            };
            CachedEntry {
                parent: 0,
                row: CachedRow {
                    entry: (i as u64).to_le_bytes().to_vec().into_boxed_slice(),
                    object: (i as u64).to_le_bytes().to_vec().into_boxed_slice(),
                    folded: super::folded_name(&name),
                    name: name.into_boxed_str(),
                    kind: CachedKind::File,
                    attributes: 0,
                    size: Some((i % 10000) as u64 * 1048576),
                    created: Some(133000000000000000),
                    modified: Some(133000000000000000),
                    content_version: None,
                },
            }
        })
        .collect();
    Source {
        video_results: Default::default(),
        id: format!("synthetic-{start}"),
        name: "Synthetic".into(),
        filesystem: format!("synthetic-{start}"),
        connection: "offline".into(),
        mounts: vec![],
        needs_validation: false,
        index: Arc::new(SearchIndex {
            generation: 1,
            revision: 0,
            partial: false,
            indexed_at: Some(1),
            needs_validation: false,
            retry_cursor: None,
            startup_cache_loaded: false,
            directories: Arc::new(super::Directories::from_slots(vec![Some(
                super::Directory::new(vec![0], "项目\\aaa\\level-1\\level-2\\深目录".into()),
            )])),
            entries: super::EntryPages::new(entries),
            links: Default::default(),
        }),
    }
}
use anyhow::{Context, Result, ensure};
use stashfinder_core::{index::SearchHit, search::*};
use std::{
    cmp::Ordering as Cmp,
    sync::{
        Arc, Weak,
        atomic::{AtomicBool, Ordering},
    },
    thread,
};

#[derive(Clone)]
pub struct Source {
    pub video_results: std::collections::HashMap<Vec<u8>, Option<bool>>,
    pub id: String,
    pub name: String,
    pub filesystem: String,
    pub connection: String,
    pub mounts: Vec<String>,
    pub index: Arc<SearchIndex>,
    pub needs_validation: bool,
}
#[derive(Clone, Copy, Default)]
struct Row {
    source: u32,
    entry: u32,
    group: u32,
}
pub struct ResultSet {
    pub sources: Vec<Source>,
    rows: Vec<Row>,
    pub groups: usize,
    pub missing: usize,
}

// The active tab already owns the previous snapshot. Never keep it alive after
// cancellation, or retain a chain of older results during continuous updates.
#[derive(Default)]
pub struct LiveSearch {
    previous: Option<(Query, QueryOptions, Weak<ResultSet>)>,
}

impl LiveSearch {
    pub fn run(
        &mut self,
        sources: Vec<Source>,
        query: Query,
        options: QueryOptions,
        cancel: &AtomicBool,
    ) -> Result<Arc<ResultSet>> {
        // Duplicate grouping drops singleton matches. A new file can bring them back.
        // Compare compiled predicates too, since relative date bounds can change.
        if !query.duplicate().is_empty() {
            return ResultSet::run(sources, &query, &options, cancel).map(Arc::new);
        }
        let previous = self
            .previous
            .as_ref()
            .filter(|(q, o, _)| *q == query && *o == options)
            .and_then(|(_, _, result)| result.upgrade());
        let result = Arc::new(ResultSet::scan(
            sources,
            &query,
            &options,
            cancel,
            previous.as_deref(),
        )?);
        self.previous = Some((query, options, Arc::downgrade(&result)));
        Ok(result)
    }
}

impl ResultSet {
    pub fn len(&self) -> usize {
        self.rows.len()
    }
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
    pub fn run(
        sources: Vec<Source>,
        query: &Query,
        options: &QueryOptions,
        cancel: &AtomicBool,
    ) -> Result<Self> {
        Self::scan(sources, query, options, cancel, None)
    }
    fn scan(
        sources: Vec<Source>,
        query: &Query,
        options: &QueryOptions,
        cancel: &AtomicBool,
        previous: Option<&Self>,
    ) -> Result<Self> {
        ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
        let mut count = 0;
        let mut reuse = Vec::with_capacity(sources.len());
        for (s, source) in sources.iter().enumerate() {
            // An unchanged entry can still match differently after an ancestor
            // rename, a mount change or a new media analysis.
            let pages = previous
                .and_then(|old| old.sources.get(s))
                .filter(|old| {
                    old.id == source.id
                        && old.filesystem == source.filesystem
                        && (options.sort != SortField::Partition || old.name == source.name)
                        && old.index.generation == source.index.generation
                        && old.mounts == source.mounts
                        && Arc::ptr_eq(&old.index.directories, &source.index.directories)
                        && old.video_results == source.video_results
                })
                .map(|old| source.index.entries.shared_pages(&old.index.entries))
                .unwrap_or_default();
            count += source.index.entries.len() - pages.reused;
            reuse.push(pages);
        }
        let workers = thread::available_parallelism()
            .map_or(1, |n| n.get().min(4))
            .min(count.div_ceil(65_536).max(1));
        // Split each partition across the same workers, even when one disk holds most records.
        let scan = |worker: usize| -> Result<_> {
            let mut rows = Vec::new();
            let mut missing = 0;
            for (s, source) in sources.iter().enumerate() {
                let scope = options
                    .scope
                    .as_ref()
                    .filter(|scope| scope.partition_id == source.id);
                if options.scope.is_some() && scope.is_none() {
                    continue;
                }
                let prefix = scope
                    .map(|scope| {
                        source
                            .index
                            .directories
                            .ids
                            .get(&scope.entry)
                            .map(|i| source.index.directories[*i].path.as_str())
                            .context("搜索目录已不存在")
                    })
                    .transpose()?;
                let entries = &source.index.entries;
                for (i, entry) in entries.scan(worker, workers, &reuse[s]) {
                    ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
                    let directory = &source.index.directories[entry.parent];
                    if let Some(scope) = scope {
                        if !scope.recursive && directory.id != scope.entry {
                            continue;
                        }
                        let parent = &directory.path;
                        let prefix = prefix.unwrap();
                        if scope.recursive
                            && !prefix.is_empty()
                            && parent != prefix
                            && !parent
                                .strip_prefix(prefix)
                                .is_some_and(|p| p.starts_with('\\'))
                        {
                            continue;
                        }
                    }
                    let row = &entry.row;
                    let mut record = row.record(&directory.path, &directory.folded);
                    if query.uses_video() {
                        record.analysed_video =
                            source.video_results.get(row.object.as_ref()).copied();
                    }
                    if query.matches_record(&record, &source.mounts)? {
                        let unknown = query.duplicate().iter().any(|f| match f {
                            DuplicateField::Name => false,
                            DuplicateField::Size => {
                                row.kind == CachedKind::Folder || row.size.is_none()
                            }
                            DuplicateField::Modified => row.modified.is_none(),
                        });
                        if unknown {
                            missing += 1;
                            continue;
                        }
                        rows.push(Row {
                            source: s.try_into()?,
                            entry: i.try_into()?,
                            group: 0,
                        });
                    }
                }
            }
            Ok((rows, missing))
        };
        let (mut rows, missing) = thread::scope(|scope| -> Result<_> {
            let handles = (1..workers)
                .map(|worker| scope.spawn(move || scan(worker)))
                .collect::<Vec<_>>();
            let (mut rows, mut missing) = scan(0)?;
            for handle in handles {
                let (more, skipped) = handle.join().expect("search worker panicked")?;
                rows.extend(more);
                missing += skipped;
            }
            Ok((rows, missing))
        })?;
        let fresh = rows.len();
        if let Some(previous) = previous {
            let shared = reuse.iter().map(|pages| pages.reused).sum();
            rows.reserve(previous.rows.len().min(shared));
            for row in &previous.rows {
                ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
                if let Some(position) = reuse
                    .get(row.source as usize)
                    .and_then(|pages| pages.position(row.entry as usize))
                {
                    rows.push(Row {
                        entry: position.try_into()?,
                        ..*row
                    });
                }
            }
        }
        let retained = rows.len() - fresh;
        let mut result = Self {
            sources,
            rows,
            groups: 0,
            missing,
        };
        if !query.duplicate().is_empty() {
            let sources = &result.sources;
            let compare = |a: Row, b: Row| {
                compare_dupe(sources, a, b, query.duplicate(), options.case_sensitive)
            };
            sort(&mut result.rows, compare, cancel, workers)?;
            let mut start = 0;
            let mut kept = 0;
            while start < result.rows.len() {
                ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
                let first = result.rows[start];
                let mut end = start + 1;
                while end < result.rows.len() && compare(first, result.rows[end]) == Cmp::Equal {
                    ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
                    end += 1;
                }
                let first_source = &sources[first.source as usize];
                let first_object = &first_source.index.entries[first.entry as usize].row.object;
                let distinct = result.rows[start + 1..end].iter().any(|r| {
                    sources[r.source as usize].filesystem != first_source.filesystem
                        || &sources[r.source as usize].index.entries[r.entry as usize]
                            .row
                            .object
                            != first_object
                });
                if distinct {
                    result.groups += 1;
                    for i in start..end {
                        ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
                        let mut r = result.rows[i];
                        r.group = result.groups.try_into()?;
                        result.rows[kept] = r;
                        kept += 1;
                    }
                }
                start = end;
            }
            result.rows.truncate(kept);
            result.rows.shrink_to_fit();
        }
        let sources = &result.sources;
        let folded_partitions = (options.sort == SortField::Partition && !options.case_sensitive)
            .then(|| {
                sources
                    .iter()
                    .map(|source| source.name.to_lowercase())
                    .collect::<Vec<_>>()
            });
        sort_updates(
            &mut result.rows,
            retained,
            |a, b| {
                let sa = &sources[a.source as usize];
                let sb = &sources[b.source as usize];
                let ra = &sa.index.entries[a.entry as usize].row;
                let rb = &sb.index.entries[b.entry as usize].row;
                let cmp = match options.sort {
                    SortField::Name => ra
                        .name_key(options.case_sensitive)
                        .cmp(rb.name_key(options.case_sensitive)),
                    SortField::Path => {
                        let ap = sa.index.entries[a.entry as usize].parent;
                        let bp = sb.index.entries[b.entry as usize].parent;
                        if options.case_sensitive {
                            sa.index.directories[ap]
                                .path
                                .cmp(&sb.index.directories[bp].path)
                        } else {
                            sa.index.directories[ap]
                                .folded
                                .cmp(&sb.index.directories[bp].folded)
                        }
                    }
                    .then_with(|| {
                        ra.name_key(options.case_sensitive)
                            .cmp(rb.name_key(options.case_sensitive))
                    }),
                    SortField::Partition => folded_partitions.as_ref().map_or_else(
                        || sa.name.cmp(&sb.name),
                        |names| names[a.source as usize].cmp(&names[b.source as usize]),
                    ),
                    SortField::Group => a.group.cmp(&b.group),
                    SortField::Extension => extension(if ra.kind == CachedKind::File {
                        ra.name_key(false)
                    } else {
                        ""
                    })
                    .cmp(extension(if rb.kind == CachedKind::File {
                        rb.name_key(false)
                    } else {
                        ""
                    })),
                    SortField::Type => ra.kind.cmp(&rb.kind).reverse().then_with(|| {
                        if ra.kind == CachedKind::File {
                            extension(ra.name_key(false)).cmp(extension(rb.name_key(false)))
                        } else {
                            Cmp::Equal
                        }
                    }),
                    SortField::Attributes => ra.attributes.cmp(&rb.attributes),
                    SortField::Size => number_cmp(&ra.size, &rb.size, options.descending),
                    SortField::Created => number_cmp(&ra.created, &rb.created, options.descending),
                    SortField::Modified => {
                        number_cmp(&ra.modified, &rb.modified, options.descending)
                    }
                };
                let cmp = if options.descending
                    && !matches!(
                        options.sort,
                        SortField::Size | SortField::Created | SortField::Modified
                    ) {
                    cmp.reverse()
                } else {
                    cmp
                };
                cmp.then_with(|| sa.id.cmp(&sb.id))
                    .then_with(|| ra.entry.cmp(&rb.entry))
            },
            cancel,
            workers,
        )?;
        Ok(result)
    }
    pub fn page(&self, offset: usize, limit: usize) -> Result<Vec<SearchHit>> {
        ensure!(
            offset <= self.rows.len() && limit > 0 && limit <= 100,
            "搜索分页位置或数量无效"
        );
        Ok(self
            .rows
            .iter()
            .skip(offset)
            .take(limit)
            .map(|r| {
                let s = &self.sources[r.source as usize];
                let entry = &s.index.entries[r.entry as usize];
                let directory = &s.index.directories[entry.parent];
                let file = entry.row.materialize(&directory.id, &directory.path);
                SearchHit {
                    duplicate_group: (r.group > 0).then_some(r.group),
                    hard_link: s.index.links.contains(&file.object),
                    filesystem_id: s.filesystem.clone(),
                    partition_id: s.id.clone(),
                    partition_name: s.name.clone(),
                    connection: s.connection.clone(),
                    mounts: s.mounts.clone(),
                    generation: s.index.generation,
                    revision: s.index.revision,
                    partial: s.index.partial,
                    indexed_at: s.index.indexed_at,
                    needs_validation: s.index.needs_validation || s.needs_validation,
                    file,
                }
            })
            .collect())
    }
    pub fn reselect(&self, previous: &Self, offset: usize) -> Result<Option<usize>> {
        let row = previous.rows.get(offset).context("所选搜索位置无效")?;
        let source = &previous.sources[row.source as usize];
        let entry = &source.index.entries[row.entry as usize].row;
        let Some(source_index) = self.sources.iter().position(|candidate| {
            candidate.id == source.id && candidate.filesystem == source.filesystem
        }) else {
            return Ok(None);
        };
        let index = &self.sources[source_index].index;
        let matches = |row: &Row| {
            if row.source as usize != source_index {
                return false;
            }
            let other = &index.entries[row.entry as usize].row;
            other.entry == entry.entry
                && other.object == entry.object
                && other.kind == entry.kind
                && (index.generation == source.index.generation
                    || entry.entry != entry.object
                    || entry.created.is_some() && other.created == entry.created)
        };
        if self.rows.get(offset).is_some_and(matches) {
            return Ok(Some(offset));
        }
        // Insertions or removals before the selection leave its distance from
        // the end unchanged. Verify identity before falling back to a scan.
        let from_end = previous.len() - offset;
        if let Some(shifted) = self.len().checked_sub(from_end)
            && matches(&self.rows[shifted])
        {
            return Ok(Some(shifted));
        }
        Ok(self.rows.iter().position(matches))
    }
    pub fn reference(&self, offset: usize) -> Result<stashfinder_core::file_operations::EntryRef> {
        let row = self.rows.get(offset).context("所选搜索位置无效")?;
        let source = &self.sources[row.source as usize];
        Ok(stashfinder_core::file_operations::EntryRef {
            partition_id: source.id.clone(),
            filesystem_id: source.filesystem.clone(),
            generation: source.index.generation.to_string(),
            revision: source.index.revision.to_string(),
            entry: source.index.entries[row.entry as usize].row.entry.to_vec(),
        })
    }
}
fn number_cmp(a: &Option<u64>, b: &Option<u64>, descending: bool) -> Cmp {
    match (a, b) {
        (None, None) => Cmp::Equal,
        (None, _) => Cmp::Greater,
        (_, None) => Cmp::Less,
        (Some(a), Some(b)) => {
            let c = a.cmp(b);
            if descending { c.reverse() } else { c }
        }
    }
}
fn compare_dupe(s: &[Source], a: Row, b: Row, fields: &[DuplicateField], case: bool) -> Cmp {
    let a = &s[a.source as usize].index.entries[a.entry as usize].row;
    let b = &s[b.source as usize].index.entries[b.entry as usize].row;
    let mut cmp = a.kind.cmp(&b.kind);
    for field in fields {
        if cmp != Cmp::Equal {
            break;
        }
        cmp = match field {
            DuplicateField::Name => a.name_key(case).cmp(b.name_key(case)),
            DuplicateField::Size => number_cmp(&a.size, &b.size, false),
            DuplicateField::Modified => number_cmp(&a.modified, &b.modified, false),
        };
    }
    cmp
}
fn sort_updates(
    rows: &mut [Row],
    retained: usize,
    compare: impl Fn(Row, Row) -> Cmp + Sync,
    cancel: &AtomicBool,
    workers: usize,
) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
    let fresh = rows.len() - retained;
    if fresh == 0 {
        return Ok(());
    }
    // For dense updates the existing parallel sort is cheaper than probing
    // the retained run once per new row.
    if fresh.saturating_mul(rows.len().ilog2() as usize + 1) >= retained {
        return sort(rows, compare, cancel, workers);
    }
    // The retained suffix is still sorted. Copy only the new prefix aside,
    // then move each retained span left into the space before its insertion.
    let mut updates = rows[..fresh].to_vec();
    sort(&mut updates, &compare, cancel, workers)?;
    let mut source = fresh;
    let mut dest = 0;
    for row in updates {
        ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
        let span = rows[source..].partition_point(|old| compare(*old, row) == Cmp::Less);
        rows.copy_within(source..source + span, dest);
        source += span;
        dest += span;
        rows[dest] = row;
        dest += 1;
    }
    Ok(())
}

#[test]
fn sparse_refresh_keeps_the_sorted_run_without_comparing_every_hit() -> Result<()> {
    use std::sync::atomic::AtomicUsize;
    let calls = AtomicUsize::new(0);
    let compare = |a: Row, b: Row| {
        calls.fetch_add(1, Ordering::Relaxed);
        a.entry.cmp(&b.entry)
    };
    let mut rows = [65536, 0, 32768]
        .into_iter()
        .chain((1..65536).filter(|&i| i != 32768))
        .map(|entry| Row {
            entry,
            ..Default::default()
        })
        .collect::<Vec<_>>();
    let total = rows.len();
    let cancel = AtomicBool::new(false);
    sort_updates(&mut rows, total - 3, compare, &cancel, 1)?;
    assert!(
        rows.iter()
            .enumerate()
            .all(|(i, row)| i == row.entry as usize)
    );
    let changes = calls.swap(0, Ordering::Relaxed);
    assert!(changes < 100, "three inserts took {changes} comparisons");
    sort_updates(&mut rows, total, compare, &cancel, 1)?;
    assert_eq!(calls.load(Ordering::Relaxed), 0);
    Ok(())
}

#[test]
fn partition_rename_reorders_shared_pages() -> Result<()> {
    let options = QueryOptions {
        sort: SortField::Partition,
        ..Default::default()
    };
    let mut a = synthetic_range(0, 1);
    let mut b = synthetic_range(1, 128);
    a.name = "a".into();
    b.name = "b".into();
    let mut live = LiveSearch::default();
    let mut run = |a: Source| {
        live.run(
            vec![a, b.clone()],
            Query::parse("", false)?,
            options.clone(),
            &false.into(),
        )
    };
    let first = run(a.clone())?;
    a.name = "c".into();
    let second = run(a)?;
    assert_eq!(first.page(0, 1)?[0].partition_name, "a");
    assert_eq!(second.page(0, 1)?[0].partition_name, "b");
    assert_eq!(second.page(128, 1)?[0].partition_name, "c");
    Ok(())
}

// Small sorted runs and interruptible merges bound cancellation latency during sorting.
fn sort(
    rows: &mut [Row],
    compare: impl Fn(Row, Row) -> Cmp + Sync,
    cancel: &AtomicBool,
    workers: usize,
) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
    if rows.len() <= 2048 {
        rows.sort_unstable_by(|a, b| compare(*a, *b));
        return Ok(());
    }
    let mut buffer = rows.to_vec();
    sort_into(&mut buffer, rows, &compare, cancel, workers)
}

// Both slices start with the same rows. Each level merges into its caller's input.
fn sort_into(
    input: &mut [Row],
    output: &mut [Row],
    compare: &(impl Fn(Row, Row) -> Cmp + Sync),
    cancel: &AtomicBool,
    workers: usize,
) -> Result<()> {
    ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
    if output.len() <= 2048 {
        output.sort_unstable_by(|a, b| compare(*a, *b));
        return Ok(());
    }
    let middle = input.len() / 2;
    let (a, b) = input.split_at_mut(middle);
    let (left, right) = output.split_at_mut(middle);
    if workers > 1 && middle >= 65_536 {
        thread::scope(|scope| -> Result<()> {
            let other = scope.spawn(|| sort_into(left, a, compare, cancel, workers / 2));
            sort_into(right, b, compare, cancel, workers - workers / 2)?;
            other.join().expect("sort worker panicked")
        })?;
    } else {
        sort_into(left, a, compare, cancel, 1)?;
        sort_into(right, b, compare, cancel, 1)?;
    }
    if compare(a[a.len() - 1], b[0]) != Cmp::Greater {
        left.copy_from_slice(a);
        right.copy_from_slice(b);
        return Ok(());
    }
    let (mut i, mut j) = (0, 0);
    for row in output {
        ensure!(!cancel.load(Ordering::Relaxed), "搜索已取消");
        if j == b.len() || (i < a.len() && compare(a[i], b[j]) != Cmp::Greater) {
            *row = a[i];
            i += 1;
        } else {
            *row = b[j];
            j += 1;
        }
    }
    Ok(())
}
