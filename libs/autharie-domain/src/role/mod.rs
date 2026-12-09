use autharie_permission::Permissions;
use chrono::{DateTime, Utc};
use serde::Serialize;
use utoipa::ToSchema;
use uuid::Uuid;

use crate::{CoreError, organisation::OrganisationId};

pub mod commands;
pub mod ports;
pub mod service;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, ToSchema)]
pub struct RoleId(pub Uuid);

impl From<Uuid> for RoleId {
    fn from(value: Uuid) -> Self {
        RoleId(value)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, ToSchema, Serialize)]
pub struct Role {
    pub id: RoleId,
    pub name: String,
    pub permissions: u64,
    pub organisation_id: Option<OrganisationId>,
    pub color: Option<String>,
    pub created_at: DateTime<Utc>,
}

impl Role {
    pub fn grants(&self) -> Permissions {
        Permissions::from_bits_retain(self.permissions)
    }
}

pub fn declared_permissions(bits: u64) -> Result<Permissions, CoreError> {
    Permissions::from_bits(bits).ok_or(CoreError::UnknownPermissions { bits })
}

pub fn granted_by<'a>(roles: impl IntoIterator<Item = &'a Role>) -> Permissions {
    roles
        .into_iter()
        .fold(Permissions::empty(), |granted, role| {
            granted | role.grants()
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::Utc;

    #[test]
    fn a_bit_no_permission_declares_is_refused() {
        let refused = declared_permissions(Permissions::VIEW_ROLES.bits() | 1 << 40);

        assert!(matches!(
            refused,
            Err(CoreError::UnknownPermissions { bits }) if bits & (1 << 40) != 0
        ));
    }

    #[test]
    fn declared_bits_are_read_as_they_are() {
        let bits = (Permissions::VIEW_ROLES | Permissions::ADMINISTRATOR).bits();

        assert_eq!(
            declared_permissions(bits).unwrap(),
            Permissions::VIEW_ROLES | Permissions::ADMINISTRATOR
        );
    }

    #[test]
    fn several_roles_grant_the_union_of_what_each_grants() {
        let role = |permissions: Permissions| Role {
            id: RoleId(Uuid::new_v4()),
            name: "role".to_string(),
            permissions: permissions.bits(),
            organisation_id: None,
            color: None,
            created_at: Utc::now(),
        };
        let roles = [
            role(Permissions::VIEW_ROLES),
            role(Permissions::MANAGE_BILLING),
        ];

        assert_eq!(
            granted_by(&roles),
            Permissions::VIEW_ROLES | Permissions::MANAGE_BILLING
        );
        assert_eq!(granted_by(&[]), Permissions::empty());
    }

    #[test]
    fn role_id_from_uuid() {
        let uuid = Uuid::new_v4();
        let role_id = RoleId::from(uuid);

        assert_eq!(role_id.0, uuid);
    }

    #[test]
    fn role_struct_holds_values() {
        let role = Role {
            id: RoleId(Uuid::new_v4()),
            name: "admin".to_string(),
            permissions: 255,
            organisation_id: None,
            color: Some("#ffffff".to_string()),
            created_at: Utc::now(),
        };

        assert_eq!(role.name, "admin");
        assert_eq!(role.permissions, 255);
        assert!(role.organisation_id.is_none());
        assert_eq!(role.color.as_deref(), Some("#ffffff"));
    }
}
