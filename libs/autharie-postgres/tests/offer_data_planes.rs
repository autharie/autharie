//! The data planes an offer names, against a real Postgres: what is stored with the
//! offer, what the check accepts, and how placement stays inside them.
//!
//! Runs only when `DATABASE_URL` is set. See `heartbeat_activates.rs`.

use autharie_domain::{
    CoreError,
    billing::{
        BillingUnit, Money, NewOffer, OfferVisibility, TierCode, TierLimits, ports::TierRepository,
    },
    dataplane::{
        entities::DataPlane,
        ports::DataPlaneRepository,
        value_objects::{
            Capacity, DataPlaneAllocation, DataPlaneId, DataPlaneMode, DataPlaneStatus,
            DeploymentResources, PlacementPolicy, PlacementRequest, Region,
        },
    },
    deployments::{DeploymentId, ports::DeploymentRepository},
    offers::Offer,
    organisation::OrganisationId,
    user::UserId,
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::{
    billing::PostgresTierRepository, dataplane::PostgresDataPlaneRepository,
    deployments::PostgresDeploymentRepository,
};
use chrono::{Duration, Utc};
use uuid::Uuid;

mod support;
use support::pool;

const REGION: &str = "offer-data-planes-test";

fn failed(error: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: error.to_string(),
    }
}

async fn shared_plane(
    dataplanes: &PostgresDataPlaneRepository<'_>,
    max_deployments: Option<u32>,
) -> Result<DataPlane, CoreError> {
    let mut capacity = Capacity::new(64_000, 131_072, 2_000)?;
    if let Some(max) = max_deployments {
        capacity = capacity.with_max_deployments(max)?;
    }

    let mut plane = DataPlane::new(DataPlaneAllocation::Shared, Region::new(REGION), capacity);
    plane.status = DataPlaneStatus::Active;
    dataplanes.save(&plane).await?;
    dataplanes
        .touch_last_seen(&plane.id, Utc::now(), None, None)
        .await?;

    Ok(plane)
}

async fn organisation(tx: &SharedTx<'_>) -> Result<(UserId, OrganisationId), CoreError> {
    let user = UserId(Uuid::new_v4());
    let organisation = OrganisationId(Uuid::new_v4());
    let mut guard = tx.lock().await;

    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'planes', $3)")
        .bind(user.0)
        .bind(format!("{}@planes.test", user.0))
        .bind(user.0.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(failed)?;
    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'planes', $2, $3, 'active', 'free', 1, 1, 1, now(), now())",
    )
    .bind(organisation.0)
    .bind(organisation.0.to_string())
    .bind(user.0)
    .execute(&mut ***guard)
    .await
    .map_err(failed)?;

    Ok((user, organisation))
}

fn request(organisation: OrganisationId, candidates: Vec<DataPlaneId>) -> PlacementRequest {
    PlacementRequest {
        region: None,
        organisation_id: organisation,
        mode: DataPlaneMode::Shared,
        resources: DeploymentResources::DEFAULT,
        candidates,
        policy: PlacementPolicy::default(),
        seen_since: Utc::now() - Duration::seconds(90),
    }
}

/// @offer-data-planes-A3
#[tokio::test]
async fn placement_picks_among_the_planes_of_the_offer_the_one_with_room() {
    let Some(pool) = pool().await else {
        eprintln!("skipped: DATABASE_URL is not set");
        return;
    };

    let result: Result<(bool, Option<DataPlaneId>, Option<DataPlaneId>), CoreError> =
        in_scratch_tx(&pool, failed, async |tx| {
            let dataplanes = PostgresDataPlaneRepository::new(&tx);
            let deployments = PostgresDeploymentRepository::new(&tx);
            let (_, organisation) = organisation(&tx).await?;

            let full = shared_plane(&dataplanes, Some(1)).await?;
            let roomy = shared_plane(&dataplanes, None).await?;
            let (user, _) = organisation_user(&tx).await?;
            deployments
                .insert(placed(full.id, organisation, user))
                .await?;

            let only_the_full_one = dataplanes
                .find_available(request(organisation, vec![full.id]))
                .await?;
            let both = dataplanes
                .find_available(request(organisation, vec![full.id, roomy.id]))
                .await?;
            let only_the_roomy_one = dataplanes
                .find_available(request(organisation, vec![roomy.id]))
                .await?;

            Ok((
                only_the_full_one.is_none(),
                both.map(|plane| plane.id).filter(|id| *id == roomy.id),
                only_the_roomy_one
                    .map(|plane| plane.id)
                    .filter(|id| *id == roomy.id),
            ))
        })
        .await;

    let (full_alone_is_refused, both_choose_the_roomy_one, roomy_alone) =
        result.expect("the transaction committed");

    assert!(full_alone_is_refused, "a full plane is not handed back");
    assert!(
        both_choose_the_roomy_one.is_some(),
        "the one with room wins"
    );
    assert!(roomy_alone.is_some());
}

async fn organisation_user(tx: &SharedTx<'_>) -> Result<(UserId, ()), CoreError> {
    let user = UserId(Uuid::new_v4());
    let mut guard = tx.lock().await;
    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'owner', $3)")
        .bind(user.0)
        .bind(format!("{}@owner.test", user.0))
        .bind(user.0.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(failed)?;

    Ok((user, ()))
}

fn placed(
    dataplane_id: DataPlaneId,
    organisation_id: OrganisationId,
    created_by: UserId,
) -> autharie_domain::deployments::Deployment {
    use autharie_domain::deployments::{
        Deployment, DeploymentKind, DeploymentName, DeploymentStatus,
    };

    let at = Utc::now();

    Deployment {
        topology: Default::default(),
        id: DeploymentId(Uuid::new_v4()),
        organisation_id,
        dataplane_id,
        name: DeploymentName("planes".to_string()),
        kind: DeploymentKind::Ferriskey,
        version: autharie_domain::version::Version::new(26, 0, 1),
        status: DeploymentStatus::Successful,
        namespace: format!("offer-data-planes-test-{}", Uuid::new_v4()),
        environment: autharie_domain::deployments::environment::Environment::Development,
        offer: None,
        restored_from: None,
        resources: DeploymentResources::DEFAULT,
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

/// @offer-data-planes-A4
#[tokio::test]
async fn the_planes_of_an_offer_are_stored_replaced_and_checked() {
    let Some(pool) = pool().await else {
        eprintln!("skipped: DATABASE_URL is not set");
        return;
    };

    let result: Result<(usize, usize, bool, bool, bool), CoreError> =
        in_scratch_tx(&pool, failed, async |tx| {
            let dataplanes = PostgresDataPlaneRepository::new(&tx);
            let tiers = PostgresTierRepository::new(&tx);

            let first = shared_plane(&dataplanes, None).await?;
            let second = shared_plane(&dataplanes, None).await?;
            let code = TierCode::parse(&format!("planes-{}", Uuid::new_v4().simple()))
                .map_err(CoreError::from)?;

            let mut tier = NewOffer {
                code: code.clone(),
                name: "Planes".to_string(),
                description: None,
                price: Money::from_minor(1000),
                vat_rate_bp: 0,
                unit: BillingUnit::PerDeploymentMonth,
                data_planes: vec![first.id, second.id],
                limits: TierLimits::default(),
                profile: Offer::Free,
                availability: OfferVisibility::Available,
            }
            .into_tier()
            .map_err(CoreError::from)?;
            tiers.insert(&tier).await?;
            let stored = tiers.find(&code).await?.expect("the offer");

            tier.data_planes = vec![second.id];
            tiers.update(&tier).await?;
            let replaced = tiers.find(&code).await?.expect("the offer");

            let both_shared = tiers.all_shared_data_planes(&[first.id, second.id]).await?;
            let unknown = tiers
                .all_shared_data_planes(&[first.id, DataPlaneId(Uuid::new_v4())])
                .await?;
            let listed = tiers
                .list()
                .await?
                .into_iter()
                .any(|listed| listed.code == code && listed.data_planes == vec![second.id]);

            Ok((
                stored.data_planes.len(),
                replaced.data_planes.len(),
                both_shared,
                unknown,
                listed,
            ))
        })
        .await;

    let (stored, replaced, both_shared, unknown, listed) =
        result.expect("the transaction committed");

    assert_eq!(stored, 2);
    assert_eq!(replaced, 1, "an update replaces the planes");
    assert!(both_shared);
    assert!(!unknown, "a plane that does not exist is refused");
    assert!(listed, "the list carries the planes too");
}
