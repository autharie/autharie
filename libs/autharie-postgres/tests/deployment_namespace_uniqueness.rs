//! Two live deployments cannot hold one hostname (#184), checked against a
//! real Postgres rather than a mock.
//!
//! The rule lives in a partial unique index on `(hostname_slug)
//! WHERE deleted_at IS NULL` -- SQL, not a service-level
//! check -- so this is the shape of logic that has to meet the real engine.
//! See `heartbeat_activates.rs` for why these skip without `DATABASE_URL`.

use autharie_domain::{
    CoreError,
    dataplane::{
        ports::DataPlaneRepository,
        value_objects::{Capacity, DataPlaneAllocation, DataPlaneStatus, Region},
    },
    deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
        ports::DeploymentRepository,
    },
    organisation::OrganisationId,
    user::UserId,
};
use autharie_postgres::{
    dataplane::PostgresDataPlaneRepository, deployments::PostgresDeploymentRepository,
};
use chrono::Utc;
use uuid::Uuid;

use autharie_persistence::in_scratch_tx;

mod support;
use support::pool;

const TEST_REGION: &str = "deployment-namespace-uniqueness-test";

async fn seed_organisation(
    tx: &autharie_persistence::SharedTx<'_>,
    label: &str,
) -> Result<(UserId, OrganisationId), CoreError> {
    let user_id = UserId(Uuid::new_v4());
    let organisation_id = OrganisationId(Uuid::new_v4());

    let mut guard = tx.lock().await;
    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'bound', $3)")
        .bind(user_id.0)
        .bind(format!("{}@bound.test", user_id.0))
        .bind(user_id.0.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(|e| CoreError::DatabaseError {
            message: e.to_string(),
        })?;

    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, $2, $3, $4, 'active', 'free', 100, 100, 100, now(), now())",
    )
    .bind(organisation_id.0)
    .bind(label)
    .bind(format!("{label}-{}", organisation_id.0))
    .bind(user_id.0)
    .execute(&mut ***guard)
    .await
    .map_err(|e| CoreError::DatabaseError {
        message: e.to_string(),
    })?;

    Ok((user_id, organisation_id))
}

async fn seed_dataplane(tx: &autharie_persistence::SharedTx<'_>) -> Result<Uuid, CoreError> {
    let dataplanes = PostgresDataPlaneRepository::new(tx);

    let mut dataplane = autharie_domain::dataplane::entities::DataPlane::new(
        DataPlaneAllocation::Shared,
        Region::new(TEST_REGION),
        Capacity::new(64_000, 131_072, 2_000).expect("non-zero capacity"),
    );
    dataplane.status = DataPlaneStatus::Active;
    dataplanes.save(&dataplane).await?;

    Ok(dataplane.id.0)
}

fn deployment(
    organisation_id: OrganisationId,
    dataplane_id: Uuid,
    created_by: UserId,
    name: &str,
    namespace: &str,
) -> Deployment {
    let at = Utc::now();

    Deployment {
        topology: Default::default(),
        id: DeploymentId(Uuid::new_v4()),
        organisation_id,
        dataplane_id: autharie_domain::dataplane::value_objects::DataPlaneId(dataplane_id),
        name: DeploymentName(name.to_string()),
        kind: DeploymentKind::Ferriskey,
        version: autharie_domain::version::Version::new(26, 0, 1),
        status: DeploymentStatus::Successful,
        namespace: namespace.to_string(),
        environment: autharie_domain::deployments::environment::Environment::Development,
        offer: None,
        restored_from: None,
        resources: autharie_domain::dataplane::value_objects::DeploymentResources::DEFAULT,
        created_by,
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
        distribution: Default::default(),
    }
}

#[tokio::test]
async fn two_live_deployments_cannot_hold_the_same_namespace() {
    let Some(pool) = pool().await else {
        eprintln!("skipped: DATABASE_URL is not set");
        return;
    };

    let result: Result<bool, CoreError> = in_scratch_tx(
        &pool,
        |e| CoreError::DatabaseError {
            message: e.to_string(),
        },
        async |tx| {
            let dataplane_id = seed_dataplane(&tx).await?;
            let (mine_user, mine_org) = seed_organisation(&tx, "acme").await?;
            let (theirs_user, theirs_org) = seed_organisation(&tx, "acme-corp").await?;
            let deployments = PostgresDeploymentRepository::new(&tx);

            deployments
                .insert(deployment(
                    mine_org,
                    dataplane_id,
                    mine_user,
                    "namespace-uniqueness-corp-prod",
                    "acme-corp-prod",
                ))
                .await?;

            let collision = deployments
                .insert(deployment(
                    theirs_org,
                    dataplane_id,
                    theirs_user,
                    "namespace-uniqueness-prod",
                    "acme-corp-prod",
                ))
                .await;

            Ok(collision.is_err())
        },
    )
    .await;

    assert!(
        result.expect("the transaction committed"),
        "a second live deployment in the same namespace must be refused"
    );
}

#[tokio::test]
async fn a_deleted_deployment_does_not_hold_its_namespace() {
    let Some(pool) = pool().await else {
        eprintln!("skipped: DATABASE_URL is not set");
        return;
    };

    let result: Result<(), CoreError> = in_scratch_tx(
        &pool,
        |e| CoreError::DatabaseError {
            message: e.to_string(),
        },
        async |tx| {
            let dataplane_id = seed_dataplane(&tx).await?;
            let (user_id, organisation_id) = seed_organisation(&tx, "acme").await?;
            let deployments = PostgresDeploymentRepository::new(&tx);

            let first = deployment(
                organisation_id,
                dataplane_id,
                user_id,
                "namespace-uniqueness-demo",
                "acme-demo",
            );
            deployments.insert(first.clone()).await?;
            deployments.delete(first.id).await?;

            deployments
                .insert(deployment(
                    organisation_id,
                    dataplane_id,
                    user_id,
                    "namespace-uniqueness-demo",
                    "acme-demo",
                ))
                .await?;

            Ok(())
        },
    )
    .await;

    result.expect("a deleted deployment's namespace does not block a live one");
}
