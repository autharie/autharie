use autharie_auth::Identity;
use autharie_permission::Permissions;

use crate::domain::{
    CoreError,
    logs::ports::LogPolicy,
    organisation::OrganisationId,
    platform::{PlatformRight, PlatformRights, ports::PlatformPolicy},
    role::ports::{PermissionProvider, RolePolicy},
};

#[derive(Debug, Clone, Copy)]
pub struct PolicyContext {
    permissions: Permissions,
}

impl PolicyContext {
    pub fn new(permissions: Permissions) -> Self {
        Self { permissions }
    }

    pub fn permissions(&self) -> Permissions {
        self.permissions
    }

    pub fn can(&self, permission: Permissions) -> bool {
        self.permissions.can(permission)
    }

    pub fn can_any(&self, permissions: &[Permissions]) -> bool {
        self.permissions.has_any(permissions)
    }

    pub fn can_all(&self, permissions: &[Permissions]) -> bool {
        permissions.iter().all(|&perm| self.permissions.can(perm))
    }

    pub fn require_permission(&self, permission: Permissions) -> Result<(), CoreError> {
        if self.can(permission) {
            Ok(())
        } else {
            Err(CoreError::PermissionDenied {
                reason: "insufficient permissions".to_string(),
            })
        }
    }

    pub fn require_any(&self, permissions: &[Permissions]) -> Result<(), CoreError> {
        if self.can_any(permissions) {
            Ok(())
        } else {
            Err(CoreError::PermissionDenied {
                reason: "insufficient permissions".to_string(),
            })
        }
    }

    pub fn require_all(&self, permissions: &[Permissions]) -> Result<(), CoreError> {
        if self.can_all(permissions) {
            Ok(())
        } else {
            Err(CoreError::PermissionDenied {
                reason: "insufficient permissions".to_string(),
            })
        }
    }
}

pub struct AuthariePolicy<R>
where
    R: PermissionProvider,
{
    role_permission_provider: R,
}

impl<R> AuthariePolicy<R>
where
    R: PermissionProvider,
{
    pub fn new(role_permission_provider: R) -> Self {
        Self {
            role_permission_provider,
        }
    }

    /// Resolve, then require. Written once because every rule below is the
    /// same two steps with a different bit, and a rule that reads differently
    /// invites the question of whether it decides differently.
    async fn require(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        permission: Permissions,
    ) -> Result<(), CoreError> {
        let permissions = self
            .role_permission_provider
            .permissions_for_organisation(identity, organisation_id)
            .await?;

        PolicyContext::new(permissions).require_permission(permission)
    }

    async fn require_grant(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        granted: Permissions,
    ) -> Result<(), CoreError> {
        let held = self
            .role_permission_provider
            .permissions_for_organisation(identity, organisation_id)
            .await?;

        if held.can(granted) {
            Ok(())
        } else {
            Err(CoreError::PermissionDenied {
                reason: "a member cannot grant a permission it does not hold".to_string(),
            })
        }
    }
}

impl<R> autharie_domain::upgrades::ports::UpgradePolicy for AuthariePolicy<R>
where
    R: PermissionProvider,
{
    async fn can_upgrade_deployment(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        let permissions = self
            .role_permission_provider
            .permissions_for_organisation(identity, organisation_id)
            .await?;

        PolicyContext::new(permissions).require_permission(Permissions::UPGRADE_INSTANCES)
    }
}

impl<R> autharie_domain::deployments::ports::NetworkAccessPolicy for AuthariePolicy<R>
where
    R: PermissionProvider,
{
    async fn can_view_network_access(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        let permissions = self
            .role_permission_provider
            .permissions_for_organisation(identity, organisation_id)
            .await?;

        PolicyContext::new(permissions).require_permission(Permissions::VIEW_INSTANCES)
    }

    /// MANAGE_INSTANCES, not VIEW. Narrowing an allow list is how a
    /// deployment is taken off the air, so it sits with the other settings
    /// that change what an instance does rather than with reading it.
    async fn can_change_network_access(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        let permissions = self
            .role_permission_provider
            .permissions_for_organisation(identity, organisation_id)
            .await?;

        PolicyContext::new(permissions).require_permission(Permissions::MANAGE_INSTANCES)
    }
}

impl<R> autharie_domain::backups::ports::BackupPolicy for AuthariePolicy<R>
where
    R: PermissionProvider,
{
    async fn can_view_backups(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::VIEW_BACKUPS)
            .await
    }

    /// Its own bit, not MANAGE_INSTANCES. Deciding how long a customer's data
    /// survives, and later where it is written, is not the same right as
    /// resizing an instance.
    async fn can_manage_backups(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::MANAGE_BACKUPS)
            .await
    }
}

impl<R> autharie_domain::deployments::ports::DeploymentPolicy for AuthariePolicy<R>
where
    R: PermissionProvider,
{
    async fn can_view_deployments(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::VIEW_INSTANCES)
            .await
    }

    async fn can_create_deployments(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::CREATE_INSTANCES)
            .await
    }

    async fn can_manage_deployments(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::MANAGE_INSTANCES)
            .await
    }

    async fn can_delete_deployments(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::DELETE_INSTANCES)
            .await
    }
}

impl<R> autharie_domain::billing::ports::BillingPolicy for AuthariePolicy<R>
where
    R: PermissionProvider,
{
    async fn can_view_billing(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::VIEW_BILLING)
            .await
    }

    async fn can_manage_billing(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::MANAGE_BILLING)
            .await
    }
}

impl<R> autharie_domain::organisation::ports::InvitationPolicy for AuthariePolicy<R>
where
    R: PermissionProvider,
{
    /// Seeing what is outstanding is seeing who is on their way in, so it
    /// rides on the same right as seeing who is already there.
    async fn can_view_invitations(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::VIEW_MEMBERS)
            .await
    }

    async fn can_invite_members(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::INVITE_MEMBERS)
            .await
    }

    async fn can_grant(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        granted: Permissions,
    ) -> Result<(), CoreError> {
        self.require_grant(identity, organisation_id, granted).await
    }
}

impl<R> autharie_domain::organisation::ports::MemberPolicy for AuthariePolicy<R>
where
    R: PermissionProvider,
{
    async fn can_view_members(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::VIEW_MEMBERS)
            .await
    }

    async fn can_manage_members(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::MANAGE_MEMBERS)
            .await
    }

    /// Its own bit. Changing what somebody may do can be undone by changing
    /// it back; putting them out cannot, because getting back in needs an
    /// invitation somebody has to send.
    async fn can_remove_members(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::KICK_MEMBERS)
            .await
    }

    async fn can_grant(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        granted: Permissions,
    ) -> Result<(), CoreError> {
        self.require_grant(identity, organisation_id, granted).await
    }
}

impl<R> autharie_domain::support::ports::SupportPolicy for AuthariePolicy<R>
where
    R: PermissionProvider,
{
    async fn can_use_support(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        self.require(identity, organisation_id, Permissions::VIEW_MEMBERS)
            .await
    }
}

impl<R> LogPolicy for AuthariePolicy<R>
where
    R: PermissionProvider,
{
    async fn can_read_logs(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        let permissions = self
            .role_permission_provider
            .permissions_for_organisation(identity, organisation_id)
            .await?;

        PolicyContext::new(permissions).require_permission(Permissions::READ_INSTANCE_LOGS)
    }
}

impl<R> RolePolicy for AuthariePolicy<R>
where
    R: PermissionProvider,
{
    async fn can_view_roles(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        let permissions = self
            .role_permission_provider
            .permissions_for_organisation(identity, organisation_id)
            .await?;

        let context = PolicyContext::new(permissions);
        context.require_any(&[
            Permissions::VIEW_ROLES,
            Permissions::MANAGE_ROLES,
            Permissions::MANAGE_ORGANISATION,
        ])
    }

    async fn can_manage_roles(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<(), CoreError> {
        let permissions = self
            .role_permission_provider
            .permissions_for_organisation(identity, organisation_id)
            .await?;

        let context = PolicyContext::new(permissions);
        context.require_any(&[Permissions::MANAGE_ROLES, Permissions::MANAGE_ORGANISATION])
    }

    async fn can_grant(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        granted: Permissions,
    ) -> Result<(), CoreError> {
        self.require_grant(identity, organisation_id, granted).await
    }
}

/// Platform rights from the realm role in the token, all or none.
#[derive(Debug, Clone, Copy, Default)]
pub struct PlatformRightsPolicy;

impl PlatformRightsPolicy {
    pub fn new() -> Self {
        Self
    }
}

impl PlatformPolicy for PlatformRightsPolicy {
    async fn require(&self, identity: Identity, right: PlatformRight) -> Result<(), CoreError> {
        if self.rights_of(identity).await?.holds(right) {
            return Ok(());
        }

        Err(CoreError::MissingPlatformRight {
            right: right.to_string(),
        })
    }

    async fn rights_of(&self, identity: Identity) -> Result<PlatformRights, CoreError> {
        if identity.is_operator() {
            Ok(PlatformRights::everything())
        } else {
            Ok(PlatformRights::default())
        }
    }
}

#[cfg(test)]
mod tests {

    use super::*;
    use crate::domain::role::ports::PermissionProvider;
    use uuid::Uuid;

    #[derive(Debug, Clone, Copy)]
    struct StaticPermissionProvider {
        permissions: Permissions,
    }

    impl PermissionProvider for StaticPermissionProvider {
        fn permissions_for_organisation(
            &self,
            _identity: Identity,
            _organisation_id: OrganisationId,
        ) -> impl std::future::Future<Output = Result<Permissions, CoreError>> + Send {
            let permissions = self.permissions;
            async move { Ok(permissions) }
        }
    }

    #[test]
    fn policy_context_checks_permissions() {
        let perms = Permissions::VIEW_ROLES | Permissions::MANAGE_ROLES;
        let ctx = PolicyContext::new(perms);

        assert!(ctx.can(Permissions::VIEW_ROLES));
        assert!(ctx.can_any(&[Permissions::MANAGE_ROLES, Permissions::VIEW_MEMBERS]));
        assert!(!ctx.can_all(&[Permissions::VIEW_ROLES, Permissions::MANAGE_ORGANISATION]));
    }

    #[test]
    fn policy_context_require_helpers() {
        let ctx = PolicyContext::new(Permissions::VIEW_ROLES);

        assert!(ctx.require_permission(Permissions::VIEW_ROLES).is_ok());
        assert!(
            ctx.require_any(&[Permissions::MANAGE_ROLES, Permissions::VIEW_ROLES])
                .is_ok()
        );
        assert!(
            ctx.require_all(&[Permissions::VIEW_ROLES, Permissions::MANAGE_ROLES])
                .is_err()
        );
    }

    fn somebody() -> Identity {
        Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: None,
            id: "user-1".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    async fn grant(held: Permissions, granted: Permissions) -> Result<(), CoreError> {
        let policy = AuthariePolicy::new(StaticPermissionProvider { permissions: held });

        RolePolicy::can_grant(&policy, somebody(), OrganisationId(Uuid::new_v4()), granted).await
    }

    #[tokio::test]
    async fn a_right_to_manage_roles_does_not_grant_administrator() {
        for held in [
            Permissions::MANAGE_ROLES,
            Permissions::INVITE_MEMBERS,
            Permissions::MANAGE_MEMBERS,
        ] {
            assert!(matches!(
                grant(held, Permissions::ADMINISTRATOR).await,
                Err(CoreError::PermissionDenied { .. })
            ));
        }
    }

    #[tokio::test]
    async fn a_member_grants_what_it_holds_and_nothing_beyond() {
        let held = Permissions::MANAGE_ROLES | Permissions::VIEW_INSTANCES;

        assert!(grant(held, Permissions::VIEW_INSTANCES).await.is_ok());
        assert!(grant(held, held).await.is_ok());
        assert!(grant(held, Permissions::empty()).await.is_ok());
        assert!(
            grant(
                held,
                Permissions::VIEW_INSTANCES | Permissions::MANAGE_BILLING
            )
            .await
            .is_err()
        );
    }

    #[tokio::test]
    async fn an_administrator_grants_anything() {
        assert!(
            grant(Permissions::ADMINISTRATOR, Permissions::all())
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn autharie_policy_allows_view_roles() {
        let policy = AuthariePolicy::new(StaticPermissionProvider {
            permissions: Permissions::VIEW_ROLES,
        });
        let identity = Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: None,
            id: "user-1".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        });

        let result = policy
            .can_view_roles(identity, OrganisationId(Uuid::new_v4()))
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn autharie_policy_allows_manage_roles_with_manage_permission() {
        let policy = AuthariePolicy::new(StaticPermissionProvider {
            permissions: Permissions::MANAGE_ROLES,
        });
        let identity = Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: None,
            id: "user-1".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        });

        let result = policy
            .can_manage_roles(identity, OrganisationId(Uuid::new_v4()))
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn autharie_policy_allows_view_roles_with_manage_permission() {
        let policy = AuthariePolicy::new(StaticPermissionProvider {
            permissions: Permissions::MANAGE_ROLES,
        });
        let identity = Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: None,
            id: "user-1".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        });

        let result = policy
            .can_view_roles(identity, OrganisationId(Uuid::new_v4()))
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn autharie_policy_denies_manage_roles() {
        let policy = AuthariePolicy::new(StaticPermissionProvider {
            permissions: Permissions::VIEW_ROLES,
        });
        let identity = Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: None,
            id: "user-1".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        });

        let result = policy
            .can_manage_roles(identity, OrganisationId(Uuid::new_v4()))
            .await;

        assert!(result.is_err());
    }

    fn test_identity() -> Identity {
        Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: None,
            id: "user-1".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles: vec![],
        })
    }

    #[tokio::test]
    async fn a_role_holding_only_administrator_passes_every_role_policy_check() {
        let policy = AuthariePolicy::new(StaticPermissionProvider {
            permissions: Permissions::ADMINISTRATOR,
        });
        let organisation_id = OrganisationId(Uuid::new_v4());

        assert!(
            policy
                .can_view_roles(test_identity(), organisation_id)
                .await
                .is_ok()
        );
        assert!(
            policy
                .can_manage_roles(test_identity(), organisation_id)
                .await
                .is_ok()
        );
    }

    fn policy_holding(permissions: Permissions) -> AuthariePolicy<StaticPermissionProvider> {
        AuthariePolicy::new(StaticPermissionProvider { permissions })
    }

    #[tokio::test]
    async fn support_is_open_to_whoever_may_view_members() {
        use autharie_domain::support::ports::SupportPolicy;

        let organisation_id = OrganisationId(Uuid::new_v4());

        assert!(
            policy_holding(Permissions::VIEW_MEMBERS)
                .can_use_support(test_identity(), organisation_id)
                .await
                .is_ok()
        );
        assert!(matches!(
            policy_holding(Permissions::VIEW_BILLING)
                .can_use_support(test_identity(), organisation_id)
                .await,
            Err(CoreError::PermissionDenied { .. })
        ));
    }

    #[tokio::test]
    async fn a_member_holding_view_billing_may_view_billing_and_not_manage_it() {
        use autharie_domain::billing::ports::BillingPolicy;

        let policy = policy_holding(Permissions::VIEW_BILLING);
        let organisation_id = OrganisationId(Uuid::new_v4());

        assert!(
            policy
                .can_view_billing(test_identity(), organisation_id)
                .await
                .is_ok()
        );
        assert!(matches!(
            policy
                .can_manage_billing(test_identity(), organisation_id)
                .await,
            Err(CoreError::PermissionDenied { .. })
        ));
    }

    #[tokio::test]
    async fn a_member_holding_manage_billing_may_manage_billing_and_not_view_it() {
        use autharie_domain::billing::ports::BillingPolicy;

        let policy = policy_holding(Permissions::MANAGE_BILLING);
        let organisation_id = OrganisationId(Uuid::new_v4());

        assert!(
            policy
                .can_manage_billing(test_identity(), organisation_id)
                .await
                .is_ok()
        );
        assert!(matches!(
            policy
                .can_view_billing(test_identity(), organisation_id)
                .await,
            Err(CoreError::PermissionDenied { .. })
        ));
    }

    #[tokio::test]
    async fn a_member_holding_neither_billing_bit_may_do_neither() {
        use autharie_domain::billing::ports::BillingPolicy;

        let policy = policy_holding(Permissions::VIEW_INSTANCES | Permissions::MANAGE_INSTANCES);
        let organisation_id = OrganisationId(Uuid::new_v4());

        assert!(matches!(
            policy
                .can_view_billing(test_identity(), organisation_id)
                .await,
            Err(CoreError::PermissionDenied { .. })
        ));
        assert!(matches!(
            policy
                .can_manage_billing(test_identity(), organisation_id)
                .await,
            Err(CoreError::PermissionDenied { .. })
        ));
    }

    #[tokio::test]
    async fn a_member_holding_both_billing_bits_may_do_both() {
        use autharie_domain::billing::ports::BillingPolicy;

        let policy = policy_holding(Permissions::VIEW_BILLING | Permissions::MANAGE_BILLING);
        let organisation_id = OrganisationId(Uuid::new_v4());

        assert!(
            policy
                .can_view_billing(test_identity(), organisation_id)
                .await
                .is_ok()
        );
        assert!(
            policy
                .can_manage_billing(test_identity(), organisation_id)
                .await
                .is_ok()
        );
    }

    #[tokio::test]
    async fn removing_administrator_from_the_require_any_lists_does_not_change_manage_organisation_access()
     {
        let policy = AuthariePolicy::new(StaticPermissionProvider {
            permissions: Permissions::MANAGE_ORGANISATION,
        });
        let organisation_id = OrganisationId(Uuid::new_v4());

        assert!(
            policy
                .can_view_roles(test_identity(), organisation_id)
                .await
                .is_ok()
        );
        assert!(
            policy
                .can_manage_roles(test_identity(), organisation_id)
                .await
                .is_ok()
        );
    }

    fn identity_with_roles(roles: Vec<String>) -> Identity {
        Identity::User(autharie_auth::User {
            scopes: Vec::new(),
            act: None,
            id: "user-1".to_string(),
            username: "user".to_string(),
            email: None,
            name: None,
            roles,
        })
    }

    #[tokio::test]
    async fn the_operator_role_holds_every_platform_right() {
        let policy = PlatformRightsPolicy::new();
        let identity = identity_with_roles(vec!["autharie-operator".to_string()]);

        assert_eq!(
            policy.rights_of(identity.clone()).await.unwrap(),
            PlatformRights::everything()
        );
        for right in PlatformRight::ALL {
            assert!(policy.require(identity.clone(), right).await.is_ok());
        }
    }

    #[tokio::test]
    async fn without_the_operator_role_every_platform_right_is_missing() {
        let policy = PlatformRightsPolicy::new();
        let identity = identity_with_roles(vec!["member".to_string()]);

        assert!(policy.rights_of(identity.clone()).await.unwrap().is_empty());
        for right in PlatformRight::ALL {
            let refused = policy.require(identity.clone(), right).await;

            assert!(matches!(
                refused,
                Err(CoreError::MissingPlatformRight { right: ref named }) if *named == right.to_string()
            ));
        }
    }
}
