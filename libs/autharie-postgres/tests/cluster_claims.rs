use std::collections::HashSet;

use autharie_domain::{
    CoreError,
    action::{
        Action, ActionConstraints, ActionId, ActionMetadata, ActionPayload, ActionSource,
        ActionStatus, ActionTarget, ActionType, ActionVersion, TargetKind, ports::ActionRepository,
    },
    backups::keys::{KeyName, KeyRef, KeyVersion, ProviderName, WrappedDek},
    dataplane::{
        blueprint::ClusterBlueprint,
        cloud_provider::{
            ControlPlaneKind, ControlPlaneOffer, ControlPlaneOfferId, Money, NodeType, Provider,
        },
        cluster_profile::{ClusterMode, ClusterProfile, Replication},
        credential::{CloudCredential, CloudCredentialId, ScopeCheck},
        credential_repository::{
            CloudCredentialRepository, SealedCredential, SealedSecret, SealedSecretRepository,
        },
        entities::DataPlane,
        herald_identity::HeraldBinding,
        inventory::{ClusterInventory, ProvisionedResource, ResourceKind},
        ports::{DataPlaneRepository, Removal},
        shape::ClusterShape,
        value_objects::{
            Capacity, ClaimRenewal, DataPlaneAllocation, DataPlaneId, DataPlaneMode,
            DataPlaneStatus, DeploymentResources, PlacementPolicy, PlacementRequest, Region,
        },
    },
    deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
        distribution::Distribution, ports::DeploymentRepository,
    },
    organisation::OrganisationId,
    user::UserId,
    version::Version,
};
use autharie_persistence::{SharedTx, with_tx};
use autharie_postgres::{
    action::PostgresActionRepository,
    credentials::{PostgresCloudCredentialRepository, PostgresSealedSecretRepository},
    dataplane::{PostgresClusterClaims, PostgresClusterInventory, PostgresDataPlaneRepository},
    deployments::PostgresDeploymentRepository,
};
use chrono::{Duration, Utc};
use sqlx::{PgPool, postgres::PgPoolOptions};
use tokio::sync::Mutex;
use uuid::Uuid;

const REGION: &str = "cluster-claims-test";

static COMMITTED: Mutex<()> = Mutex::const_new(());

fn db_error(error: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: error.to_string(),
    }
}

async fn pool() -> Option<PgPool> {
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
        .max_connections(8)
        .connect(&url)
        .await
        .expect("DATABASE_URL is set but the database is unreachable");
    wipe(&pool).await;
    Some(pool)
}

async fn wipe(pool: &PgPool) {
    for statement in [
        "DELETE FROM actions WHERE dataplane_id IN \
         (SELECT id FROM data_planes WHERE region = $1)",
        "DELETE FROM cluster_inventory WHERE data_plane_id IN \
         (SELECT id FROM data_planes WHERE region = $1)",
        "DELETE FROM deployments WHERE dataplane_id IN \
         (SELECT id FROM data_planes WHERE region = $1)",
        "DELETE FROM data_planes WHERE region = $1",
    ] {
        sqlx::query(statement)
            .bind(REGION)
            .execute(pool)
            .await
            .expect("the test data was removed");
    }
}

fn profile() -> ClusterProfile {
    ClusterProfile::restore(
        ClusterMode::Standard,
        ControlPlaneOffer {
            id: ControlPlaneOfferId::new("kapsule-dedicated-4"),
            kind: ControlPlaneKind::Dedicated,
            monthly_price: Money::new(7_000),
        },
        NodeType::new("PRO2-S"),
        2,
        6,
        Replication::new(2).expect("replicas"),
    )
    .expect("a valid profile")
}

struct Seeded {
    user: UserId,
    organisation: OrganisationId,
    credential: CloudCredentialId,
}

async fn seed_account(pool: &PgPool) -> Seeded {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        let user = UserId(Uuid::new_v4());
        let organisation = OrganisationId(Uuid::new_v4());
        let credential = CloudCredentialId(Uuid::new_v4());
        {
            let mut guard = tx.lock().await;
            sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'claims', $3)")
                .bind(user.0)
                .bind(format!("{}@cluster-claims.test", user.0))
                .bind(user.0.to_string())
                .execute(&mut ***guard)
                .await
                .map_err(db_error)?;
            sqlx::query(
                "INSERT INTO organisations \
                 (id, name, slug, owner_id, status, plan, max_instances, max_users, \
                  max_storage_gb, created_at, updated_at) \
                 VALUES ($1, 'claims', $2, $3, 'active', 'free', 100, 100, 100, now(), now())",
            )
            .bind(organisation.0)
            .bind(format!("claims-{}", organisation.0))
            .bind(user.0)
            .execute(&mut ***guard)
            .await
            .map_err(db_error)?;
        }
        PostgresSealedSecretRepository::new(&tx)
            .insert(&SealedCredential {
                id: credential,
                organisation_id: organisation,
                provider: Provider::Scaleway,
                sealed: SealedSecret {
                    ciphertext: vec![1, 2, 3, 4],
                    nonce: vec![9; 12],
                    wrapped_dek: WrappedDek::new("vault:v1:opaque"),
                    key: KeyRef::new(
                        ProviderName::platform(),
                        KeyName::new("cloud-credentials").expect("a key name"),
                        KeyVersion::new(1),
                    ),
                },
            })
            .await?;
        PostgresCloudCredentialRepository::new(&tx)
            .insert(&CloudCredential {
                id: credential,
                organisation_id: organisation,
                provider: Provider::Scaleway,
                label: "claims".to_string(),
                scope_check: ScopeCheck {
                    checked_at: Utc::now(),
                    application_name: None,
                },
                created_at: Utc::now(),
            })
            .await?;
        Ok(Seeded {
            user,
            organisation,
            credential,
        })
    })
    .await
    .expect("the account was seeded")
}

async fn seed_customer_plane(pool: &PgPool, account: &Seeded) -> (DataPlaneId, DeploymentId) {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        let deployment_id = DeploymentId(Uuid::new_v4());
        let plane = DataPlane::new(
            DataPlaneAllocation::Customer {
                organisation_id: account.organisation,
                deployment_id,
                credential_id: account.credential,
            },
            Region::new(REGION),
            Capacity::new(1, 1, 1).expect("non-zero capacity"),
        );
        PostgresDataPlaneRepository::new(&tx).save(&plane).await?;

        let at = Utc::now();
        PostgresDeploymentRepository::new(&tx)
            .insert(Deployment {
                topology: Default::default(),
                id: deployment_id,
                organisation_id: account.organisation,
                dataplane_id: plane.id,
                name: DeploymentName(format!("claims-{}", deployment_id.0)),
                kind: DeploymentKind::Ferriskey,
                version: Version::new(26, 0, 1),
                status: DeploymentStatus::Pending,
                namespace: format!("claims-{}", deployment_id.0),
                environment: autharie_domain::deployments::environment::Environment::Development,
                offer: None,
                restored_from: None,
                resources: DeploymentResources::DEFAULT,
                created_by: account.user,
                created_at: at,
                updated_at: at,
                deployed_at: None,
                deleted_at: None,
                auto_upgrade: Default::default(),
                maintenance_window: None,
                network_access: autharie_domain::deployments::network::NetworkAccess::Open,
                last_verified_restore_at: None,
                last_restore_drill_seconds: None,
                log_shipping_enabled: false,
                failure_reason: None,
                iam_settings: Default::default(),
                distribution: Distribution::CustomerCloud {
                    credential_id: account.credential,
                    profile: profile(),
                },
            })
            .await?;
        Ok((plane.id, deployment_id))
    })
    .await
    .expect("the plane was seeded")
}

fn a_deployment(
    id: DeploymentId,
    plane: DataPlaneId,
    account: &Seeded,
    distribution: Distribution,
) -> Deployment {
    let at = Utc::now();
    Deployment {
        topology: Default::default(),
        id,
        organisation_id: account.organisation,
        dataplane_id: plane,
        name: DeploymentName(format!("claims-{}", id.0)),
        kind: DeploymentKind::Ferriskey,
        version: Version::new(26, 0, 1),
        status: DeploymentStatus::Pending,
        namespace: format!("claims-{}", id.0),
        environment: autharie_domain::deployments::environment::Environment::Development,
        offer: None,
        restored_from: None,
        resources: DeploymentResources::DEFAULT,
        created_by: account.user,
        created_at: at,
        updated_at: at,
        deployed_at: None,
        deleted_at: None,
        auto_upgrade: Default::default(),
        maintenance_window: None,
        network_access: autharie_domain::deployments::network::NetworkAccess::Open,
        last_verified_restore_at: None,
        last_restore_drill_seconds: None,
        log_shipping_enabled: false,
        failure_reason: None,
        iam_settings: Default::default(),
        distribution,
    }
}

fn a_shape() -> ClusterShape {
    ClusterShape::new("DEV1-M", 2, 2, 40).expect("a shape")
}

async fn seed_exclusive_plane(pool: &PgPool, account: &Seeded) -> (DataPlaneId, DeploymentId) {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        let deployment_id = DeploymentId(Uuid::new_v4());
        let plane = DataPlane::to_build(
            DataPlaneAllocation::Exclusive {
                organisation_id: account.organisation,
                deployment_id,
            },
            Region::new(REGION),
            Capacity::new(1, 1, 1).expect("non-zero capacity"),
            ClusterBlueprint::Starter,
            a_shape(),
        );
        PostgresDataPlaneRepository::new(&tx).save(&plane).await?;
        PostgresDeploymentRepository::new(&tx)
            .insert(a_deployment(
                deployment_id,
                plane.id,
                account,
                Distribution::Shared,
            ))
            .await?;
        Ok((plane.id, deployment_id))
    })
    .await
    .expect("the exclusive plane was seeded")
}

async fn seed_shared_plane(pool: &PgPool, blueprint: Option<ClusterBlueprint>) -> DataPlaneId {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        let capacity = Capacity::new(8_000, 16_384, 100)?.with_max_deployments(50)?;
        let plane = match blueprint {
            Some(blueprint) => DataPlane::to_build(
                DataPlaneAllocation::Shared,
                Region::new(REGION),
                capacity,
                blueprint,
                a_shape(),
            ),
            None => DataPlane::new(DataPlaneAllocation::Shared, Region::new(REGION), capacity),
        };
        PostgresDataPlaneRepository::new(&tx).save(&plane).await?;
        Ok(plane.id)
    })
    .await
    .expect("the shared plane was seeded")
}

async fn mine(pool: &PgPool, ids: Vec<DataPlaneId>) -> Vec<DataPlaneId> {
    let raw: Vec<Uuid> = ids.iter().map(|id| id.0).collect();
    let owned: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM data_planes WHERE id = ANY($1) AND region = $2")
            .bind(&raw)
            .bind(REGION)
            .fetch_all(pool)
            .await
            .expect("the ownership read ran");
    ids.into_iter().filter(|id| owned.contains(&id.0)).collect()
}

async fn claim(pool: &PgPool, lease_seconds: f64, limit: i64) -> Vec<DataPlaneId> {
    let claimed = with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .claim_provisioning(lease_seconds, limit)
            .await
    })
    .await
    .expect("the claim ran");
    mine(pool, claimed).await
}

async fn candidates(pool: &PgPool) -> Vec<DataPlaneId> {
    let listed = with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .teardown_candidates(0.0, 1000)
            .await
    })
    .await
    .expect("the listing ran");
    mine(pool, listed).await
}

async fn next_teardowns(pool: &PgPool, retry_after: f64, limit: i64) -> Vec<DataPlaneId> {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .teardown_candidates(retry_after, limit)
            .await
    })
    .await
    .expect("the listing ran")
}

async fn attempt_teardown(pool: &PgPool, id: DataPlaneId) {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx).begin_teardown(&id).await
    })
    .await
    .expect("the attempt was recorded");
}

async fn seed_released_plane(pool: &PgPool, account: &Seeded) -> DataPlaneId {
    let (plane, deployment) = seed_customer_plane(pool, account).await;
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDeploymentRepository::new(&tx)
            .delete(deployment)
            .await
    })
    .await
    .expect("the deployment was deleted");
    plane
}

async fn read(pool: &PgPool, id: DataPlaneId) -> DataPlane {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDataPlaneRepository::new(&tx).find_by_id(&id).await
    })
    .await
    .expect("the read ran")
    .expect("the plane exists")
}

fn built(plane: &DataPlane) -> DataPlane {
    let mut built = plane.clone();
    built.herald = Some(HeraldBinding {
        client_id: format!("herald-{}", plane.id.0),
        subject: format!("sub-{}", plane.id.0),
    });
    built.capacity = Capacity::new(8_000, 32_768, 20).expect("capacity");
    built
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn concurrent_workers_never_claim_the_same_plane() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let mut seeded = HashSet::new();
    for _ in 0..24 {
        seeded.insert(seed_customer_plane(&pool, &account).await.0);
    }

    let workers: Vec<_> = (0..4)
        .map(|_| {
            let pool = pool.clone();
            tokio::spawn(async move {
                let mut taken = Vec::new();
                loop {
                    let batch = claim(&pool, 3600.0, 3).await;
                    if batch.is_empty() {
                        break;
                    }
                    taken.extend(batch);
                }
                taken
            })
        })
        .collect();

    let mut all = Vec::new();
    for worker in workers {
        all.extend(worker.await.expect("the worker finished"));
    }
    let distinct: HashSet<_> = all.iter().copied().collect();

    assert_eq!(all.len(), distinct.len(), "a plane was claimed twice");
    assert_eq!(distinct, seeded);
    assert!(claim(&pool, 3600.0, 10).await.is_empty());
    wipe(&pool).await;
}

#[tokio::test]
async fn a_stale_claim_is_taken_over_by_the_next_worker() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, _) = seed_customer_plane(&pool, &account).await;

    assert_eq!(claim(&pool, 0.0, 10).await, vec![plane]);
    assert_eq!(claim(&pool, 3600.0, 10).await, vec![plane]);
    assert!(claim(&pool, 3600.0, 10).await.is_empty());
    wipe(&pool).await;
}

async fn renew(pool: &PgPool, plane: DataPlaneId, lease_seconds: f64) -> bool {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .renew_provisioning(&plane, lease_seconds)
            .await
    })
    .await
    .expect("the renewal ran")
        == ClaimRenewal::Held
}

async fn as_worker<T>(
    pool: &PgPool,
    worker: Uuid,
    work: impl AsyncFnOnce(PostgresClusterClaims<'_>) -> Result<T, CoreError>,
) -> T {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        work(PostgresClusterClaims::of_worker(&tx, worker)).await
    })
    .await
    .expect("the worker's query ran")
}

#[tokio::test]
async fn a_worker_whose_build_was_taken_over_can_no_longer_write_to_the_plane() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (id, _) = seed_customer_plane(&pool, &account).await;
    let (first, second) = (Uuid::new_v4(), Uuid::new_v4());
    let mut built = read(&pool, id).await;
    built.herald = Some(HeraldBinding {
        client_id: "herald-1".to_string(),
        subject: "subject-1".to_string(),
    });

    as_worker(&pool, first, async |claims| {
        assert_eq!(claims.claim_provisioning(0.0, 10).await?, vec![id]);
        assert_eq!(
            claims.renew_provisioning(&id, 0.0).await?,
            ClaimRenewal::Held
        );
        Ok(())
    })
    .await;
    as_worker(&pool, second, async |claims| {
        assert_eq!(claims.claim_provisioning(3600.0, 10).await?, vec![id]);
        Ok(())
    })
    .await;

    as_worker(&pool, first, async |claims| {
        assert_eq!(
            claims.renew_provisioning(&id, 3600.0).await?,
            ClaimRenewal::TakenOver
        );
        assert!(!claims.fail_provisioning(&id, "too late").await?);
        assert!(!claims.complete_provisioning(&built).await?);
        Ok(())
    })
    .await;
    assert_eq!(read(&pool, id).await.status, DataPlaneStatus::Provisioning);

    as_worker(&pool, second, async |claims| {
        assert_eq!(
            claims.renew_provisioning(&id, 3600.0).await?,
            ClaimRenewal::Held
        );
        assert!(claims.complete_provisioning(&built).await?);
        assert_eq!(
            claims.renew_provisioning(&id, 3600.0).await?,
            ClaimRenewal::Ended
        );
        Ok(())
    })
    .await;
    wipe(&pool).await;
}

#[tokio::test]
async fn a_worker_whose_reshape_was_taken_over_can_no_longer_write_to_the_plane() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let pending = shape_of("DEV1-L", 1, 3);
    let id = seed_reshaping_plane(&pool, DataPlaneStatus::Active, Some(pending.clone())).await;
    let capacity = Capacity::new(12_000, 24_576, 100).expect("a capacity");
    let (first, second) = (Uuid::new_v4(), Uuid::new_v4());

    as_worker(&pool, first, async |claims| {
        assert_eq!(claims.claim_reshapes(0.0, 10).await?, vec![id]);
        Ok(())
    })
    .await;
    as_worker(&pool, second, async |claims| {
        assert_eq!(claims.claim_reshapes(3600.0, 10).await?, vec![id]);
        Ok(())
    })
    .await;

    as_worker(&pool, first, async |claims| {
        assert_eq!(
            claims.renew_reshape(&id, 3600.0).await?,
            ClaimRenewal::TakenOver
        );
        assert!(!claims.fail_reshape(&id, "too late").await?);
        assert!(!claims.defer_reshape(&id, "too late", 0.0).await?);
        assert!(!claims.complete_reshape(&id, &pending, &capacity).await?);
        Ok(())
    })
    .await;

    as_worker(&pool, second, async |claims| {
        assert_eq!(claims.renew_reshape(&id, 3600.0).await?, ClaimRenewal::Held);
        assert!(claims.complete_reshape(&id, &pending, &capacity).await?);
        Ok(())
    })
    .await;
    wipe(&pool).await;
}

#[tokio::test]
async fn a_renewed_claim_holds_the_plane_and_a_lapsed_one_frees_it_for_teardown() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, deployment) = seed_customer_plane(&pool, &account).await;

    assert_eq!(claim(&pool, 0.0, 10).await, vec![plane]);
    assert!(
        renew(&pool, plane, 3600.0).await,
        "a claimed plane is renewed"
    );
    assert!(
        claim(&pool, 3600.0, 10).await.is_empty(),
        "a renewed claim is not taken over"
    );

    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDeploymentRepository::new(&tx)
            .delete(deployment)
            .await
    })
    .await
    .expect("the deployment was deleted");
    assert!(
        candidates(&pool).await.is_empty(),
        "a renewed claim is respected"
    );

    assert!(renew(&pool, plane, 0.0).await);
    assert_eq!(
        candidates(&pool).await,
        vec![plane],
        "once no worker renews it, the claim lapses and the plane is torn down"
    );
    wipe(&pool).await;
}

#[tokio::test]
async fn a_released_or_completed_plane_is_not_renewed() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, _) = seed_customer_plane(&pool, &account).await;

    assert!(!renew(&pool, plane, 3600.0).await, "an unclaimed plane");
    assert_eq!(claim(&pool, 3600.0, 10).await, vec![plane]);
    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx).release_claim(&plane).await
    })
    .await
    .expect("the claim was released");
    assert!(!renew(&pool, plane, 3600.0).await, "a released claim");
    wipe(&pool).await;
}

#[tokio::test]
async fn only_a_live_provisioning_customer_plane_is_claimed() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (bound, _) = seed_customer_plane(&pool, &account).await;
    let (failed, _) = seed_customer_plane(&pool, &account).await;
    let (removed, removed_deployment) = seed_customer_plane(&pool, &account).await;
    let (open, _) = seed_customer_plane(&pool, &account).await;

    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let claims = PostgresClusterClaims::new(&tx);
        assert!(
            claims
                .complete_provisioning(&built(&read_in(&tx, bound).await?))
                .await?
        );
        assert!(claims.fail_provisioning(&failed, "quota").await?);
        PostgresDeploymentRepository::new(&tx)
            .delete(removed_deployment)
            .await?;
        Ok(())
    })
    .await
    .expect("the setup ran");

    let claimed = claim(&pool, 3600.0, 10).await;

    assert_eq!(claimed, vec![open]);
    assert!(!claimed.contains(&removed));
    wipe(&pool).await;
}

async fn read_in(tx: &SharedTx<'_>, id: DataPlaneId) -> Result<DataPlane, CoreError> {
    PostgresDataPlaneRepository::new(tx)
        .find_by_id(&id)
        .await?
        .ok_or(CoreError::DataPlaneNotFound { id })
}

#[tokio::test]
async fn completing_applies_the_binding_and_capacity_and_stays_provisioning() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (id, _) = seed_customer_plane(&pool, &account).await;
    let target = built(&read(&pool, id).await);

    let applied = with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .complete_provisioning(&target)
            .await
    })
    .await
    .expect("the update ran");

    let stored = read(&pool, id).await;
    assert!(applied);
    assert_eq!(stored.status, DataPlaneStatus::Provisioning);
    assert_eq!(stored.herald, target.herald);
    assert_eq!(stored.capacity, target.capacity);
    assert_eq!(stored.last_seen_at, None);
    assert!(claim(&pool, 3600.0, 10).await.is_empty());
    wipe(&pool).await;
}

#[tokio::test]
async fn completing_records_the_capacity_of_a_plane_whose_herald_already_reported() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (id, _) = seed_customer_plane(&pool, &account).await;
    let target = built(&read(&pool, id).await);

    let applied = with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        assert!(
            PostgresDataPlaneRepository::new(&tx)
                .touch_last_seen(&id, Utc::now(), None, None)
                .await?
        );
        PostgresClusterClaims::new(&tx)
            .complete_provisioning(&target)
            .await
    })
    .await
    .expect("the updates ran");

    let stored = read(&pool, id).await;
    assert!(applied);
    assert_eq!(stored.status, DataPlaneStatus::Active);
    assert_eq!(stored.herald, target.herald);
    assert_eq!(stored.capacity, target.capacity);
    assert!(claim(&pool, 3600.0, 10).await.is_empty());
    wipe(&pool).await;
}

#[tokio::test]
async fn completing_never_overwrites_a_plane_that_failed_or_was_disabled() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (failed, _) = seed_customer_plane(&pool, &account).await;
    let (disabled, _) = seed_customer_plane(&pool, &account).await;

    let outcome = with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let claims = PostgresClusterClaims::new(&tx);
        assert!(
            claims
                .fail_provisioning(&failed, "the node pool never became ready")
                .await?
        );
        let mut plane = read_in(&tx, disabled).await?;
        plane.disable();
        PostgresDataPlaneRepository::new(&tx).save(&plane).await?;

        let late_failed = claims
            .complete_provisioning(&built(&read_in(&tx, failed).await?))
            .await?;
        let late_disabled = claims
            .complete_provisioning(&built(&read_in(&tx, disabled).await?))
            .await?;
        let refail = claims.fail_provisioning(&disabled, "too late").await?;
        Ok((late_failed, late_disabled, refail))
    })
    .await
    .expect("the updates ran");

    assert_eq!(outcome, (false, false, false));
    let failed = read(&pool, failed).await;
    assert_eq!(failed.status, DataPlaneStatus::Failed);
    assert_eq!(
        failed.failure_reason.as_deref(),
        Some("the node pool never became ready")
    );
    assert_eq!(failed.herald, None);
    let disabled = read(&pool, disabled).await;
    assert_eq!(disabled.status, DataPlaneStatus::Disabled);
    assert_eq!(disabled.herald, None);
    wipe(&pool).await;
}

async fn record(pool: &PgPool, plane: DataPlaneId, provider_id: &str) -> ProvisionedResource {
    let resource = ProvisionedResource {
        kind: ResourceKind::Cluster,
        provider_id: provider_id.to_string(),
    };
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterInventory::new(&tx)
            .record(&plane, &resource)
            .await
    })
    .await
    .expect("the resource was recorded");
    resource
}

#[tokio::test]
async fn teardown_lists_deleted_deployments_and_failed_planes_with_something_left() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (live, _) = seed_customer_plane(&pool, &account).await;
    let (deleted, deleted_deployment) = seed_customer_plane(&pool, &account).await;
    let (failed_built, _) = seed_customer_plane(&pool, &account).await;
    let (failed_empty, _) = seed_customer_plane(&pool, &account).await;
    record(&pool, live, "live-cluster").await;
    record(&pool, failed_built, "failed-cluster").await;

    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let claims = PostgresClusterClaims::new(&tx);
        claims.fail_provisioning(&failed_built, "quota").await?;
        claims.fail_provisioning(&failed_empty, "quota").await?;
        PostgresDeploymentRepository::new(&tx)
            .delete(deleted_deployment)
            .await
    })
    .await
    .expect("the setup ran");

    let listed: HashSet<_> = candidates(&pool).await.into_iter().collect();

    assert_eq!(listed, HashSet::from([deleted, failed_built]));
    assert!(!listed.contains(&live));
    assert!(!listed.contains(&failed_empty));
    wipe(&pool).await;
}

async fn overdue(pool: &PgPool, grace_seconds: f64) -> Vec<(DataPlaneId, Uuid, String, String)> {
    let listed = with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .overdue_teardowns(grace_seconds)
            .await
    })
    .await
    .expect("the overdue listing ran");
    let planes = mine(pool, listed.iter().map(|row| DataPlaneId(row.0)).collect()).await;
    listed
        .into_iter()
        .filter(|row| planes.contains(&DataPlaneId(row.0)))
        .map(|(plane, deployment, provider, region, _)| {
            (DataPlaneId(plane), deployment, provider, region)
        })
        .collect()
}

#[tokio::test]
async fn a_deleted_deployment_whose_cluster_outlives_the_grace_is_overdue_until_released() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (live, _) = seed_customer_plane(&pool, &account).await;
    let (stuck, stuck_deployment) = seed_customer_plane(&pool, &account).await;
    let (_, emptied_deployment) = seed_customer_plane(&pool, &account).await;
    record(&pool, live, "live-cluster").await;
    let resource = record(&pool, stuck, "stuck-cluster").await;

    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let deployments = PostgresDeploymentRepository::new(&tx);
        deployments.delete(stuck_deployment).await?;
        deployments.delete(emptied_deployment).await?;
        let mut guard = tx.lock().await;
        sqlx::query(
            "UPDATE deployments SET deleted_at = now() - interval '20 minutes' WHERE id = ANY($1)",
        )
        .bind(vec![stuck_deployment.0, emptied_deployment.0])
        .execute(&mut ***guard)
        .await
        .map_err(db_error)?;
        Ok(())
    })
    .await
    .expect("the setup ran");

    assert_eq!(
        overdue(&pool, 600.0).await,
        vec![(
            stuck,
            stuck_deployment.0,
            "scaleway".to_string(),
            REGION.to_string()
        )],
        "only the deleted deployment whose plane still holds a resource is overdue"
    );
    assert!(
        overdue(&pool, 3600.0).await.is_empty(),
        "within the grace nothing is overdue"
    );

    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterInventory::new(&tx)
            .mark_released(&stuck, &resource)
            .await
    })
    .await
    .expect("the resource was released");
    assert!(
        overdue(&pool, 600.0).await.is_empty(),
        "a released plane is not overdue"
    );
    wipe(&pool).await;
}

#[tokio::test]
async fn planes_whose_teardown_was_just_attempted_let_the_next_one_through() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let mut planes = Vec::new();
    for _ in 0..5 {
        planes.push(seed_released_plane(&pool, &account).await);
    }
    assert_eq!(next_teardowns(&pool, 0.0, 4).await, planes[..4]);

    for plane in &planes[..4] {
        attempt_teardown(&pool, *plane).await;
    }

    assert_eq!(
        next_teardowns(&pool, 3600.0, 4).await,
        vec![planes[4]],
        "the four attempted planes wait for their retry"
    );
    assert_eq!(
        next_teardowns(&pool, 0.0, 4).await,
        vec![planes[4], planes[0], planes[1], planes[2]],
        "a plane never attempted goes first, then the least recently attempted"
    );
    wipe(&pool).await;
}

#[tokio::test]
async fn a_plane_being_provisioned_is_not_torn_down_and_a_disabled_one_is_left_alone() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, deployment) = seed_customer_plane(&pool, &account).await;
    assert_eq!(claim(&pool, 3600.0, 10).await, vec![plane]);

    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDeploymentRepository::new(&tx)
            .delete(deployment)
            .await
    })
    .await
    .expect("the deployment was deleted");

    assert!(
        candidates(&pool).await.is_empty(),
        "a live claim is respected"
    );

    let disabled = with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let claims = PostgresClusterClaims::new(&tx);
        claims.release_claim(&plane).await?;
        let first = claims.disable(&plane).await?;
        let second = claims.disable(&plane).await?;
        Ok((first, second))
    })
    .await
    .expect("the plane was disabled");

    assert_eq!(disabled, (true, false));
    assert_eq!(read(&pool, plane).await.status, DataPlaneStatus::Disabled);
    assert!(candidates(&pool).await.is_empty());
    wipe(&pool).await;
}

#[tokio::test]
async fn a_failed_built_shared_plane_with_unreleased_inventory_is_torn_down() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let failed_holding = seed_shared_plane(&pool, Some(ClusterBlueprint::Launch)).await;
    let failed_released = seed_shared_plane(&pool, Some(ClusterBlueprint::Launch)).await;
    let active = seed_shared_plane(&pool, Some(ClusterBlueprint::Launch)).await;
    let disabled = seed_shared_plane(&pool, Some(ClusterBlueprint::Launch)).await;
    let registered_failed = seed_shared_plane(&pool, None).await;
    record(&pool, failed_holding, "failed-built").await;
    record(&pool, active, "active-built").await;
    record(&pool, registered_failed, "registered-failed").await;

    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let claims = PostgresClusterClaims::new(&tx);
        claims.fail_provisioning(&failed_holding, "quota").await?;
        claims.fail_provisioning(&failed_released, "quota").await?;
        claims
            .fail_provisioning(&registered_failed, "quota")
            .await?;
        claims.disable(&disabled).await?;
        Ok(())
    })
    .await
    .expect("the setup ran");
    sqlx::query("UPDATE data_planes SET status = 'active' WHERE id = $1")
        .bind(active.0)
        .execute(&pool)
        .await
        .expect("the plane was activated");

    let listed: HashSet<_> = candidates(&pool).await.into_iter().collect();

    assert_eq!(listed, HashSet::from([failed_holding]));
    wipe(&pool).await;
}

async fn disabled_launch_plane_holding_a_cluster(
    pool: &PgPool,
) -> (DataPlaneId, ProvisionedResource) {
    let plane = seed_shared_plane(pool, Some(ClusterBlueprint::Launch)).await;
    let resource = record(pool, plane, "launch-cluster").await;
    make_active(pool, plane).await;
    sqlx::query("UPDATE data_planes SET status = 'disabled' WHERE id = $1")
        .bind(plane.0)
        .execute(pool)
        .await
        .expect("the plane was disabled");
    (plane, resource)
}

async fn remove(pool: &PgPool, plane: DataPlaneId) -> Removal {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDataPlaneRepository::new(&tx).remove(&plane).await
    })
    .await
    .expect("the removal ran")
}

/// @spec-shape-16
#[tokio::test]
async fn a_disabled_launch_plane_hosting_nothing_is_torn_down_then_removed() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let (plane, resource) = disabled_launch_plane_holding_a_cluster(&pool).await;

    assert_eq!(remove(&pool, plane).await, Removal::InfrastructureRemains);
    assert_eq!(candidates(&pool).await, vec![plane]);

    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let claims = PostgresClusterClaims::new(&tx);
        let disabled = claims.disable(&plane).await?;
        PostgresClusterInventory::new(&tx)
            .mark_released(&plane, &resource)
            .await?;
        Ok(disabled)
    })
    .await
    .map(|disabled| assert!(!disabled))
    .expect("the cluster was released");

    assert!(candidates(&pool).await.is_empty());
    assert_eq!(remove(&pool, plane).await, Removal::Removed);
    wipe(&pool).await;
}

/// @spec-shape-17
#[tokio::test]
async fn a_disabled_launch_plane_still_hosting_a_deployment_is_left_alone() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, _resource) = disabled_launch_plane_holding_a_cluster(&pool).await;
    let deployment = DeploymentId(Uuid::new_v4());
    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDeploymentRepository::new(&tx)
            .insert(a_deployment(
                deployment,
                plane,
                &account,
                Distribution::Shared,
            ))
            .await
    })
    .await
    .expect("the deployment was placed");

    assert!(candidates(&pool).await.is_empty());
    assert_eq!(remove(&pool, plane).await, Removal::InfrastructureRemains);

    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDeploymentRepository::new(&tx)
            .delete(deployment)
            .await
    })
    .await
    .expect("the deployment was deleted");

    assert_eq!(candidates(&pool).await, vec![plane]);
    wipe(&pool).await;
}

async fn awaiting(pool: &PgPool) -> Vec<DataPlaneId> {
    let listed = with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .awaiting_deletion(1000)
            .await
    })
    .await
    .expect("the listing ran");
    mine(pool, listed).await
}

#[tokio::test]
async fn a_released_plane_of_a_deleting_deployment_awaits_its_deleted_status_until_it_is_set() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (live, _) = seed_customer_plane(&pool, &account).await;
    let (released, released_deployment) = seed_customer_plane(&pool, &account).await;
    let (holding, holding_deployment) = seed_customer_plane(&pool, &account).await;
    let (failed, failed_deployment) = seed_customer_plane(&pool, &account).await;
    record(&pool, holding, "still-there").await;

    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let claims = PostgresClusterClaims::new(&tx);
        let deployments = PostgresDeploymentRepository::new(&tx);
        deployments.delete(released_deployment).await?;
        deployments.delete(holding_deployment).await?;
        deployments.delete(failed_deployment).await?;
        claims.release_claim(&released).await?;
        claims.disable(&released).await?;
        claims.fail_provisioning(&failed, "quota").await?;
        Ok(())
    })
    .await
    .expect("the setup ran");

    let listed: HashSet<_> = awaiting(&pool).await.into_iter().collect();
    assert_eq!(listed, HashSet::from([released, failed]));
    assert!(!listed.contains(&live));
    assert!(!listed.contains(&holding));

    let confirmed = with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let deployments = PostgresDeploymentRepository::new(&tx);
        let mut deployment = deployments
            .get_by_id(released_deployment)
            .await?
            .expect("the deployment exists");
        let first = deployment.confirm_deletion(Utc::now());
        deployments.update(deployment).await?;
        let again = deployments
            .get_by_id(released_deployment)
            .await?
            .expect("the deployment exists");
        Ok((first, again.status, again.deleted_at.is_some()))
    })
    .await
    .expect("the confirmation ran");

    assert_eq!(confirmed, (true, DeploymentStatus::Deleted, true));
    assert_eq!(awaiting(&pool).await, vec![failed]);
    wipe(&pool).await;
}

async fn bind(pool: &PgPool, id: DataPlaneId) {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .complete_provisioning(&built(&read_in(&tx, id).await?))
            .await
    })
    .await
    .expect("the plane was bound");
}

async fn set_lease(pool: &PgPool, id: DataPlaneId, seconds_from_now: Option<i32>) {
    sqlx::query(
        "UPDATE data_planes \
         SET provisioning_claimed_until = now() + make_interval(secs => $2) \
         WHERE id = $1",
    )
    .bind(id.0)
    .bind(seconds_from_now.map(f64::from))
    .execute(pool)
    .await
    .expect("the lease was set");
}

async fn age(pool: &PgPool, id: DataPlaneId, seconds: i32) {
    sqlx::query(
        "UPDATE data_planes SET updated_at = now() - make_interval(secs => $2) WHERE id = $1",
    )
    .bind(id.0)
    .bind(f64::from(seconds))
    .execute(pool)
    .await
    .expect("the plane was aged");
}

async fn fail_silent(pool: &PgPool, silent_for_seconds: f64) -> Vec<DataPlaneId> {
    let failed = with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .fail_silent(silent_for_seconds, "no heartbeat")
            .await
    })
    .await
    .expect("the sweep ran");
    mine(pool, failed).await
}

#[tokio::test]
async fn a_bound_plane_whose_build_was_interrupted_is_claimed_again_issue_38() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, _) = seed_customer_plane(&pool, &account).await;
    assert_eq!(claim(&pool, 3600.0, 10).await, vec![plane]);
    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let mut bound = read_in(&tx, plane).await?;
        bound.herald = Some(HeraldBinding {
            client_id: "minted".to_string(),
            subject: "minted-subject".to_string(),
        });
        PostgresDataPlaneRepository::new(&tx).save(&bound).await
    })
    .await
    .expect("the binding was written");

    assert!(
        read(&pool, plane).await.herald.is_some(),
        "the bind kept the lease"
    );
    assert!(claim(&pool, 3600.0, 10).await.is_empty());

    set_lease(&pool, plane, Some(-60)).await;

    assert_eq!(claim(&pool, 3600.0, 10).await, vec![plane]);
    wipe(&pool).await;
}

async fn heartbeat(pool: &PgPool, id: DataPlaneId) {
    let recorded = with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDataPlaneRepository::new(&tx)
            .touch_last_seen(&id, Utc::now(), None, None)
            .await
    })
    .await
    .expect("the heartbeat ran");
    assert!(recorded);
}

#[tokio::test]
async fn a_build_that_fails_after_a_heartbeat_ends_failed_and_is_torn_down() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, _) = seed_exclusive_plane(&pool, &account).await;
    assert_eq!(claim(&pool, 3600.0, 10).await, vec![plane]);
    record(&pool, plane, "half-built-cluster").await;

    heartbeat(&pool, plane).await;

    let building = read(&pool, plane).await;
    assert_eq!(building.status, DataPlaneStatus::Provisioning);
    assert!(building.last_seen_at.is_some());
    assert!(renew(&pool, plane, 3600.0).await);

    fail_plane(&pool, plane).await;

    let failed = read(&pool, plane).await;
    assert_eq!(failed.status, DataPlaneStatus::Failed);
    assert_eq!(failed.failure_reason.as_deref(), Some("quota"));
    assert_eq!(candidates(&pool).await, vec![plane]);
    wipe(&pool).await;
}

#[tokio::test]
async fn a_build_interrupted_after_a_heartbeat_is_claimed_again() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, _) = seed_exclusive_plane(&pool, &account).await;
    assert_eq!(claim(&pool, 3600.0, 10).await, vec![plane]);
    heartbeat(&pool, plane).await;
    set_lease(&pool, plane, Some(-60)).await;

    assert_eq!(claim(&pool, 3600.0, 10).await, vec![plane]);
    wipe(&pool).await;
}

#[tokio::test]
async fn a_finished_build_is_promoted_by_its_next_heartbeat() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, _) = seed_exclusive_plane(&pool, &account).await;
    assert_eq!(claim(&pool, 3600.0, 10).await, vec![plane]);
    heartbeat(&pool, plane).await;
    bind(&pool, plane).await;
    assert_eq!(
        read(&pool, plane).await.status,
        DataPlaneStatus::Provisioning
    );

    heartbeat(&pool, plane).await;

    assert_eq!(read(&pool, plane).await.status, DataPlaneStatus::Active);
    wipe(&pool).await;
}

#[tokio::test]
async fn a_plane_heard_only_while_it_was_built_is_failed_as_silent() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, _) = seed_exclusive_plane(&pool, &account).await;
    assert_eq!(claim(&pool, 3600.0, 10).await, vec![plane]);
    heartbeat(&pool, plane).await;
    bind(&pool, plane).await;
    age(&pool, plane, 7200).await;

    assert_eq!(fail_silent(&pool, 1800.0).await, vec![plane]);
    wipe(&pool).await;
}

async fn claim_actions(
    pool: &PgPool,
    plane: DataPlaneId,
    deployment: DeploymentId,
) -> Vec<ActionId> {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresActionRepository::new(&tx)
            .claim_pending(
                plane,
                vec![deployment],
                10,
                Utc::now(),
                Utc::now() + Duration::seconds(60),
            )
            .await
    })
    .await
    .expect("the claim ran")
    .into_iter()
    .map(|action| action.id)
    .collect()
}

fn pending_create(id: ActionId, plane: DataPlaneId, deployment: DeploymentId) -> Action {
    Action {
        id,
        deployment_id: Some(deployment),
        dataplane_id: plane,
        action_type: ActionType("deployment.create".to_string()),
        target: ActionTarget {
            kind: TargetKind::Deployment,
            id: deployment.0,
        },
        payload: ActionPayload {
            data: serde_json::json!({}),
        },
        version: ActionVersion(1),
        status: ActionStatus::Pending,
        metadata: ActionMetadata {
            source: ActionSource::System,
            created_at: Utc::now(),
            constraints: ActionConstraints::default(),
        },
        leased_until: None,
    }
}

/// A rebuilt cluster starts empty: an action the previous one took would never
/// reach it.
#[tokio::test]
async fn the_actions_of_a_deployment_wait_until_its_cluster_is_built() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, deployment) = seed_exclusive_plane(&pool, &account).await;
    let create = ActionId(Uuid::new_v4());
    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresActionRepository::new(&tx)
            .append(pending_create(create, plane, deployment))
            .await
    })
    .await
    .expect("the action was recorded");
    assert_eq!(claim(&pool, 3600.0, 10).await, vec![plane]);

    assert!(claim_actions(&pool, plane, deployment).await.is_empty());
    set_lease(&pool, plane, Some(-60)).await;
    assert!(claim_actions(&pool, plane, deployment).await.is_empty());

    bind(&pool, plane).await;

    assert_eq!(claim_actions(&pool, plane, deployment).await, vec![create]);
    wipe(&pool).await;
}

#[tokio::test]
async fn a_bound_plane_with_a_live_lease_and_a_finished_plane_are_not_claimed() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (building, _) = seed_customer_plane(&pool, &account).await;
    let (finished, _) = seed_customer_plane(&pool, &account).await;
    bind(&pool, building).await;
    set_lease(&pool, building, Some(600)).await;
    bind(&pool, finished).await;

    assert!(claim(&pool, 3600.0, 10).await.is_empty());
    wipe(&pool).await;
}

#[tokio::test]
async fn a_finished_plane_silent_past_the_deadline_is_failed_and_left_for_teardown() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (silent, _) = seed_customer_plane(&pool, &account).await;
    let (young, _) = seed_customer_plane(&pool, &account).await;
    let (unbound, _) = seed_customer_plane(&pool, &account).await;
    let (leased, _) = seed_customer_plane(&pool, &account).await;
    let (reporting, _) = seed_customer_plane(&pool, &account).await;
    for id in [silent, young, leased, reporting] {
        bind(&pool, id).await;
    }
    set_lease(&pool, leased, Some(600)).await;
    heartbeat(&pool, reporting).await;
    record(&pool, silent, "silent-cluster").await;
    for id in [silent, unbound, leased, reporting] {
        age(&pool, id, 7200).await;
    }
    age(&pool, young, 60).await;

    assert_eq!(fail_silent(&pool, 1800.0).await, vec![silent]);

    let failed = read(&pool, silent).await;
    assert_eq!(failed.status, DataPlaneStatus::Failed);
    assert_eq!(failed.failure_reason.as_deref(), Some("no heartbeat"));
    for untouched in [young, unbound, leased] {
        assert_eq!(
            read(&pool, untouched).await.status,
            DataPlaneStatus::Provisioning
        );
    }
    assert_eq!(read(&pool, reporting).await.status, DataPlaneStatus::Active);
    assert_eq!(candidates(&pool).await, vec![silent]);
    assert!(fail_silent(&pool, 1800.0).await.is_empty());
    wipe(&pool).await;
}

/// @spec-offers-13
#[tokio::test]
async fn a_registered_shared_plane_in_provisioning_is_never_claimed() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    seed_shared_plane(&pool, None).await;

    assert!(claim(&pool, 3600.0, 10).await.is_empty());
    wipe(&pool).await;
}

#[tokio::test]
async fn a_built_shared_plane_in_provisioning_is_claimed_with_no_deployment() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let registered = seed_shared_plane(&pool, None).await;
    let built_plane = seed_shared_plane(&pool, Some(ClusterBlueprint::Launch)).await;

    let claimed = claim(&pool, 3600.0, 10).await;

    assert_eq!(claimed, vec![built_plane]);
    assert!(!claimed.contains(&registered));
    let stored = read(&pool, built_plane).await;
    assert_eq!(stored.blueprint, Some(ClusterBlueprint::Launch));
    assert_eq!(stored.capacity.max_deployments(), Some(50));
    wipe(&pool).await;
}

#[tokio::test]
async fn an_exclusive_plane_is_claimed_while_its_deployment_lives_and_not_once_it_is_deleted() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (live, _) = seed_exclusive_plane(&pool, &account).await;
    let (removed, removed_deployment) = seed_exclusive_plane(&pool, &account).await;
    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDeploymentRepository::new(&tx)
            .delete(removed_deployment)
            .await
    })
    .await
    .expect("the deployment was deleted");

    let claimed = claim(&pool, 3600.0, 10).await;

    assert_eq!(claimed, vec![live]);
    assert!(!claimed.contains(&removed));
    let stored = read(&pool, live).await;
    assert_eq!(stored.blueprint, Some(ClusterBlueprint::Starter));
    assert!(matches!(
        stored.allocation,
        DataPlaneAllocation::Exclusive { .. }
    ));
    wipe(&pool).await;
}

#[tokio::test]
async fn a_lease_still_running_is_not_claimed_again_for_a_platform_built_plane() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (exclusive, _) = seed_exclusive_plane(&pool, &account).await;
    let shared = seed_shared_plane(&pool, Some(ClusterBlueprint::Launch)).await;

    let first: HashSet<_> = claim(&pool, 3600.0, 10).await.into_iter().collect();

    assert_eq!(first, HashSet::from([exclusive, shared]));
    assert!(claim(&pool, 3600.0, 10).await.is_empty());
    wipe(&pool).await;
}

#[tokio::test]
async fn the_exclusive_plane_of_a_deleted_deployment_is_a_teardown_candidate() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (live, _) = seed_exclusive_plane(&pool, &account).await;
    let (deleted, deleted_deployment) = seed_exclusive_plane(&pool, &account).await;
    let built_shared = seed_shared_plane(&pool, Some(ClusterBlueprint::Launch)).await;
    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDeploymentRepository::new(&tx)
            .delete(deleted_deployment)
            .await
    })
    .await
    .expect("the deployment was deleted");

    let listed: HashSet<_> = candidates(&pool).await.into_iter().collect();

    assert_eq!(listed, HashSet::from([deleted]));
    assert!(!listed.contains(&live));
    assert!(!listed.contains(&built_shared));
    wipe(&pool).await;
}

#[tokio::test]
async fn a_released_exclusive_plane_of_a_deleting_deployment_awaits_its_deleted_status() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, deployment) = seed_exclusive_plane(&pool, &account).await;
    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let claims = PostgresClusterClaims::new(&tx);
        PostgresDeploymentRepository::new(&tx)
            .delete(deployment)
            .await?;
        claims.disable(&plane).await?;
        Ok(())
    })
    .await
    .expect("the setup ran");

    assert_eq!(awaiting(&pool).await, vec![plane]);
    wipe(&pool).await;
}

#[tokio::test]
async fn a_built_plane_that_never_reports_ends_failed() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (exclusive, _) = seed_exclusive_plane(&pool, &account).await;
    let shared = seed_shared_plane(&pool, Some(ClusterBlueprint::Launch)).await;
    let registered = seed_shared_plane(&pool, None).await;
    for id in [exclusive, shared, registered] {
        bind(&pool, id).await;
        age(&pool, id, 7200).await;
    }

    let failed: HashSet<_> = fail_silent(&pool, 1800.0).await.into_iter().collect();

    assert_eq!(failed, HashSet::from([exclusive, shared]));
    assert_eq!(
        read(&pool, registered).await.status,
        DataPlaneStatus::Provisioning
    );
    wipe(&pool).await;
}

#[tokio::test]
async fn completing_records_the_egress_address() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (id, _) = seed_exclusive_plane(&pool, &account).await;
    let mut target = built(&read(&pool, id).await);
    target.egress_address = Some(std::net::IpAddr::from([51, 15, 0, 7]));

    let applied = with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .complete_provisioning(&target)
            .await
    })
    .await
    .expect("the update ran");

    assert!(applied);
    assert_eq!(read(&pool, id).await.egress_address, target.egress_address);
    wipe(&pool).await;
}

/// @spec-devoff-4
#[tokio::test]
async fn completing_records_the_gateway_address_and_keeps_one_when_there_is_none() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (id, _) = seed_exclusive_plane(&pool, &account).await;
    let mut target = built(&read(&pool, id).await);
    target.gateway_address = Some("cl-1.nodes.k8s.fr-par.scw.cloud".to_string());

    let applied = with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .complete_provisioning(&target)
            .await
    })
    .await
    .expect("the update ran");

    assert!(applied);
    assert_eq!(
        read(&pool, id).await.gateway_address,
        target.gateway_address
    );

    let mut reported = read(&pool, id).await;
    reported.gateway_address = None;
    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .complete_provisioning(&reported)
            .await
    })
    .await
    .expect("the update ran");

    assert_eq!(
        read(&pool, id).await.gateway_address,
        target.gateway_address
    );
    wipe(&pool).await;
}

async fn make_active(pool: &PgPool, id: DataPlaneId) {
    sqlx::query("UPDATE data_planes SET status = 'active', last_seen_at = now() WHERE id = $1")
        .bind(id.0)
        .execute(pool)
        .await
        .expect("the plane was activated");
}

fn placement(
    account: &Seeded,
    mode: DataPlaneMode,
    blueprint: Option<ClusterBlueprint>,
) -> PlacementRequest {
    PlacementRequest {
        region: Some(Region::new(REGION)),
        organisation_id: account.organisation,
        mode,
        resources: DeploymentResources::DEFAULT,
        blueprint,
        provider: None,
        policy: PlacementPolicy::default(),
        seen_since: Utc::now() - Duration::seconds(90),
    }
}

/// @spec-offers-19
#[tokio::test]
async fn placement_never_selects_an_exclusive_plane() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (exclusive, _) = seed_exclusive_plane(&pool, &account).await;
    make_active(&pool, exclusive).await;

    let found = with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let shared = planes
            .find_available(placement(&account, DataPlaneMode::Shared, None))
            .await?;
        let dedicated = planes
            .find_available(placement(&account, DataPlaneMode::Dedicated, None))
            .await?;
        let named = planes
            .find_available(placement(
                &account,
                DataPlaneMode::Dedicated,
                Some(ClusterBlueprint::Starter),
            ))
            .await?;
        Ok((shared, dedicated, named))
    })
    .await
    .expect("the placements ran");

    assert!(found.0.is_none_or(|plane| plane.id != exclusive));
    assert!(found.1.is_none());
    assert!(found.2.is_none());
    wipe(&pool).await;
}

/// @spec-offers-19
#[tokio::test]
async fn the_dedicated_plane_of_an_organisation_is_never_its_exclusive_plane() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (exclusive, _) = seed_exclusive_plane(&pool, &account).await;
    make_active(&pool, exclusive).await;

    let found = with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDataPlaneRepository::new(&tx)
            .find_dedicated_for_organisation(&account.organisation, &Region::new(REGION))
            .await
    })
    .await
    .expect("the lookup ran");

    assert!(found.is_none());
    wipe(&pool).await;
}

#[tokio::test]
async fn an_exclusive_plane_does_not_make_a_region_served() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    seed_exclusive_plane(&pool, &account).await;
    let served = |pool: PgPool| async move {
        with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
            PostgresDataPlaneRepository::new(&tx)
                .region_is_served(&Region::new(REGION))
                .await
        })
        .await
        .expect("the check ran")
    };

    assert!(!served(pool.clone()).await);

    seed_shared_plane(&pool, None).await;

    assert!(served(pool.clone()).await);
    wipe(&pool).await;
}

fn shape_of(node_type: &str, min_nodes: u32, max_nodes: u32) -> ClusterShape {
    ClusterShape::new(node_type, min_nodes, max_nodes, 100).expect("a shape")
}

async fn seed_reshaping_plane(
    pool: &PgPool,
    status: DataPlaneStatus,
    pending: Option<ClusterShape>,
) -> DataPlaneId {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        let mut plane = DataPlane::to_build(
            DataPlaneAllocation::Shared,
            Region::new(REGION),
            Capacity::new(8_000, 16_384, 100)?.with_max_deployments(50)?,
            ClusterBlueprint::Launch,
            shape_of("DEV1-M", 1, 2),
        );
        plane.status = status;
        if let Some(pending) = pending {
            plane
                .request_reshape(pending)
                .expect("an active or draining plane takes a reshape");
        }
        PostgresDataPlaneRepository::new(&tx).save(&plane).await?;
        Ok(plane.id)
    })
    .await
    .expect("the reshaping plane was seeded")
}

async fn claim_reshapes(pool: &PgPool, lease_seconds: f64) -> Vec<DataPlaneId> {
    let claimed = with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .claim_reshapes(lease_seconds, 1000)
            .await
    })
    .await
    .expect("the claim ran");
    mine(pool, claimed).await
}

async fn reshape_claim(pool: &PgPool, id: DataPlaneId) -> bool {
    sqlx::query_scalar("SELECT reshape_claimed_until IS NOT NULL FROM data_planes WHERE id = $1")
        .bind(id.0)
        .fetch_one(pool)
        .await
        .expect("the claim column was read")
}

#[tokio::test]
async fn only_an_active_or_draining_plane_with_a_pending_shape_and_no_live_lease_is_claimed_for_a_reshape()
 {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let pending = Some(shape_of("DEV1-M", 1, 3));
    let active = seed_reshaping_plane(&pool, DataPlaneStatus::Active, pending.clone()).await;
    let draining = seed_reshaping_plane(&pool, DataPlaneStatus::Draining, pending.clone()).await;
    seed_reshaping_plane(&pool, DataPlaneStatus::Provisioning, None).await;
    seed_reshaping_plane(&pool, DataPlaneStatus::Active, None).await;
    let disabled = seed_reshaping_plane(&pool, DataPlaneStatus::Active, pending.clone()).await;
    sqlx::query("UPDATE data_planes SET status = 'disabled' WHERE id = $1")
        .bind(disabled.0)
        .execute(&pool)
        .await
        .expect("the plane was disabled");

    let first: HashSet<_> = claim_reshapes(&pool, 3600.0).await.into_iter().collect();

    assert_eq!(first, HashSet::from([active, draining]));
    assert!(reshape_claim(&pool, active).await);
    assert!(claim_reshapes(&pool, 3600.0).await.is_empty());
    wipe(&pool).await;
}

#[tokio::test]
async fn a_stale_reshape_claim_is_taken_over() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let plane = seed_reshaping_plane(
        &pool,
        DataPlaneStatus::Active,
        Some(shape_of("DEV1-L", 1, 3)),
    )
    .await;

    assert_eq!(claim_reshapes(&pool, 0.0).await, vec![plane]);
    assert_eq!(claim_reshapes(&pool, 3600.0).await, vec![plane]);
    assert!(claim_reshapes(&pool, 3600.0).await.is_empty());
    wipe(&pool).await;
}

#[tokio::test]
async fn completing_a_reshape_applies_the_shape_and_capacity_and_clears_the_rest() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let pending = shape_of("DEV1-L", 1, 3);
    let plane = seed_reshaping_plane(&pool, DataPlaneStatus::Active, Some(pending.clone())).await;
    sqlx::query("UPDATE data_planes SET reshape_failure = 'an earlier failure' WHERE id = $1")
        .bind(plane.0)
        .execute(&pool)
        .await
        .expect("a stale failure was set");
    claim_reshapes(&pool, 3600.0).await;
    let capacity = Capacity::new(12_000, 24_576, 100).expect("capacity");

    let applied = with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .complete_reshape(&plane, &pending, &capacity)
            .await
    })
    .await
    .expect("the completion ran");

    assert!(applied);
    let stored = read(&pool, plane).await;
    assert_eq!(stored.shape, Some(pending));
    assert_eq!(stored.pending_shape, None);
    assert_eq!(stored.reshape_failure, None);
    assert_eq!(stored.status, DataPlaneStatus::Active);
    assert_eq!(stored.capacity.cpu_millis(), 12_000);
    assert_eq!(stored.capacity.memory_mib(), 24_576);
    assert_eq!(stored.capacity.storage_gib(), 100);
    assert_eq!(stored.capacity.max_deployments(), Some(50));
    assert!(!reshape_claim(&pool, plane).await);
    wipe(&pool).await;
}

#[tokio::test]
async fn a_reshape_is_not_completed_for_a_shape_that_is_no_longer_pending() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let plane = seed_reshaping_plane(
        &pool,
        DataPlaneStatus::Active,
        Some(shape_of("DEV1-L", 1, 3)),
    )
    .await;
    let other = shape_of("DEV1-M", 1, 3);
    let capacity = Capacity::new(12_000, 24_576, 100).expect("capacity");

    let applied = with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .complete_reshape(&plane, &other, &capacity)
            .await
    })
    .await
    .expect("the completion ran");

    assert!(!applied);
    let stored = read(&pool, plane).await;
    assert_eq!(stored.shape, Some(shape_of("DEV1-M", 1, 2)));
    assert_eq!(stored.pending_shape, Some(shape_of("DEV1-L", 1, 3)));
    assert_eq!(stored.capacity.cpu_millis(), 8_000);
    wipe(&pool).await;
}

#[tokio::test]
async fn a_failed_reshape_clears_the_pending_shape_and_keeps_the_plane_as_it_was() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let plane = seed_reshaping_plane(
        &pool,
        DataPlaneStatus::Draining,
        Some(shape_of("DEV1-L", 1, 3)),
    )
    .await;
    claim_reshapes(&pool, 3600.0).await;

    let recorded = with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        let claims = PostgresClusterClaims::new(&tx);
        let first = claims
            .fail_reshape(&plane, "the node pool never became ready")
            .await?;
        let second = claims.fail_reshape(&plane, "again").await?;
        Ok((first, second))
    })
    .await
    .expect("the failure ran");

    assert_eq!(recorded, (true, false));
    let stored = read(&pool, plane).await;
    assert_eq!(stored.pending_shape, None);
    assert_eq!(
        stored.reshape_failure.as_deref(),
        Some("the node pool never became ready")
    );
    assert_eq!(stored.status, DataPlaneStatus::Draining);
    assert_eq!(stored.shape, Some(shape_of("DEV1-M", 1, 2)));
    assert_eq!(stored.capacity.cpu_millis(), 8_000);
    assert!(!reshape_claim(&pool, plane).await);
    assert!(claim_reshapes(&pool, 3600.0).await.is_empty());
    wipe(&pool).await;
}

/// @spec-shape-19
#[tokio::test]
async fn an_unfinished_reshape_is_claimed_again_after_its_pause() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let pending = shape_of("DEV1-L", 1, 3);
    let plane = seed_reshaping_plane(&pool, DataPlaneStatus::Active, Some(pending.clone())).await;
    claim_reshapes(&pool, 3600.0).await;

    defer_reshape(&pool, plane, 3600.0).await;

    let stored = read(&pool, plane).await;
    assert_eq!(stored.pending_shape, Some(pending.clone()));
    assert_eq!(stored.reshape_failure.as_deref(), Some("not ready yet"));
    assert!(claim_reshapes(&pool, 3600.0).await.is_empty());

    defer_reshape(&pool, plane, 0.0).await;

    assert_eq!(claim_reshapes(&pool, 3600.0).await, vec![plane]);
    let stored = read(&pool, plane).await;
    assert_eq!(stored.pending_shape, Some(pending));
    assert_eq!(stored.reshape_failure, None, "an attempt is running");
    wipe(&pool).await;
}

/// @spec-shape-20
#[tokio::test]
async fn a_new_shape_does_not_wait_for_the_pause_of_the_one_it_replaces() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let plane = seed_reshaping_plane(
        &pool,
        DataPlaneStatus::Active,
        Some(shape_of("DEV1-L", 1, 3)),
    )
    .await;
    claim_reshapes(&pool, 3600.0).await;
    defer_reshape(&pool, plane, 3600.0).await;

    save_again(&pool, plane, None).await;
    assert!(claim_reshapes(&pool, 3600.0).await.is_empty());

    save_again(&pool, plane, Some(shape_of("DEV1-M", 1, 3))).await;
    assert_eq!(claim_reshapes(&pool, 3600.0).await, vec![plane]);

    save_again(&pool, plane, None).await;
    assert!(
        claim_reshapes(&pool, 3600.0).await.is_empty(),
        "saving the plane during an attempt keeps the claim"
    );
    wipe(&pool).await;
}

async fn defer_reshape(pool: &PgPool, id: DataPlaneId, retry_after_seconds: f64) {
    let recorded = with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .defer_reshape(&id, "not ready yet", retry_after_seconds)
            .await
    })
    .await
    .expect("the deferral ran");
    assert!(recorded);
}

async fn save_again(pool: &PgPool, id: DataPlaneId, shape: Option<ClusterShape>) {
    let mut plane = read(pool, id).await;
    if let Some(shape) = shape {
        plane.request_reshape(shape).expect("the shape is replaced");
    }
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDataPlaneRepository::new(&tx).save(&plane).await
    })
    .await
    .expect("the plane was saved");
}

async fn removable(pool: &PgPool) -> Vec<DataPlaneId> {
    let listed = with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx).removable(1000).await
    })
    .await
    .expect("the listing ran");
    mine(pool, listed).await
}

async fn remove_released(pool: &PgPool, id: DataPlaneId) -> bool {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx).remove_released(&id).await
    })
    .await
    .expect("the removal ran")
}

async fn plane_exists(pool: &PgPool, id: DataPlaneId) -> bool {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM data_planes WHERE id = $1)")
        .bind(id.0)
        .fetch_one(pool)
        .await
        .expect("the existence read ran")
}

async fn deployment_exists(pool: &PgPool, id: DeploymentId) -> bool {
    sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM deployments WHERE id = $1)")
        .bind(id.0)
        .fetch_one(pool)
        .await
        .expect("the existence read ran")
}

async fn removal_entries(pool: &PgPool, id: DataPlaneId) -> i64 {
    sqlx::query_scalar(
        "SELECT count(*) FROM fleet_audit_log \
         WHERE target_dataplane_id = $1 AND action = 'dataplane.removed' \
           AND actor_type = 'system'",
    )
    .bind(id.0)
    .fetch_one(pool)
    .await
    .expect("the audit read ran")
}

async fn delete_and_confirm(pool: &PgPool, deployment: DeploymentId) {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        let deployments = PostgresDeploymentRepository::new(&tx);
        deployments.delete(deployment).await?;
        let mut confirmed = deployments
            .get_by_id(deployment)
            .await?
            .expect("the deployment exists");
        assert!(confirmed.confirm_deletion(Utc::now()));
        deployments.update(confirmed).await
    })
    .await
    .expect("the deployment was deleted and confirmed");
}

async fn purge(pool: &PgPool, deployment: DeploymentId) {
    sqlx::query("DELETE FROM deployments WHERE id = $1")
        .bind(deployment.0)
        .execute(pool)
        .await
        .expect("the deployment was purged");
}

async fn disable_plane(pool: &PgPool, id: DataPlaneId) {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx).disable(&id).await
    })
    .await
    .expect("the plane was disabled");
}

async fn fail_plane(pool: &PgPool, id: DataPlaneId) {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterClaims::new(&tx)
            .fail_provisioning(&id, "quota")
            .await
    })
    .await
    .expect("the plane was failed");
}

async fn release(pool: &PgPool, id: DataPlaneId, resource: &ProvisionedResource) {
    with_tx(pool, db_error, async |tx: SharedTx<'_>| {
        PostgresClusterInventory::new(&tx)
            .mark_released(&id, resource)
            .await
    })
    .await
    .expect("the resource was released");
}

#[tokio::test]
async fn a_disabled_exclusive_plane_is_kept_until_its_deployment_is_purged_then_removed_with_a_system_audit_entry()
 {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, deployment) = seed_exclusive_plane(&pool, &account).await;
    let resource = record(&pool, plane, "starter-cluster").await;
    delete_and_confirm(&pool, deployment).await;
    disable_plane(&pool, plane).await;
    release(&pool, plane, &resource).await;

    assert!(removable(&pool).await.is_empty());
    assert!(!remove_released(&pool, plane).await);
    assert!(plane_exists(&pool, plane).await);

    purge(&pool, deployment).await;

    assert_eq!(removable(&pool).await, vec![plane]);
    assert!(remove_released(&pool, plane).await);

    assert!(!plane_exists(&pool, plane).await);
    assert!(!deployment_exists(&pool, deployment).await);
    assert_eq!(removal_entries(&pool, plane).await, 1);
    assert!(removable(&pool).await.is_empty());
    wipe(&pool).await;
}

#[tokio::test]
async fn a_failed_exclusive_plane_of_a_purged_deployment_is_cleaned_up() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, deployment) = seed_exclusive_plane(&pool, &account).await;
    fail_plane(&pool, plane).await;
    delete_and_confirm(&pool, deployment).await;

    assert!(removable(&pool).await.is_empty());

    purge(&pool, deployment).await;

    assert_eq!(removable(&pool).await, vec![plane]);
    assert!(remove_released(&pool, plane).await);
    assert!(!plane_exists(&pool, plane).await);
    wipe(&pool).await;
}

#[tokio::test]
async fn an_exclusive_plane_whose_deployment_row_is_missing_is_removed() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, deployment) = seed_exclusive_plane(&pool, &account).await;
    disable_plane(&pool, plane).await;
    sqlx::query("DELETE FROM deployments WHERE id = $1")
        .bind(deployment.0)
        .execute(&pool)
        .await
        .expect("the deployment was purged");

    assert_eq!(removable(&pool).await, vec![plane]);
    assert!(remove_released(&pool, plane).await);
    assert!(!plane_exists(&pool, plane).await);
    wipe(&pool).await;
}

#[tokio::test]
async fn an_exclusive_plane_whose_deployment_is_not_deleted_is_never_removed() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (failed_build, deployment) = seed_exclusive_plane(&pool, &account).await;
    let (disabled, _) = seed_exclusive_plane(&pool, &account).await;
    fail_plane(&pool, failed_build).await;
    disable_plane(&pool, disabled).await;

    assert!(removable(&pool).await.is_empty());
    assert!(!remove_released(&pool, failed_build).await);
    assert!(!remove_released(&pool, disabled).await);

    assert!(plane_exists(&pool, failed_build).await);
    assert!(plane_exists(&pool, disabled).await);
    assert!(deployment_exists(&pool, deployment).await);
    wipe(&pool).await;
}

#[tokio::test]
async fn an_exclusive_plane_whose_deployment_is_still_deleting_is_not_removed() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, deployment) = seed_exclusive_plane(&pool, &account).await;
    disable_plane(&pool, plane).await;
    with_tx(&pool, db_error, async |tx: SharedTx<'_>| {
        PostgresDeploymentRepository::new(&tx)
            .delete(deployment)
            .await
    })
    .await
    .expect("the deployment was deleted");

    assert!(removable(&pool).await.is_empty());
    assert!(!remove_released(&pool, plane).await);
    assert!(plane_exists(&pool, plane).await);
    wipe(&pool).await;
}

#[tokio::test]
async fn an_exclusive_plane_still_holding_infrastructure_is_kept_for_the_next_pass() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, deployment) = seed_exclusive_plane(&pool, &account).await;
    let resource = record(&pool, plane, "starter-cluster").await;
    delete_and_confirm(&pool, deployment).await;
    purge(&pool, deployment).await;
    disable_plane(&pool, plane).await;

    assert!(removable(&pool).await.is_empty());
    assert!(!remove_released(&pool, plane).await);
    assert!(plane_exists(&pool, plane).await);
    assert_eq!(removal_entries(&pool, plane).await, 0);

    release(&pool, plane, &resource).await;

    assert_eq!(removable(&pool).await, vec![plane]);
    assert!(remove_released(&pool, plane).await);
    wipe(&pool).await;
}

#[tokio::test]
async fn an_active_exclusive_plane_of_a_deleted_deployment_is_not_removed() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let (plane, deployment) = seed_exclusive_plane(&pool, &account).await;
    make_active(&pool, plane).await;
    delete_and_confirm(&pool, deployment).await;

    assert!(removable(&pool).await.is_empty());
    assert!(!remove_released(&pool, plane).await);
    assert!(plane_exists(&pool, plane).await);
    wipe(&pool).await;
}

#[tokio::test]
async fn a_shared_or_customer_plane_is_never_removed_by_the_cleanup() {
    let _serial = COMMITTED.lock().await;
    let Some(pool) = pool().await else { return };
    let account = seed_account(&pool).await;
    let shared_failed = seed_shared_plane(&pool, Some(ClusterBlueprint::Launch)).await;
    let shared_disabled = seed_shared_plane(&pool, Some(ClusterBlueprint::Launch)).await;
    let (customer, customer_deployment) = seed_customer_plane(&pool, &account).await;
    fail_plane(&pool, shared_failed).await;
    disable_plane(&pool, shared_disabled).await;
    delete_and_confirm(&pool, customer_deployment).await;
    disable_plane(&pool, customer).await;

    assert!(removable(&pool).await.is_empty());
    for plane in [shared_failed, shared_disabled, customer] {
        assert!(!remove_released(&pool, plane).await);
        assert!(plane_exists(&pool, plane).await);
    }
    wipe(&pool).await;
}
