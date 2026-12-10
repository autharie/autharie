use std::sync::{Arc, Mutex};

use autharie_auth::Identity;
use chrono::{DateTime, Duration, Utc};
use uuid::Uuid;

use super::*;
use crate::{
    CoreError,
    custom_domains::{
        ports::{CustomDomainPolicy, CustomDomainRepository, DomainResolver, LookupError},
        service::CustomDomainServiceImpl,
    },
    dataplane::value_objects::{DataPlaneId, DeploymentResources},
    deployments::{
        Deployment, DeploymentId, DeploymentKind, DeploymentName, DeploymentStatus,
        ports::MockDeploymentRepository,
    },
    organisation::OrganisationId,
    user::UserId,
    version::Version,
};

const ORGANISATION: Uuid = Uuid::from_u128(1);
const DEPLOYMENT: Uuid = Uuid::from_u128(2);
const ZONE: &str = "autharie.fr";
const HOSTNAME: &str = "auth.autharie.fr";

#[derive(Clone, Default)]
struct Memory(Arc<Mutex<Vec<CustomDomain>>>);

impl Memory {
    fn all(&self) -> Vec<CustomDomain> {
        self.0.lock().unwrap().clone()
    }

    fn put(&self, domain: CustomDomain) {
        self.0.lock().unwrap().push(domain);
    }
}

impl CustomDomainRepository for Memory {
    async fn insert(&self, domain: &CustomDomain) -> Result<(), CoreError> {
        self.put(domain.clone());
        Ok(())
    }

    async fn list(&self, deployment_id: DeploymentId) -> Result<Vec<CustomDomain>, CoreError> {
        Ok(self
            .all()
            .into_iter()
            .filter(|domain| domain.deployment_id == deployment_id)
            .collect())
    }

    async fn count_for_insert(&self, deployment_id: DeploymentId) -> Result<usize, CoreError> {
        Ok(self.list(deployment_id).await?.len())
    }

    async fn name_taken(&self, name: &DomainName) -> Result<bool, CoreError> {
        Ok(self.all().iter().any(|domain| domain.name == *name))
    }

    async fn find_for_update(
        &self,
        deployment_id: DeploymentId,
        id: CustomDomainId,
    ) -> Result<Option<CustomDomain>, CoreError> {
        Ok(self
            .all()
            .into_iter()
            .find(|domain| domain.id == id && domain.deployment_id == deployment_id))
    }

    async fn save_check(&self, domain: &CustomDomain) -> Result<(), CoreError> {
        let mut held = self.0.lock().unwrap();
        if let Some(stored) = held.iter_mut().find(|stored| stored.id == domain.id) {
            *stored = domain.clone();
        }
        Ok(())
    }

    async fn delete(
        &self,
        deployment_id: DeploymentId,
        id: CustomDomainId,
    ) -> Result<bool, CoreError> {
        let mut held = self.0.lock().unwrap();
        let before = held.len();
        held.retain(|domain| !(domain.id == id && domain.deployment_id == deployment_id));
        Ok(held.len() != before)
    }
}

#[derive(Clone)]
struct Answers {
    txt: Result<Vec<String>, LookupError>,
    cname: Result<Option<String>, LookupError>,
}

#[derive(Clone)]
struct Dns(Arc<Mutex<Answers>>);

impl Dns {
    fn new() -> Self {
        Self(Arc::new(Mutex::new(Answers {
            txt: Ok(Vec::new()),
            cname: Ok(None),
        })))
    }

    fn publish(&self, txt: &[&str], cname: Option<&str>) {
        *self.0.lock().unwrap() = Answers {
            txt: Ok(txt.iter().map(|text| text.to_string()).collect()),
            cname: Ok(cname.map(str::to_string)),
        };
    }

    fn time_out(&self) {
        *self.0.lock().unwrap() = Answers {
            txt: Err(LookupError::Timeout),
            cname: Err(LookupError::Timeout),
        };
    }
}

impl DomainResolver for Dns {
    async fn txt(&self, _: &str) -> Result<Vec<String>, LookupError> {
        self.0.lock().unwrap().txt.clone()
    }

    async fn cname(&self, _: &str) -> Result<Option<String>, LookupError> {
        self.0.lock().unwrap().cname.clone()
    }
}

#[derive(Clone, Copy)]
struct Policy {
    view: bool,
    manage: bool,
}

fn denied() -> CoreError {
    CoreError::PermissionDenied {
        reason: "insufficient permissions".to_string(),
    }
}

impl CustomDomainPolicy for Policy {
    async fn can_view_domains(&self, _: Identity, _: OrganisationId) -> Result<(), CoreError> {
        if self.view { Ok(()) } else { Err(denied()) }
    }

    async fn can_manage_domains(&self, _: Identity, _: OrganisationId) -> Result<(), CoreError> {
        if self.manage { Ok(()) } else { Err(denied()) }
    }
}

const ALLOWED: Policy = Policy {
    view: true,
    manage: true,
};

type Service = CustomDomainServiceImpl<'static, MockDeploymentRepository, Memory, Dns, Policy>;

fn caller() -> Identity {
    Identity::User(autharie_auth::User {
        id: "user".to_string(),
        username: "user".to_string(),
        email: None,
        name: None,
        roles: vec![],
        scopes: vec![],
        act: None,
    })
}

fn deployment(organisation: Uuid) -> Deployment {
    let at = Utc::now();
    Deployment {
        topology: Default::default(),
        id: DeploymentId(DEPLOYMENT),
        organisation_id: OrganisationId(organisation),
        dataplane_id: DataPlaneId(Uuid::from_u128(3)),
        name: DeploymentName("auth".to_string()),
        kind: DeploymentKind::Ferriskey,
        version: Version::new(26, 0, 1),
        status: DeploymentStatus::Successful,
        namespace: "production-auth".to_string(),
        environment: crate::deployments::environment::Environment::Development,
        offer: None,
        restored_from: None,
        resources: DeploymentResources::DEFAULT,
        created_by: UserId(Uuid::from_u128(4)),
        created_at: at,
        updated_at: at,
        deleted_at: None,
        deployed_at: None,
        auto_upgrade: Default::default(),
        maintenance_window: None,
        network_access: crate::deployments::network::NetworkAccess::Open,
        last_verified_restore_at: None,
        last_restore_drill_seconds: None,
        log_shipping_enabled: false,
        failure_reason: None,
        iam_settings: Default::default(),
        distribution: Default::default(),
    }
}

fn deployments_of(organisation: Uuid) -> MockDeploymentRepository {
    let mut deployments = MockDeploymentRepository::new();
    deployments.expect_get_by_id().returning(move |_| {
        let found = deployment(organisation);
        Box::pin(async move { Ok(Some(found)) })
    });
    deployments
}

struct Fixture {
    memory: Memory,
    dns: Dns,
}

impl Fixture {
    fn new() -> Self {
        Self {
            memory: Memory::default(),
            dns: Dns::new(),
        }
    }

    fn service(&self, policy: Policy, zone: Option<&'static str>) -> Service {
        CustomDomainServiceImpl::new(
            deployments_of(ORGANISATION),
            self.memory.clone(),
            self.dns.clone(),
            policy,
            zone,
        )
    }

    fn standard(&self) -> Service {
        self.service(ALLOWED, Some(ZONE))
    }

    async fn add(&self, name: &str, now: DateTime<Utc>) -> Result<CustomDomainView, CoreError> {
        self.standard()
            .add(
                caller(),
                OrganisationId(ORGANISATION),
                DeploymentId(DEPLOYMENT),
                name,
                now,
            )
            .await
    }

    async fn verify(
        &self,
        id: CustomDomainId,
        now: DateTime<Utc>,
    ) -> Result<CustomDomainView, CoreError> {
        self.standard()
            .verify(
                caller(),
                OrganisationId(ORGANISATION),
                DeploymentId(DEPLOYMENT),
                id,
                now,
            )
            .await
    }

    fn good_records(&self, domain: &CustomDomainView) {
        self.dns
            .publish(&[domain.records[1].value.as_str()], Some(HOSTNAME));
    }
}

fn custom(error: CoreError) -> CustomDomainError {
    match error {
        CoreError::CustomDomain(error) => error,
        other => panic!("not a custom domain error: {other:?}"),
    }
}

fn reason(view: &CustomDomainView) -> &str {
    view.last_error.as_deref().expect("a reason")
}

#[tokio::test]
async fn spec_custom_domains_1_each_invalid_name_is_a_bad_request_shape() {
    let fixture = Fixture::new();
    for name in [
        "",
        "localhost",
        "*.example.com",
        "1.2.3.4",
        "autharie.fr",
        "x.autharie.fr",
    ] {
        let error = fixture.add(name, Utc::now()).await.expect_err("refused");
        assert!(
            matches!(custom(error), CustomDomainError::Invalid { .. }),
            "{name:?}"
        );
    }
    assert!(fixture.memory.all().is_empty());
}

#[tokio::test]
async fn spec_custom_domains_1_a_taken_name_is_a_conflict_whatever_the_deployment() {
    let fixture = Fixture::new();
    fixture.memory.put(CustomDomain::new(
        CustomDomainId(Uuid::from_u128(90)),
        DeploymentId(Uuid::from_u128(91)),
        DomainName::parse("app.example.com", None).unwrap(),
        Utc::now(),
    ));

    let error = fixture
        .add("App.Example.com.", Utc::now())
        .await
        .expect_err("refused");

    assert!(matches!(custom(error), CustomDomainError::NameTaken { .. }));
}

#[tokio::test]
async fn spec_custom_domains_1_an_eleventh_domain_is_a_conflict() {
    let fixture = Fixture::new();
    for index in 0..10 {
        fixture
            .add(&format!("d{index}.example.com"), Utc::now())
            .await
            .expect("within the limit");
    }

    let error = fixture
        .add("d10.example.com", Utc::now())
        .await
        .expect_err("refused");

    assert_eq!(custom(error), CustomDomainError::DomainLimit);
    assert_eq!(fixture.memory.all().len(), 10);
}

#[tokio::test]
async fn spec_custom_domains_1_without_a_zone_adding_is_a_conflict_and_listing_works() {
    let fixture = Fixture::new();
    let service = fixture.service(ALLOWED, None);

    let error = service
        .add(
            caller(),
            OrganisationId(ORGANISATION),
            DeploymentId(DEPLOYMENT),
            "app.example.com",
            Utc::now(),
        )
        .await
        .expect_err("refused");
    let listed = service
        .list(
            caller(),
            OrganisationId(ORGANISATION),
            DeploymentId(DEPLOYMENT),
        )
        .await
        .expect("listing works");

    assert_eq!(custom(error), CustomDomainError::NoZone);
    assert!(listed.is_empty());
}

#[tokio::test]
async fn spec_custom_domains_1_a_foreign_deployment_is_not_found() {
    let fixture = Fixture::new();
    let service = CustomDomainServiceImpl::new(
        deployments_of(Uuid::from_u128(77)),
        fixture.memory.clone(),
        fixture.dns.clone(),
        ALLOWED,
        Some(ZONE),
    );

    let error = service
        .add(
            caller(),
            OrganisationId(ORGANISATION),
            DeploymentId(DEPLOYMENT),
            "app.example.com",
            Utc::now(),
        )
        .await
        .expect_err("refused");

    assert!(matches!(error, CoreError::DeploymentNotFound { .. }));
}

#[tokio::test]
async fn spec_custom_domains_1_a_missing_permission_is_denied_for_every_call() {
    let fixture = Fixture::new();
    let id = fixture.add("app.example.com", Utc::now()).await.unwrap().id;
    let organisation = OrganisationId(ORGANISATION);
    let deployment = DeploymentId(DEPLOYMENT);

    let cannot_view = fixture.service(
        Policy {
            view: false,
            manage: true,
        },
        Some(ZONE),
    );
    assert!(matches!(
        cannot_view.list(caller(), organisation, deployment).await,
        Err(CoreError::PermissionDenied { .. })
    ));

    let cannot_manage = fixture.service(
        Policy {
            view: true,
            manage: false,
        },
        Some(ZONE),
    );
    assert!(
        cannot_manage
            .list(caller(), organisation, deployment)
            .await
            .is_ok()
    );
    assert!(matches!(
        cannot_manage
            .add(
                caller(),
                organisation,
                deployment,
                "b.example.com",
                Utc::now()
            )
            .await,
        Err(CoreError::PermissionDenied { .. })
    ));
    assert!(matches!(
        cannot_manage
            .verify(caller(), organisation, deployment, id, Utc::now())
            .await,
        Err(CoreError::PermissionDenied { .. })
    ));
    assert!(matches!(
        cannot_manage
            .remove(caller(), organisation, deployment, id)
            .await,
        Err(CoreError::PermissionDenied { .. })
    ));
}

#[tokio::test]
async fn spec_custom_domains_2_a_created_domain_is_listed_oldest_first_with_its_records() {
    let fixture = Fixture::new();
    let now = Utc::now();
    let created = fixture.add("First.Example.com", now).await.unwrap();
    fixture
        .add("second.example.com", now + Duration::seconds(1))
        .await
        .unwrap();

    let listed = fixture
        .standard()
        .list(
            caller(),
            OrganisationId(ORGANISATION),
            DeploymentId(DEPLOYMENT),
        )
        .await
        .unwrap();

    assert_eq!(listed.len(), 2);
    assert_eq!(listed[0], created);
    assert_eq!(created.name, "first.example.com");
    assert_eq!(created.status, DomainStatus::Pending);
    assert_eq!(created.records[0].value, HOSTNAME);
    assert_eq!(
        created.records[1].name,
        "_autharie-challenge.first.example.com"
    );
    let token = fixture.memory.all()[0].token.clone();
    assert_eq!(created.records[1].value, token.expected_txt());
}

#[tokio::test]
async fn spec_custom_domains_3_both_records_verify_the_domain() {
    let fixture = Fixture::new();
    let now = Utc::now();
    let created = fixture.add("app.example.com", now).await.unwrap();
    fixture.good_records(&created);

    let verified = fixture
        .verify(created.id, now + Duration::seconds(30))
        .await
        .unwrap();

    assert_eq!(verified.status, DomainStatus::Verified);
    assert_eq!(verified.verified_at, Some(now + Duration::seconds(30)));
    assert_eq!(verified.last_checked_at, Some(now + Duration::seconds(30)));
    assert_eq!(verified.last_error, None);
}

#[tokio::test]
async fn spec_custom_domains_3_a_failed_check_is_cleared_by_a_good_one() {
    let fixture = Fixture::new();
    let now = Utc::now();
    let created = fixture.add("app.example.com", now).await.unwrap();
    let failed = fixture
        .verify(created.id, now + Duration::seconds(20))
        .await
        .unwrap();
    assert!(failed.last_error.is_some());

    fixture.good_records(&created);
    let verified = fixture
        .verify(created.id, now + Duration::seconds(40))
        .await
        .unwrap();

    assert_eq!(verified.last_error, None);
}

#[tokio::test]
async fn spec_custom_domains_3_a_trailing_dot_and_case_on_the_cname_are_ignored() {
    let fixture = Fixture::new();
    let now = Utc::now();
    let created = fixture.add("app.example.com", now).await.unwrap();
    fixture.dns.publish(
        &[created.records[1].value.as_str()],
        Some("Auth.Autharie.FR."),
    );

    let verified = fixture
        .verify(created.id, now + Duration::seconds(20))
        .await
        .unwrap();

    assert_eq!(verified.status, DomainStatus::Verified);
}

#[tokio::test]
async fn spec_custom_domains_3_a_verified_domain_keeps_its_first_verified_at() {
    let fixture = Fixture::new();
    let now = Utc::now();
    let created = fixture.add("app.example.com", now).await.unwrap();
    fixture.good_records(&created);
    fixture
        .verify(created.id, now + Duration::seconds(20))
        .await
        .unwrap();

    let again = fixture
        .verify(created.id, now + Duration::seconds(60))
        .await
        .unwrap();

    assert_eq!(again.verified_at, Some(now + Duration::seconds(20)));
    assert_eq!(again.last_checked_at, Some(now + Duration::seconds(60)));
}

#[tokio::test]
async fn spec_custom_domains_4_a_missing_or_wrong_record_stays_pending_and_says_which() {
    let now = Utc::now();
    let cases: [(&[&str], Option<&str>, &str); 5] = [
        (&[], Some(HOSTNAME), "the TXT record was not found"),
        (
            &["autharie-verify=wrong"],
            Some(HOSTNAME),
            "the TXT record does not hold the expected value",
        ),
        (&["TOKEN"], None, "the CNAME record was not found"),
        (
            &["TOKEN"],
            Some("x.example.com."),
            "the CNAME points to x.example.com",
        ),
        (
            &["other", "TOKEN"],
            Some("auth.autharie.fr.evil.com"),
            "the CNAME points to auth.autharie.fr.evil.com",
        ),
    ];

    for (txt, cname, expected) in cases {
        let fixture = Fixture::new();
        let created = fixture.add("app.example.com", now).await.unwrap();
        let token = created.records[1].value.clone();
        let txt: Vec<&str> = txt
            .iter()
            .map(|text| {
                if *text == "TOKEN" {
                    token.as_str()
                } else {
                    *text
                }
            })
            .collect();
        fixture.dns.publish(&txt, cname);

        let checked = fixture
            .verify(created.id, now + Duration::seconds(20))
            .await
            .unwrap();

        assert_eq!(checked.status, DomainStatus::Pending, "{expected}");
        assert_eq!(reason(&checked), expected);
        assert_eq!(checked.verified_at, None);
        assert_eq!(checked.last_checked_at, Some(now + Duration::seconds(20)));
    }
}

#[tokio::test]
async fn spec_custom_domains_4_a_verified_domain_whose_records_disappear_goes_back_to_pending() {
    let fixture = Fixture::new();
    let now = Utc::now();
    let created = fixture.add("app.example.com", now).await.unwrap();
    fixture.good_records(&created);
    let verified = fixture
        .verify(created.id, now + Duration::seconds(20))
        .await
        .unwrap();
    assert_eq!(verified.status, DomainStatus::Verified);

    fixture.dns.publish(&[], None);
    let back = fixture
        .verify(created.id, now + Duration::seconds(40))
        .await
        .unwrap();

    assert_eq!(back.status, DomainStatus::Pending);
    assert_eq!(back.verified_at, None);
    assert_eq!(reason(&back), "the TXT record was not found");
}

#[tokio::test]
async fn spec_custom_domains_5_a_timeout_keeps_the_status_and_says_the_dns_did_not_answer() {
    let fixture = Fixture::new();
    let now = Utc::now();
    let created = fixture.add("app.example.com", now).await.unwrap();

    fixture.dns.time_out();
    let pending = fixture
        .verify(created.id, now + Duration::seconds(20))
        .await
        .unwrap();
    assert_eq!(pending.status, DomainStatus::Pending);
    assert_eq!(reason(&pending), "the DNS did not answer");
    assert_eq!(pending.last_checked_at, Some(now + Duration::seconds(20)));

    fixture.good_records(&created);
    fixture
        .verify(created.id, now + Duration::seconds(40))
        .await
        .unwrap();
    fixture.dns.time_out();
    let still = fixture
        .verify(created.id, now + Duration::seconds(60))
        .await
        .unwrap();

    assert_eq!(still.status, DomainStatus::Verified);
    assert_eq!(still.verified_at, Some(now + Duration::seconds(40)));
    assert_eq!(reason(&still), "the DNS did not answer");
}

#[tokio::test]
async fn spec_custom_domains_6_a_second_verify_within_ten_seconds_is_refused() {
    let fixture = Fixture::new();
    let now = Utc::now();
    let created = fixture.add("app.example.com", now).await.unwrap();
    fixture
        .verify(created.id, now + Duration::seconds(20))
        .await
        .unwrap();

    let too_soon = fixture
        .verify(created.id, now + Duration::seconds(29))
        .await
        .expect_err("refused");
    let on_time = fixture
        .verify(created.id, now + Duration::seconds(30))
        .await;

    assert!(matches!(
        custom(too_soon),
        CustomDomainError::TooSoon { .. }
    ));
    assert!(on_time.is_ok());
}

#[tokio::test]
async fn spec_custom_domains_6_the_first_verify_is_never_too_soon() {
    let fixture = Fixture::new();
    let now = Utc::now();
    let created = fixture.add("app.example.com", now).await.unwrap();

    assert!(fixture.verify(created.id, now).await.is_ok());
}

#[tokio::test]
async fn spec_custom_domains_6_a_refused_verify_does_not_touch_the_domain() {
    let fixture = Fixture::new();
    let now = Utc::now();
    let created = fixture.add("app.example.com", now).await.unwrap();
    fixture
        .verify(created.id, now + Duration::seconds(20))
        .await
        .unwrap();
    let before = fixture.memory.all();

    fixture.good_records(&created);
    fixture
        .verify(created.id, now + Duration::seconds(21))
        .await
        .expect_err("refused");

    assert_eq!(fixture.memory.all(), before);
}

#[tokio::test]
async fn spec_custom_domains_7_a_deleted_domain_is_gone_and_its_name_can_be_added_again() {
    let fixture = Fixture::new();
    let created = fixture.add("app.example.com", Utc::now()).await.unwrap();

    fixture
        .standard()
        .remove(
            caller(),
            OrganisationId(ORGANISATION),
            DeploymentId(DEPLOYMENT),
            created.id,
        )
        .await
        .unwrap();
    assert!(fixture.memory.all().is_empty());

    let again = fixture.add("app.example.com", Utc::now()).await.unwrap();
    assert_ne!(again.id, created.id);
}

#[tokio::test]
async fn spec_custom_domains_7_an_unknown_domain_is_not_found_to_verify_or_delete() {
    let fixture = Fixture::new();
    let unknown = CustomDomainId(Uuid::from_u128(404));

    let verify = fixture
        .verify(unknown, Utc::now())
        .await
        .expect_err("missing");
    let remove = fixture
        .standard()
        .remove(
            caller(),
            OrganisationId(ORGANISATION),
            DeploymentId(DEPLOYMENT),
            unknown,
        )
        .await
        .expect_err("missing");

    assert!(matches!(custom(verify), CustomDomainError::NotFound { .. }));
    assert!(matches!(custom(remove), CustomDomainError::NotFound { .. }));
}
