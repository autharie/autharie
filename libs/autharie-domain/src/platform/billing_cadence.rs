use autharie_auth::Identity;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::{
    CoreError,
    audit::{
        AuditAction, AuditChange, AuditEntry, AuditEntryId, AuditTarget, AuditTargetKind,
        ports::AuditRepository, service::audit_actor,
    },
    billing::{BillingCadence, BillingPeriod, CadenceSchedule, ports::BillingCadenceRepository},
    organisation::OrganisationId,
    platform::{
        PlatformRight,
        ports::{EstateRepository, PlatformPolicy, TenantBillingCadenceService},
    },
    user::ports::UserRepository,
};

pub struct TenantBillingCadenceServiceImpl<E, C, A, U, P>
where
    E: EstateRepository,
    C: BillingCadenceRepository,
    A: AuditRepository,
    U: UserRepository,
    P: PlatformPolicy,
{
    estate: E,
    cadences: C,
    audit: A,
    users: U,
    policy: P,
}

impl<E, C, A, U, P> TenantBillingCadenceServiceImpl<E, C, A, U, P>
where
    E: EstateRepository,
    C: BillingCadenceRepository,
    A: AuditRepository,
    U: UserRepository,
    P: PlatformPolicy,
{
    pub fn new(estate: E, cadences: C, audit: A, users: U, policy: P) -> Self {
        Self {
            estate,
            cadences,
            audit,
            users,
            policy,
        }
    }

    async fn require_tenant(
        &self,
        identity: &Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::ActOnTenant)
            .await?;

        self.estate
            .find_tenant(organisation_id)
            .await?
            .map(|_| ())
            .ok_or(CoreError::OrganisationNotFound {
                id: organisation_id.0,
            })
    }
}

impl<E, C, A, U, P> TenantBillingCadenceService for TenantBillingCadenceServiceImpl<E, C, A, U, P>
where
    E: EstateRepository,
    C: BillingCadenceRepository,
    A: AuditRepository,
    U: UserRepository,
    P: PlatformPolicy,
{
    async fn tenant_billing_cadence(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        now: DateTime<Utc>,
    ) -> Result<CadenceSchedule, CoreError> {
        self.require_tenant(&identity, organisation_id).await?;

        self.cadences
            .of(&organisation_id, BillingPeriod::containing(now))
            .await
    }

    async fn set_tenant_billing_cadence(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        cadence: BillingCadence,
        now: DateTime<Utc>,
    ) -> Result<CadenceSchedule, CoreError> {
        self.require_tenant(&identity, organisation_id).await?;

        let current = BillingPeriod::containing(now);
        let before = self.cadences.of(&organisation_id, current).await?;

        self.cadences
            .schedule(&organisation_id, cadence, current.next())
            .await?;
        let after = self.cadences.of(&organisation_id, current).await?;

        self.audit
            .append(AuditEntry::record(
                AuditEntryId(Uuid::new_v4()),
                organisation_id,
                audit_actor(&identity, &self.users).await?,
                AuditAction("organisation.billing_cadence.scheduled".to_string()),
                AuditTarget {
                    kind: AuditTargetKind::Organisation,
                    id: organisation_id.0,
                },
                Some(AuditChange::new(describe(&before), describe(&after))?),
                now,
            ))
            .await?;

        Ok(after)
    }
}

fn describe(schedule: &CadenceSchedule) -> serde_json::Value {
    serde_json::json!({
        "current": schedule.current.to_string(),
        "next": schedule.next.map(|(cadence, from)| serde_json::json!({
            "cadence": cadence.to_string(),
            "from": from.to_string(),
        })),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    use chrono::TimeZone;

    use crate::{
        audit::ports::MockAuditRepository,
        billing::ports::MockBillingCadenceRepository,
        organisation::{
            Organisation,
            value_objects::{
                OrganisationLimits, OrganisationName, OrganisationSlug, OrganisationStatus, Plan,
            },
        },
        platform::{EstatePage, EstateQuery, PlatformRights, Tenant, TenantPage, TenantQuery},
        user::{User, ports::UserRepository},
    };

    const ORGANISATION: Uuid = Uuid::from_u128(1);

    fn tenant() -> Tenant {
        let now = Utc::now();
        let plan = Plan::Free;

        Tenant {
            organisation: Organisation {
                id: OrganisationId(ORGANISATION),
                name: OrganisationName::new("Acme").expect("a name"),
                slug: OrganisationSlug::new("acme").expect("a slug"),
                owner_id: crate::user::UserId(Uuid::from_u128(2)),
                status: OrganisationStatus::Active,
                plan,
                limits: OrganisationLimits::from_plan(&plan),
                created_at: now,
                updated_at: now,
                deleted_at: None,
                mcp_enabled: false,
            },
            deployments: 0,
            members: 1,
        }
    }

    struct OneTenant(Tenant);

    impl EstateRepository for OneTenant {
        async fn list_deployments(&self, _query: &EstateQuery) -> Result<EstatePage, CoreError> {
            unreachable!("the cadence service never lists the estate")
        }

        async fn list_tenants(&self, _query: &TenantQuery) -> Result<TenantPage, CoreError> {
            unreachable!("the cadence service never lists tenants")
        }

        async fn find_tenant(
            &self,
            organisation_id: OrganisationId,
        ) -> Result<Option<Tenant>, CoreError> {
            Ok((organisation_id == self.0.organisation.id).then(|| self.0.clone()))
        }
    }

    struct NoUsers;

    impl UserRepository for NoUsers {
        async fn upsert_by_email(&self, _user: &User) -> Result<User, CoreError> {
            unreachable!("nothing here writes a user")
        }

        async fn find_by_sub(&self, _sub: &str) -> Result<Option<User>, CoreError> {
            unreachable!("the caller in these tests is a client, not a person")
        }

        async fn find_by_email(&self, _email: &str) -> Result<Option<User>, CoreError> {
            unreachable!("nothing here looks a user up by email")
        }
    }

    struct Holding(PlatformRights);

    impl PlatformPolicy for Holding {
        async fn require(
            &self,
            _identity: Identity,
            right: PlatformRight,
        ) -> Result<(), CoreError> {
            if self.0.holds(right) {
                return Ok(());
            }

            Err(CoreError::MissingPlatformRight {
                right: right.to_string(),
            })
        }

        async fn rights_of(&self, _identity: Identity) -> Result<PlatformRights, CoreError> {
            Ok(self.0.clone())
        }
    }

    fn caller() -> Identity {
        Identity::Client(autharie_auth::Client {
            id: "me".to_string(),
            client_id: "somebody".to_string(),
            roles: vec![],
            scopes: vec![],
            act: None,
        })
    }

    fn december() -> DateTime<Utc> {
        Utc.with_ymd_and_hms(2026, 12, 20, 9, 0, 0).unwrap()
    }

    fn january() -> BillingPeriod {
        BillingPeriod::new(2027, 1).unwrap()
    }

    fn acting() -> PlatformRights {
        PlatformRights::of([PlatformRight::ActOnTenant])
    }

    type Scheduled = Arc<Mutex<Vec<(BillingCadence, BillingPeriod)>>>;
    type Recorded = Arc<Mutex<Vec<AuditEntry>>>;

    fn service(
        holding: PlatformRights,
    ) -> (
        TenantBillingCadenceServiceImpl<
            OneTenant,
            MockBillingCadenceRepository,
            MockAuditRepository,
            NoUsers,
            Holding,
        >,
        Scheduled,
        Recorded,
    ) {
        let scheduled: Scheduled = Arc::default();
        let recorded: Recorded = Arc::default();

        let mut cadences = MockBillingCadenceRepository::new();
        let kept = Arc::clone(&scheduled);
        cadences
            .expect_schedule()
            .returning(move |_, cadence, from| {
                kept.lock().expect("the writes").push((cadence, from));
                Box::pin(async { Ok(()) })
            });
        let seen = Arc::clone(&scheduled);
        cadences.expect_of().returning(move |_, _| {
            let next = seen.lock().expect("the writes").last().copied();
            Box::pin(async move {
                Ok(CadenceSchedule {
                    current: BillingCadence::Hourly,
                    next,
                })
            })
        });

        let mut audit = MockAuditRepository::new();
        let heard = Arc::clone(&recorded);
        audit.expect_append().returning(move |entry| {
            heard.lock().expect("the entries").push(entry);
            Box::pin(async { Ok(()) })
        });

        (
            TenantBillingCadenceServiceImpl::new(
                OneTenant(tenant()),
                cadences,
                audit,
                NoUsers,
                Holding(holding),
            ),
            scheduled,
            recorded,
        )
    }

    #[tokio::test]
    async fn staff_schedule_a_cadence_from_the_next_month_and_it_is_audited_once() {
        let (service, scheduled, recorded) = service(acting());

        let schedule = service
            .set_tenant_billing_cadence(
                caller(),
                OrganisationId(ORGANISATION),
                BillingCadence::Monthly,
                december(),
            )
            .await
            .expect("scheduled");

        assert_eq!(
            *scheduled.lock().expect("the writes"),
            vec![(BillingCadence::Monthly, january())]
        );
        assert_eq!(schedule.current, BillingCadence::Hourly);
        assert_eq!(schedule.next, Some((BillingCadence::Monthly, january())));
        assert_eq!(recorded.lock().expect("the entries").len(), 1);
    }

    #[tokio::test]
    async fn without_the_right_to_act_on_a_tenant_nothing_is_written() {
        let (service, scheduled, recorded) =
            service(PlatformRights::of([PlatformRight::ViewEstate]));

        let refused = service
            .set_tenant_billing_cadence(
                caller(),
                OrganisationId(ORGANISATION),
                BillingCadence::Hourly,
                december(),
            )
            .await
            .expect_err("a reader changed a cadence");

        assert!(matches!(
            refused,
            CoreError::MissingPlatformRight { ref right } if right == "act_on_tenant"
        ));
        assert!(scheduled.lock().expect("the writes").is_empty());
        assert!(recorded.lock().expect("the entries").is_empty());
    }

    #[tokio::test]
    async fn an_unknown_organisation_is_said_so_and_nothing_is_written() {
        let (service, scheduled, recorded) = service(acting());

        let refused = service
            .set_tenant_billing_cadence(
                caller(),
                OrganisationId(Uuid::from_u128(99)),
                BillingCadence::Hourly,
                december(),
            )
            .await
            .expect_err("a tenant nobody has");

        assert!(matches!(refused, CoreError::OrganisationNotFound { .. }));
        assert!(scheduled.lock().expect("the writes").is_empty());
        assert!(recorded.lock().expect("the entries").is_empty());
    }

    #[tokio::test]
    async fn reading_the_schedule_needs_the_same_right() {
        let (service, _scheduled, _recorded) =
            service(PlatformRights::of([PlatformRight::ViewEstate]));

        let refused = service
            .tenant_billing_cadence(caller(), OrganisationId(ORGANISATION), december())
            .await
            .expect_err("a reader read a cadence");

        assert!(matches!(refused, CoreError::MissingPlatformRight { .. }));
    }
}
