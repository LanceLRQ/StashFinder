use super::{
    CachedEntry, CachedKind, CachedRow, SearchIndex, Volume, decode_name, decode_time_value,
    folded_name,
};
use crate::volume::{Entry, Object};
use anyhow::Result;
use rusqlite::{Connection, params};
use std::{
    collections::{BTreeMap, HashSet},
    ops::Index,
    sync::Arc,
};

// A result position encodes the page and slot within its immutable snapshot.
const PAGE: usize = 256;
pub(super) struct EntryPages(Vec<Arc<Vec<CachedEntry>>>);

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

    pub(super) fn scan(
        &self,
        worker: usize,
        workers: usize,
    ) -> impl Iterator<Item = (usize, &CachedEntry)> {
        let chunk = self.0.len().div_ceil(workers);
        self.0
            .iter()
            .enumerate()
            .skip(worker * chunk)
            .take(chunk)
            .flat_map(|(page, rows)| {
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

#[derive(Default)]
pub(crate) struct FileChanges {
    generation: i64,
    batches: i64,
    objects: HashSet<Vec<u8>>,
    previous: Vec<Vec<u8>>,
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
    ) -> Result<bool> {
        if self.batches > 0 && self.generation != generation
            || objects.iter().any(|object| object.kind != "file")
        {
            return Ok(false);
        }
        self.generation = generation;
        self.batches += 1;
        let mut paths =
            db.prepare_cached("SELECT id FROM paths WHERE generation=?1 AND object=?2")?;
        for id in objects.iter().map(|o| &o.id).chain(removed) {
            if !self.objects.insert(id.clone()) {
                continue;
            }
            if self.objects.len() > 4096 {
                return Ok(false);
            }
            let mut rows = paths.query(params![generation, id])?;
            while let Some(row) = rows.next()? {
                self.previous.push(row.get(0)?);
            }
        }
        Ok(entries
            .iter()
            .all(|entry| self.objects.contains(&entry.object)))
    }
}

impl SearchIndex {
    /// Return None when the update cannot account for the entire published revision.
    pub fn refresh_files(&self, db: &Volume) -> Result<Option<Self>> {
        let Some(changes) = &db.file_changes else {
            return Ok(None);
        };
        if self.partial
            || self.needs_validation
            || changes.generation != self.generation
            || changes
                .previous
                .iter()
                .any(|key| self.directory_ids.contains_key(key))
        {
            return Ok(None);
        }
        let tx = db.db.unchecked_transaction()?;
        let (revision, completed, phase): (i64, Option<i64>, String) = tx.query_row(
            "SELECT revision,completed,phase FROM generations WHERE id=?1",
            [self.generation],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        // Each committed batch and the final publication advance the revision once.
        if phase != "ready"
            || db.active_generation()? != Some(self.generation)
            || revision != self.revision + changes.batches + 1
        {
            return Ok(None);
        }
        let mut edits: BTreeMap<_, _> = changes
            .previous
            .iter()
            .cloned()
            .map(|key| (key, None))
            .collect();
        let mut links = self.links.clone();
        let mut paths = tx.prepare(
            "SELECT p.id,p.parent,p.name,o.size,o.created,o.modified,o.attributes
             FROM paths p JOIN objects o ON o.generation=p.generation AND o.id=p.object
             WHERE p.generation=?1 AND p.object=?2",
        )?;
        for id in &changes.objects {
            links.remove(id);
            let mut rows = paths.query(params![self.generation, id])?;
            let mut seen = false;
            while let Some(row) = rows.next()? {
                let Some(parent) = row
                    .get_ref(1)?
                    .as_blob_or_null()?
                    .and_then(|key| self.directory_ids.get(key))
                else {
                    return Ok(None);
                };
                if seen {
                    links.insert(id.clone());
                }
                seen = true;
                let key: Vec<u8> = row.get(0)?;
                let name = decode_name(row.get_ref(2)?.as_blob()?)?;
                let entry = CachedEntry {
                    parent: *parent,
                    row: CachedRow {
                        entry: key.as_slice().into(),
                        object: id.as_slice().into(),
                        folded: folded_name(&name),
                        name: name.into_boxed_str(),
                        kind: CachedKind::File,
                        size: row.get::<_, Option<i64>>(3)?.map(|n| n as u64),
                        created: decode_time_value(row.get_ref(4)?.as_blob_or_null()?)?,
                        modified: decode_time_value(row.get_ref(5)?.as_blob_or_null()?)?,
                        attributes: row.get(6)?,
                    },
                };
                edits.insert(key, Some(entry));
            }
        }
        Ok(Some(Self {
            generation: self.generation,
            revision,
            indexed_at: completed.map(u64::try_from).transpose()?,
            partial: false,
            needs_validation: false,
            startup_cache_loaded: false,
            directories: self.directories.clone(),
            folded_directories: self.folded_directories.clone(),
            directory_entries: self.directory_entries.clone(),
            directory_ids: self.directory_ids.clone(),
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
    let actual = (0..3)
        .flat_map(|worker| updated.scan(worker, 3))
        .map(|(i, row)| {
            assert!(std::ptr::eq(&updated[i], row));
            u16::from_be_bytes(row.row.entry.as_ref().try_into().unwrap())
        })
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
}
