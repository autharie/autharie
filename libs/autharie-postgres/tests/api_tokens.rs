use autharie_auth::{Identity, User as AuthUser};
use autharie_domain::{
    CoreError,
    api_tokens::{
        ApiTokenError, ApiTokenId, ApiTokenSecret, CreateApiTokenCommand, MAX_ACTIVE_TOKENS,
        NewApiToken, TokenName,
        ports::{ApiTokenRepository, ApiTokenService},
        service::ApiTokenServiceImpl,
    },
    organisation::OrganisationId,
    role::{
        Role, RoleId,
        ports::{PermissionProvider, RoleRepository},
    },
    user::UserId,
};
use autharie_permission::Permissions;
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::{
    api_tokens::PostgresApiTokenRepository, role::PostgresRoleRepository,
    user::PostgresUserRepository,
};
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

mod support;
use support::pool;

fn db(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

struct Held(Permissions);

impl PermissionProvider for Held {
    async fn permissions_for_organisation(
        &self,
        _: Identity,
        _: OrganisationId,
    ) -> Result<Permissions, CoreError> {
        Ok(self.0)
    }
}

struct World {
    organisation: OrganisationId,
    creator: UserId,
    role: RoleId,
}

async fn user(tx: &SharedTx<'_>, name: &str) -> Result<UserId, CoreError> {
    let id = UserId(Uuid::new_v4());
    let mut guard = tx.lock().await;
    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, $3, $4)")
        .bind(id.0)
        .bind(format!("{}@api-tokens.test", id.0))
        .bind(name)
        .bind(id.0.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(db)?;
    Ok(id)
}

async fn organisation(tx: &SharedTx<'_>, owner: UserId) -> Result<OrganisationId, CoreError> {
    let id = OrganisationId(Uuid::new_v4());
    let mut guard = tx.lock().await;
    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'tokens-test', $2, $3, 'active', 'free', 50, 5, 5, now(), now())",
    )
    .bind(id.0)
    .bind(id.0.to_string())
    .bind(owner.0)
    .execute(&mut ***guard)
    .await
    .map_err(db)?;
    Ok(id)
}

async fn role(
    tx: &SharedTx<'_>,
    organisation: OrganisationId,
    name: &str,
    permissions: Permissions,
) -> Result<RoleId, CoreError> {
    let id = RoleId(Uuid::new_v4());
    PostgresRoleRepository::new(tx)
        .insert(Role {
            id,
            name: name.to_string(),
            permissions: permissions.bits(),
            organisation_id: Some(organisation),
            color: None,
            created_at: Utc::now(),
        })
        .await?;
    Ok(id)
}

async fn world(tx: &SharedTx<'_>) -> Result<World, CoreError> {
    let creator = user(tx, "Creator").await?;
    let organisation = organisation(tx, creator).await?;
    let role = role(tx, organisation, "reader", Permissions::VIEW_INSTANCES).await?;
    Ok(World {
        organisation,
        creator,
        role,
    })
}

fn new_token(world: &World, name: &str, at: DateTime<Utc>) -> (NewApiToken, ApiTokenSecret) {
    let secret = ApiTokenSecret::generate().expect("a secret");
    (
        NewApiToken {
            id: ApiTokenId(Uuid::new_v4()),
            organisation_id: world.organisation,
            name: TokenName::parse(name).expect("a name"),
            role_id: world.role,
            created_by: world.creator,
            secret_hash: secret.hash(),
            created_at: at,
            expires_at: None,
        },
        secret,
    )
}

fn person(user: UserId) -> Identity {
    Identity::User(AuthUser {
        id: user.0.to_string(),
        username: "creator".to_string(),
        email: None,
        name: None,
        roles: Vec::new(),
        scopes: Vec::new(),
        act: None,
    })
}

#[tokio::test]
async fn tokens_are_created_listed_newest_first_and_revoked() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let world = world(&tx).await?;
        let tokens = PostgresApiTokenRepository::new(&tx);
        let now = Utc::now();
        let (first, _) = new_token(&world, "first", now - Duration::minutes(2));
        let (second, _) = new_token(&world, "second", now - Duration::minutes(1));
        let (third, _) = new_token(&world, "third", now);
        for token in [&first, &second, &third] {
            tokens.insert(token).await?;
        }

        let listed = tokens.list(world.organisation).await?;
        assert_eq!(
            listed.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["third", "second", "first"]
        );
        assert_eq!(listed[0].role_name, "reader");
        assert_eq!(listed[0].role_id, world.role);
        assert_eq!(listed[0].created_by.id, world.creator.0);
        assert_eq!(listed[0].created_by.name, "Creator");
        assert_eq!(listed[0].last_used_at, None);

        assert!(tokens.revoke(world.organisation, second.id, now).await?);
        assert!(!tokens.revoke(world.organisation, second.id, now).await?);
        assert!(
            !tokens
                .revoke(OrganisationId(Uuid::new_v4()), first.id, now)
                .await?
        );

        let listed = tokens.list(world.organisation).await?;
        assert_eq!(
            listed.iter().map(|t| t.name.as_str()).collect::<Vec<_>>(),
            ["third", "first"]
        );
        assert!(
            tokens
                .find_view(world.organisation, second.id)
                .await?
                .is_none()
        );
        assert!(
            tokens
                .find_view(world.organisation, first.id)
                .await?
                .is_some()
        );
        assert!(
            tokens
                .find_view(OrganisationId(Uuid::new_v4()), first.id)
                .await?
                .is_none()
        );
        Ok(())
    })
    .await;

    outcome.expect("the repository answered");
}

#[tokio::test]
async fn only_the_hash_is_stored_and_a_lookup_goes_by_it() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let world = world(&tx).await?;
        let tokens = PostgresApiTokenRepository::new(&tx);
        let (token, secret) = new_token(&world, "ci", Utc::now());
        tokens.insert(&token).await?;

        let (stored, row_text): (Vec<u8>, String) = {
            let mut guard = tx.lock().await;
            sqlx::query_as("SELECT secret_hash, api_tokens::text FROM api_tokens WHERE id = $1")
                .bind(token.id.0)
                .fetch_one(&mut ***guard)
                .await
                .map_err(db)?
        };

        assert_eq!(stored, secret.hash().as_bytes());
        assert_eq!(stored.len(), 32);
        let body = secret.expose().trim_start_matches("aut_");
        assert!(!row_text.contains(secret.expose()));
        assert!(!row_text.contains(body));

        let found = tokens
            .find_by_hash(&secret.hash())
            .await?
            .expect("found by hash");
        assert_eq!(found.id, token.id);
        assert_eq!(found.organisation_id, world.organisation);
        assert_eq!(found.role_id, world.role);
        assert_eq!(found.created_by, world.creator);
        assert_eq!(found.revoked_at, None);

        let (_, other) = new_token(&world, "other", Utc::now());
        assert!(tokens.find_by_hash(&other.hash()).await?.is_none());

        tokens
            .revoke(world.organisation, token.id, Utc::now())
            .await?;
        let revoked = tokens
            .find_by_hash(&secret.hash())
            .await?
            .expect("still found, as revoked");
        assert!(revoked.revoked_at.is_some());
        assert!(!revoked.is_usable_at(Utc::now()));
        Ok(())
    })
    .await;

    outcome.expect("the repository answered");
}

#[tokio::test]
async fn a_name_is_unique_among_active_tokens_of_an_organisation() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let world = world(&tx).await?;
        let tokens = PostgresApiTokenRepository::new(&tx);
        let (first, _) = new_token(&world, "ci", Utc::now());
        tokens.insert(&first).await?;

        assert!(tokens.name_in_use(world.organisation, "ci").await?);
        assert!(!tokens.name_in_use(world.organisation, "CI").await?);
        assert!(
            !tokens
                .name_in_use(OrganisationId(Uuid::new_v4()), "ci")
                .await?
        );

        let duplicate = {
            let (second, _) = new_token(&world, "ci", Utc::now());
            let mut guard = tx.lock().await;
            sqlx::query("SAVEPOINT duplicate")
                .execute(&mut ***guard)
                .await
                .map_err(db)?;
            drop(guard);
            let refused = tokens.insert(&second).await;
            let mut guard = tx.lock().await;
            sqlx::query("ROLLBACK TO SAVEPOINT duplicate")
                .execute(&mut ***guard)
                .await
                .map_err(db)?;
            refused
        };
        assert!(matches!(duplicate, Err(CoreError::DatabaseError { .. })));

        tokens
            .revoke(world.organisation, first.id, Utc::now())
            .await?;
        assert!(!tokens.name_in_use(world.organisation, "ci").await?);
        let (again, _) = new_token(&world, "ci", Utc::now());
        tokens.insert(&again).await?;

        let elsewhere_owner = user(&tx, "Elsewhere").await?;
        let elsewhere_organisation = organisation(&tx, elsewhere_owner).await?;
        let elsewhere = World {
            organisation: elsewhere_organisation,
            creator: elsewhere_owner,
            role: role(&tx, elsewhere_organisation, "reader", Permissions::empty()).await?,
        };
        let (other, _) = new_token(&elsewhere, "ci", Utc::now());
        tokens.insert(&other).await?;
        Ok(())
    })
    .await;

    outcome.expect("the repository answered");
}

#[tokio::test]
async fn the_twenty_sixth_active_token_is_refused_and_a_revoked_one_does_not_count() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let world = world(&tx).await?;
        let service = || {
            ApiTokenServiceImpl::new(
                PostgresApiTokenRepository::new(&tx),
                PostgresRoleRepository::new(&tx),
                PostgresUserRepository::new(&tx),
                Held(Permissions::ADMINISTRATOR),
            )
        };
        let command = |name: String| CreateApiTokenCommand {
            name,
            role_id: world.role,
            expires_in_days: Some(30),
        };

        let mut first = None;
        for index in 0..MAX_ACTIVE_TOKENS {
            let created = service()
                .create_api_token(
                    person(world.creator),
                    world.organisation,
                    command(format!("token-{index}")),
                )
                .await?;
            first.get_or_insert(created.token.id);
        }

        let tokens = PostgresApiTokenRepository::new(&tx);
        assert_eq!(
            tokens.count_unrevoked(world.organisation).await?,
            MAX_ACTIVE_TOKENS
        );
        let refused = service()
            .create_api_token(
                person(world.creator),
                world.organisation,
                command("one-more".to_string()),
            )
            .await;
        assert!(matches!(
            refused,
            Err(CoreError::ApiToken(ApiTokenError::TokenLimit))
        ));
        let duplicate = service()
            .create_api_token(
                person(world.creator),
                world.organisation,
                command("token-3".to_string()),
            )
            .await;
        assert!(matches!(
            duplicate,
            Err(CoreError::ApiToken(
                ApiTokenError::TokenLimit | ApiTokenError::NameTaken { .. }
            ))
        ));

        service()
            .revoke_api_token(
                person(world.creator),
                world.organisation,
                first.expect("one was made"),
            )
            .await?;
        let created = service()
            .create_api_token(
                person(world.creator),
                world.organisation,
                command("one-more".to_string()),
            )
            .await?;
        assert!(created.secret.expose().starts_with("aut_"));
        assert!(created.token.expires_at.is_some());
        Ok(())
    })
    .await;

    outcome.expect("the repository answered");
}

#[tokio::test]
async fn last_used_is_written_at_most_once_a_minute() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let world = world(&tx).await?;
        let tokens = PostgresApiTokenRepository::new(&tx);
        let (token, _) = new_token(&world, "ci", Utc::now());
        tokens.insert(&token).await?;
        let last_used = async || -> Result<Option<DateTime<Utc>>, CoreError> {
            Ok(tokens
                .find_view(world.organisation, token.id)
                .await?
                .and_then(|view| view.last_used_at))
        };
        let start = Utc::now();

        assert_eq!(last_used().await?, None);
        assert!(tokens.touch(token.id, start).await?);
        let written = last_used().await?.expect("written");

        assert!(
            !tokens
                .touch(token.id, start + Duration::seconds(30))
                .await?
        );
        assert!(
            !tokens
                .touch(token.id, start + Duration::seconds(59))
                .await?
        );
        assert_eq!(last_used().await?, Some(written));

        assert!(
            tokens
                .touch(token.id, start + Duration::seconds(61))
                .await?
        );
        assert!(last_used().await?.expect("written") > written);
        Ok(())
    })
    .await;

    outcome.expect("the repository answered");
}

#[tokio::test]
async fn deleting_the_role_removes_the_token_and_deleting_the_organisation_revokes_it() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<_, CoreError> = in_scratch_tx(&pool, db, async |tx| {
        let world = world(&tx).await?;
        let tokens = PostgresApiTokenRepository::new(&tx);

        let (by_role, role_secret) = new_token(&world, "by-role", Utc::now());
        tokens.insert(&by_role).await?;
        PostgresRoleRepository::new(&tx)
            .delete(world.organisation, world.role)
            .await?;
        assert!(tokens.find_by_hash(&role_secret.hash()).await?.is_none());

        let other_role = role(&tx, world.organisation, "other", Permissions::VIEW_MEMBERS).await?;
        let kept = World {
            organisation: world.organisation,
            creator: world.creator,
            role: other_role,
        };
        let (by_organisation, organisation_secret) = new_token(&kept, "by-org", Utc::now());
        tokens.insert(&by_organisation).await?;
        assert!(
            tokens
                .find_by_hash(&organisation_secret.hash())
                .await?
                .is_some()
        );
        {
            let mut guard = tx.lock().await;
            sqlx::query(
                "UPDATE organisations SET status = 'deleted', deleted_at = now() WHERE id = $1",
            )
            .bind(world.organisation.0)
            .execute(&mut ***guard)
            .await
            .map_err(db)?;
        }
        assert!(
            tokens
                .find_by_hash(&organisation_secret.hash())
                .await?
                .is_none()
        );
        let revoked: bool = {
            let mut guard = tx.lock().await;
            sqlx::query_scalar("SELECT revoked_at IS NOT NULL FROM api_tokens WHERE id = $1")
                .bind(by_organisation.id.0)
                .fetch_one(&mut ***guard)
                .await
                .map_err(db)?
        };
        assert!(revoked);
        Ok(())
    })
    .await;

    outcome.expect("the repository answered");
}
