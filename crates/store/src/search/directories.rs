use super::{decode_name, incremental::MAX_CHANGES};
use anyhow::Result;
use rusqlite::{Connection, params};
use std::{collections::HashMap, ops::Index, sync::Arc};

#[derive(serde::Serialize, serde::Deserialize)]
pub(super) struct Directory {
    #[serde(with = "serde_bytes")]
    pub id: Vec<u8>,
    pub path: String,
    pub folded: String,
}

impl Directory {
    pub fn child_path(parent: &str, name: String) -> String {
        if parent.is_empty() {
            name
        } else {
            format!("{parent}\\{name}")
        }
    }

    pub fn new(id: Vec<u8>, path: String) -> Self {
        Self {
            id,
            folded: path.to_lowercase(),
            path,
        }
    }
}

// Entry pages hold slot numbers. A snapshot may reuse a removed slot only after
// all paths that referenced it have been accounted for.
#[derive(Clone)]
pub(super) struct Directories {
    pub slots: Vec<Option<Arc<Directory>>>,
    pub ids: Arc<HashMap<Vec<u8>, usize>>,
    pub free: Vec<usize>,
}

impl Index<usize> for Directories {
    type Output = Directory;

    fn index(&self, slot: usize) -> &Directory {
        self.slots[slot]
            .as_deref()
            .expect("entry references a live directory")
    }
}

impl Directories {
    pub fn from_slots(slots: Vec<Option<Directory>>) -> Self {
        let mut ids = HashMap::with_capacity(slots.len());
        let mut free = Vec::new();
        for (slot, dir) in slots.iter().enumerate() {
            if let Some(dir) = dir {
                ids.insert(dir.id.clone(), slot);
            } else {
                free.push(slot);
            }
        }
        Self {
            slots: slots.into_iter().map(|d| d.map(Arc::new)).collect(),
            ids: Arc::new(ids),
            free,
        }
    }

    pub fn remove(&mut self, key: &[u8]) -> Option<()> {
        let slot = Arc::make_mut(&mut self.ids).remove(key)?;
        self.slots[slot] = None;
        self.free.push(slot);
        Some(())
    }

    pub fn refresh(
        &mut self,
        db: &Connection,
        generation: i64,
        mut changed: HashMap<Vec<u8>, (Vec<u8>, String)>,
    ) -> Result<bool> {
        // Read the final tree, since both an ancestor and its child can move in one batch.
        let mut pending = changed
            .keys()
            .filter(|key| self.ids.contains_key(*key))
            .cloned()
            .collect::<Vec<_>>();
        let mut children = db.prepare(
            "SELECT p.id,p.name FROM paths p CROSS JOIN objects o
             WHERE p.generation=?1 AND p.parent=?2 AND o.generation=p.generation
             AND o.id=p.object AND o.kind='folder'",
        )?;
        while let Some(key) = pending.pop() {
            let mut rows = children.query(params![generation, key])?;
            while let Some(row) = rows.next()? {
                let child: Vec<u8> = row.get(0)?;
                if changed.contains_key(&child) {
                    continue;
                }
                if changed.len() >= MAX_CHANGES || !self.ids.contains_key(&child) {
                    return Ok(false);
                }
                pending.push(child.clone());
                changed.insert(
                    child,
                    (key.clone(), decode_name(row.get_ref(1)?.as_blob()?)?),
                );
            }
        }

        // Follow parent links until reaching an unchanged or already resolved path.
        let mut chain = Vec::new();
        for start in changed.keys().cloned().collect::<Vec<_>>() {
            let mut key = start;
            while let Some((parent, name)) = changed.remove(&key) {
                chain.push((key, name));
                key = parent;
            }
            if chain.iter().any(|(id, _)| *id == key) {
                return Ok(false);
            }
            let Some(mut parent) = self.ids.get(&key).copied() else {
                return Ok(false);
            };
            while let Some((id, name)) = chain.pop() {
                let path = Directory::child_path(&self[parent].path, name);
                let slot = if let Some(&slot) = self.ids.get(&id) {
                    slot
                } else {
                    let slot = self.free.pop().unwrap_or_else(|| {
                        self.slots.push(None);
                        self.slots.len() - 1
                    });
                    Arc::make_mut(&mut self.ids).insert(id.clone(), slot);
                    slot
                };
                self.slots[slot] = Some(Arc::new(Directory::new(id, path)));
                parent = slot;
            }
        }
        Ok(true)
    }
}
