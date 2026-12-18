use autharie_domain::{
    CoreError,
    billing::{BillingCadence, BillingPeriod, CadenceSchedule, ports::BillingCadenceRepository},
    organisation::OrganisationId,
};
use autharie_macros::{repository, traced_queries};
use autharie_persistence::SharedTx;
use uuid::Uuid;

use super::columns::{failed, parsed};

#[cfg_attr(coverage_nightly, coverage(off))]
#[repository(domain = BillingCadence, backend = Postgres)]
pub struct PostgresBillingCadenceRepository<'tx> {
    tx: SharedTx<'tx>,
}

#[cfg_attr(coverage_nightly, coverage(off))]
impl<'tx> PostgresBillingCadenceRepository<'tx> {
    pub fn new(tx: &SharedTx<'tx>) -> Self {
        Self { tx: tx.clone() }
    }

    async fn latest_before(
        &self,
        organisation_id: Uuid,
        period: &str,
        inclusive: bool,
    ) -> Result<BillingCadence, CoreError> {
        let found: Option<String> = {
            let mut tx = self.tx.lock().await;
            sqlx::query_scalar!(
                r#"
                SELECT cadence
                FROM billing_cadences
                WHERE organisation_id = $1
                  AND (effective_from < $2 OR ($3 AND effective_from = $2))
                ORDER BY effective_from DESC
                LIMIT 1
                "#,
                organisation_id,
                period,
                inclusive
            )
            .fetch_optional(&mut ***tx)
            .await
        }
        .map_err(failed("read the billing cadence in force"))?;

        found
            .as_deref()
            .map_or(Ok(BillingCadence::default()), |cadence| {
                parsed::<BillingCadence>("billing_cadences.cadence", cadence)
            })
    }
}

#[traced_queries]
impl BillingCadenceRepository for PostgresBillingCadenceRepository<'_> {
    async fn in_force(
        &self,
        organisation_id: &OrganisationId,
        period: BillingPeriod,
    ) -> Result<BillingCadence, CoreError> {
        self.latest_before(organisation_id.0, &period.to_string(), true)
            .await
    }

    async fn schedule(
        &self,
        organisation_id: &OrganisationId,
        cadence: BillingCadence,
        from: BillingPeriod,
    ) -> Result<(), CoreError> {
        let from = from.to_string();
        let before = self.latest_before(organisation_id.0, &from, false).await?;

        let mut tx = self.tx.lock().await;
        sqlx::query!(
            "DELETE FROM billing_cadences WHERE organisation_id = $1 AND effective_from >= $2",
            organisation_id.0,
            from
        )
        .execute(&mut ***tx)
        .await
        .map_err(failed("clear the pending billing cadence"))?;

        if before != cadence {
            sqlx::query!(
                r#"
                INSERT INTO billing_cadences (organisation_id, cadence, effective_from)
                VALUES ($1, $2, $3)
                "#,
                organisation_id.0,
                cadence.to_string(),
                from
            )
            .execute(&mut ***tx)
            .await
            .map_err(failed("schedule the billing cadence"))?;
        }

        Ok(())
    }

    async fn of(
        &self,
        organisation_id: &OrganisationId,
        current: BillingPeriod,
    ) -> Result<CadenceSchedule, CoreError> {
        let in_force = self
            .latest_before(organisation_id.0, &current.to_string(), true)
            .await?;

        let pending = {
            let mut tx = self.tx.lock().await;
            sqlx::query!(
                r#"
                SELECT cadence, effective_from
                FROM billing_cadences
                WHERE organisation_id = $1 AND effective_from > $2
                ORDER BY effective_from
                LIMIT 1
                "#,
                organisation_id.0,
                current.to_string()
            )
            .fetch_optional(&mut ***tx)
            .await
        }
        .map_err(failed("read the pending billing cadence"))?;

        let next = pending
            .map(|row| {
                Ok::<_, CoreError>((
                    parsed::<BillingCadence>("billing_cadences.cadence", &row.cadence)?,
                    parsed::<BillingPeriod>(
                        "billing_cadences.effective_from",
                        &row.effective_from,
                    )?,
                ))
            })
            .transpose()?;

        Ok(CadenceSchedule {
            current: in_force,
            next,
        })
    }
}
