use autharie_domain::{
    CoreError,
    auth_pages::{PageDocument, PageType, PageVersion, ports::AuthPageRepository},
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
    themes::{ThemeRealm, parse_realm},
    upgrades::policy::AutoUpgradePolicy,
    user::UserId,
    version::Version,
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::{
    auth_pages::PostgresAuthPageRepository, dataplane::PostgresDataPlaneRepository,
    deployments::PostgresDeploymentRepository,
};
use chrono::Utc;
use serde_json::{Value, json};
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
    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'pages', $3)")
        .bind(user_id.0)
        .bind(format!("{}@auth-pages.test", user_id.0))
        .bind(user_id.0.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(db)?;

    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'pages-test', $2, $3, 'active', 'free', 50, 5, 5, now(), now())",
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
        Region::new("pages-test"),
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
            name: DeploymentName(format!("ap-{}", id.simple())),
            kind: DeploymentKind::Ferriskey,
            version: Version::new(0, 5, 0),
            status: DeploymentStatus::Successful,
            namespace: format!("ap-{}", id.simple()),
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

fn realm(name: &str) -> ThemeRealm {
    parse_realm(name).expect("a realm")
}

fn document(text: &str) -> (PageDocument, Value) {
    let value = json!({
        "va": "center",
        "tree": [{
            "id": "title",
            "type": "heading",
            "content": text,
            "p": { "level": 1, "list": ["a", "b"], "href": "/x" },
            "c": []
        }]
    });

    (PageDocument::parse(&value).expect("a document"), value)
}

fn version(value: i64) -> PageVersion {
    PageVersion::new(value).expect("a version")
}

async fn count_rows(tx: &SharedTx<'_>, deployment: &Deployment) -> Result<i64, CoreError> {
    let mut guard = tx.lock().await;
    sqlx::query_scalar("SELECT COUNT(*) FROM auth_pages WHERE deployment_id = $1")
        .bind(deployment.id.0)
        .fetch_one(&mut ***guard)
        .await
        .map_err(db)
}

#[tokio::test]
async fn a_page_survives_a_round_trip_and_is_listed_by_page_type() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 1).await?;
        let repository = PostgresAuthPageRepository::new(&tx);
        let (login, login_value) = document("login");
        let (consent, _) = document("consent");
        let (totp, _) = document("totp");
        let master = realm("master");
        let now = Utc::now();
        repository
            .create(made[0].id, &master, PageType::Login, &login, now)
            .await?;
        repository
            .create(made[0].id, &master, PageType::Consent, &consent, now)
            .await?;
        repository
            .create(made[0].id, &master, PageType::Totp, &totp, now)
            .await?;

        Ok((login_value, repository.list(made[0].id, &master).await?))
    })
    .await;

    let (value, listed) = outcome.expect("the transaction");
    let types: Vec<_> = listed.iter().map(|page| page.page_type).collect();
    assert_eq!(
        types,
        vec![PageType::Consent, PageType::Login, PageType::Totp]
    );
    assert_eq!(listed[1].document, value);
    assert_eq!(listed[1].version, version(1));
}

#[tokio::test]
async fn versions_start_at_one_and_each_save_adds_one() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 1).await?;
        let repository = PostgresAuthPageRepository::new(&tx);
        let master = realm("master");
        let now = Utc::now();
        let (first, _) = document("one");
        let (second, second_value) = document("two");
        let (third, _) = document("three");

        let created = repository
            .create(made[0].id, &master, PageType::Login, &first, now)
            .await?;
        let again = repository
            .create(made[0].id, &master, PageType::Login, &first, now)
            .await?;
        let stale = repository
            .replace(
                made[0].id,
                &master,
                PageType::Login,
                &second,
                version(2),
                now,
            )
            .await?;
        let replaced = repository
            .replace(
                made[0].id,
                &master,
                PageType::Login,
                &second,
                version(1),
                now,
            )
            .await?;
        let stale_again = repository
            .replace(
                made[0].id,
                &master,
                PageType::Login,
                &third,
                version(1),
                now,
            )
            .await?;
        let third_save = repository
            .replace(
                made[0].id,
                &master,
                PageType::Login,
                &third,
                version(2),
                now,
            )
            .await?;
        let missing = repository
            .replace(
                made[0].id,
                &master,
                PageType::Register,
                &first,
                version(1),
                now,
            )
            .await?;
        let stored = repository.list(made[0].id, &master).await?;

        Ok((
            created,
            again,
            stale,
            replaced,
            stale_again,
            third_save,
            missing,
            stored,
            second_value,
        ))
    })
    .await;

    let (created, again, stale, replaced, stale_again, third_save, missing, stored, second_value) =
        outcome.expect("the transaction");
    assert_eq!(created.expect("created").version, version(1));
    assert!(again.is_none());
    assert!(stale.is_none());
    let replaced = replaced.expect("replaced");
    assert_eq!(replaced.version, version(2));
    assert_eq!(replaced.document, second_value);
    assert!(stale_again.is_none());
    assert_eq!(third_save.expect("third").version, version(3));
    assert!(missing.is_none());
    assert_eq!(stored.len(), 1);
    assert_eq!(stored[0].version, version(3));
}

#[tokio::test]
async fn pages_are_separate_per_deployment_and_per_realm() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let repository = PostgresAuthPageRepository::new(&tx);
        let now = Utc::now();
        let (master_page, _) = document("master");
        let (other_page, _) = document("other");
        let (elsewhere_page, _) = document("elsewhere");
        repository
            .create(
                made[0].id,
                &realm("master"),
                PageType::Login,
                &master_page,
                now,
            )
            .await?;
        repository
            .create(
                made[0].id,
                &realm("other"),
                PageType::Login,
                &other_page,
                now,
            )
            .await?;
        repository
            .create(
                made[1].id,
                &realm("master"),
                PageType::Login,
                &elsewhere_page,
                now,
            )
            .await?;
        repository
            .delete(made[0].id, &realm("other"), PageType::Login)
            .await?;

        Ok((
            repository.list(made[0].id, &realm("master")).await?,
            repository.list(made[0].id, &realm("other")).await?,
            repository.list(made[1].id, &realm("master")).await?,
            repository.list(made[1].id, &realm("other")).await?,
        ))
    })
    .await;

    let (first, other, second, second_other) = outcome.expect("the transaction");
    assert_eq!(first.len(), 1);
    assert_eq!(first[0].document["tree"][0]["content"], "master");
    assert!(other.is_empty());
    assert_eq!(second.len(), 1);
    assert_eq!(second[0].document["tree"][0]["content"], "elsewhere");
    assert!(second_other.is_empty());
}

#[tokio::test]
async fn a_delete_removes_the_page_and_a_second_one_removes_nothing() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 1).await?;
        let repository = PostgresAuthPageRepository::new(&tx);
        let master = realm("master");
        let now = Utc::now();
        let (page, _) = document("x");
        repository
            .create(made[0].id, &master, PageType::Login, &page, now)
            .await?;
        repository
            .create(made[0].id, &master, PageType::Totp, &page, now)
            .await?;

        let first = repository
            .delete(made[0].id, &master, PageType::Login)
            .await?;
        let second = repository
            .delete(made[0].id, &master, PageType::Login)
            .await?;
        let recreated = repository
            .create(made[0].id, &master, PageType::Login, &page, now)
            .await?;

        Ok((
            first,
            second,
            recreated,
            repository.list(made[0].id, &master).await?,
        ))
    })
    .await;

    let (first, second, recreated, listed) = outcome.expect("the transaction");
    assert!(first);
    assert!(!second);
    assert_eq!(recreated.expect("recreated").version, version(1));
    assert_eq!(listed.len(), 2);
}

#[tokio::test]
async fn purging_a_deployment_removes_its_pages() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(i64, i64), CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let (page, _) = document("x");
        let repository = PostgresAuthPageRepository::new(&tx);
        for deployment in &made {
            repository
                .create(
                    deployment.id,
                    &realm("master"),
                    PageType::Login,
                    &page,
                    Utc::now(),
                )
                .await?;
        }

        {
            let mut guard = tx.lock().await;
            sqlx::query("DELETE FROM deployments WHERE id = $1")
                .bind(made[0].id.0)
                .execute(&mut ***guard)
                .await
                .map_err(db)?;
        }

        Ok((
            count_rows(&tx, &made[0]).await?,
            count_rows(&tx, &made[1]).await?,
        ))
    })
    .await;

    assert_eq!(outcome.expect("the transaction"), (0, 1));
}

#[tokio::test]
async fn soft_deleting_a_deployment_removes_its_pages() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(i64, i64), CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let made = deployments(&tx, 2).await?;
        let (page, _) = document("x");
        let repository = PostgresAuthPageRepository::new(&tx);
        for deployment in &made {
            repository
                .create(
                    deployment.id,
                    &realm("master"),
                    PageType::Login,
                    &page,
                    Utc::now(),
                )
                .await?;
        }

        {
            let mut guard = tx.lock().await;
            sqlx::query("UPDATE deployments SET deleted_at = now() WHERE id = $1")
                .bind(made[0].id.0)
                .execute(&mut ***guard)
                .await
                .map_err(db)?;
        }

        Ok((
            count_rows(&tx, &made[0]).await?,
            count_rows(&tx, &made[1]).await?,
        ))
    })
    .await;

    assert_eq!(outcome.expect("the transaction"), (0, 1));
}
