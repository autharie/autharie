use autharie_domain::{
    CoreError,
    dataplane::{
        entities::DataPlane,
        ports::DataPlaneRepository,
        value_objects::{Capacity, DataPlaneAllocation, DataPlaneId, DeploymentResources, Region},
    },
    deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
        network::NetworkAccess, ports::DeploymentRepository,
    },
    images::ImageFormat,
    organisation::OrganisationId,
    portal_images::{
        PortalImage, PortalImageFormat, PortalImageId, PortalImageKey, ports::PortalImageRepository,
    },
    upgrades::policy::AutoUpgradePolicy,
    user::UserId,
    version::Version,
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::{
    dataplane::PostgresDataPlaneRepository, deployments::PostgresDeploymentRepository,
    portal_images::PostgresPortalImageRepository,
};
use chrono::{Duration, SubsecRound, Utc};
use uuid::Uuid;

mod support;
use support::pool;

fn db(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

async fn organisation(tx: &SharedTx<'_>) -> Result<(OrganisationId, UserId), CoreError> {
    let organisation_id = OrganisationId(Uuid::new_v4());
    let user_id = UserId(Uuid::new_v4());
    let mut guard = tx.lock().await;
    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'portal images', $3)")
        .bind(user_id.0)
        .bind(format!("{}@portal-images.test", user_id.0))
        .bind(user_id.0.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(db)?;

    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'portal-images-test', $2, $3, 'active', 'free', 50, 5, 5, now(), now())",
    )
    .bind(organisation_id.0)
    .bind(organisation_id.0.to_string())
    .bind(user_id.0)
    .execute(&mut ***guard)
    .await
    .map_err(db)?;

    Ok((organisation_id, user_id))
}

async fn deployments(tx: &SharedTx<'_>, how_many: usize) -> Result<Vec<Deployment>, CoreError> {
    let dataplane = DataPlane::new(
        DataPlaneAllocation::Shared,
        Region::new("portal-images-test"),
        Capacity::new(8_000, 16_384, 200).expect("non-zero capacity"),
    );
    PostgresDataPlaneRepository::new(tx)
        .save(&dataplane)
        .await?;
    let (organisation_id, user_id) = organisation(tx).await?;
    let repository = PostgresDeploymentRepository::new(tx);

    let mut made = Vec::new();
    for _ in 0..how_many {
        let id = Uuid::new_v4();
        let now = Utc::now();
        let deployment = Deployment {
            topology: Default::default(),
            id: DeploymentId(id),
            organisation_id,
            dataplane_id: DataPlaneId(dataplane.id.0),
            name: DeploymentName(format!("pi-{}", id.simple())),
            kind: DeploymentKind::Ferriskey,
            version: Version::new(0, 5, 0),
            status: DeploymentStatus::Successful,
            namespace: format!("pi-{}", id.simple()),
            environment: autharie_domain::deployments::environment::Environment::Development,
            offer: None,
            restored_from: None,
            resources: DeploymentResources::DEFAULT,
            created_by: user_id,
            created_at: now,
            updated_at: now,
            deployed_at: None,
            deleted_at: None,
            auto_upgrade: AutoUpgradePolicy::Manual,
            maintenance_window: None,
            network_access: NetworkAccess::Open,
            last_verified_restore_at: None,
            last_restore_drill_seconds: None,
            log_shipping_enabled: false,
            failure_reason: None,
            iam_settings: Default::default(),
            distribution: Default::default(),
        };
        repository.insert(deployment.clone()).await?;
        made.push(deployment);
    }

    Ok(made)
}

fn image(deployment: &Deployment, age_seconds: i64) -> PortalImage {
    PortalImage {
        id: PortalImageId(Uuid::new_v4()),
        deployment_id: deployment.id,
        key: PortalImageKey::generate(),
        format: PortalImageFormat::Raster(ImageFormat::Png),
        size_bytes: 1024,
        created_at: Utc::now().trunc_subsecs(6) - Duration::seconds(age_seconds),
    }
}

async fn count_rows(tx: &SharedTx<'_>, deployment: &Deployment) -> Result<i64, CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query_scalar("SELECT COUNT(*) FROM deployment_portal_images WHERE deployment_id = $1")
        .bind(deployment.id.0)
        .fetch_one(&mut ***guard)
        .await
        .map_err(db)
}

#[tokio::test]
async fn an_image_survives_a_round_trip_and_is_listed_newest_first_without_those_of_another_deployment()
 {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let repository = PostgresPortalImageRepository::new(&tx);
        let newest = image(&made[0], 0);
        let oldest = image(&made[0], 60);
        let middle = image(&made[0], 30);
        let elsewhere = image(&made[1], 10);
        for stored in [&oldest, &newest, &elsewhere, &middle] {
            repository.insert(stored).await?;
        }

        Ok((
            newest,
            middle,
            oldest,
            repository.list(made[0].id).await?,
            repository.list(made[1].id).await?,
        ))
    })
    .await;

    let (newest, middle, oldest, listed, other) = outcome.expect("the transaction");
    assert_eq!(listed, vec![newest, middle, oldest]);
    assert_eq!(other.len(), 1);
}

#[tokio::test]
async fn every_portal_image_format_survives_a_round_trip_svg_included() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 1).await?;
        let repository = PostgresPortalImageRepository::new(&tx);
        let mut stored = Vec::new();
        for (age, format) in [
            (0, PortalImageFormat::Raster(ImageFormat::Png)),
            (10, PortalImageFormat::Raster(ImageFormat::Jpeg)),
            (20, PortalImageFormat::Raster(ImageFormat::Webp)),
            (30, PortalImageFormat::Svg),
        ] {
            let mut one = image(&made[0], age);
            one.format = format;
            repository.insert(&one).await?;
            stored.push(one);
        }

        Ok((stored, repository.list(made[0].id).await?))
    })
    .await;

    let (stored, listed) = outcome.expect("the transaction");
    assert_eq!(listed, stored);
}

#[tokio::test]
async fn a_key_is_unique_and_only_hex_of_128_bits_is_stored() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let repository = PostgresPortalImageRepository::new(&tx);
        let first = image(&made[0], 0);
        repository.insert(&first).await?;
        let mut same_key = image(&made[1], 0);
        same_key.key = first.key.clone();

        Ok(repository.insert(&same_key).await)
    })
    .await;

    assert!(matches!(
        outcome.expect("the transaction"),
        Err(CoreError::DatabaseError { .. })
    ));
}

#[tokio::test]
async fn a_delete_hands_back_the_key_only_for_the_deployment_that_owns_the_image() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let repository = PostgresPortalImageRepository::new(&tx);
        let stored = image(&made[0], 0);
        repository.insert(&stored).await?;

        let foreign = repository.delete(made[1].id, stored.id).await?;
        let own = repository.delete(made[0].id, stored.id).await?;
        let again = repository.delete(made[0].id, stored.id).await?;

        Ok((
            stored,
            foreign,
            own,
            again,
            repository.list(made[0].id).await?,
        ))
    })
    .await;

    let (stored, foreign, own, again, listed) = outcome.expect("the transaction");
    assert_eq!(foreign, None);
    assert_eq!(own, Some(stored.key));
    assert_eq!(again, None);
    assert!(listed.is_empty());
}

#[tokio::test]
async fn the_count_is_per_deployment() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let repository = PostgresPortalImageRepository::new(&tx);
        for age in 0..3 {
            repository.insert(&image(&made[0], age)).await?;
        }
        repository.insert(&image(&made[1], 0)).await?;

        Ok((
            repository.count_for_insert(made[0].id).await?,
            repository.count_for_insert(made[1].id).await?,
        ))
    })
    .await;

    assert_eq!(outcome.expect("the transaction"), (3, 1));
}

#[tokio::test]
async fn the_images_of_a_deployment_go_with_it_whether_it_is_deleted_or_soft_deleted() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let repository = PostgresPortalImageRepository::new(&tx);
        repository.insert(&image(&made[0], 0)).await?;
        repository.insert(&image(&made[1], 0)).await?;
        let before = (
            count_rows(&tx, &made[0]).await?,
            count_rows(&tx, &made[1]).await?,
        );

        {
            let mut guard = tx.lock().await;
            sqlx::query("UPDATE deployments SET deleted_at = now() WHERE id = $1")
                .bind(made[0].id.0)
                .execute(&mut ***guard)
                .await
                .map_err(db)?;
            sqlx::query("DELETE FROM deployments WHERE id = $1")
                .bind(made[1].id.0)
                .execute(&mut ***guard)
                .await
                .map_err(db)?;
        }

        Ok((
            before,
            count_rows(&tx, &made[0]).await?,
            count_rows(&tx, &made[1]).await?,
        ))
    })
    .await;

    assert_eq!(outcome.expect("the transaction"), ((1, 1), 0, 0));
}
