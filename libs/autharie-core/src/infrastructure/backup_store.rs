use std::{
    collections::BTreeMap,
    sync::{Mutex, PoisonError},
};

use autharie_domain::backups::{
    ArchivePrefix, ObjectLocation, ObjectStoreError, ports::BackupStore,
};

#[derive(Debug, Default)]
pub struct MemoryBackupStore {
    objects: Mutex<BTreeMap<String, (ObjectLocation, Vec<u8>)>>,
    refused: Mutex<Option<String>>,
}

impl MemoryBackupStore {
    pub fn holding(objects: impl IntoIterator<Item = (ObjectLocation, Vec<u8>)>) -> Self {
        let store = Self::default();
        for (at, body) in objects {
            store
                .objects
                .lock()
                .unwrap()
                .insert(at.as_path(), (at, body));
        }
        store
    }

    pub fn refuse_to_delete(&self, path_fragment: &str) {
        *self.refused.lock().unwrap_or_else(PoisonError::into_inner) =
            Some(path_fragment.to_string());
    }

    pub fn paths(&self) -> Vec<String> {
        self.objects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .keys()
            .cloned()
            .collect()
    }
}

impl BackupStore for MemoryBackupStore {
    async fn put(
        &self,
        at: &ObjectLocation,
        body: Vec<u8>,
        _content_type: &str,
    ) -> Result<(), ObjectStoreError> {
        self.objects
            .lock()
            .unwrap()
            .insert(at.as_path(), (at.clone(), body));
        Ok(())
    }

    async fn get(&self, at: &ObjectLocation) -> Result<Option<Vec<u8>>, ObjectStoreError> {
        Ok(self
            .objects
            .lock()
            .unwrap()
            .get(&at.as_path())
            .map(|(_, body)| body.clone()))
    }

    async fn list(&self, prefix: &ArchivePrefix) -> Result<Vec<ObjectLocation>, ObjectStoreError> {
        Ok(self
            .objects
            .lock()
            .unwrap()
            .values()
            .filter(|(at, _)| at.prefix() == prefix)
            .map(|(at, _)| at.clone())
            .collect())
    }

    async fn delete(&self, at: &ObjectLocation) -> Result<(), ObjectStoreError> {
        let path = at.as_path();
        if let Some(fragment) = self
            .refused
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_deref()
            && path.contains(fragment)
        {
            return Err(ObjectStoreError::Unavailable {
                operation: "delete".to_string(),
                location: path,
                reason: "the store is away".to_string(),
            });
        }

        self.objects
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&path);
        Ok(())
    }
}
