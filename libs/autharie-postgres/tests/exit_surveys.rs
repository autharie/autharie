use autharie_domain::{
    CoreError,
    deployments::DeploymentId,
    exit_surveys::{
        CreateExitSurveyCommand, ExitReason, ExitSurvey, ExitSurveyId, ports::ExitSurveyRepository,
    },
    organisation::OrganisationId,
};
use autharie_persistence::{SharedTx, in_scratch_tx};
use autharie_postgres::exit_surveys::PostgresExitSurveyRepository;
use chrono::Utc;
use uuid::Uuid;

mod support;
use support::pool;

fn map_err(e: sqlx::Error) -> CoreError {
    CoreError::DatabaseError {
        message: e.to_string(),
    }
}

async fn an_organisation(tx: &SharedTx<'_>) -> Result<OrganisationId, CoreError> {
    let organisation_id = OrganisationId(Uuid::new_v4());
    let user_id = Uuid::new_v4();

    let mut guard = tx.lock().await;
    sqlx::query("INSERT INTO users (id, email, name, sub) VALUES ($1, $2, 'surveys', $3)")
        .bind(user_id)
        .bind(format!("{user_id}@exit-surveys.test"))
        .bind(user_id.to_string())
        .execute(&mut ***guard)
        .await
        .map_err(map_err)?;

    sqlx::query(
        "INSERT INTO organisations \
         (id, name, slug, owner_id, status, plan, max_instances, max_users, \
          max_storage_gb, created_at, updated_at) \
         VALUES ($1, 'surveys', $2, $3, 'active', 'free', 5, 5, 5, now(), now())",
    )
    .bind(organisation_id.0)
    .bind(organisation_id.0.to_string())
    .bind(user_id)
    .execute(&mut ***guard)
    .await
    .map_err(map_err)?;

    Ok(organisation_id)
}

async fn raw_insert(
    pool: &sqlx::PgPool,
    reason: &str,
    score: Option<i16>,
    comment: Option<String>,
) -> Option<String> {
    let outcome: Result<Option<String>, CoreError> = in_scratch_tx(pool, map_err, async |tx| {
        let organisation = an_organisation(&tx).await?;
        let mut guard = tx.lock().await;

        let inserted = sqlx::query(
            "INSERT INTO exit_surveys (id, organisation_id, reason, score, comment) \
             VALUES ($1, $2, $3, $4, $5)",
        )
        .bind(Uuid::new_v4())
        .bind(organisation.0)
        .bind(reason)
        .bind(score)
        .bind(comment)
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

fn survey(organisation: OrganisationId, reason: &str, comment: Option<&str>) -> ExitSurvey {
    ExitSurvey::record(
        ExitSurveyId(Uuid::new_v4()),
        organisation,
        &CreateExitSurveyCommand {
            deployment_id: Some(DeploymentId(Uuid::new_v4())),
            reason: reason.to_string(),
            score: Some(4),
            comment: comment.map(str::to_string),
        },
        Utc::now(),
    )
    .expect("a valid survey")
}

#[tokio::test]
async fn every_known_reason_is_accepted_and_nothing_else() {
    let Some(pool) = pool().await else {
        return;
    };

    for reason in ExitReason::ALL {
        assert_eq!(
            raw_insert(&pool, reason.as_str(), None, None).await,
            None,
            "{reason}"
        );
    }
    for refused in ["Too expensive", "", "price", "OTHER"] {
        assert_eq!(
            raw_insert(&pool, refused, None, None).await.as_deref(),
            Some("exit_surveys_reason_is_known"),
            "{refused:?}"
        );
    }
}

#[tokio::test]
async fn a_score_is_between_one_and_five_or_absent() {
    let Some(pool) = pool().await else {
        return;
    };

    for accepted in [None, Some(1), Some(5)] {
        assert_eq!(raw_insert(&pool, "other", accepted, None).await, None);
    }
    for refused in [0, 6, -1] {
        assert_eq!(
            raw_insert(&pool, "other", Some(refused), None)
                .await
                .as_deref(),
            Some("exit_surveys_score_range"),
            "{refused}"
        );
    }
}

#[tokio::test]
async fn a_comment_holds_at_most_a_thousand_characters() {
    let Some(pool) = pool().await else {
        return;
    };

    assert_eq!(
        raw_insert(&pool, "other", None, Some("é".repeat(1000))).await,
        None
    );
    assert_eq!(
        raw_insert(&pool, "other", None, Some("é".repeat(1001)))
            .await
            .as_deref(),
        Some("exit_surveys_comment_length")
    );
}

#[tokio::test]
async fn a_survey_survives_a_round_trip_and_is_counted() {
    let Some(pool) = pool().await else {
        return;
    };

    let outcome: Result<(), CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let organisation = an_organisation(&tx).await?;
        let repository = PostgresExitSurveyRepository::new(&tx);
        let before = repository.reason_counts().await?;
        let expensive_before = before
            .iter()
            .find(|counted| counted.reason == ExitReason::TooExpensive)
            .map_or(0, |counted| counted.count);

        let written = survey(organisation, "too_expensive", Some("dear\nreally"));
        repository.insert(&written).await?;
        repository
            .insert(&survey(organisation, "too_expensive", None))
            .await?;

        let recent = repository.recent(1000).await?;
        let stored = recent
            .iter()
            .find(|stored| stored.id == written.id)
            .expect("the survey is among the recent ones");
        assert_eq!(stored.organisation_id, organisation);
        assert_eq!(stored.deployment_id, written.deployment_id);
        assert_eq!(stored.reason, ExitReason::TooExpensive);
        assert_eq!(stored.score, written.score);
        assert_eq!(stored.comment, written.comment);

        let after = repository.reason_counts().await?;
        let expensive_after = after
            .iter()
            .find(|counted| counted.reason == ExitReason::TooExpensive)
            .map_or(0, |counted| counted.count);
        assert_eq!(expensive_after, expensive_before + 2);
        assert!(repository.average_score().await?.is_some());

        let newest = repository.recent(1).await?;
        assert_eq!(newest.len(), 1);

        Ok(())
    })
    .await;

    outcome.expect("the round trip");
}

#[tokio::test]
async fn an_unknown_deployment_does_not_belong_to_an_organisation() {
    let Some(pool) = pool().await else {
        return;
    };

    let belongs: Result<bool, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let organisation = an_organisation(&tx).await?;
        PostgresExitSurveyRepository::new(&tx)
            .deployment_belongs_to(organisation, DeploymentId(Uuid::new_v4()))
            .await
    })
    .await;

    assert!(!belongs.expect("the question was answered"));
}

#[tokio::test]
async fn deleting_the_organisation_deletes_its_surveys() {
    let Some(pool) = pool().await else {
        return;
    };

    let remaining: Result<i64, CoreError> = in_scratch_tx(&pool, map_err, async |tx| {
        let organisation = an_organisation(&tx).await?;
        PostgresExitSurveyRepository::new(&tx)
            .insert(&survey(organisation, "other", None))
            .await?;

        let mut guard = tx.lock().await;
        sqlx::query("DELETE FROM organisations WHERE id = $1")
            .bind(organisation.0)
            .execute(&mut ***guard)
            .await
            .map_err(map_err)?;

        sqlx::query_scalar("SELECT COUNT(*) FROM exit_surveys WHERE organisation_id = $1")
            .bind(organisation.0)
            .fetch_one(&mut ***guard)
            .await
            .map_err(map_err)
    })
    .await;

    assert_eq!(remaining.expect("counted"), 0);
}
