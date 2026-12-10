use std::time::Duration;

use autharie_core::{
    ArchiveConfig, AutharieService, DataPlaneConfig, MemoryBackupStore,
    archive_retention::{PurgeReport, RetentionReport, empty_prefix, sweep_prefix},
    backups::{
        ArchivePrefix, BucketName, ObjectLocation, StoreEncryption,
        archive_sweep::RetentionVerdict,
        ports::{BackupStore, BackupStoreAdmin},
    },
    deployments::DeploymentId,
    organisation::OrganisationId,
};
use autharie_s3::{ObjectStoreConfig, S3ObjectStore};
use chrono::{DateTime, TimeZone, Utc};
use sqlx::{PgPool, Postgres, pool::PoolConnection, postgres::PgPoolOptions};
use uuid::Uuid;

const LOCK: i64 = 360_036;
const SERVER: &str = "deployment-retention-db";
const OBJECTS_PER_ARCHIVE: usize = 3 * 2 + 11 + 3;
const BUCKET: &str = "archive-retention-test";

fn taken(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, day, 1, 30, 0).unwrap()
}

fn finished(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, day, 1, 34, 10).unwrap()
}

fn on(day: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 9, day, 12, 0, 0).unwrap()
}

fn segment(number: u32) -> String {
    format!("0000000100000000{number:08X}")
}

fn manifest_key(day: u32) -> String {
    format!("autharie/nightly-{day}.json")
}

fn base_backup_directory(day: u32) -> String {
    format!("{SERVER}/base/202609{day:02}T013000")
}

fn base_backup(prefix: &ArchivePrefix, day: u32, begin: u32) -> Vec<(ObjectLocation, Vec<u8>)> {
    let directory = base_backup_directory(day);
    let info = format!(
        "begin_wal={}\nend_time=2026-09-{day:02} 01:34:10.000000+00:00\nstatus=DONE\n",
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

fn manifest(prefix: &ArchivePrefix, day: u32) -> (ObjectLocation, Vec<u8>) {
    (prefix.object(manifest_key(day)).unwrap(), b"{}".to_vec())
}

fn three_archives(prefix: &ArchivePrefix) -> Vec<(ObjectLocation, Vec<u8>)> {
    [
        base_backup(prefix, 1, 3),
        base_backup(prefix, 2, 6),
        base_backup(prefix, 3, 9),
        segments(prefix, 1..12),
        vec![
            manifest(prefix, 1),
            manifest(prefix, 2),
            manifest(prefix, 3),
        ],
    ]
    .concat()
}

fn paths_under(store: &MemoryBackupStore, prefix: &ArchivePrefix) -> Vec<String> {
    store
        .paths()
        .into_iter()
        .filter(|path| path.starts_with(&prefix.as_path()))
        .collect()
}

fn has(paths: &[String], tail: &str) -> bool {
    paths.iter().any(|path| path.ends_with(tail))
}

fn is_the_newest_archive_intact(paths: &[String]) -> bool {
    has(paths, &manifest_key(3))
        && has(paths, "20260903T013000/data.tar.gz")
        && has(paths, "20260903T013000/backup.info")
        && (9..12).all(|number| has(paths, &format!("{}.gz", segment(number))))
}

fn nothing_of_the_old_archives_is_left(paths: &[String]) -> bool {
    !has(paths, &manifest_key(1))
        && !has(paths, &manifest_key(2))
        && !paths.iter().any(|path| path.contains("20260901T013000"))
        && !paths.iter().any(|path| path.contains("20260902T013000"))
        && (1..9).all(|number| !has(paths, &format!("{}.gz", segment(number))))
}

struct Estate {
    pool: PgPool,
    lock: PoolConnection<Postgres>,
    owner: Uuid,
    organisation: Uuid,
    data_plane: Uuid,
}

impl Estate {
    async fn seed(pool: PgPool) -> Self {
        let mut lock = pool.acquire().await.expect("a connection");
        sqlx::query("SELECT pg_advisory_lock($1)")
            .bind(LOCK)
            .execute(&mut *lock)
            .await
            .expect("the retention lock");

        let estate = Self {
            pool,
            lock,
            owner: Uuid::new_v4(),
            organisation: Uuid::new_v4(),
            data_plane: Uuid::new_v4(),
        };

        sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'retention', $3)")
            .bind(estate.owner)
            .bind(format!("{}@retention.test", estate.owner))
            .bind(estate.owner.to_string())
            .execute(&estate.pool)
            .await
            .expect("a user");
        sqlx::query(
            "INSERT INTO organisations \
             (id, name, slug, owner_id, status, plan, max_instances, max_users, \
              max_storage_gb, created_at, updated_at) \
             VALUES ($1, 'retention', $2, $3, 'active', 'free', 5, 5, 5, now(), now())",
        )
        .bind(estate.organisation)
        .bind(estate.organisation.to_string())
        .bind(estate.owner)
        .execute(&estate.pool)
        .await
        .expect("an organisation");
        sqlx::query(
            "INSERT INTO data_planes \
             (id, mode, region, status, capacity_cpu_millis, capacity_memory_mib, \
              capacity_storage_gib, created_at, updated_at) \
             VALUES ($1, 'shared', $2, 'active', 8000, 16384, 200, now(), now())",
        )
        .bind(estate.data_plane)
        .bind(format!("retention-{}", estate.data_plane))
        .execute(&estate.pool)
        .await
        .expect("a data plane");

        estate
    }

    fn service(&self) -> AutharieService {
        AutharieService::with_config(
            self.pool.clone(),
            DataPlaneConfig {
                heartbeat_window: chrono::Duration::seconds(60),
                provisioning_timeout: chrono::Duration::minutes(10),
                deleted_retention: chrono::Duration::days(30),
            },
            ArchiveConfig {
                bucket: Some(BucketName::new(BUCKET).expect("a bucket")),
                encryption: StoreEncryption::Managed,
            },
        )
    }

    fn prefix(&self, deployment: Uuid) -> ArchivePrefix {
        ArchivePrefix::new(OrganisationId(self.organisation), DeploymentId(deployment))
    }

    async fn deployment(&self, status: &str, updated_days_ago: i64) -> Uuid {
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO deployments \
             (id, organisation_id, dataplane_id, name, kind, status, namespace, version, \
              cpu_millis, memory_mib, storage_gib, created_by, created_at, \
              updated_at, hostname_slug) \
             VALUES ($1, $2, $3, 'auth', 'keycloak', $4, $1::text, '26.0.0', \
                     500, 1024, 1, $5, now(), now() - make_interval(days => $6), $1::text)",
        )
        .bind(id)
        .bind(self.organisation)
        .bind(self.data_plane)
        .bind(status)
        .bind(self.owner)
        .bind(updated_days_ago as i32)
        .execute(&self.pool)
        .await
        .expect("a deployment");

        id
    }

    async fn archive_row(&self, deployment: Uuid, day: u32) {
        sqlx::query(
            "INSERT INTO backups \
             (id, deployment_id, organisation_id, kind, version, postgres_major, method, \
              object_key, size_bytes, started_at, finished_at, protection, server_name) \
             VALUES ($1, $2, $3, 'keycloak', '26.0.0', 17, 'physical', $4, 4096, $5, $6, \
                     'store_managed', $7)",
        )
        .bind(Uuid::new_v4())
        .bind(deployment)
        .bind(self.organisation)
        .bind(manifest_key(day))
        .bind(taken(day))
        .bind(finished(day))
        .bind(SERVER)
        .execute(&self.pool)
        .await
        .expect("an archive row");
    }

    async fn three_archive_rows(&self, deployment: Uuid) {
        for day in 1..=3 {
            self.archive_row(deployment, day).await;
        }
    }

    async fn keep(&self, deployment: Uuid, keep_last: i32, keep_for_days: i64) {
        sqlx::query(
            "INSERT INTO backup_schedules \
             (deployment_id, organisation_id, cadence, zone, keep_last, keep_for_days, method) \
             VALUES ($1, $2, '{\"every\":\"daily\",\"at\":\"02:30:00\"}', 'UTC', $3, $4, 'physical')",
        )
        .bind(deployment)
        .bind(self.organisation)
        .bind(keep_last)
        .bind(keep_for_days)
        .execute(&self.pool)
        .await
        .expect("a schedule");
    }

    async fn manifests_left(&self, deployment: Uuid) -> Vec<String> {
        sqlx::query_scalar("SELECT object_key FROM backups WHERE deployment_id = $1 ORDER BY 1")
            .bind(deployment)
            .fetch_all(&self.pool)
            .await
            .expect("the rows")
    }

    async fn exists(&self, deployment: Uuid) -> bool {
        sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM deployments WHERE id = $1)")
            .bind(deployment)
            .fetch_one(&self.pool)
            .await
            .expect("the deployment")
    }

    async fn finish(mut self) {
        sqlx::query("DELETE FROM organisations WHERE id = $1")
            .bind(self.organisation)
            .execute(&self.pool)
            .await
            .expect("cleanup");
        sqlx::query("DELETE FROM users WHERE id = $1")
            .bind(self.owner)
            .execute(&self.pool)
            .await
            .expect("cleanup");
        sqlx::query("DELETE FROM data_planes WHERE id = $1")
            .bind(self.data_plane)
            .execute(&self.pool)
            .await
            .expect("cleanup");
        sqlx::query("SELECT pg_advisory_unlock($1)")
            .bind(LOCK)
            .execute(&mut *self.lock)
            .await
            .expect("the lock released");
    }
}

async fn estate_or_skip() -> Option<Estate> {
    let url = std::env::var("DATABASE_URL")
        .ok()
        .filter(|url| !url.is_empty());

    let Some(url) = url else {
        assert!(
            std::env::var("REQUIRE_DATABASE_URL").is_err(),
            "REQUIRE_DATABASE_URL is set but DATABASE_URL is not"
        );
        eprintln!("skipped: DATABASE_URL is not set");
        return None;
    };

    let pool = PgPoolOptions::new()
        .max_connections(4)
        .acquire_timeout(Duration::from_secs(10))
        .connect(&url)
        .await
        .expect("DATABASE_URL is set but the database is unreachable");

    Some(Estate::seed(pool).await)
}

macro_rules! estate_or_skip {
    () => {
        match estate_or_skip().await {
            Some(estate) => estate,
            None => return,
        }
    };
}

#[tokio::test]
async fn retention_removes_what_expired_and_leaves_the_newest_archive_intact() {
    let estate = estate_or_skip!();
    let deployment = estate.deployment("successful", 0).await;
    let prefix = estate.prefix(deployment);
    estate.three_archive_rows(deployment).await;
    estate.keep(deployment, 1, 0).await;
    let store = MemoryBackupStore::holding(three_archives(&prefix));

    let report = estate
        .service()
        .apply_backup_retention(&store, on(10))
        .await
        .expect("the retention applied");
    let left = paths_under(&store, &prefix);
    let rows = estate.manifests_left(deployment).await;
    estate.finish().await;

    assert_eq!(
        report,
        RetentionReport {
            deployments: 1,
            archives: 2,
            objects: 4 + 8 + 2,
            failed: 0,
        }
    );
    assert_eq!(rows, vec![manifest_key(3)]);
    assert!(nothing_of_the_old_archives_is_left(&left), "{left:?}");
    assert!(is_the_newest_archive_intact(&left), "{left:?}");
}

#[tokio::test]
async fn a_deployment_with_no_saved_schedule_is_kept_to_the_default() {
    let estate = estate_or_skip!();
    let deployment = estate.deployment("successful", 0).await;
    let prefix = estate.prefix(deployment);
    estate.three_archive_rows(deployment).await;
    let store = MemoryBackupStore::holding(
        [
            base_backup(&prefix, 1, 3),
            base_backup(&prefix, 2, 6),
            base_backup(&prefix, 3, 9),
            segments(&prefix, 3..12),
            vec![
                manifest(&prefix, 1),
                manifest(&prefix, 2),
                manifest(&prefix, 3),
            ],
        ]
        .concat(),
    );
    let before = store.paths();

    let report = estate
        .service()
        .apply_backup_retention(&store, on(10))
        .await
        .expect("the retention applied");
    let rows = estate.manifests_left(deployment).await;
    estate.finish().await;

    assert_eq!(report, RetentionReport::default());
    assert_eq!(rows.len(), 3);
    assert_eq!(store.paths(), before);
}

#[tokio::test]
async fn a_store_that_refuses_leaves_the_rows_and_does_not_stop_the_next_deployment() {
    let estate = estate_or_skip!();
    let refused = estate.deployment("successful", 0).await;
    let swept = estate.deployment("successful", 0).await;
    let (refused_prefix, swept_prefix) = (estate.prefix(refused), estate.prefix(swept));
    for deployment in [refused, swept] {
        estate.three_archive_rows(deployment).await;
        estate.keep(deployment, 1, 0).await;
    }
    let store = MemoryBackupStore::holding(
        [
            three_archives(&refused_prefix),
            three_archives(&swept_prefix),
        ]
        .concat(),
    );
    store.refuse_to_delete(&refused_prefix.as_path());
    let refused_before = paths_under(&store, &refused_prefix);

    let report = estate
        .service()
        .apply_backup_retention(&store, on(10))
        .await
        .expect("the retention applied");
    let refused_rows = estate.manifests_left(refused).await;
    let swept_rows = estate.manifests_left(swept).await;
    estate.finish().await;

    assert_eq!(report.failed, 1);
    assert_eq!(
        (report.deployments, report.archives),
        (1, 2),
        "only the other deployment was swept"
    );
    assert_eq!(refused_rows.len(), 3);
    assert_eq!(swept_rows, vec![manifest_key(3)]);
    assert_eq!(paths_under(&store, &refused_prefix), refused_before);
    assert!(nothing_of_the_old_archives_is_left(&paths_under(
        &store,
        &swept_prefix
    )));
}

struct Purged {
    report: PurgeReport,
    gone: bool,
    recent_kept: bool,
    old_left: usize,
    recent_left: usize,
    neighbour_left: usize,
    neighbour_before: usize,
}

async fn purge_with(refusing: bool, without_a_store: bool) -> Option<Purged> {
    let estate = estate_or_skip().await?;
    let old = estate.deployment("deleted", 90).await;
    let recent = estate.deployment("deleted", 5).await;
    let neighbour = estate.deployment("successful", 0).await;
    let (old_prefix, recent_prefix, neighbour_prefix) = (
        estate.prefix(old),
        estate.prefix(recent),
        estate.prefix(neighbour),
    );
    for deployment in [old, recent, neighbour] {
        estate.three_archive_rows(deployment).await;
    }
    let store = MemoryBackupStore::holding(
        [
            three_archives(&old_prefix),
            three_archives(&recent_prefix),
            three_archives(&neighbour_prefix),
        ]
        .concat(),
    );
    if refusing {
        store.refuse_to_delete(&old_prefix.as_path());
    }
    let neighbour_before = paths_under(&store, &neighbour_prefix).len();

    let retention = chrono::Duration::days(30);
    let service = estate.service();
    let report = if without_a_store {
        service
            .purge_deleted_deployments(None::<&MemoryBackupStore>, retention)
            .await
    } else {
        service
            .purge_deleted_deployments(Some(&store), retention)
            .await
    }
    .expect("the purge ran");

    let purged = Purged {
        report,
        gone: !estate.exists(old).await,
        recent_kept: estate.exists(recent).await,
        old_left: paths_under(&store, &old_prefix).len(),
        recent_left: paths_under(&store, &recent_prefix).len(),
        neighbour_left: paths_under(&store, &neighbour_prefix).len(),
        neighbour_before,
    };
    estate.finish().await;

    Some(purged)
}

#[tokio::test]
async fn a_purged_deployment_has_its_archive_prefix_emptied_before_its_row_goes() {
    let Some(purged) = purge_with(false, false).await else {
        return;
    };

    assert_eq!(
        purged.report,
        PurgeReport {
            purged: 1,
            objects: OBJECTS_PER_ARCHIVE as u64,
            failed: 0,
        }
    );
    assert!(purged.gone);
    assert_eq!(purged.old_left, 0);
    assert!(purged.recent_kept);
    assert_eq!(purged.recent_left, OBJECTS_PER_ARCHIVE);
    assert_eq!(purged.neighbour_left, purged.neighbour_before);
}

#[tokio::test]
async fn a_store_that_refuses_keeps_the_deployment_row_for_the_next_pass() {
    let Some(purged) = purge_with(true, false).await else {
        return;
    };

    assert_eq!(purged.report.failed, 1);
    assert_eq!(purged.report.purged, 0);
    assert!(!purged.gone);
    assert!(purged.old_left > 0);
    assert_eq!(purged.neighbour_left, purged.neighbour_before);
}

#[tokio::test]
async fn without_an_archive_bucket_the_rows_are_purged_as_before() {
    let Some(purged) = purge_with(false, true).await else {
        return;
    };

    assert_eq!(
        purged.report,
        PurgeReport {
            purged: 1,
            objects: 0,
            failed: 0,
        }
    );
    assert!(purged.gone);
    assert!(purged.recent_kept);
    assert!(purged.old_left > 0);
}

async fn real_store() -> Option<(S3ObjectStore, ArchivePrefix)> {
    let endpoint = match std::env::var("OBJECT_STORE_ENDPOINT")
        .ok()
        .filter(|value| !value.is_empty())
    {
        Some(endpoint) => endpoint,
        None => {
            assert!(
                std::env::var("REQUIRE_OBJECT_STORE_ENDPOINT").is_err(),
                "REQUIRE_OBJECT_STORE_ENDPOINT is set but OBJECT_STORE_ENDPOINT is not"
            );
            eprintln!("skipped: OBJECT_STORE_ENDPOINT is not set");
            return None;
        }
    };
    let bucket = BucketName::new(format!("autharie-test-{}", Uuid::new_v4().simple())).unwrap();

    let store = S3ObjectStore::new(ObjectStoreConfig {
        endpoint: Some(endpoint),
        region: "us-east-1".to_string(),
        access_key_id: std::env::var("OBJECT_STORE_ACCESS_KEY")
            .unwrap_or_else(|_| "autharie".to_string()),
        secret_access_key: std::env::var("OBJECT_STORE_SECRET_KEY")
            .unwrap_or_else(|_| "autharieautharie".to_string()),
        force_path_style: true,
        bucket: bucket.clone(),
        encryption: autharie_s3::StoreEncryption::Managed,
    });
    store.ensure_bucket(&bucket).await.expect("a bucket");

    let prefix = ArchivePrefix::new(OrganisationId(Uuid::new_v4()), DeploymentId(Uuid::new_v4()));

    Some((store, prefix))
}

async fn keys_of(store: &S3ObjectStore, prefix: &ArchivePrefix) -> Vec<String> {
    store
        .list(prefix)
        .await
        .expect("a listing")
        .iter()
        .map(|at| at.as_path())
        .collect()
}

async fn fill(store: &S3ObjectStore, objects: Vec<(ObjectLocation, Vec<u8>)>) {
    for (at, body) in objects {
        store
            .put(&at, body, "application/octet-stream")
            .await
            .expect("an object put");
    }
}

#[tokio::test]
async fn a_real_store_is_swept_and_emptied_the_way_the_memory_store_is() {
    let Some((store, prefix)) = real_store().await else {
        return;
    };
    let neighbour =
        ArchivePrefix::new(OrganisationId(Uuid::new_v4()), DeploymentId(Uuid::new_v4()));
    fill(&store, three_archives(&prefix)).await;
    fill(&store, three_archives(&neighbour)).await;
    let neighbour_before = keys_of(&store, &neighbour).await;
    let retention = RetentionVerdict {
        oldest_kept_started_at: taken(3),
        kept: 1,
        expired: Vec::new(),
    };

    let swept = sweep_prefix(&store, &prefix, &retention)
        .await
        .expect("a sweep");
    let left = keys_of(&store, &prefix).await;

    assert_eq!(swept.base_backups, 2);
    assert_eq!(swept.objects, 4 + 8);
    assert!(
        !left.iter().any(|path| path.contains("20260901T013000")),
        "{left:?}"
    );
    assert!(
        !left.iter().any(|path| path.contains("20260902T013000")),
        "{left:?}"
    );
    assert!((1..9).all(|number| !has(&left, &format!("{}.gz", segment(number)))));
    assert!(has(&left, "20260903T013000/data.tar.gz"));
    assert!(has(&left, "20260903T013000/backup.info"));
    assert!((9..12).all(|number| has(&left, &format!("{}.gz", segment(number)))));
    assert!((1..=3).all(|day| has(&left, &manifest_key(day))));

    let second = sweep_prefix(&store, &prefix, &retention)
        .await
        .expect("a second sweep");
    assert_eq!(second.objects, 0);

    let emptied = empty_prefix(&store, &prefix).await.expect("an emptying");

    assert_eq!(emptied, left.len());
    assert!(keys_of(&store, &prefix).await.is_empty());
    assert_eq!(keys_of(&store, &neighbour).await, neighbour_before);

    empty_prefix(&store, &neighbour).await.expect("a cleanup");
}
