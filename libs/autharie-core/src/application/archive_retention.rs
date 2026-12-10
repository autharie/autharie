use std::collections::HashMap;

use autharie_domain::backups::{
    ArchivePrefix, ObjectLocation, ObjectStoreError,
    archive_sweep::{ArchiveInventory, BaseBackupInfo, RetentionVerdict},
    ports::BackupStore,
};
use chrono::{DateTime, Duration, Utc};
use futures::{StreamExt, TryStreamExt, stream};
use tracing::error;

use autharie_domain::deployments::{DeploymentId, ports::DeploymentService};

use crate::{AutharieService, CoreError};

const DELETES_IN_FLIGHT: usize = 16;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PrefixSweep {
    pub base_backups: usize,
    pub objects: usize,
}

pub async fn sweep_prefix<S: BackupStore>(
    store: &S,
    prefix: &ArchivePrefix,
    retention: &RetentionVerdict,
) -> Result<PrefixSweep, ObjectStoreError> {
    let inventory = ArchiveInventory::of(store.list(prefix).await?);

    let mut infos = HashMap::new();
    for at in inventory.base_backup_infos() {
        let Some(body) = store.get(at).await? else {
            continue;
        };
        if let Some(info) = std::str::from_utf8(&body)
            .ok()
            .and_then(BaseBackupInfo::parse)
        {
            infos.insert(at.clone(), info);
        }
    }

    let plan = inventory.plan(&infos, retention);
    let mut swept = PrefixSweep::default();

    for base_backup in &plan.base_backups {
        delete_all(store, &base_backup.files).await?;
        store.delete(&base_backup.info).await?;
        swept.base_backups += 1;
        swept.objects += base_backup.files.len() + 1;
    }

    delete_all(store, &plan.wal_files).await?;
    swept.objects += plan.wal_files.len();

    Ok(swept)
}

pub async fn empty_prefix<S: BackupStore>(
    store: &S,
    prefix: &ArchivePrefix,
) -> Result<usize, ObjectStoreError> {
    let objects = store.list(prefix).await?;
    delete_all(store, &objects).await?;

    Ok(objects.len())
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RetentionReport {
    pub deployments: u32,
    pub archives: u32,
    pub objects: u64,
    pub failed: u32,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PurgeReport {
    pub purged: u64,
    pub objects: u64,
    pub failed: u32,
}

#[derive(Debug, Default)]
struct Removed {
    archives: u32,
    objects: u64,
}

impl AutharieService {
    pub async fn apply_backup_retention<S: BackupStore>(
        &self,
        store: &S,
        now: DateTime<Utc>,
    ) -> Result<RetentionReport, CoreError> {
        let mut report = RetentionReport::default();

        for deployment in self.deployments_with_archives().await? {
            let mut removed = Removed::default();
            match self
                .apply_retention_to(store, &deployment, now, &mut removed)
                .await
            {
                Ok(()) => {}
                Err(failure) => {
                    error!(deployment = %deployment.0, error = %failure, "applying the backup retention failed");
                    report.failed += 1;
                }
            }

            if removed.archives > 0 || removed.objects > 0 {
                report.deployments += 1;
            }
            report.archives += removed.archives;
            report.objects += removed.objects;
        }

        Ok(report)
    }

    async fn apply_retention_to<S: BackupStore>(
        &self,
        store: &S,
        deployment: &DeploymentId,
        now: DateTime<Utc>,
        removed: &mut Removed,
    ) -> Result<(), CoreError> {
        let Some((prefix, verdict)) = self.retention_verdict(deployment, now).await? else {
            return Ok(());
        };

        let swept = sweep_prefix(store, &prefix, &verdict).await?;
        removed.objects += swept.objects as u64;

        let mut forgotten = Vec::with_capacity(verdict.expired.len());
        for backup in &verdict.expired {
            store.delete(&backup.location).await?;
            removed.objects += 1;
            forgotten.push(backup.id);
        }

        self.forget_archives(&forgotten).await?;
        removed.archives += forgotten.len() as u32;

        Ok(())
    }

    pub async fn purge_deleted_deployments<S: BackupStore>(
        &self,
        store: Option<&S>,
        retention: Duration,
    ) -> Result<PurgeReport, CoreError> {
        let mut report = PurgeReport::default();

        for prefix in self.purgeable_deployments(retention).await? {
            if let Some(store) = store {
                match empty_prefix(store, &prefix).await {
                    Ok(emptied) => report.objects += emptied as u64,
                    Err(failure) => {
                        error!(deployment = %prefix.deployment().0, error = %failure, "emptying the archive of a deleted deployment failed");
                        report.failed += 1;
                        continue;
                    }
                }
            }

            match self.purge_deployment(prefix.deployment(), retention).await {
                Ok(true) => report.purged += 1,
                Ok(false) => {}
                Err(failure) => {
                    error!(deployment = %prefix.deployment().0, error = %failure, "purging a deleted deployment failed");
                    report.failed += 1;
                }
            }
        }

        Ok(report)
    }
}

async fn delete_all<S: BackupStore>(
    store: &S,
    objects: &[ObjectLocation],
) -> Result<(), ObjectStoreError> {
    stream::iter(objects)
        .map(Ok)
        .try_for_each_concurrent(DELETES_IN_FLIGHT, |at| store.delete(at))
        .await
}

#[cfg(test)]
mod tests {
    use autharie_domain::{deployments::DeploymentId, organisation::OrganisationId};
    use chrono::{DateTime, TimeZone, Utc};
    use uuid::Uuid;

    use super::*;
    use crate::infrastructure::backup_store::MemoryBackupStore;

    const SERVER: &str = "deployment-abc-db";

    fn prefix_of(deployment: u128) -> ArchivePrefix {
        ArchivePrefix::new(
            OrganisationId(Uuid::from_u128(1)),
            DeploymentId(Uuid::from_u128(deployment)),
        )
    }

    fn day(day: u32) -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 9, day, 1, 30, 0).unwrap()
    }

    fn segment(number: u32) -> String {
        format!("0000000100000000{number:08X}")
    }

    fn base_backup(
        prefix: &ArchivePrefix,
        day_taken: u32,
        begin: u32,
    ) -> Vec<(ObjectLocation, Vec<u8>)> {
        let directory = format!("{SERVER}/base/202609{day_taken:02}T013000");
        let info = format!(
            "begin_wal={}\nend_time=2026-09-{day_taken:02} 01:34:10.120000+00:00\nstatus=DONE\n",
            segment(begin)
        );

        vec![
            (
                prefix.object(format!("{directory}/data.tar.gz")).unwrap(),
                b"data".to_vec(),
            ),
            (
                prefix.object(format!("{directory}/backup.info")).unwrap(),
                info.into_bytes(),
            ),
        ]
    }

    fn segments(
        prefix: &ArchivePrefix,
        numbers: std::ops::Range<u32>,
    ) -> Vec<(ObjectLocation, Vec<u8>)> {
        numbers
            .map(|number| {
                (
                    prefix
                        .object(format!(
                            "{SERVER}/wals/0000000100000000/{}.gz",
                            segment(number)
                        ))
                        .unwrap(),
                    b"wal".to_vec(),
                )
            })
            .collect()
    }

    fn manifest(prefix: &ArchivePrefix) -> (ObjectLocation, Vec<u8>) {
        (
            prefix.object("autharie/nightly.json").unwrap(),
            b"{}".to_vec(),
        )
    }

    fn keeping_from(day_kept: u32, kept: usize) -> RetentionVerdict {
        RetentionVerdict {
            oldest_kept_started_at: day(day_kept),
            kept,
            expired: Vec::new(),
        }
    }

    fn archive_of(prefix: &ArchivePrefix) -> MemoryBackupStore {
        MemoryBackupStore::holding(
            [
                base_backup(prefix, 1, 3),
                base_backup(prefix, 2, 6),
                base_backup(prefix, 3, 9),
                segments(prefix, 1..12),
                vec![manifest(prefix)],
            ]
            .concat(),
        )
    }

    #[tokio::test]
    async fn a_sweep_removes_expired_base_backups_and_the_segments_only_they_needed() {
        let prefix = prefix_of(2);
        let store = archive_of(&prefix);

        let swept = sweep_prefix(&store, &prefix, &keeping_from(2, 2))
            .await
            .unwrap();

        assert_eq!(
            swept,
            PrefixSweep {
                base_backups: 1,
                objects: 2 + 5
            }
        );
        let left = store.paths();
        assert!(left.iter().all(|path| !path.contains("20260901T013000")));
        assert!(left.iter().any(|path| path.contains("20260902T013000")));
        assert!(
            left.iter()
                .any(|path| path.ends_with(&format!("{}.gz", segment(6))))
        );
        assert!(
            left.iter()
                .all(|path| !path.ends_with(&format!("{}.gz", segment(5))))
        );
        assert!(
            left.iter()
                .any(|path| path.ends_with("autharie/nightly.json"))
        );
    }

    #[tokio::test]
    async fn a_second_sweep_finds_nothing_left_to_remove() {
        let prefix = prefix_of(2);
        let store = archive_of(&prefix);
        let retention = keeping_from(2, 2);

        sweep_prefix(&store, &prefix, &retention).await.unwrap();
        let left = store.paths();

        assert_eq!(
            sweep_prefix(&store, &prefix, &retention).await.unwrap(),
            PrefixSweep::default()
        );
        assert_eq!(store.paths(), left);
    }

    #[tokio::test]
    async fn a_base_backup_keeps_its_info_until_its_files_are_gone() {
        let prefix = prefix_of(2);
        let store = archive_of(&prefix);
        store.refuse_to_delete("20260901T013000/data.tar.gz");

        let swept = sweep_prefix(&store, &prefix, &keeping_from(2, 2)).await;

        assert!(matches!(swept, Err(ObjectStoreError::Unavailable { .. })));
        assert!(
            store
                .paths()
                .iter()
                .any(|path| path.ends_with("20260901T013000/backup.info"))
        );
    }

    #[tokio::test]
    async fn a_sweep_never_reaches_another_deployment() {
        let prefix = prefix_of(2);
        let neighbour = prefix_of(3);
        let store = MemoryBackupStore::holding(
            [
                base_backup(&prefix, 1, 3),
                base_backup(&prefix, 2, 6),
                base_backup(&neighbour, 1, 3),
                segments(&neighbour, 1..4),
            ]
            .concat(),
        );
        let of_the_neighbour = |store: &MemoryBackupStore| {
            store
                .paths()
                .into_iter()
                .filter(|path| path.starts_with(&neighbour.as_path()))
                .count()
        };
        let before = of_the_neighbour(&store);

        sweep_prefix(&store, &prefix, &keeping_from(2, 1))
            .await
            .unwrap();
        empty_prefix(&store, &prefix).await.unwrap();

        assert_eq!(of_the_neighbour(&store), before);
    }

    #[tokio::test]
    async fn emptying_a_prefix_removes_everything_under_it() {
        let prefix = prefix_of(2);
        let store = archive_of(&prefix);
        let held = store.paths().len();

        assert_eq!(empty_prefix(&store, &prefix).await.unwrap(), held);
        assert!(store.paths().is_empty());
        assert_eq!(empty_prefix(&store, &prefix).await.unwrap(), 0);
    }
}
