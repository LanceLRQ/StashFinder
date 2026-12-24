use super::{
    CachedEntry, CachedKind, CachedRow, SearchIndex, Volume, decode_name, decode_time_value,
    folded_name,
};
use crate::volume::{Cursor, Entry, Object};
use anyhow::Result;
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    ops::Index,
    sync::Arc,
};

// A result position encodes the page and slot within its immutable snapshot.
const PAGE: usize = 256;
pub(super) const MAX_CHANGES: usize = 4096;
#[derive(Clone)]
pub(super) struct EntryPages(Vec<Arc<Vec<CachedEntry>>>);

#[derive(Default)]
pub(super) struct PageReuse {
    skip: Vec<bool>,
    new_positions: Vec<Option<usize>>,
    pub(super) reused: usize,
}

impl PageReuse {
    pub(super) fn position(&self, old: usize) -> Option<usize> {
        self.new_positions
            .get(old / PAGE)?
            .map(|page| page * PAGE + old % PAGE)
    }
}

#[cfg(test)]
thread_local! {
    static SCANNED_PAGES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

impl Index<usize> for EntryPages {
    type Output = CachedEntry;
    fn index(&self, position: usize) -> &CachedEntry {
        &self.0[position / PAGE][position % PAGE]
    }
}

impl EntryPages {
    pub(super) fn new(entries: Vec<CachedEntry>) -> Self {
        let mut pages = Self(Vec::new());
        pages.append(entries);
        pages
    }

    fn append(&mut self, entries: Vec<CachedEntry>) {
        let mut rows = entries.into_iter();
        // Split overflowing pages evenly to leave room for nearby insertions.
        let page_count = rows.len().div_ceil(PAGE).max(1);
        let size = rows.len().div_ceil(page_count);
        while rows.len() > 0 {
            self.0.push(Arc::new(rows.by_ref().take(size).collect()));
        }
    }

    pub(super) fn len(&self) -> usize {
        self.0.iter().map(|page| page.len()).sum()
    }

    pub(super) fn iter(&self) -> impl Iterator<Item = &CachedEntry> {
        self.0.iter().flat_map(|page| page.iter())
    }

    pub(super) fn shared_pages(&self, previous: &Self) -> PageReuse {
        // A split or deletion shifts later pages without changing their contents.
        // Both snapshots own their pages throughout this comparison.
        let positions = previous
            .0
            .iter()
            .enumerate()
            .map(|(i, page)| (Arc::as_ptr(page), i))
            .collect::<HashMap<_, _>>();
        let mut reuse = PageReuse {
            skip: vec![false; self.0.len()],
            new_positions: vec![None; previous.0.len()],
            reused: 0,
        };
        for (i, page) in self.0.iter().enumerate() {
            if let Some(&old) = positions.get(&Arc::as_ptr(page)) {
                reuse.new_positions[old] = Some(i);
                reuse.skip[i] = true;
                reuse.reused += page.len();
            }
        }
        reuse
    }

    pub(super) fn scan<'a>(
        &'a self,
        worker: usize,
        workers: usize,
        reuse: &'a PageReuse,
    ) -> impl Iterator<Item = (usize, &'a CachedEntry)> {
        let chunk = self.0.len().div_ceil(workers);
        self.0
            .iter()
            .enumerate()
            .skip(worker * chunk)
            .take(chunk)
            .filter(move |(page, _)| !reuse.skip.get(*page).copied().unwrap_or(false))
            .flat_map(|(page, rows)| {
                #[cfg(test)]
                SCANNED_PAGES.set(SCANNED_PAGES.get() + 1);
                rows.iter()
                    .enumerate()
                    .map(move |(slot, entry)| (page * PAGE + slot, entry))
            })
    }

    fn replace(&self, edits: BTreeMap<Vec<u8>, Option<CachedEntry>>) -> Self {
        let mut result = Self(Vec::with_capacity(self.0.len()));
        let mut changes = edits.into_iter().peekable();
        for (i, page) in self.0.iter().enumerate() {
            let last = &page.last().unwrap().row.entry;
            let in_page = |key: &[u8]| i + 1 == self.0.len() || key <= last.as_ref();
            if !changes.peek().is_some_and(|(key, _)| in_page(key)) {
                result.0.push(page.clone());
                continue;
            }
            let mut rows = page.iter().peekable();
            let mut next = Vec::with_capacity(page.len());
            while let Some((key, value)) = changes.next_if(|(key, _)| in_page(key)) {
                while let Some(row) = rows.next_if(|r| r.row.entry.as_ref() < key.as_slice()) {
                    next.push(row.clone());
                }
                rows.next_if(|r| r.row.entry.as_ref() == key.as_slice());
                next.extend(value);
            }
            next.extend(rows.cloned());
            result.append(next);
        }
        if self.0.is_empty() {
            result.append(changes.filter_map(|(_, value)| value).collect());
        }
        result
    }
}

struct DirectoryLink {
    object: Vec<u8>,
    parent: Option<Vec<u8>>,
    name: Vec<u8>,
}

#[derive(Default)]
pub(crate) struct FileChanges {
    generation: i64,
    batches: i64,
    pub(crate) start_cursor: Option<Cursor>,
    objects: HashSet<Vec<u8>>,
    previous: Vec<Vec<u8>>,
    directories: HashMap<Vec<u8>, DirectoryLink>,
}

impl Volume {
    pub fn track_file_changes(&mut self) {
        self.file_changes = Some(FileChanges::default());
    }
}

impl FileChanges {
    // Capture old links before DELETE. Only committed batches are kept by Volume.
    pub(crate) fn record(
        &mut self,
        db: &Connection,
        generation: i64,
        objects: &[Object],
        entries: &[Entry],
        removed: &[Vec<u8>],
        writes: &HashSet<[u8; 8]>,
    ) -> Result<bool> {
        if self.batches > 0 && self.generation != generation {
            return Ok(false);
        }
        self.generation = generation;
        self.batches += 1;
        // Volume deletes a whole subtree for a removed directory. Track the
        // objects under it too, including files with links outside the subtree.
        let mut descendants = HashSet::new();
        if !removed.is_empty() {
            let mut subtree = db.prepare_cached(
                "WITH RECURSIVE tree(id,object) AS (
                     SELECT id,object FROM paths WHERE generation=?1 AND object=?2
                     UNION SELECT p.id,p.object FROM tree t CROSS JOIN paths p
                     WHERE p.generation=?1 AND p.parent=t.id
                 ) SELECT object FROM tree WHERE object<>?2",
            )?;
            for id in removed {
                let mut rows = subtree.query(params![generation, id])?;
                while let Some(row) = rows.next()? {
                    descendants.insert(row.get::<_, Vec<u8>>(0)?);
                    if descendants.len() > MAX_CHANGES {
                        return Ok(false);
                    }
                }
            }
        }
        let mut paths = db.prepare_cached(
            "SELECT p.id,p.parent,p.name,o.kind FROM paths p
             JOIN objects o ON o.generation=p.generation AND o.id=p.object
             WHERE p.generation=?1 AND p.object=?2",
        )?;
        // An object may be invalidated before new metadata is available.
        for id in objects
            .iter()
            .map(|o| &o.id)
            .chain(removed)
            .chain(&descendants)
            .map(Vec::as_slice)
            .chain(writes.iter().map(|id| id.as_slice()))
        {
            if !self.objects.insert(id.to_vec()) {
                continue;
            }
            if self.objects.len() > MAX_CHANGES {
                return Ok(false);
            }
            let mut rows = paths.query(params![generation, id])?;
            while let Some(row) = rows.next()? {
                if row.get_ref(3)?.as_str()? == "folder" {
                    self.directories.insert(
                        row.get(0)?,
                        DirectoryLink {
                            object: id.to_vec(),
                            parent: row.get(1)?,
                            name: row.get(2)?,
                        },
                    );
                } else {
                    self.previous.push(row.get(0)?);
                }
            }
        }
        Ok(entries
            .iter()
            .all(|entry| self.objects.contains(&entry.object)))
    }
}

impl SearchIndex {
    /// Keep the published pages only if the failed turn committed no changes.
    pub fn after_sync_failure(&self, db: &Volume) -> Result<Option<Self>> {
        if self.partial || (self.needs_validation && self.retry_cursor.is_none()) {
            return Ok(None);
        }
        // Every batch, including a cursor-only update, increments the revision.
        let cursor = db
            .db
            .query_row(
                "SELECT journal,next_usn FROM generations
             WHERE id=(SELECT active_generation FROM index_state WHERE id=1)
               AND id=?1 AND revision=?2 AND phase='needs_validation' AND journal IS NOT NULL",
                params![self.generation, self.revision],
                |row| {
                    Ok(Cursor {
                        journal: row.get(0)?,
                        next: row.get(1)?,
                    })
                },
            )
            .optional()?;
        let Some(cursor) = cursor else {
            return Ok(None);
        };
        if self
            .retry_cursor
            .as_ref()
            .is_some_and(|saved| saved != &cursor)
        {
            return Ok(None);
        }
        Ok(Some(Self {
            generation: self.generation,
            revision: self.revision,
            indexed_at: self.indexed_at,
            partial: false,
            needs_validation: true,
            retry_cursor: Some(cursor),
            startup_cache_loaded: false,
            directories: self.directories.clone(),
            entries: self.entries.clone(),
            links: self.links.clone(),
        }))
    }

    /// Return None when the update cannot account for the entire published revision.
    pub fn refresh_files(&self, db: &Volume) -> Result<Option<Self>> {
        let Some(changes) = &db.file_changes else {
            return Ok(None);
        };
        if self.partial
            || (self.needs_validation && self.retry_cursor.is_none())
            || (changes.batches > 0 && changes.generation != self.generation)
            || changes
                .previous
                .iter()
                .any(|key| self.directories.ids.contains_key(key))
        {
            return Ok(None);
        }
        let tx = db.db.unchecked_transaction()?;
        if db.active_generation()? != Some(self.generation) {
            return Ok(None);
        }
        let (revision, completed, phase): (i64, Option<i64>, String) = tx.query_row(
            "SELECT revision,completed,phase FROM generations WHERE id=?1",
            [self.generation],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        // Each committed batch and the final publication advance the revision once.
        if phase != "ready" || revision != self.revision + changes.batches + 1 {
            return Ok(None);
        }
        if let Some(saved) = &self.retry_cursor {
            // With no batches, only the ready publication may have changed.
            let same_cursor = if changes.batches == 0 {
                db.cursor(self.generation)?.as_ref() == Some(saved)
            } else {
                changes.start_cursor.as_ref() == Some(saved)
            };
            if !same_cursor {
                return Ok(None);
            }
        } else if changes.batches == 0 {
            return Ok(None);
        }
        let mut edits: BTreeMap<_, _> = changes
            .previous
            .iter()
            .cloned()
            .map(|key| (key, None))
            .collect();
        let mut links = self.links.clone();
        let mut directories = self.directories.clone();
        let mut deleted = changes.directories.keys().collect::<HashSet<_>>();
        let mut changed = HashMap::new();
        let mut updated = Vec::new();
        let mut paths = tx.prepare(
            "SELECT p.id,p.parent,p.name,o.size,o.created,o.modified,o.attributes,o.kind,o.content_version
             FROM paths p JOIN objects o ON o.generation=p.generation AND o.id=p.object
             WHERE p.generation=?1 AND p.object=?2",
        )?;
        for id in &changes.objects {
            let mut rows = paths.query(params![self.generation, id])?;
            let mut link_count = 0;
            while let Some(row) = rows.next()? {
                let key: Vec<u8> = row.get(0)?;
                let parent = row.get_ref(1)?.as_blob_or_null()?;
                let name = row.get_ref(2)?.as_blob()?;
                let kind = match row.get_ref(7)?.as_str()? {
                    "folder" => {
                        let old = changes.directories.get(&key);
                        if old.is_some() != directories.ids.contains_key(&key)
                            || old.is_some_and(|link| link.object != *id)
                        {
                            return Ok(None);
                        }
                        deleted.remove(&key);
                        if old.is_none_or(|link| {
                            link.parent.as_deref() != parent || link.name != name
                        }) {
                            let Some(parent) = parent else {
                                return Ok(None);
                            };
                            if old.is_some_and(|link| link.parent.is_none()) {
                                return Ok(None);
                            }
                            changed.insert(key.clone(), (parent.to_vec(), decode_name(name)?));
                        }
                        if parent.is_none() {
                            continue;
                        }
                        CachedKind::Folder
                    }
                    "file" if !directories.ids.contains_key(&key) => CachedKind::File,
                    _ => return Ok(None),
                };
                let Some(parent) = parent else {
                    return Ok(None);
                };
                link_count += 1;
                let name = decode_name(name)?;
                let row = CachedRow {
                    entry: key.as_slice().into(),
                    object: id.as_slice().into(),
                    folded: folded_name(&name),
                    name: name.into_boxed_str(),
                    kind,
                    size: row.get::<_, Option<i64>>(3)?.map(|n| n as u64),
                    created: decode_time_value(row.get_ref(4)?.as_blob_or_null()?)?,
                    modified: decode_time_value(row.get_ref(5)?.as_blob_or_null()?)?,
                    attributes: row.get(6)?,
                    content_version: row.get(8)?,
                };
                updated.push((parent.to_vec(), row));
            }
            // Metadata changes alone leave the shared hard-link set intact.
            let multiple = link_count > 1;
            if multiple != links.contains(id) {
                if multiple {
                    Arc::make_mut(&mut links).insert(id.clone());
                } else {
                    Arc::make_mut(&mut links).remove(id);
                }
            }
        }
        for key in deleted {
            if changes.directories[key].parent.is_none()
                || Arc::make_mut(&mut directories).remove(key).is_none()
            {
                return Ok(None);
            }
            edits.insert(key.clone(), None);
        }
        if !changed.is_empty()
            && !Arc::make_mut(&mut directories).refresh(&tx, self.generation, changed)?
        {
            return Ok(None);
        }
        for (parent, row) in updated {
            let Some(&parent) = directories.ids.get(&parent) else {
                return Ok(None);
            };
            edits.insert(row.entry.to_vec(), Some(CachedEntry { parent, row }));
        }
        Ok(Some(Self {
            generation: self.generation,
            revision,
            indexed_at: completed.map(u64::try_from).transpose()?,
            partial: false,
            needs_validation: false,
            retry_cursor: None,
            startup_cache_loaded: false,
            directories,
            entries: self.entries.replace(edits),
            links,
        }))
    }
}

#[test]
fn a_split_page_keeps_order_positions_and_untouched_pages() {
    let entry = |id: u16| CachedEntry {
        parent: 0,
        row: CachedRow {
            entry: id.to_be_bytes().to_vec().into(),
            object: id.to_be_bytes().to_vec().into(),
            name: "file".into(),
            folded: None,
            kind: CachedKind::File,
            size: None,
            created: None,
            modified: None,
            content_version: None,
            attributes: 0,
        },
    };
    let ids = (0..(PAGE * 6) as u16).step_by(2);
    let old = EntryPages::new(ids.clone().map(entry).collect());
    let updated = old.replace(BTreeMap::from([
        (1u16.to_be_bytes().to_vec(), Some(entry(1))),
        (1024u16.to_be_bytes().to_vec(), None),
    ]));
    assert_eq!(old.len(), updated.len());
    assert!(Arc::ptr_eq(&old.0[1], &updated.0[2]));
    let mut expected = ids.filter(|&id| id != 1024).collect::<Vec<_>>();
    expected.insert(1, 1);
    let reuse = PageReuse::default();
    let actual = (0..3)
        .flat_map(|worker| updated.scan(worker, 3, &reuse))
        .map(|(i, row)| {
            assert!(std::ptr::eq(&updated[i], row));
            u16::from_be_bytes(row.row.entry.as_ref().try_into().unwrap())
        })
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
}

#[cfg(test)]
fn failed_sync_fixture() -> Result<(tempfile::TempDir, Volume, SearchIndex)> {
    let dir = tempfile::tempdir()?;
    let mut db = Volume::create(&dir.path().join("volume.sqlite"), "{}")?;
    let g = db.begin_generation()?;
    db.db.execute_batch(
        "UPDATE generations SET journal=x'01', next_usn=10;
         INSERT INTO objects(generation,id,source,kind) VALUES
            (1,x'01','ntfs','folder'),(1,x'02','ntfs','file');
         INSERT INTO paths VALUES (1,x'01',x'01',NULL,x'5c00'),
            (1,x'02',x'02',x'01',x'4100');",
    )?;
    db.complete(g)?;
    db.publish(g)?;
    let old = SearchIndex::load(&db)?.unwrap();
    db.track_file_changes();
    db.mark_stale(g, "read failed", false)?;
    Ok((dir, db, old))
}

#[cfg(test)]
fn remove_file(db: &mut Volume, generation: i64) -> Result<()> {
    db.apply_incremental(
        generation,
        crate::volume::Changes {
            objects: &[],
            entries: &[],
            removed: &[vec![2]],
            pending: &[],
            replace_links: false,
            cursor: Some(&Cursor {
                journal: vec![1],
                next: 12,
            }),
        },
    )
}

#[test]
fn failed_sync_shares_pages_until_a_verified_retry() -> Result<()> {
    let (_dir, mut db, old) = failed_sync_fixture()?;
    let stale = old.after_sync_failure(&db)?.expect("no batch committed");
    assert!(!old.needs_validation && stale.needs_validation);
    assert_eq!(old.revision, stale.revision);
    assert!(Arc::ptr_eq(&old.entries.0[0], &stale.entries.0[0]));
    assert!(Arc::ptr_eq(&old.directories, &stale.directories));
    assert!(Arc::ptr_eq(&old.links, &stale.links));

    db.track_file_changes();
    remove_file(&mut db, old.generation)?;
    db.finish_incremental(old.generation)?;
    let recovered = stale.refresh_files(&db)?.expect("complete delta");
    assert!(!recovered.needs_validation);
    assert_eq!(recovered.record_count(), 0);
    assert_eq!(stale.record_count(), 1);
    assert!(Arc::ptr_eq(&old.directories, &recovered.directories));
    Ok(())
}

#[test]
fn failed_sync_rejects_a_partial_commit_and_a_different_start_cursor() -> Result<()> {
    let (_dir, mut db, old) = failed_sync_fixture()?;
    let stale = old.after_sync_failure(&db)?.unwrap();
    db.db.execute_batch("UPDATE generations SET next_usn=11")?;
    assert!(stale.after_sync_failure(&db)?.is_none());
    db.track_file_changes();
    remove_file(&mut db, old.generation)?;
    db.mark_stale(old.generation, "second page failed", false)?;
    assert!(old.after_sync_failure(&db)?.is_none());
    assert_eq!(SearchIndex::load(&db)?.unwrap().record_count(), 0);
    db.finish_incremental(old.generation)?;
    assert!(stale.refresh_files(&db)?.is_none());
    Ok(())
}

#[test]
fn failed_sync_requires_the_saved_cursor_even_if_no_files_changed() -> Result<()> {
    let (_dir, mut db, old) = failed_sync_fixture()?;
    let stale = old.after_sync_failure(&db)?.unwrap();
    let loaded = SearchIndex::load(&db)?.unwrap();
    db.track_file_changes();
    db.finish_incremental(old.generation)?;
    let recovered = stale.refresh_files(&db)?.expect("validated with no events");
    assert!(!recovered.needs_validation);
    assert_eq!(recovered.revision, old.revision + 1);
    assert!(loaded.refresh_files(&db)?.is_none());
    db.db.execute_batch("UPDATE generations SET next_usn=11")?;
    assert!(stale.refresh_files(&db)?.is_none());
    db.db
        .execute_batch("UPDATE generations SET journal=x'02', next_usn=10")?;
    assert!(stale.refresh_files(&db)?.is_none());
    Ok(())
}

#[test]
fn unchanged_hard_links_share_storage_across_metadata_updates() -> Result<()> {
    use crate::volume::{Changes, Cursor};
    let dir = tempfile::tempdir()?;
    let mut db = Volume::create(&dir.path().join("volume.sqlite"), "{}")?;
    let generation = db.begin_generation()?;
    db.db.execute_batch(
        "UPDATE generations SET journal=x'01', next_usn=0;
         INSERT INTO objects(generation,id,source,kind) VALUES
            (1,x'01','ntfs','folder'),(1,x'02','ntfs','file');
         INSERT INTO paths VALUES (1,x'01',x'01',NULL,x'5c00'),
            (1,x'02',x'02',x'01',x'4100'),(1,x'03',x'02',x'01',x'4200');",
    )?;
    db.complete(generation)?;
    db.publish(generation)?;
    let old = SearchIndex::load(&db)?.unwrap();
    db.track_file_changes();
    db.apply_incremental(
        generation,
        Changes {
            objects: &[Object {
                identity: None,
                id: vec![2],
                source: "ntfs".into(),
                kind: "file".into(),
                size: Some(3),
                created: None,
                modified: None,
                attributes: 0,
            }],
            entries: &[],
            removed: &[],
            pending: &[],
            replace_links: false,
            cursor: Some(&Cursor {
                journal: vec![1],
                next: 1,
            }),
        },
    )?;
    db.finish_incremental(generation)?;
    let new = old.refresh_files(&db)?.unwrap();
    assert!(new.links.contains([2].as_slice()));
    assert!(Arc::ptr_eq(&old.links, &new.links));
    Ok(())
}

#[test]
fn live_search_scans_only_changed_pages_and_remaps_shifted_hits() -> Result<()> {
    use super::query::{LiveSearch, ResultSet, Source, synthetic_range};
    use stashfinder_core::search::Query;
    use std::sync::atomic::AtomicBool;
    let cancel = AtomicBool::new(false);
    let mut first = synthetic_range(0, 3 * PAGE);
    let index = Arc::get_mut(&mut first.index).unwrap();
    for (i, row) in index
        .entries
        .0
        .iter_mut()
        .flat_map(Arc::make_mut)
        .enumerate()
    {
        row.row.entry = (2 * i).to_be_bytes().into();
    }
    let mut next = synthetic_range(0, 0);
    let updated = Arc::get_mut(&mut next.index).unwrap();
    updated.directories = index.directories.clone();
    updated.revision = 1;
    let mut added = index.entries[2].clone();
    added.row.entry = 1usize.to_be_bytes().into();
    added.row.name = "new.jpg".into();
    updated.entries = index.entries.replace(BTreeMap::from([
        (added.row.entry.to_vec(), Some(added)),
        (index.entries[2 * PAGE].row.entry.to_vec(), None),
    ]));
    let mut live = LiveSearch::default();
    let mut run = |source: Source, text: &str| -> Result<Arc<ResultSet>> {
        let query = Query::parse(text, false)?;
        live.run(vec![source], query, Default::default(), &cancel)
    };
    let old = run(first, "ext:mkv")?;
    SCANNED_PAGES.set(0);
    let fresh = run(next.clone(), "ext:mkv")?;
    assert_eq!(fresh.len(), old.len() - 1);
    assert_eq!(
        SCANNED_PAGES.get(),
        3,
        "the middle page moved but did not change"
    );
    let expected = ResultSet::run(
        vec![next.clone()],
        &Query::parse("ext:mkv", false)?,
        &Default::default(),
        &cancel,
    )?;
    for i in 0..expected.len() {
        assert_eq!(fresh.reference(i)?, expected.reference(i)?);
    }
    SCANNED_PAGES.set(0);
    let repeated = run(next.clone(), "ext:mkv")?;
    assert_eq!(repeated.len(), fresh.len());
    assert_eq!(SCANNED_PAGES.get(), 0);
    assert_eq!(run(next, "ext:jpg")?.len(), 1);
    Ok(())
}

#[test]
fn live_search_rechecks_paths_and_media_when_only_their_context_changed() -> Result<()> {
    use super::query::{LiveSearch, Source, synthetic_range};
    use stashfinder_core::search::{Query, QueryOptions};
    let mut live = LiveSearch::default();
    let mut run = |source: &Source, text: &str, options: QueryOptions| {
        let query = Query::compile(text, false, &options)?;
        live.run(vec![source.clone()], query, options, &false.into())
    };
    let mut disk = synthetic_range(0, 1);
    disk.mounts.push("C:\\".into());
    let before = run(&disk, r"path:C:\项目", QueryOptions::default())?;
    disk.mounts = vec!["D:\\".into()];
    let after = run(&disk, r"path:C:\项目", QueryOptions::default())?;
    assert_eq!((before.len(), after.len()), (1, 0));

    let before = run(&disk, "path:项目", QueryOptions::default())?;
    let mut renamed = synthetic_range(0, 0);
    let index = Arc::get_mut(&mut renamed.index).unwrap();
    index.entries = disk.index.entries.replace(BTreeMap::new());
    index.directories = Arc::new(super::Directories::from_slots(vec![Some(
        super::Directory::new(vec![0], "移动后".into()),
    )]));
    renamed.mounts.clone_from(&disk.mounts);
    let after = run(&renamed, "path:项目", QueryOptions::default())?;
    assert_eq!((before.len(), after.len()), (1, 0));

    let video = QueryOptions {
        video_extensions: vec!["mkv".into()],
        ..Default::default()
    };
    let before = run(&disk, "", video.clone())?;
    disk.video_results
        .insert(0u64.to_le_bytes().to_vec(), Some(false));
    let after = run(&disk, "", video)?;
    assert_eq!((before.len(), after.len()), (1, 0));
    Ok(())
}
