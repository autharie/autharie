use std::future::Future;

use autharie_auth::Identity;
use chrono::Utc;
use serde::Serialize;
use serde_json::json;
use utoipa::ToSchema;

use crate::{
    CoreError,
    audit::{
        AuditChange,
        fleet::{
            FleetAuditAction, FleetAuditEntry, FleetAuditEntryId, FleetTarget,
            ports::FleetAuditRepository, service::fleet_actor,
        },
    },
    dataplane::{
        blueprint::ClusterBlueprint,
        ports::DataPlaneRepository,
        value_objects::{DataPlaneAllocation, DataPlaneId, Region},
    },
    generate_uuid_v7,
    organisation::{Organisation, OrganisationId, ports::OrganisationRepository},
    platform::{PlatformRight, ports::PlatformPolicy},
};

pub const MAX_ALLOWED_ORGANISATIONS: usize = 100;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum AccessError {
    #[error("a data plane accepts at most {max} organisations, {given} were given")]
    TooMany { max: usize, given: usize },

    #[error("only a shared data plane can be limited to a list of organisations")]
    NotShared,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AllowedOrganisations(Vec<OrganisationId>);

impl AllowedOrganisations {
    pub fn new(mut ids: Vec<OrganisationId>) -> Result<Self, AccessError> {
        ids.sort_by_key(|id| id.0);
        ids.dedup();

        if ids.len() > MAX_ALLOWED_ORGANISATIONS {
            return Err(AccessError::TooMany {
                max: MAX_ALLOWED_ORGANISATIONS,
                given: ids.len(),
            });
        }

        Ok(Self(ids))
    }

    pub fn is_open(&self) -> bool {
        self.0.is_empty()
    }

    pub fn as_slice(&self) -> &[OrganisationId] {
        &self.0
    }

    pub fn contains(&self, id: &OrganisationId) -> bool {
        self.0.binary_search_by_key(&id.0, |held| held.0).is_ok()
    }
}

#[cfg_attr(test, mockall::automock)]
pub trait DataPlaneAccessRepository: Send + Sync {
    fn allowed(
        &self,
        dataplane_id: &DataPlaneId,
    ) -> impl Future<Output = Result<Vec<OrganisationId>, CoreError>> + Send;

    fn replace(
        &self,
        dataplane_id: &DataPlaneId,
        allowed: &AllowedOrganisations,
    ) -> impl Future<Output = Result<(), CoreError>> + Send;

    fn hosted_outside(
        &self,
        dataplane_id: &DataPlaneId,
    ) -> impl Future<Output = Result<Vec<(OrganisationId, u32)>, CoreError>> + Send;

    #[allow(clippy::needless_lifetimes)]
    fn admits_any<'a>(
        &self,
        organisation_id: &OrganisationId,
        candidates: &[DataPlaneId],
        region: Option<&'a Region>,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;
}

#[derive(Debug, Clone, Copy, Default)]
pub struct NoAccessLimits;

impl DataPlaneAccessRepository for NoAccessLimits {
    async fn allowed(&self, _dataplane_id: &DataPlaneId) -> Result<Vec<OrganisationId>, CoreError> {
        Ok(Vec::new())
    }

    async fn replace(
        &self,
        _dataplane_id: &DataPlaneId,
        _allowed: &AllowedOrganisations,
    ) -> Result<(), CoreError> {
        Ok(())
    }

    async fn hosted_outside(
        &self,
        _dataplane_id: &DataPlaneId,
    ) -> Result<Vec<(OrganisationId, u32)>, CoreError> {
        Ok(Vec::new())
    }

    async fn admits_any(
        &self,
        _organisation_id: &OrganisationId,
        _candidates: &[DataPlaneId],
        _region: Option<&Region>,
    ) -> Result<bool, CoreError> {
        Ok(true)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct OrganisationSummary {
    pub id: OrganisationId,
    pub name: String,
    pub slug: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct HostedOrganisation {
    pub id: OrganisationId,
    pub name: String,
    pub slug: String,
    pub deployments: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct DataPlaneAccess {
    pub allowed: Vec<OrganisationSummary>,
    pub hosted_outside: Vec<HostedOrganisation>,
}

pub trait DataPlaneAccessService: Send + Sync {
    fn get_access(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
    ) -> impl Future<Output = Result<DataPlaneAccess, CoreError>> + Send;

    fn set_allowed_organisations(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        organisation_ids: Vec<OrganisationId>,
    ) -> impl Future<Output = Result<DataPlaneAccess, CoreError>> + Send;
}

pub struct DataPlaneAccessServiceImpl<DP, A, O, P, F>
where
    DP: DataPlaneRepository,
    A: DataPlaneAccessRepository,
    O: OrganisationRepository,
    P: PlatformPolicy,
    F: FleetAuditRepository,
{
    dataplane_repository: DP,
    access_repository: A,
    organisation_repository: O,
    policy: P,
    fleet_audit: F,
}

impl<DP, A, O, P, F> DataPlaneAccessServiceImpl<DP, A, O, P, F>
where
    DP: DataPlaneRepository,
    A: DataPlaneAccessRepository,
    O: OrganisationRepository,
    P: PlatformPolicy,
    F: FleetAuditRepository,
{
    pub fn new(
        dataplane_repository: DP,
        access_repository: A,
        organisation_repository: O,
        policy: P,
        fleet_audit: F,
    ) -> Self {
        Self {
            dataplane_repository,
            access_repository,
            organisation_repository,
            policy,
            fleet_audit,
        }
    }

    pub async fn prepare_build(
        &self,
        identity: Identity,
        blueprint: ClusterBlueprint,
        organisation_ids: Vec<OrganisationId>,
    ) -> Result<AllowedOrganisations, CoreError> {
        self.policy
            .require(identity, PlatformRight::OperateFleet)
            .await?;

        if blueprint != ClusterBlueprint::Launch {
            return Err(AccessError::NotShared.into());
        }

        let allowed = AllowedOrganisations::new(organisation_ids)?;
        self.ensure_they_exist(&allowed).await?;

        Ok(allowed)
    }

    pub async fn attach_to_new_plane(
        &self,
        dataplane_id: &DataPlaneId,
        allowed: &AllowedOrganisations,
    ) -> Result<(), CoreError> {
        if allowed.is_open() {
            return Ok(());
        }

        self.access_repository.replace(dataplane_id, allowed).await
    }

    async fn live_organisation(&self, id: &OrganisationId) -> Result<Organisation, CoreError> {
        self.organisation_repository
            .find_by_id(id)
            .await?
            .filter(|organisation| organisation.deleted_at.is_none())
            .ok_or(CoreError::OrganisationNotFound { id: id.0 })
    }

    async fn ensure_they_exist(&self, allowed: &AllowedOrganisations) -> Result<(), CoreError> {
        for id in allowed.as_slice() {
            self.live_organisation(id).await?;
        }

        Ok(())
    }

    async fn describe(&self, dataplane_id: &DataPlaneId) -> Result<DataPlaneAccess, CoreError> {
        let mut allowed = Vec::new();
        for id in self.access_repository.allowed(dataplane_id).await? {
            if let Some(organisation) = self.present(&id).await? {
                allowed.push(OrganisationSummary {
                    id,
                    name: organisation.name.as_str().to_string(),
                    slug: organisation.slug.as_str().to_string(),
                });
            }
        }
        allowed.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.0.cmp(&b.id.0)));

        let mut hosted_outside = Vec::new();
        for (id, deployments) in self.access_repository.hosted_outside(dataplane_id).await? {
            if let Some(organisation) = self.present(&id).await? {
                hosted_outside.push(HostedOrganisation {
                    id,
                    name: organisation.name.as_str().to_string(),
                    slug: organisation.slug.as_str().to_string(),
                    deployments,
                });
            }
        }
        hosted_outside.sort_by(|a, b| a.name.cmp(&b.name).then(a.id.0.cmp(&b.id.0)));

        Ok(DataPlaneAccess {
            allowed,
            hosted_outside,
        })
    }

    async fn present(&self, id: &OrganisationId) -> Result<Option<Organisation>, CoreError> {
        Ok(self
            .organisation_repository
            .find_by_id(id)
            .await?
            .filter(|organisation| organisation.deleted_at.is_none()))
    }
}

impl<DP, A, O, P, F> DataPlaneAccessService for DataPlaneAccessServiceImpl<DP, A, O, P, F>
where
    DP: DataPlaneRepository,
    A: DataPlaneAccessRepository,
    O: OrganisationRepository,
    P: PlatformPolicy,
    F: FleetAuditRepository,
{
    async fn get_access(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
    ) -> Result<DataPlaneAccess, CoreError> {
        self.policy
            .require(identity, PlatformRight::ViewEstate)
            .await?;

        self.dataplane_repository
            .find_by_id(&dataplane_id)
            .await?
            .ok_or(CoreError::DataPlaneNotFound { id: dataplane_id })?;

        self.describe(&dataplane_id).await
    }

    async fn set_allowed_organisations(
        &self,
        identity: Identity,
        dataplane_id: DataPlaneId,
        organisation_ids: Vec<OrganisationId>,
    ) -> Result<DataPlaneAccess, CoreError> {
        self.policy
            .require(identity.clone(), PlatformRight::OperateFleet)
            .await?;

        let plane = self
            .dataplane_repository
            .find_by_id(&dataplane_id)
            .await?
            .ok_or(CoreError::DataPlaneNotFound { id: dataplane_id })?;

        if plane.allocation != DataPlaneAllocation::Shared {
            return Err(AccessError::NotShared.into());
        }

        let allowed = AllowedOrganisations::new(organisation_ids)?;
        self.ensure_they_exist(&allowed).await?;

        let stored =
            AllowedOrganisations::new(self.access_repository.allowed(&dataplane_id).await?)?;

        if stored == allowed {
            return self.describe(&dataplane_id).await;
        }

        let added: Vec<_> = allowed
            .as_slice()
            .iter()
            .filter(|id| !stored.contains(id))
            .map(|id| id.0)
            .collect();
        let removed: Vec<_> = stored
            .as_slice()
            .iter()
            .filter(|id| !allowed.contains(id))
            .map(|id| id.0)
            .collect();

        self.access_repository
            .replace(&dataplane_id, &allowed)
            .await?;

        self.fleet_audit
            .append(FleetAuditEntry::record(
                FleetAuditEntryId(generate_uuid_v7()),
                fleet_actor(&identity),
                FleetAuditAction::DataPlaneOrganisationsChanged,
                FleetTarget::DataPlane { id: dataplane_id },
                Some(AuditChange::new(
                    json!({
                        "organisation_ids": stored.as_slice().iter().map(|id| id.0).collect::<Vec<_>>(),
                    }),
                    json!({
                        "organisation_ids": allowed.as_slice().iter().map(|id| id.0).collect::<Vec<_>>(),
                        "added": added,
                        "removed": removed,
                    }),
                )?),
                Utc::now(),
            ))
            .await?;

        self.describe(&dataplane_id).await
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::{
        audit::fleet::fixtures::Recording,
        dataplane::{
            credential::CloudCredentialId,
            entities::DataPlane,
            ports::MockDataPlaneRepository,
            value_objects::{Capacity, DataPlaneAllocation},
        },
        deployments::DeploymentId,
        organisation::{
            Organisation,
            ports::MockOrganisationRepository,
            value_objects::{OrganisationName, OrganisationSlug, Plan},
        },
        platform::fixtures::Granting,
        user::UserId,
    };
    use uuid::Uuid;

    fn identity() -> Identity {
        Identity::Client(autharie_auth::Client {
            id: "me".to_string(),
            client_id: "somebody".to_string(),
            roles: vec![],
            scopes: vec![],
            act: None,
        })
    }

    fn organisation_id(n: u128) -> OrganisationId {
        OrganisationId(Uuid::from_u128(n))
    }

    fn organisation(n: u128, name: &str, deleted: bool) -> Organisation {
        let mut organisation = Organisation::new(
            OrganisationName::new(name).expect("a name"),
            OrganisationSlug::new(name.to_lowercase()).expect("a slug"),
            UserId(Uuid::from_u128(999)),
            Plan::Free,
        );
        organisation.id = organisation_id(n);
        if deleted {
            organisation.deleted_at = Some(Utc::now());
        }
        organisation
    }

    fn plane(allocation: DataPlaneAllocation) -> DataPlane {
        DataPlane::new(
            allocation,
            Region::new("fr-par"),
            Capacity::new(1000, 1024, 10).expect("a capacity"),
        )
    }

    fn knowing(known: &[(u128, &str, bool)]) -> MockOrganisationRepository {
        let known: Vec<Organisation> = known
            .iter()
            .map(|(n, name, deleted)| organisation(*n, name, *deleted))
            .collect();
        let mut organisations = MockOrganisationRepository::new();
        organisations.expect_find_by_id().returning(move |id| {
            let found = known.iter().find(|held| held.id == *id).cloned();
            Box::pin(async move { Ok(found) })
        });
        organisations
    }

    fn holding(plane: DataPlane) -> MockDataPlaneRepository {
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes.expect_find_by_id().returning(move |_| {
            let found = plane.clone();
            Box::pin(async move { Ok(Some(found)) })
        });
        dataplanes
    }

    type Written = Arc<Mutex<Vec<Vec<OrganisationId>>>>;

    fn storing(stored: Vec<OrganisationId>) -> (MockDataPlaneAccessRepository, Written) {
        let written: Written = Arc::new(Mutex::new(Vec::new()));
        let mut access = MockDataPlaneAccessRepository::new();
        let current = Arc::new(Mutex::new(stored));

        let read = Arc::clone(&current);
        access.expect_allowed().returning(move |_| {
            let held = read.lock().expect("the list").clone();
            Box::pin(async move { Ok(held) })
        });

        let write = Arc::clone(&current);
        let kept = Arc::clone(&written);
        access.expect_replace().returning(move |_, allowed| {
            *write.lock().expect("the list") = allowed.as_slice().to_vec();
            kept.lock()
                .expect("the writes")
                .push(allowed.as_slice().to_vec());
            Box::pin(async { Ok(()) })
        });

        access
            .expect_hosted_outside()
            .returning(|_| Box::pin(async { Ok(Vec::new()) }));

        (access, written)
    }

    type Service = DataPlaneAccessServiceImpl<
        MockDataPlaneRepository,
        MockDataPlaneAccessRepository,
        MockOrganisationRepository,
        Granting,
        Recording,
    >;

    fn service(
        plane: DataPlane,
        access: MockDataPlaneAccessRepository,
        organisations: MockOrganisationRepository,
        granting: Granting,
    ) -> (Service, Recording) {
        let recorded = Recording::new();
        (
            DataPlaneAccessServiceImpl::new(
                holding(plane),
                access,
                organisations,
                granting,
                recorded.clone(),
            ),
            recorded,
        )
    }

    fn operating() -> Granting {
        Granting::only(PlatformRight::OperateFleet)
    }

    const KNOWN: [(u128, &str, bool); 3] = [
        (1, "Alpha", false),
        (2, "Bravo", false),
        (3, "Charlie", false),
    ];

    /// @spec-access-5
    #[tokio::test]
    async fn a_plane_that_is_not_shared_has_no_list() {
        for allocation in [
            DataPlaneAllocation::Dedicated {
                organisation_id: organisation_id(1),
            },
            DataPlaneAllocation::Exclusive {
                organisation_id: organisation_id(1),
                deployment_id: DeploymentId(Uuid::from_u128(5)),
            },
            DataPlaneAllocation::Customer {
                organisation_id: organisation_id(1),
                deployment_id: DeploymentId(Uuid::from_u128(5)),
                credential_id: CloudCredentialId(Uuid::from_u128(6)),
            },
        ] {
            let (access, written) = storing(vec![]);
            let (service, recorded) =
                service(plane(allocation), access, knowing(&KNOWN), operating());

            let refused = service
                .set_allowed_organisations(
                    identity(),
                    DataPlaneId(Uuid::new_v4()),
                    vec![organisation_id(1)],
                )
                .await
                .expect_err("not shared");

            assert!(
                matches!(refused, CoreError::Access(AccessError::NotShared)),
                "{refused}"
            );
            assert!(written.lock().expect("the writes").is_empty());
            assert!(recorded.entries().is_empty());
        }
    }

    /// @spec-access-6
    #[tokio::test]
    async fn an_unknown_organisation_is_refused_and_the_list_is_unchanged() {
        let (access, written) = storing(vec![organisation_id(1)]);
        let (service, recorded) = service(
            plane(DataPlaneAllocation::Shared),
            access,
            knowing(&KNOWN),
            operating(),
        );

        let refused = service
            .set_allowed_organisations(
                identity(),
                DataPlaneId(Uuid::new_v4()),
                vec![organisation_id(2), organisation_id(77)],
            )
            .await
            .expect_err("unknown");

        assert!(
            matches!(refused, CoreError::OrganisationNotFound { id } if id == Uuid::from_u128(77)),
            "{refused}"
        );
        assert!(written.lock().expect("the writes").is_empty());
        assert!(recorded.entries().is_empty());
    }

    #[tokio::test]
    async fn a_soft_deleted_organisation_does_not_exist_for_the_list() {
        let known = [(1, "Alpha", true)];
        let (access, written) = storing(vec![]);
        let (service, _) = service(
            plane(DataPlaneAllocation::Shared),
            access,
            knowing(&known),
            operating(),
        );

        let refused = service
            .set_allowed_organisations(
                identity(),
                DataPlaneId(Uuid::new_v4()),
                vec![organisation_id(1)],
            )
            .await
            .expect_err("deleted");

        assert!(
            matches!(refused, CoreError::OrganisationNotFound { .. }),
            "{refused}"
        );
        assert!(written.lock().expect("the writes").is_empty());
    }

    /// @spec-access-7
    #[test]
    fn more_than_a_hundred_organisations_are_refused() {
        let ids: Vec<_> = (1..=101).map(organisation_id).collect();

        assert_eq!(
            AllowedOrganisations::new(ids),
            Err(AccessError::TooMany {
                max: 100,
                given: 101
            })
        );
    }

    /// @spec-access-7
    #[test]
    fn an_organisation_named_twice_is_stored_once() {
        let allowed = AllowedOrganisations::new(vec![
            organisation_id(2),
            organisation_id(1),
            organisation_id(2),
        ])
        .expect("a list");

        assert_eq!(
            allowed.as_slice(),
            &[organisation_id(1), organisation_id(2)]
        );
        assert!(allowed.contains(&organisation_id(2)));
        assert!(!allowed.contains(&organisation_id(3)));
        assert!(!allowed.is_open());
        assert!(AllowedOrganisations::default().is_open());
    }

    /// @spec-access-7
    #[tokio::test]
    async fn a_hundred_and_one_ids_are_refused_by_the_service_and_nothing_is_written() {
        let (access, written) = storing(vec![]);
        let (service, _) = service(
            plane(DataPlaneAllocation::Shared),
            access,
            knowing(&KNOWN),
            operating(),
        );

        let refused = service
            .set_allowed_organisations(
                identity(),
                DataPlaneId(Uuid::new_v4()),
                (1..=101).map(organisation_id).collect(),
            )
            .await
            .expect_err("too many");

        assert!(
            matches!(refused, CoreError::Access(AccessError::TooMany { .. })),
            "{refused}"
        );
        assert!(written.lock().expect("the writes").is_empty());
    }

    /// @spec-access-9
    #[tokio::test]
    async fn the_stored_list_again_writes_nothing_and_records_nothing() {
        let (access, written) = storing(vec![organisation_id(1), organisation_id(2)]);
        let (service, recorded) = service(
            plane(DataPlaneAllocation::Shared),
            access,
            knowing(&KNOWN),
            operating(),
        );

        let access = service
            .set_allowed_organisations(
                identity(),
                DataPlaneId(Uuid::new_v4()),
                vec![organisation_id(2), organisation_id(1)],
            )
            .await
            .expect("unchanged");

        assert_eq!(access.allowed.len(), 2);
        assert!(written.lock().expect("the writes").is_empty());
        assert!(recorded.entries().is_empty());
    }

    /// @spec-access-9
    #[tokio::test]
    async fn a_change_records_one_entry_with_what_was_added_and_removed() {
        let (access, written) = storing(vec![organisation_id(1), organisation_id(3)]);
        let (service, recorded) = service(
            plane(DataPlaneAllocation::Shared),
            access,
            knowing(&KNOWN),
            operating(),
        );

        let dataplane_id = DataPlaneId(Uuid::new_v4());
        let access = service
            .set_allowed_organisations(
                identity(),
                dataplane_id,
                vec![organisation_id(1), organisation_id(2)],
            )
            .await
            .expect("changed");

        assert_eq!(
            access
                .allowed
                .iter()
                .map(|o| o.name.as_str())
                .collect::<Vec<_>>(),
            vec!["Alpha", "Bravo"]
        );
        assert_eq!(written.lock().expect("the writes").len(), 1);

        let entry = recorded.only();
        assert_eq!(
            entry.action,
            FleetAuditAction::DataPlaneOrganisationsChanged
        );
        assert_eq!(entry.target, FleetTarget::DataPlane { id: dataplane_id });
        let after = entry.change.expect("a change");
        assert_eq!(after.after()["added"], json!([Uuid::from_u128(2)]));
        assert_eq!(after.after()["removed"], json!([Uuid::from_u128(3)]));
    }

    /// @spec-access-10
    #[tokio::test]
    async fn an_empty_list_opens_the_plane_again() {
        let (access, written) = storing(vec![organisation_id(1)]);
        let (service, recorded) = service(
            plane(DataPlaneAllocation::Shared),
            access,
            knowing(&KNOWN),
            operating(),
        );

        let access = service
            .set_allowed_organisations(identity(), DataPlaneId(Uuid::new_v4()), vec![])
            .await
            .expect("opened");

        assert!(access.allowed.is_empty());
        assert_eq!(
            written.lock().expect("the writes").as_slice(),
            &[Vec::new()]
        );
        assert_eq!(recorded.entries().len(), 1);
    }

    /// @spec-access-8
    #[tokio::test]
    async fn the_organisations_hosted_outside_the_list_are_named_with_their_count() {
        let mut access = MockDataPlaneAccessRepository::new();
        access
            .expect_allowed()
            .returning(|_| Box::pin(async { Ok(vec![organisation_id(1)]) }));
        access.expect_hosted_outside().returning(|_| {
            Box::pin(async { Ok(vec![(organisation_id(3), 2), (organisation_id(2), 1)]) })
        });
        let (service, _) = service(
            plane(DataPlaneAllocation::Shared),
            access,
            knowing(&KNOWN),
            Granting::only(PlatformRight::ViewEstate),
        );

        let access = service
            .get_access(identity(), DataPlaneId(Uuid::new_v4()))
            .await
            .expect("read");

        assert_eq!(
            access
                .hosted_outside
                .iter()
                .map(|o| (o.name.as_str(), o.deployments))
                .collect::<Vec<_>>(),
            vec![("Bravo", 1), ("Charlie", 2)]
        );
    }

    #[tokio::test]
    async fn a_soft_deleted_organisation_is_left_out_of_what_is_read() {
        let known = [(1, "Alpha", true), (2, "Bravo", false)];
        let mut access = MockDataPlaneAccessRepository::new();
        access
            .expect_allowed()
            .returning(|_| Box::pin(async { Ok(vec![organisation_id(1), organisation_id(2)]) }));
        access
            .expect_hosted_outside()
            .returning(|_| Box::pin(async { Ok(vec![(organisation_id(1), 4)]) }));
        let (service, _) = service(
            plane(DataPlaneAllocation::Shared),
            access,
            knowing(&known),
            Granting::only(PlatformRight::ViewEstate),
        );

        let access = service
            .get_access(identity(), DataPlaneId(Uuid::new_v4()))
            .await
            .expect("read");

        assert_eq!(access.allowed.len(), 1);
        assert!(access.hosted_outside.is_empty());
    }

    /// @spec-access-11
    #[tokio::test]
    async fn without_operate_fleet_nothing_is_written() {
        let (access, written) = storing(vec![]);
        let (service, recorded) = service(
            plane(DataPlaneAllocation::Shared),
            access,
            knowing(&KNOWN),
            Granting::only(PlatformRight::ViewEstate),
        );

        let refused = service
            .set_allowed_organisations(
                identity(),
                DataPlaneId(Uuid::new_v4()),
                vec![organisation_id(1)],
            )
            .await
            .expect_err("a reader");

        assert!(
            matches!(refused, CoreError::MissingPlatformRight { .. }),
            "{refused}"
        );
        assert!(written.lock().expect("the writes").is_empty());
        assert!(recorded.entries().is_empty());
    }

    #[tokio::test]
    async fn an_unknown_plane_is_not_found() {
        let mut dataplanes = MockDataPlaneRepository::new();
        dataplanes
            .expect_find_by_id()
            .returning(|_| Box::pin(async { Ok(None) }));
        let service = DataPlaneAccessServiceImpl::new(
            dataplanes,
            MockDataPlaneAccessRepository::new(),
            MockOrganisationRepository::new(),
            operating(),
            Recording::new(),
        );

        let refused = service
            .set_allowed_organisations(identity(), DataPlaneId(Uuid::new_v4()), vec![])
            .await
            .expect_err("unknown plane");

        assert!(
            matches!(refused, CoreError::DataPlaneNotFound { .. }),
            "{refused}"
        );
    }

    /// @spec-access-12
    #[tokio::test]
    async fn a_starter_build_with_a_list_is_refused() {
        let (access, _) = storing(vec![]);
        let (service, _) = service(
            plane(DataPlaneAllocation::Shared),
            access,
            knowing(&KNOWN),
            operating(),
        );

        let refused = service
            .prepare_build(
                identity(),
                ClusterBlueprint::Starter,
                vec![organisation_id(1)],
            )
            .await
            .expect_err("starter");

        assert!(
            matches!(refused, CoreError::Access(AccessError::NotShared)),
            "{refused}"
        );
    }

    /// @spec-access-12
    #[tokio::test]
    async fn a_launch_build_with_a_list_keeps_it_for_the_new_plane() {
        let (access, written) = storing(vec![]);
        let (service, _) = service(
            plane(DataPlaneAllocation::Shared),
            access,
            knowing(&KNOWN),
            operating(),
        );

        let allowed = service
            .prepare_build(
                identity(),
                ClusterBlueprint::Launch,
                vec![organisation_id(1)],
            )
            .await
            .expect("launch");
        service
            .attach_to_new_plane(&DataPlaneId(Uuid::new_v4()), &allowed)
            .await
            .expect("stored");

        assert_eq!(
            written.lock().expect("the writes").as_slice(),
            &[vec![organisation_id(1)]]
        );
    }
}
