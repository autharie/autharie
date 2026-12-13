use autharie_domain::{
    CoreError,
    billing::{
        BillingUnit, Money, NewOffer, OfferVisibility, TierCode, TierLimits, ports::TierRepository,
    },
    dataplane::{
        access::{AllowedOrganisations, DataPlaneAccessRepository},
        blueprint::ClusterBlueprint,
        cloud_provider::Provider,
        entities::DataPlane,
        ports::DataPlaneRepository,
        shape::ClusterShape,
        value_objects::{
            Capacity, DataPlaneAllocation, DataPlaneId, DataPlaneMode, DataPlaneStatus,
            DeploymentResources, PlacementPolicy, PlacementRequest, Region,
        },
    },
    deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
        ports::DeploymentRepository,
    },
    offers::Offer,
    organisation::OrganisationId,
    user::UserId,
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::{
    billing::PostgresTierRepository,
    dataplane::{PostgresDataPlaneAccessRepository, PostgresDataPlaneRepository},
    deployments::PostgresDeploymentRepository,
};
use chrono::{Duration, Utc};
use uuid::Uuid;

mod support;
use support::pool;

const AMSTERDAM: &str = "nl-ams";
const PARIS: &str = "fr-par";

fn failed(error: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: error.to_string(),
    }
}

async fn shared_plane(
    tx: &SharedTx<'_>,
    region: &str,
    blueprint: Option<ClusterBlueprint>,
    max_deployments: Option<u32>,
) -> Result<DataPlane, CoreError> {
    let dataplanes = PostgresDataPlaneRepository::new(tx);
    let mut capacity = Capacity::new(64_000, 131_072, 2_000)?;
    if let Some(max) = max_deployments {
        capacity = capacity.with_max_deployments(max)?;
    }

    let mut plane = match blueprint {
        Some(blueprint) => DataPlane::to_build(
            DataPlaneAllocation::Shared,
            Region::new(region),
            capacity,
            blueprint,
            ClusterShape::new("DEV1-M", 2, 2, 40).expect("a shape"),
        ),
        None => DataPlane::new(DataPlaneAllocation::Shared, Region::new(region), capacity),
    };
    plane.status = DataPlaneStatus::Active;
    dataplanes.save(&plane).await?;
    dataplanes
        .touch_last_seen(&plane.id, Utc::now(), None, None)
        .await?;

    Ok(plane)
}

async fn only(tx: &SharedTx<'_>, kept: &[DataPlaneId]) -> Result<(), CoreError> {
    let kept: Vec<Uuid> = kept.iter().map(|id| id.0).collect();
    let mut guard = tx.lock().await;
    sqlx::query(
        "UPDATE data_planes SET status = CASE WHEN id = ANY($1) THEN 'active' ELSE 'draining' END",
    )
    .bind(&kept)
    .execute(&mut ***guard)
    .await
    .map_err(failed)?;

    Ok(())
}

async fn organisation(tx: &SharedTx<'_>) -> Result<(UserId, OrganisationId), CoreError> {
    let user = UserId(Uuid::new_v4());
    let organisation = OrganisationId(Uuid::new_v4());
    let mut guard = tx.lock().await;

    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'stock', $3)")
        .bind(user.0)
        .bind(format!("{}@stock.test", user.0))
        .bind(user.0.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(failed)?;
    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'stock', $2, $3, 'active', 'free', 100, 1, 1, now(), now())",
    )
    .bind(organisation.0)
    .bind(organisation.0.to_string())
    .bind(user.0)
    .execute(&mut ***guard)
    .await
    .map_err(failed)?;

    Ok((user, organisation))
}

fn request(
    organisation: OrganisationId,
    region: Option<&str>,
    blueprint: Option<ClusterBlueprint>,
) -> PlacementRequest {
    PlacementRequest {
        region: region.map(Region::new),
        organisation_id: organisation,
        mode: DataPlaneMode::Shared,
        resources: DeploymentResources::DEFAULT,
        blueprint,
        provider: None,
        policy: PlacementPolicy::default(),
        seen_since: Utc::now() - Duration::seconds(90),
    }
}

fn hosted(plane: DataPlaneId, organisation: OrganisationId, created_by: UserId) -> Deployment {
    let at = Utc::now();
    let id = DeploymentId(Uuid::new_v4());

    Deployment {
        topology: Default::default(),
        id,
        organisation_id: organisation,
        dataplane_id: plane,
        name: DeploymentName(format!("d{}", id.0.simple())),
        kind: DeploymentKind::Ferriskey,
        version: autharie_domain::version::Version::new(26, 0, 1),
        status: DeploymentStatus::Successful,
        namespace: format!("offer-placement-{}", id.0),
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

/// @spec-oplace-3
#[tokio::test]
async fn a_free_plane_in_another_region_takes_a_deployment_that_names_no_region() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<Option<DataPlaneId>, CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let (_, organisation) = organisation(&tx).await?;
        let free = shared_plane(&tx, AMSTERDAM, None, None).await?;
        only(&tx, &[free.id]).await?;

        Ok(PostgresDataPlaneRepository::new(&tx)
            .find_available(request(organisation, None, None))
            .await?
            .map(|plane| plane.id)
            .filter(|id| *id == free.id))
    })
    .await;

    assert!(result.expect("the transaction").is_some());
}

/// @spec-oplace-4
#[tokio::test]
async fn a_launch_plane_never_takes_a_free_deployment() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<bool, CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let (_, organisation) = organisation(&tx).await?;
        let launch = shared_plane(&tx, AMSTERDAM, Some(ClusterBlueprint::Launch), None).await?;
        only(&tx, &[launch.id]).await?;

        Ok(PostgresDataPlaneRepository::new(&tx)
            .find_available(request(organisation, None, None))
            .await?
            .is_none())
    })
    .await;

    assert!(result.expect("the transaction"));
}

/// @spec-oplace-5
#[tokio::test]
async fn a_launch_deployment_goes_to_the_launch_plane_and_a_free_one_to_the_free_plane() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(bool, bool), CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let (_, organisation) = organisation(&tx).await?;
        let free = shared_plane(&tx, AMSTERDAM, None, None).await?;
        let launch = shared_plane(&tx, AMSTERDAM, Some(ClusterBlueprint::Launch), None).await?;
        only(&tx, &[free.id, launch.id]).await?;

        let mut launch_always_on_launch = true;
        let mut free_always_on_free = true;
        for _ in 0..4 {
            launch_always_on_launch &= planes
                .find_available(request(organisation, None, Some(ClusterBlueprint::Launch)))
                .await?
                .is_some_and(|plane| plane.id == launch.id);
            free_always_on_free &= planes
                .find_available(request(organisation, None, None))
                .await?
                .is_some_and(|plane| plane.id == free.id);
        }

        Ok((launch_always_on_launch, free_always_on_free))
    })
    .await;

    assert_eq!(result.expect("the transaction"), (true, true));
}

/// @spec-oplace-6
#[tokio::test]
async fn a_launch_plane_limited_to_another_organisation_is_not_stock() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(bool, bool), CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let access = PostgresDataPlaneAccessRepository::new(&tx);
        let (_, listed) = organisation(&tx).await?;
        let (_, other) = organisation(&tx).await?;
        let launch = shared_plane(&tx, AMSTERDAM, Some(ClusterBlueprint::Launch), None).await?;
        only(&tx, &[launch.id]).await?;
        access
            .replace(
                &launch.id,
                &AllowedOrganisations::new(vec![listed]).expect("a list"),
            )
            .await?;

        Ok((
            planes
                .find_available(request(other, None, Some(ClusterBlueprint::Launch)))
                .await?
                .is_none(),
            planes
                .find_available(request(listed, None, Some(ClusterBlueprint::Launch)))
                .await?
                .is_some(),
        ))
    })
    .await;

    assert_eq!(result.expect("the transaction"), (true, true));
}

/// @spec-oplace-7
#[tokio::test]
async fn a_launch_plane_at_its_deployment_limit_is_not_stock() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(bool, bool), CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let deployments = PostgresDeploymentRepository::new(&tx);
        let (user, organisation) = organisation(&tx).await?;
        let launch = shared_plane(&tx, AMSTERDAM, Some(ClusterBlueprint::Launch), Some(1)).await?;
        only(&tx, &[launch.id]).await?;

        let before = planes
            .find_available(request(organisation, None, Some(ClusterBlueprint::Launch)))
            .await?
            .is_some();
        deployments
            .insert(hosted(launch.id, organisation, user))
            .await?;
        let after = planes
            .find_available(request(organisation, None, Some(ClusterBlueprint::Launch)))
            .await?
            .is_none();

        Ok((before, after))
    })
    .await;

    assert_eq!(result.expect("the transaction"), (true, true));
}

/// @spec-oplace-10
#[tokio::test]
async fn a_pinned_region_is_not_served_by_a_plane_elsewhere() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(bool, bool), CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let (_, organisation) = organisation(&tx).await?;
        let free = shared_plane(&tx, AMSTERDAM, None, None).await?;
        only(&tx, &[free.id]).await?;

        Ok((
            planes
                .find_available(request(organisation, Some(PARIS), None))
                .await?
                .is_none(),
            planes
                .find_available(request(organisation, Some(AMSTERDAM), None))
                .await?
                .is_some(),
        ))
    })
    .await;

    assert_eq!(result.expect("the transaction"), (true, true));
}

/// @spec-oplace-1
#[tokio::test]
async fn a_stored_offer_holds_no_data_plane() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(OfferVisibility, bool), CoreError> =
        in_scratch_tx(&pool, failed, async |tx| {
            let tiers = PostgresTierRepository::new(&tx);
            let code = TierCode::parse(&format!("placed-{}", Uuid::new_v4().simple()))
                .map_err(CoreError::from)?;
            let tier = NewOffer {
                code: code.clone(),
                name: "Placed".to_string(),
                description: None,
                price: Money::from_minor(1000),
                vat_rate_bp: 0,
                unit: BillingUnit::PerDeploymentMonth,
                limits: TierLimits::default(),
                profile: Offer::Free,
                availability: OfferVisibility::Available,
            }
            .into_tier()
            .map_err(CoreError::from)?;
            tiers.insert(&tier).await?;
            let stored = tiers.find(&code).await?.expect("the offer");

            let mut guard = tx.lock().await;
            let table: Option<String> =
                sqlx::query_scalar("SELECT to_regclass('billing_tier_data_planes')::text")
                    .fetch_one(&mut ***guard)
                    .await
                    .map_err(failed)?;

            Ok((stored.availability, table.is_none()))
        })
        .await;

    assert_eq!(
        result.expect("the transaction"),
        (OfferVisibility::Available, true)
    );
}

/// @spec-oplace-11
#[tokio::test]
async fn the_migration_drops_the_table_and_leaves_the_tier_as_it_was() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(bool, bool, i64), CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let tiers = PostgresTierRepository::new(&tx);
        let free = shared_plane(&tx, AMSTERDAM, None, None).await?;
        let code = TierCode::parse(&format!("migrated-{}", Uuid::new_v4().simple()))
            .map_err(CoreError::from)?;
        let tier = NewOffer {
            code: code.clone(),
            name: "Migrated".to_string(),
            description: None,
            price: Money::from_minor(1000),
            vat_rate_bp: 0,
            unit: BillingUnit::PerDeploymentMonth,
            limits: TierLimits::default(),
            profile: Offer::Free,
            availability: OfferVisibility::Available,
        }
        .into_tier()
        .map_err(CoreError::from)?;
        tiers.insert(&tier).await?;

        let mut guard = tx.lock().await;
        sqlx::raw_sql(include_str!(
            "../../autharie-core/migrations/20261231000003_drop_offer_data_planes.down.sql"
        ))
        .execute(&mut ***guard)
        .await
        .map_err(failed)?;
        sqlx::query("INSERT INTO billing_tier_data_planes (tier_code, data_plane_id) VALUES ($1, $2)")
            .bind(code.as_str())
            .bind(free.id.0)
            .execute(&mut ***guard)
            .await
            .map_err(failed)?;
        sqlx::raw_sql(include_str!(
            "../../autharie-core/migrations/20261231000003_drop_offer_data_planes.up.sql"
        ))
        .execute(&mut ***guard)
        .await
        .map_err(failed)?;

        let table: Option<String> =
            sqlx::query_scalar("SELECT to_regclass('billing_tier_data_planes')::text")
                .fetch_one(&mut ***guard)
                .await
                .map_err(failed)?;
        let kept: i64 =
            sqlx::query_scalar("SELECT count(*) FROM billing_tiers WHERE code = $1 AND name = 'Migrated' AND availability = 'available'")
                .bind(code.as_str())
                .fetch_one(&mut ***guard)
                .await
                .map_err(failed)?;
        let plane_kept: i64 = sqlx::query_scalar("SELECT count(*) FROM data_planes WHERE id = $1")
            .bind(free.id.0)
            .fetch_one(&mut ***guard)
            .await
            .map_err(failed)?;

        Ok((table.is_none(), kept == 1, plane_kept))
    })
    .await;

    assert_eq!(result.expect("the transaction"), (true, true, 1));
}

fn scaleway(request: PlacementRequest) -> PlacementRequest {
    PlacementRequest {
        provider: Some(Provider::Scaleway),
        ..request
    }
}

async fn full_plane(
    tx: &SharedTx<'_>,
    region: &str,
    blueprint: Option<ClusterBlueprint>,
    organisation: OrganisationId,
    user: UserId,
) -> Result<DataPlane, CoreError> {
    let plane = shared_plane(tx, region, blueprint, Some(1)).await?;
    PostgresDeploymentRepository::new(tx)
        .insert(hosted(plane.id, organisation, user))
        .await?;

    Ok(plane)
}

/// @spec-oplace-13
#[tokio::test]
async fn a_chosen_provider_and_region_find_the_plane_that_has_room_there() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(Option<DataPlaneId>, DataPlaneId), CoreError> =
        in_scratch_tx(&pool, failed, async |tx| {
            let planes = PostgresDataPlaneRepository::new(&tx);
            let (_, organisation) = organisation(&tx).await?;
            let amsterdam = shared_plane(&tx, AMSTERDAM, None, None).await?;
            let paris = shared_plane(&tx, PARIS, None, None).await?;
            only(&tx, &[amsterdam.id, paris.id]).await?;

            Ok((
                planes
                    .find_available(scaleway(request(organisation, Some(AMSTERDAM), None)))
                    .await?
                    .map(|plane| plane.id),
                amsterdam.id,
            ))
        })
        .await;

    let (found, amsterdam) = result.expect("the transaction");
    assert_eq!(found, Some(amsterdam));
}

/// @spec-oplace-14
#[tokio::test]
async fn a_full_region_is_out_of_stock_even_when_another_region_has_room() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(bool, bool), CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let (user, organisation) = organisation(&tx).await?;
        let paris = full_plane(&tx, PARIS, None, organisation, user).await?;
        let amsterdam = shared_plane(&tx, AMSTERDAM, None, None).await?;
        only(&tx, &[paris.id, amsterdam.id]).await?;

        Ok((
            planes
                .find_available(scaleway(request(organisation, Some(PARIS), None)))
                .await?
                .is_none(),
            planes
                .find_available(request(organisation, None, None))
                .await?
                .is_some_and(|plane| plane.id == amsterdam.id),
        ))
    })
    .await;

    assert_eq!(result.expect("the transaction"), (true, true));
}

/// @spec-oplace-17
#[tokio::test]
async fn the_locations_of_an_offer_say_which_regions_have_room() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<Vec<(String, bool)>, CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let (user, organisation) = organisation(&tx).await?;
        let paris = full_plane(&tx, PARIS, None, organisation, user).await?;
        let amsterdam = shared_plane(&tx, AMSTERDAM, None, None).await?;
        let launch = shared_plane(&tx, "pl-waw", Some(ClusterBlueprint::Launch), None).await?;
        only(&tx, &[paris.id, amsterdam.id, launch.id]).await?;

        Ok(planes
            .shared_locations(request(organisation, None, None))
            .await?
            .into_iter()
            .map(|location| (location.region.as_str().to_string(), location.has_room))
            .collect())
    })
    .await;

    assert_eq!(
        result.expect("the transaction"),
        vec![(PARIS.to_string(), false), (AMSTERDAM.to_string(), true)]
    );
}

/// @spec-oplace-18
#[tokio::test]
async fn a_launch_plane_limited_to_another_organisation_is_not_a_location() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(usize, usize), CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let planes = PostgresDataPlaneRepository::new(&tx);
        let access = PostgresDataPlaneAccessRepository::new(&tx);
        let (_, listed) = organisation(&tx).await?;
        let (_, other) = organisation(&tx).await?;
        let launch = shared_plane(&tx, AMSTERDAM, Some(ClusterBlueprint::Launch), None).await?;
        only(&tx, &[launch.id]).await?;
        access
            .replace(
                &launch.id,
                &AllowedOrganisations::new(vec![listed]).expect("a list"),
            )
            .await?;

        let for_other = planes
            .shared_locations(request(other, None, Some(ClusterBlueprint::Launch)))
            .await?;
        let for_listed = planes
            .shared_locations(request(listed, None, Some(ClusterBlueprint::Launch)))
            .await?;

        Ok((for_other.len(), for_listed.len()))
    })
    .await;

    assert_eq!(result.expect("the transaction"), (0, 1));
}

/// @spec-oplace-20
#[tokio::test]
async fn the_provider_migration_gives_every_existing_plane_scaleway() {
    let Some(pool) = pool().await else {
        return;
    };

    let result: Result<(String, bool), CoreError> = in_scratch_tx(&pool, failed, async |tx| {
        let mut guard = tx.lock().await;
        sqlx::raw_sql(include_str!(
            "../../autharie-core/migrations/20261231000004_dataplane_provider.down.sql"
        ))
        .execute(&mut ***guard)
        .await
        .map_err(failed)?;
        let id = Uuid::new_v4();
        sqlx::query(
            "INSERT INTO data_planes \
             (id, mode, region, status, capacity_cpu_millis, capacity_memory_mib, \
              capacity_storage_gib, created_at, updated_at) \
             VALUES ($1, 'shared', 'migrated-region', 'active', 1, 1, 1, now(), now())",
        )
        .bind(id)
        .execute(&mut ***guard)
        .await
        .map_err(failed)?;
        sqlx::raw_sql(include_str!(
            "../../autharie-core/migrations/20261231000004_dataplane_provider.up.sql"
        ))
        .execute(&mut ***guard)
        .await
        .map_err(failed)?;

        let provider: String = sqlx::query_scalar("SELECT provider FROM data_planes WHERE id = $1")
            .bind(id)
            .fetch_one(&mut ***guard)
            .await
            .map_err(failed)?;
        let refused = sqlx::query("UPDATE data_planes SET provider = 'aws' WHERE id = $1")
            .bind(id)
            .execute(&mut ***guard)
            .await
            .is_err();

        Ok((provider, refused))
    })
    .await;

    assert_eq!(
        result.expect("the transaction"),
        ("scaleway".to_string(), true)
    );
}
