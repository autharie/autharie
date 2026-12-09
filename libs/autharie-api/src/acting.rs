use autharie_auth::Identity;
use autharie_core::user::UserId;

use crate::errors::ApiError;

pub fn acting_user(identity: &Identity) -> Result<UserId, ApiError> {
    match identity {
        Identity::User(_) | Identity::Client(_) => {
            identity
                .id()
                .parse::<UserId>()
                .map_err(|e| ApiError::InternalServerError {
                    reason: e.to_string(),
                })
        }
        Identity::ApiToken(_) => Err(ApiError::Forbidden {
            reason: "an API token cannot do this".to_string(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use autharie_auth::ApiToken;
    use uuid::Uuid;

    use super::*;
    use crate::test_helpers::user_identity;

    #[test]
    fn a_person_is_their_user_id() {
        let id = Uuid::new_v4();

        assert_eq!(acting_user(&user_identity(&id.to_string())).unwrap().0, id);
    }

    #[test]
    fn an_api_token_is_not_a_person() {
        let token = Identity::ApiToken(ApiToken::new(
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            Uuid::new_v4(),
            "ci".to_string(),
        ));

        assert!(matches!(
            acting_user(&token),
            Err(ApiError::Forbidden { .. })
        ));
    }
}
