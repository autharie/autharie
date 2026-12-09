use autharie_auth::Identity;
use autharie_permission::require_permission;
use chrono::Utc;
use uuid::Uuid;

use crate::{
    CoreError,
    organisation::OrganisationId,
    role::{
        Role, RoleId,
        commands::{CreateRoleCommand, UpdateRoleCommand},
        declared_permissions,
        ports::{RolePolicy, RoleRepository, RoleService},
    },
};

#[derive(Clone)]
pub struct RoleServiceImpl<R, P>
where
    R: RoleRepository,
    P: RolePolicy,
{
    role_repository: R,
    role_policy: P,
}

impl<R, P> RoleServiceImpl<R, P>
where
    R: RoleRepository,
    P: RolePolicy,
{
    pub fn new(role_repository: R, role_policy: P) -> Self {
        Self {
            role_repository,
            role_policy,
        }
    }
}

impl<R, P> RoleService for RoleServiceImpl<R, P>
where
    R: RoleRepository,
    P: RolePolicy,
{
    async fn create_role(
        &self,
        identity: Identity,
        command: CreateRoleCommand,
    ) -> Result<Role, CoreError> {
        let organisation_id = command.organisation_id.ok_or(CoreError::InternalError(
            "Organisation id is required to create a role".to_string(),
        ))?;
        require_permission!(
            self.role_policy
                .can_manage_roles(identity.clone(), organisation_id)
                .await
        );

        let granted = declared_permissions(command.permissions)?;
        self.role_policy
            .can_grant(identity, organisation_id, granted)
            .await?;

        let role = Role {
            id: RoleId(Uuid::new_v4()),
            name: command.name,
            permissions: command.permissions,
            organisation_id: command.organisation_id,
            color: command.color,
            created_at: Utc::now(),
        };

        self.role_repository.insert(role.clone()).await?;
        Ok(role)
    }

    async fn delete_role(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        role_id: RoleId,
    ) -> Result<(), CoreError> {
        require_permission!(
            self.role_policy
                .can_manage_roles(identity, organisation_id)
                .await
        );

        self.role_repository.delete(organisation_id, role_id).await
    }

    async fn get_role(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        role_id: RoleId,
    ) -> Result<Option<Role>, CoreError> {
        require_permission!(
            self.role_policy
                .can_view_roles(identity, organisation_id)
                .await
        );

        let role = self.role_repository.get_by_id(role_id).await?;
        match role {
            Some(role) if role.organisation_id == Some(organisation_id) => Ok(Some(role)),
            _ => Ok(None),
        }
    }

    async fn list_roles_by_organisation(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
    ) -> Result<Vec<Role>, CoreError> {
        require_permission!(
            self.role_policy
                .can_view_roles(identity, organisation_id)
                .await
        );

        self.role_repository
            .list_by_organisation(organisation_id)
            .await
    }

    async fn update_role(
        &self,
        identity: Identity,
        organisation_id: OrganisationId,
        role_id: RoleId,
        command: UpdateRoleCommand,
    ) -> Result<Role, CoreError> {
        require_permission!(
            self.role_policy
                .can_manage_roles(identity.clone(), organisation_id)
                .await
        );

        if command.is_empty() {
            return Err(CoreError::InternalError(
                "Update command cannot be empty".to_string(),
            ));
        }

        let mut role = self
            .role_repository
            .get_by_id(role_id)
            .await?
            .ok_or(CoreError::InternalError("Role not found".to_string()))?;

        if role.organisation_id != Some(organisation_id) {
            return Err(CoreError::InternalError("Role not found".to_string()));
        }

        if let Some(name) = command.name {
            role.name = name;
        }
        if let Some(permissions) = command.permissions {
            let added = declared_permissions(permissions)?.difference(role.grants());
            self.role_policy
                .can_grant(identity, organisation_id, added)
                .await?;

            role.permissions = permissions;
        }
        if let Some(organisation_id) = command.organisation_id {
            role.organisation_id = Some(organisation_id);
        }
        if let Some(color) = command.color {
            role.color = Some(color);
        }

        self.role_repository.update(role.clone()).await?;
        Ok(role)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::role::ports::{MockRolePolicy, MockRoleRepository};
    use autharie_permission::Permissions;

    fn sample_role(role_id: RoleId, organisation_id: Option<OrganisationId>) -> Role {
        Role {
            id: role_id,
            name: "admin".to_string(),
            permissions: 7,
            organisation_id,
            color: Some("#ff0000".to_string()),
            created_at: Utc::now(),
        }
    }

    fn identity() -> Identity {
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

    fn managing_roles_and_holding(held: Permissions) -> MockRolePolicy {
        let mut policy = MockRolePolicy::new();
        policy
            .expect_can_manage_roles()
            .returning(|_, _| Box::pin(async { Ok(()) }));
        policy.expect_can_grant().returning(move |_, _, granted| {
            let allowed = held.can(granted);
            Box::pin(async move {
                if allowed {
                    Ok(())
                } else {
                    Err(CoreError::PermissionDenied {
                        reason: "not held".to_string(),
                    })
                }
            })
        });
        policy
    }

    fn holding_role(role: Role) -> MockRoleRepository {
        let mut repository = MockRoleRepository::new();
        repository.expect_get_by_id().returning(move |_| {
            let role = role.clone();
            Box::pin(async move { Ok(Some(role)) })
        });
        repository
    }

    #[tokio::test]
    async fn a_role_granting_more_than_its_author_holds_is_not_created() {
        let service = RoleServiceImpl::new(
            MockRoleRepository::new(),
            managing_roles_and_holding(Permissions::MANAGE_ROLES),
        );
        let command =
            CreateRoleCommand::new("everything".to_string(), Permissions::ADMINISTRATOR.bits())
                .with_organisation_id(OrganisationId(Uuid::new_v4()));

        let refused = service.create_role(identity(), command).await;

        assert!(matches!(refused, Err(CoreError::PermissionDenied { .. })));
    }

    #[tokio::test]
    async fn a_role_naming_an_undeclared_bit_is_not_created() {
        let service = RoleServiceImpl::new(
            MockRoleRepository::new(),
            managing_roles_and_holding(Permissions::ADMINISTRATOR),
        );
        let command = CreateRoleCommand::new("future".to_string(), 1 << 40)
            .with_organisation_id(OrganisationId(Uuid::new_v4()));

        let refused = service.create_role(identity(), command).await;

        assert!(matches!(refused, Err(CoreError::UnknownPermissions { .. })));
    }

    #[tokio::test]
    async fn a_role_is_not_raised_above_what_its_editor_holds() {
        let organisation_id = OrganisationId(Uuid::new_v4());
        let role_id = RoleId(Uuid::new_v4());
        let held = Permissions::MANAGE_ROLES | Permissions::VIEW_ROLES;
        let mut existing = sample_role(role_id, Some(organisation_id));
        existing.permissions = held.bits();
        let service =
            RoleServiceImpl::new(holding_role(existing), managing_roles_and_holding(held));
        let command =
            UpdateRoleCommand::new().with_permissions((held | Permissions::ADMINISTRATOR).bits());

        let refused = service
            .update_role(identity(), organisation_id, role_id, command)
            .await;

        assert!(matches!(refused, Err(CoreError::PermissionDenied { .. })));
    }

    #[tokio::test]
    async fn a_role_holding_more_than_its_editor_can_still_be_lowered() {
        let organisation_id = OrganisationId(Uuid::new_v4());
        let role_id = RoleId(Uuid::new_v4());
        let mut existing = sample_role(role_id, Some(organisation_id));
        existing.permissions = (Permissions::ADMINISTRATOR | Permissions::VIEW_ROLES).bits();
        let mut repository = holding_role(existing);
        repository
            .expect_update()
            .times(1)
            .withf(|role| role.permissions == Permissions::VIEW_ROLES.bits())
            .returning(|_| Box::pin(async { Ok(()) }));
        let service = RoleServiceImpl::new(
            repository,
            managing_roles_and_holding(Permissions::MANAGE_ROLES),
        );
        let command = UpdateRoleCommand::new().with_permissions(Permissions::VIEW_ROLES.bits());

        let lowered = service
            .update_role(identity(), organisation_id, role_id, command)
            .await;

        assert!(lowered.is_ok());
    }

    #[tokio::test]
    async fn create_role_persists_role() {
        let mut mock_repo = MockRoleRepository::new();
        let mut mock_policy = MockRolePolicy::new();
        let organisation_id = OrganisationId(Uuid::new_v4());

        mock_policy
            .expect_can_manage_roles()
            .times(1)
            .returning(|_, _| Box::pin(async { Ok(()) }));
        mock_policy
            .expect_can_grant()
            .times(1)
            .returning(|_, _, _| Box::pin(async { Ok(()) }));

        mock_repo
            .expect_insert()
            .times(1)
            .withf(|role| role.name == "admin" && role.permissions == 7)
            .returning(|_| Box::pin(async { Ok(()) }));

        let service = RoleServiceImpl::new(mock_repo, mock_policy);
        let command =
            CreateRoleCommand::new("admin".to_string(), 7).with_organisation_id(organisation_id);

        let result = service.create_role(identity(), command).await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap().name, "admin");
    }

    #[tokio::test]
    async fn delete_role_names_the_organisation_of_the_path() {
        let mut mock_repo = MockRoleRepository::new();
        let mut mock_policy = MockRolePolicy::new();
        let organisation_id = OrganisationId(Uuid::new_v4());
        let role_id = RoleId(Uuid::new_v4());

        mock_policy
            .expect_can_manage_roles()
            .times(1)
            .returning(|_, _| Box::pin(async { Ok(()) }));

        mock_repo
            .expect_delete()
            .times(1)
            .withf(move |organisation, role| *organisation == organisation_id && *role == role_id)
            .returning(|_, _| Box::pin(async { Ok(()) }));

        let service = RoleServiceImpl::new(mock_repo, mock_policy);

        let result = service
            .delete_role(identity(), organisation_id, role_id)
            .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn update_role_rejects_empty_command() {
        let mut mock_policy = MockRolePolicy::new();
        mock_policy
            .expect_can_manage_roles()
            .times(1)
            .returning(|_, _| Box::pin(async { Ok(()) }));

        let service = RoleServiceImpl::new(MockRoleRepository::new(), mock_policy);
        let result = service
            .update_role(
                identity(),
                OrganisationId(Uuid::new_v4()),
                RoleId(Uuid::new_v4()),
                UpdateRoleCommand::new(),
            )
            .await;

        assert!(matches!(result, Err(CoreError::InternalError(_))));
    }

    #[tokio::test]
    async fn update_role_applies_changes() {
        let mut mock_repo = MockRoleRepository::new();
        let mut mock_policy = MockRolePolicy::new();
        let role_id = RoleId(Uuid::new_v4());
        let organisation_id = OrganisationId(Uuid::new_v4());
        let existing_role = sample_role(role_id, Some(organisation_id));

        mock_policy
            .expect_can_manage_roles()
            .times(1)
            .returning(|_, _| Box::pin(async { Ok(()) }));
        mock_policy
            .expect_can_grant()
            .times(1)
            .withf(|_, _, added| added.is_empty())
            .returning(|_, _, _| Box::pin(async { Ok(()) }));

        mock_repo.expect_get_by_id().times(1).returning(move |_| {
            let role = existing_role.clone();
            Box::pin(async move { Ok(Some(role)) })
        });

        mock_repo
            .expect_update()
            .times(1)
            .withf(move |role| {
                role.name == "viewer"
                    && role.permissions == 1
                    && role.organisation_id == Some(organisation_id)
                    && role.color.as_deref() == Some("#00ff00")
            })
            .returning(|_| Box::pin(async { Ok(()) }));

        let service = RoleServiceImpl::new(mock_repo, mock_policy);
        let command = UpdateRoleCommand::new()
            .with_name("viewer".to_string())
            .with_permissions(1)
            .with_organisation_id(organisation_id)
            .with_color("#00ff00".to_string());

        let result = service
            .update_role(identity(), organisation_id, role_id, command)
            .await;
        assert!(result.is_ok());
        let role = result.unwrap();
        assert_eq!(role.name, "viewer");
        assert_eq!(role.permissions, 1);
        assert_eq!(role.organisation_id, Some(organisation_id));
    }

    #[tokio::test]
    async fn update_role_returns_error_when_missing() {
        let mut mock_repo = MockRoleRepository::new();
        let mut mock_policy = MockRolePolicy::new();
        mock_repo
            .expect_get_by_id()
            .times(1)
            .returning(|_| Box::pin(async { Ok(None) }));

        mock_policy
            .expect_can_manage_roles()
            .times(1)
            .returning(|_, _| Box::pin(async { Ok(()) }));

        let service = RoleServiceImpl::new(mock_repo, mock_policy);
        let command = UpdateRoleCommand::new().with_name("viewer".to_string());

        let result = service
            .update_role(
                identity(),
                OrganisationId(Uuid::new_v4()),
                RoleId(Uuid::new_v4()),
                command,
            )
            .await;
        assert!(matches!(result, Err(CoreError::InternalError(_))));
    }

    #[tokio::test]
    async fn list_roles_by_organisation_delegates_to_repository() {
        let mut mock_repo = MockRoleRepository::new();
        let mut mock_policy = MockRolePolicy::new();
        let organisation_id = OrganisationId(Uuid::new_v4());
        let roles = vec![sample_role(RoleId(Uuid::new_v4()), Some(organisation_id))];

        mock_policy
            .expect_can_view_roles()
            .times(1)
            .returning(|_, _| Box::pin(async { Ok(()) }));

        mock_repo
            .expect_list_by_organisation()
            .times(1)
            .returning(move |_| {
                let roles = roles.clone();
                Box::pin(async move { Ok(roles) })
            });

        let service = RoleServiceImpl::new(mock_repo, mock_policy);
        let result = service
            .list_roles_by_organisation(identity(), organisation_id)
            .await;
        assert!(result.is_ok());
        assert_eq!(result.unwrap().len(), 1);
    }
}
