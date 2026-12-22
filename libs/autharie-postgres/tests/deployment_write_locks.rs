//! Two writers of one deployment, and two placements on one data plane, over
//! real connections: what keeps them apart is a lock in Postgres.

use std::time::Duration;

use autharie_domain::{
    CoreError,
    dataplane::{
        entities::DataPlane,
        ports::DataPlaneRepository,
        value_objects::{
            Capacity, DataPlaneAllocation, DataPlaneId, DataPlaneMode, DataPlaneStatus,
            DeploymentResources, PlacementPolicy, PlacementRequest, Region,
        },
    },
    deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
        environment::Environment, network::NetworkAccess, ports::DeploymentRepository,
    },
    organisation::OrganisationId,
    user::UserId,
    version::Version,
};
use autharie_persistence::with_tx;
use autharie_postgres::{
    dataplane::PostgresDataPlaneRepository, deployments::PostgresDeploymentRepository,
};
use chrono::Utc;
use sqlx::{PgPool, postgres::PgPoolOptions};
use tokio::{sync::oneshot, time::timeout};
use uuid::Uuid;

const PATIENCE: Duration = Duration::from_millis(400);

async fn pool() -> Option<PgPool> {
    let Some(url) = std::env::var("DATABASE_URL").ok().filter(|u| !u.is_empty()) else {
        assert!(
            std::env::var("REQUIRE_DATABASE_URL").is_err(),
            "REQUIRE_DATABASE_URL is set but DATABASE_URL is not"
        );
        eprintln!("skipped: DATABASE_URL is not set");
        return None;
    };

    Some(
        PgPoolOptions::new()
            .max_connections(3)
            .connect(&url)
            .await
            .expect("DATABASE_URL is set but the database is unreachable"),
    )
}

fn map_err(error: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: error.to_string(),
    }
}

struct Estate {
    pool: PgPool,
    owner: UserId,
    organisation: OrganisationId,
    dataplane: DataPlaneId,
    region: Region,
}

impl Estate {
    async fn new(pool: PgPool, max_deployments: u32) -> Self {
        let owner = UserId(Uuid::new_v4());
        let organisation = OrganisationId(Uuid::new_v4());
        sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'locks', $3)")
            .bind(owner.0)
            .bind(format!("{}@locks.test", owner.0))
            .bind(owner.0.to_string())
            .execute(&pool)
            .await
            .expect("a user");
        sqlx::query(
            "INSERT INTO organisations \
             (id, name, slug, owner_id, status, plan, max_instances, max_users, \
              max_storage_gb, created_at, updated_at) \
             VALUES ($1, 'locks', $2, $3, 'active', 'free', 1, 1, 1, now(), now())",
        )
        .bind(organisation.0)
        .bind(organisation.0.to_string())
        .bind(owner.0)
        .execute(&pool)
        .await
        .expect("an organisation");

        let region = Region::new(format!("locks-{}", organisation.0));
        let mut dataplane = DataPlane::new(
            DataPlaneAllocation::Shared,
            region.clone(),
            Capacity::new(64_000, 131_072, 2_000)
                .and_then(|capacity| capacity.with_max_deployments(max_deployments))
                .expect("a capacity"),
        );
        dataplane.status = DataPlaneStatus::Active;
        with_tx(&pool, map_err, async |tx| {
            let planes = PostgresDataPlaneRepository::new(&tx);
            planes.save(&dataplane).await?;
            planes
                .touch_last_seen(&dataplane.id, Utc::now(), None, None)
                .await
        })
        .await
        .expect("a data plane");

        Self {
            pool,
            owner,
            organisation,
            dataplane: dataplane.id,
            region,
        }
    }

    fn deployment(&self) -> Deployment {
        let at = Utc::now();
        let id = DeploymentId(Uuid::new_v4());
        Deployment {
            topology: Default::default(),
            id,
            organisation_id: self.organisation,
            dataplane_id: self.dataplane,
            name: DeploymentName(format!("locks-{}", id.0)),
            kind: DeploymentKind::Ferriskey,
            version: Version::new(26, 0, 1),
            status: DeploymentStatus::InProgress,
            namespace: format!("locks-{}", id.0),
            environment: Environment::Development,
            offer: None,
            restored_from: None,
            resources: DeploymentResources::DEFAULT,
            created_by: self.owner,
            created_at: at,
            updated_at: at,
            deployed_at: None,
            deleted_at: None,
            auto_upgrade: Default::default(),
            maintenance_window: None,
            network_access: NetworkAccess::Open,
            last_verified_restore_at: None,
            last_restore_drill_seconds: None,
            log_shipping_enabled: false,
            failure_reason: None,
            iam_settings: Default::default(),
            distribution: Default::default(),
        }
    }

    async fn insert(&self) -> DeploymentId {
        let deployment = self.deployment();
        let id = deployment.id;
        with_tx(&self.pool, map_err, async |tx| {
            PostgresDeploymentRepository::new(&tx)
                .insert(deployment)
                .await
        })
        .await
        .expect("a deployment");
        id
    }

    async fn read(&self, id: DeploymentId) -> Result<Option<Deployment>, CoreError> {
        with_tx(&self.pool, map_err, async |tx| {
            PostgresDeploymentRepository::new(&tx).get_by_id(id).await
        })
        .await
    }

    fn request(&self) -> PlacementRequest {
        PlacementRequest {
            region: Some(self.region.clone()),
            organisation_id: self.organisation,
            mode: DataPlaneMode::Shared,
            resources: DeploymentResources::DEFAULT,
            blueprint: None,
            provider: None,
            policy: PlacementPolicy::default(),
            seen_since: Utc::now() - chrono::Duration::seconds(90),
        }
    }

    async fn forget(self) {
        for (statement, id) in [
            (
                "DELETE FROM deployments WHERE organisation_id = $1",
                self.organisation.0,
            ),
            ("DELETE FROM data_planes WHERE id = $1", self.dataplane.0),
            (
                "DELETE FROM organisations WHERE id = $1",
                self.organisation.0,
            ),
            ("DELETE FROM users WHERE id = $1", self.owner.0),
        ] {
            sqlx::query(statement)
                .bind(id)
                .execute(&self.pool)
                .await
                .expect("cleanup");
        }
    }
}

#[tokio::test]
async fn a_report_that_read_before_a_deletion_does_not_undo_it() {
    let Some(pool) = pool().await else { return };
    let estate = Estate::new(pool.clone(), 10).await;
    let id = estate.insert().await;
    let (read_tx, read_rx) = oneshot::channel::<()>();
    let (write_tx, write_rx) = oneshot::channel::<()>();

    let report = tokio::spawn({
        let pool = pool.clone();
        async move {
            with_tx(&pool, map_err, async |tx| {
                let deployments = PostgresDeploymentRepository::new(&tx);
                let mut deployment = deployments
                    .get_for_update(id)
                    .await?
                    .expect("the deployment");
                read_tx.send(()).expect("the test is listening");
                write_rx.await.expect("the test lets go");

                assert!(deployment.confirm_running(Utc::now(), None));
                deployments.update(deployment).await
            })
            .await
        }
    });
    read_rx.await.expect("the report has read");

    let mut deletion = tokio::spawn({
        let pool = pool.clone();
        async move {
            with_tx(&pool, map_err, async |tx| {
                let deployments = PostgresDeploymentRepository::new(&tx);
                deployments.get_for_update(id).await?;
                deployments.delete(id).await
            })
            .await
        }
    });
    let waited = timeout(PATIENCE, &mut deletion).await.is_err();
    let readable = timeout(PATIENCE, estate.read(id)).await.is_ok();
    write_tx.send(()).expect("the report is waiting");
    report.await.expect("it ran").expect("it committed");
    if waited {
        deletion.await.expect("it ran").expect("it committed");
    }
    let settled = estate.read(id).await.expect("a read").expect("the row");
    estate.forget().await;

    assert!(waited, "the deletion did not wait for the report");
    assert!(readable, "a plain read waited for the report");
    assert_eq!(settled.status, DeploymentStatus::Deleting);
    assert!(settled.deleted_at.is_some());
}

#[tokio::test]
async fn the_last_place_of_a_shared_plane_is_given_once() {
    let Some(pool) = pool().await else { return };
    let estate = Estate::new(pool.clone(), 1).await;
    let (found_tx, found_rx) = oneshot::channel::<()>();
    let (insert_tx, insert_rx) = oneshot::channel::<()>();

    let first = tokio::spawn({
        let (pool, request, deployment) = (pool.clone(), estate.request(), estate.deployment());
        async move {
            with_tx(&pool, map_err, async |tx| {
                let found = PostgresDataPlaneRepository::new(&tx)
                    .find_available(request)
                    .await?;
                found_tx.send(()).expect("the test is listening");
                insert_rx.await.expect("the test lets go");

                PostgresDeploymentRepository::new(&tx)
                    .insert(deployment)
                    .await?;
                Ok(found.is_some())
            })
            .await
        }
    });
    found_rx.await.expect("the first has found the plane");

    let mut second = tokio::spawn({
        let (pool, request) = (pool.clone(), estate.request());
        async move {
            with_tx(&pool, map_err, async |tx| {
                PostgresDataPlaneRepository::new(&tx)
                    .find_available(request)
                    .await
            })
            .await
        }
    });
    let early = timeout(PATIENCE, &mut second).await;
    insert_tx.send(()).expect("the first is waiting");
    let first = first.await.expect("it ran").expect("it committed");
    let second = match early {
        Ok(answered) => answered,
        Err(_) => second.await,
    }
    .expect("it ran")
    .expect("it answered");
    estate.forget().await;

    assert!(first, "the first found no plane");
    assert!(second.is_none(), "the last place was given twice");
}
