use autharie_domain::{
    CoreError,
    custom_domains::{
        CheckOutcome, CustomDomain, CustomDomainError, CustomDomainId, DomainName, DomainStatus,
        ports::CustomDomainRepository,
    },
    dataplane::{
        entities::DataPlane,
        ports::DataPlaneRepository,
        value_objects::{Capacity, DataPlaneAllocation, DataPlaneId, DeploymentResources, Region},
    },
    deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
        network::NetworkAccess, ports::DeploymentRepository,
    },
    organisation::OrganisationId,
    upgrades::policy::AutoUpgradePolicy,
    user::UserId,
    version::Version,
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::{
    custom_domains::PostgresCustomDomainRepository, dataplane::PostgresDataPlaneRepository,
    deployments::PostgresDeploymentRepository,
};
use chrono::{Duration, Utc};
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
    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'domains', $3)")
        .bind(user_id.0)
        .bind(format!("{}@custom-domains.test", user_id.0))
        .bind(user_id.0.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(db)?;

    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'domains-test', $2, $3, 'active', 'free', 50, 5, 5, now(), now())",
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
        Region::new("domains-test"),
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
            name: DeploymentName(format!("cd-{}", id.simple())),
            kind: DeploymentKind::Ferriskey,
            version: Version::new(0, 5, 0),
            status: DeploymentStatus::Successful,
            namespace: format!("cd-{}", id.simple()),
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

fn domain(deployment: &Deployment, name: &str, age_seconds: i64) -> CustomDomain {
    CustomDomain::new(
        CustomDomainId(Uuid::new_v4()),
        deployment.id,
        DomainName::parse(name, None).expect("a valid name"),
        Utc::now() - Duration::seconds(age_seconds),
    )
}

async fn count_rows(tx: &SharedTx<'_>, deployment: &Deployment) -> Result<i64, CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query_scalar("SELECT COUNT(*) FROM custom_domains WHERE deployment_id = $1")
        .bind(deployment.id.0)
        .fetch_one(&mut ***guard)
        .await
        .map_err(db)
}

#[tokio::test]
async fn a_domain_survives_a_round_trip_and_is_listed_oldest_first() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let repository = PostgresCustomDomainRepository::new(&tx);
        let newest = domain(&made[0], "newest.example.com", 0);
        let oldest = domain(&made[0], "oldest.example.com", 60);
        let elsewhere = domain(&made[1], "elsewhere.example.com", 30);
        repository.insert(&newest).await?;
        repository.insert(&oldest).await?;
        repository.insert(&elsewhere).await?;

        Ok((
            newest,
            oldest,
            repository.list(made[0].id).await?,
            repository.list(made[1].id).await?,
        ))
    })
    .await;

    let (newest, oldest, listed, other) = outcome.expect("the transaction");
    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0].id, oldest.id);
    assert_eq!(listed[1].id, newest.id);
    assert_eq!(listed[0].token, oldest.token);
    assert_eq!(listed[0].name, oldest.name);
    assert_eq!(listed[0].status, DomainStatus::Pending);
    assert_eq!(listed[0].last_checked_at, None);
    assert_eq!(listed[0].verified_at, None);
    assert_eq!(other.len(), 1);
}

#[tokio::test]
async fn a_name_is_unique_across_deployments() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let repository = PostgresCustomDomainRepository::new(&tx);
        let name = DomainName::parse("shared.example.com", None).unwrap();
        let before = repository.name_taken(&name).await?;
        repository
            .insert(&domain(&made[0], "shared.example.com", 0))
            .await?;
        let after = repository.name_taken(&name).await?;
        let refused = repository
            .insert(&domain(&made[1], "shared.example.com", 0))
            .await;

        Ok((before, after, refused))
    })
    .await;

    let (before, after, refused) = outcome.expect("the transaction");
    assert!(!before);
    assert!(after);
    assert!(matches!(
        refused,
        Err(CoreError::CustomDomain(CustomDomainError::NameTaken { .. }))
    ));
}

#[tokio::test]
async fn the_count_is_per_deployment() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let repository = PostgresCustomDomainRepository::new(&tx);
        for index in 0..3 {
            repository
                .insert(&domain(&made[0], &format!("d{index}.example.com"), 0))
                .await?;
        }
        repository
            .insert(&domain(&made[1], "other.example.com", 0))
            .await?;

        Ok((
            repository.count_for_insert(made[0].id).await?,
            repository.count_for_insert(made[1].id).await?,
            repository
                .count_for_insert(DeploymentId(Uuid::new_v4()))
                .await?,
        ))
    })
    .await;

    assert_eq!(outcome.expect("the transaction"), (3, 1, 0));
}

#[tokio::test]
async fn a_check_is_saved_and_a_domain_is_found_only_under_its_deployment() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let repository = PostgresCustomDomainRepository::new(&tx);
        let mut stored = domain(&made[0], "app.example.com", 0);
        repository.insert(&stored).await?;
        let now = Utc::now();
        stored.record_check(CheckOutcome::Verified, now);
        repository.save_check(&stored).await?;
        let verified = repository.find_for_update(made[0].id, stored.id).await?;

        stored.record_check(
            CheckOutcome::Failed("the TXT record was not found".to_string()),
            now,
        );
        repository.save_check(&stored).await?;
        let pending = repository.find_for_update(made[0].id, stored.id).await?;
        let foreign = repository.find_for_update(made[1].id, stored.id).await?;

        Ok((verified, pending, foreign))
    })
    .await;

    let (verified, pending, foreign) = outcome.expect("the transaction");
    let verified = verified.expect("found");
    assert_eq!(verified.status, DomainStatus::Verified);
    assert!(verified.verified_at.is_some());
    assert!(verified.last_checked_at.is_some());
    assert_eq!(verified.last_error, None);
    let pending = pending.expect("found");
    assert_eq!(pending.status, DomainStatus::Pending);
    assert_eq!(pending.verified_at, None);
    assert_eq!(
        pending.last_error.as_deref(),
        Some("the TXT record was not found")
    );
    assert!(foreign.is_none());
}

#[tokio::test]
async fn a_deleted_domain_is_gone_and_its_name_can_be_added_again() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let repository = PostgresCustomDomainRepository::new(&tx);
        let first = domain(&made[0], "again.example.com", 0);
        repository.insert(&first).await?;

        let foreign = repository.delete(made[1].id, first.id).await?;
        let removed = repository.delete(made[0].id, first.id).await?;
        let removed_twice = repository.delete(made[0].id, first.id).await?;
        let listed = repository.list(made[0].id).await?;
        repository
            .insert(&domain(&made[1], "again.example.com", 0))
            .await?;

        Ok((foreign, removed, removed_twice, listed.len()))
    })
    .await;

    assert_eq!(outcome.expect("the transaction"), (false, true, false, 0));
}

#[tokio::test]
async fn deleting_a_deployment_removes_its_domains_and_frees_their_names() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let repository = PostgresCustomDomainRepository::new(&tx);
        repository
            .insert(&domain(&made[0], "gone.example.com", 0))
            .await?;
        repository
            .insert(&domain(&made[1], "kept.example.com", 0))
            .await?;

        PostgresDeploymentRepository::new(&tx)
            .delete(made[0].id)
            .await?;
        let removed = count_rows(&tx, &made[0]).await?;
        let kept = count_rows(&tx, &made[1]).await?;
        repository
            .insert(&domain(&made[1], "gone.example.com", 0))
            .await?;

        Ok((removed, kept))
    })
    .await;

    assert_eq!(outcome.expect("the transaction"), (0, 1));
}

#[tokio::test]
async fn purging_a_deployment_removes_its_domains() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<i64, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 1).await?;
        PostgresCustomDomainRepository::new(&tx)
            .insert(&domain(&made[0], "purged.example.com", 0))
            .await?;

        {
            let mut guard = tx.lock().await;
            sqlx::query("DELETE FROM deployments WHERE id = $1")
                .bind(made[0].id.0)
                .execute(&mut ***guard)
                .await
                .map_err(db)?;
        }

        count_rows(&tx, &made[0]).await
    })
    .await;

    assert_eq!(outcome.expect("the transaction"), 0);
}

async fn raw_insert(
    pool: &sqlx::PgPool,
    name: &str,
    status: &str,
    verified: bool,
) -> Option<String> {
    let outcome: Result<Option<String>, CoreError> = in_scratch_tx(pool, db, async |tx| {
        let made = deployments(&tx, 1).await?;
        let mut guard = tx.lock().await;
        let inserted = sqlx::query(
            "INSERT INTO custom_domains (id, deployment_id, name, token, status, verified_at) \
             VALUES ($1, $2, $3, 'token', $4, CASE WHEN $5 THEN now() END)",
        )
        .bind(Uuid::new_v4())
        .bind(made[0].id.0)
        .bind(name)
        .bind(status)
        .bind(verified)
        .execute(&mut ***guard)
        .await;

        Ok(match inserted {
            Ok(_) => None,
            Err(sqlx::Error::Database(refusal)) => {
                Some(refusal.constraint().unwrap_or("none").to_string())
            }
            Err(other) => Some(other.to_string()),
        })
    })
    .await;

    outcome.expect("the transaction ran")
}

#[tokio::test]
async fn the_status_name_and_verified_at_are_constrained() {
    let Some(pool) = pool().await else {
        return;
    };

    assert_eq!(
        raw_insert(&pool, "ok.example.com", "pending", false).await,
        None
    );
    assert_eq!(
        raw_insert(&pool, "ok.example.com", "verified", true).await,
        None
    );
    assert_eq!(
        raw_insert(&pool, "ok.example.com", "active", false)
            .await
            .as_deref(),
        Some("custom_domains_status_is_known")
    );
    assert_eq!(
        raw_insert(&pool, "ok.example.com", "verified", false)
            .await
            .as_deref(),
        Some("custom_domains_verified_at_matches_status")
    );
    assert_eq!(
        raw_insert(&pool, "ok.example.com", "pending", true)
            .await
            .as_deref(),
        Some("custom_domains_verified_at_matches_status")
    );
    assert_eq!(
        raw_insert(&pool, "Upper.Example.com", "pending", false)
            .await
            .as_deref(),
        Some("custom_domains_name_is_normalised")
    );
}
