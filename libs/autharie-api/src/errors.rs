use autharie_core::{
    CoreError,
    activity::ActivityError,
    agents::AgentError,
    announcements::AnnouncementError,
    api_tokens::ApiTokenError,
    auth_pages::AuthPageError,
    backups::keys::KeyError,
    billing::BillingError,
    custom_domains::CustomDomainError,
    dataplane::{
        access::AccessError,
        credential::CredentialError,
        shape::{ReshapeError, ShapeError},
    },
    exit_surveys::ExitSurveyError,
    iam::IamError,
    portal_images::PortalImageError,
    revenue::RevenueError,
    smtp::SmtpError,
    support::SupportError,
    themes::ThemeError,
    webhooks::WebhookError,
};
use axum::{Json, http::StatusCode, response::IntoResponse};
use serde::Serialize;
use thiserror::Error;
use utoipa::ToSchema;

#[derive(Debug, Error, ToSchema)]
pub enum ApiError {
    #[error("token not found")]
    TokenNotFound,

    #[error("bad request: {reason}")]
    BadRequest { reason: String },

    #[error("internal server error: {reason}")]
    InternalServerError { reason: String },

    #[error("forbidden: {reason}")]
    Forbidden { reason: String },

    /// The request was understood and cannot be satisfied in the current state
    /// of the installation -- no data plane with room, no provisioner to make
    /// one. Not the caller's mistake, so not a 400; not a server fault either,
    /// so not a 500.
    #[error("{reason}")]
    Conflict { reason: String },

    #[error("{reason}")]
    FeatureNotEnabled { reason: String },

    #[error("{reason}")]
    NotFound { reason: String },

    #[error("{reason}")]
    Gone { reason: String },

    #[error("{reason}")]
    TooManyRequests { reason: String },

    #[error("{reason}")]
    Unprocessable { reason: String },

    #[error("{reason}")]
    BadGateway { reason: String },

    #[error("{reason}")]
    IdentityProviderUnavailable { reason: String },

    #[error("{reason}")]
    ServiceUnavailable { reason: String },

    #[error("{reason}")]
    PayloadTooLarge { reason: String },

    #[error("{reason}")]
    UnsupportedMediaType { reason: String },

    #[error("{reason}")]
    InvalidShape { reason: String },

    #[error("{reason}")]
    FleetCapReached { reason: String },

    #[error("{reason}")]
    ReshapeRefused { reason: String },

    #[error("{reason}")]
    ShapeTooSmall { reason: String },

    #[error("{reason}")]
    InvalidAccess { reason: String },

    #[error("{reason}")]
    AccessNotShared { reason: String },

    #[error("{reason}")]
    NoDataPlaneForOrganisation { reason: String },

    #[error("{reason}")]
    OfferOutOfStock { reason: String },

    #[error("{reason}")]
    RegionNotBuildable { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct ApiErrorResponse {
    pub code: String,
    pub status: u16,
    pub message: String,
}

impl ApiErrorResponse {
    pub fn new(code: impl Into<String>, status: StatusCode, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            status: status.as_u16(),
            message: message.into(),
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> axum::response::Response {
        match self {
            ApiError::InternalServerError { reason } => (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ApiErrorResponse::new(
                    "E_INTERNAL_SERVER_ERROR",
                    StatusCode::INTERNAL_SERVER_ERROR,
                    format!("internal server error: {reason}"),
                )),
            )
                .into_response(),
            ApiError::TokenNotFound => (
                StatusCode::UNAUTHORIZED,
                Json(ApiErrorResponse::new(
                    "E_TOKEN_NOT_FOUND",
                    StatusCode::UNAUTHORIZED,
                    "token not found",
                )),
            )
                .into_response(),
            ApiError::BadRequest { reason } => (
                StatusCode::BAD_REQUEST,
                Json(ApiErrorResponse::new(
                    "E_BAD_REQUEST",
                    StatusCode::BAD_REQUEST,
                    format!("bad request: {reason}"),
                )),
            )
                .into_response(),
            ApiError::Forbidden { reason } => (
                StatusCode::FORBIDDEN,
                Json(ApiErrorResponse::new(
                    "E_FORBIDDEN",
                    StatusCode::FORBIDDEN,
                    format!("forbidden: {reason}"),
                )),
            )
                .into_response(),
            ApiError::FeatureNotEnabled { reason } => (
                StatusCode::FORBIDDEN,
                Json(ApiErrorResponse::new(
                    "E_FEATURE_NOT_ENABLED",
                    StatusCode::FORBIDDEN,
                    reason,
                )),
            )
                .into_response(),
            ApiError::Conflict { reason } => (
                StatusCode::CONFLICT,
                Json(ApiErrorResponse::new(
                    "E_CONFLICT",
                    StatusCode::CONFLICT,
                    reason,
                )),
            )
                .into_response(),
            ApiError::NotFound { reason } => (
                StatusCode::NOT_FOUND,
                Json(ApiErrorResponse::new(
                    "E_NOT_FOUND",
                    StatusCode::NOT_FOUND,
                    reason,
                )),
            )
                .into_response(),
            ApiError::Gone { reason } => (
                StatusCode::GONE,
                Json(ApiErrorResponse::new("E_GONE", StatusCode::GONE, reason)),
            )
                .into_response(),
            ApiError::TooManyRequests { reason } => (
                StatusCode::TOO_MANY_REQUESTS,
                Json(ApiErrorResponse::new(
                    "E_TOO_MANY_REQUESTS",
                    StatusCode::TOO_MANY_REQUESTS,
                    reason,
                )),
            )
                .into_response(),
            ApiError::Unprocessable { reason } => (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(ApiErrorResponse::new(
                    "E_UNPROCESSABLE",
                    StatusCode::UNPROCESSABLE_ENTITY,
                    reason,
                )),
            )
                .into_response(),
            ApiError::BadGateway { reason } => (
                StatusCode::BAD_GATEWAY,
                Json(ApiErrorResponse::new(
                    "E_BAD_GATEWAY",
                    StatusCode::BAD_GATEWAY,
                    reason,
                )),
            )
                .into_response(),
            ApiError::IdentityProviderUnavailable { reason } => (
                StatusCode::BAD_GATEWAY,
                Json(ApiErrorResponse::new(
                    "E_IDENTITY_PROVIDER_UNAVAILABLE",
                    StatusCode::BAD_GATEWAY,
                    reason,
                )),
            )
                .into_response(),
            ApiError::ServiceUnavailable { reason } => (
                StatusCode::SERVICE_UNAVAILABLE,
                Json(ApiErrorResponse::new(
                    "E_SERVICE_UNAVAILABLE",
                    StatusCode::SERVICE_UNAVAILABLE,
                    reason,
                )),
            )
                .into_response(),
            ApiError::PayloadTooLarge { reason } => (
                StatusCode::PAYLOAD_TOO_LARGE,
                Json(ApiErrorResponse::new(
                    "E_PAYLOAD_TOO_LARGE",
                    StatusCode::PAYLOAD_TOO_LARGE,
                    reason,
                )),
            )
                .into_response(),
            ApiError::UnsupportedMediaType { reason } => (
                StatusCode::UNSUPPORTED_MEDIA_TYPE,
                Json(ApiErrorResponse::new(
                    "E_UNSUPPORTED_MEDIA_TYPE",
                    StatusCode::UNSUPPORTED_MEDIA_TYPE,
                    reason,
                )),
            )
                .into_response(),
            ApiError::InvalidShape { reason } => (
                StatusCode::BAD_REQUEST,
                Json(ApiErrorResponse::new(
                    "E_INVALID_SHAPE",
                    StatusCode::BAD_REQUEST,
                    reason,
                )),
            )
                .into_response(),
            ApiError::FleetCapReached { reason } => (
                StatusCode::CONFLICT,
                Json(ApiErrorResponse::new(
                    "E_FLEET_CAP_REACHED",
                    StatusCode::CONFLICT,
                    reason,
                )),
            )
                .into_response(),
            ApiError::ReshapeRefused { reason } => (
                StatusCode::CONFLICT,
                Json(ApiErrorResponse::new(
                    "E_RESHAPE_REFUSED",
                    StatusCode::CONFLICT,
                    reason,
                )),
            )
                .into_response(),
            ApiError::ShapeTooSmall { reason } => (
                StatusCode::CONFLICT,
                Json(ApiErrorResponse::new(
                    "E_SHAPE_TOO_SMALL",
                    StatusCode::CONFLICT,
                    reason,
                )),
            )
                .into_response(),
            ApiError::InvalidAccess { reason } => (
                StatusCode::BAD_REQUEST,
                Json(ApiErrorResponse::new(
                    "E_INVALID_ACCESS",
                    StatusCode::BAD_REQUEST,
                    reason,
                )),
            )
                .into_response(),
            ApiError::AccessNotShared { reason } => (
                StatusCode::CONFLICT,
                Json(ApiErrorResponse::new(
                    "E_ACCESS_NOT_SHARED",
                    StatusCode::CONFLICT,
                    reason,
                )),
            )
                .into_response(),
            ApiError::NoDataPlaneForOrganisation { reason } => (
                StatusCode::CONFLICT,
                Json(ApiErrorResponse::new(
                    "E_NO_DATAPLANE_FOR_ORGANISATION",
                    StatusCode::CONFLICT,
                    reason,
                )),
            )
                .into_response(),
            ApiError::RegionNotBuildable { reason } => (
                StatusCode::UNPROCESSABLE_ENTITY,
                Json(ApiErrorResponse::new(
                    "E_REGION_NOT_BUILDABLE",
                    StatusCode::UNPROCESSABLE_ENTITY,
                    reason,
                )),
            )
                .into_response(),
            ApiError::OfferOutOfStock { reason } => (
                StatusCode::CONFLICT,
                Json(ApiErrorResponse::new(
                    "E_OFFER_OUT_OF_STOCK",
                    StatusCode::CONFLICT,
                    reason,
                )),
            )
                .into_response(),
        }
    }
}

impl From<AgentError> for ApiError {
    fn from(value: AgentError) -> Self {
        CoreError::Agent(value).into()
    }
}

impl From<CoreError> for ApiError {
    fn from(value: CoreError) -> Self {
        match value {
            CoreError::FailedCreateOrganisation {
                organisation_name: _,
                reason,
            } => ApiError::BadRequest { reason },
            CoreError::PermissionDenied { reason } => ApiError::Forbidden { reason },
            CoreError::ChatAccountNotLinked => ApiError::Forbidden {
                reason: value.to_string(),
            },
            CoreError::ChatLinkNotFound
            | CoreError::IncidentNotFound
            | CoreError::SignalNotFound
            | CoreError::ScheduleNotFound { .. } => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::IncidentRefused { .. } | CoreError::ScheduleRefused { .. } => {
                ApiError::Conflict {
                    reason: value.to_string(),
                }
            }

            // Placement failures are the caller's business, and each carries a
            // message written to be read. They used to fall through to a
            // catch-all and come back as "an unexpected error occurred" --
            // so asking for a region nothing serves, or for a dedicated
            // deployment this installation cannot provision, looked exactly like
            // a bug in the control plane.
            CoreError::UnknownRegion { .. } => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::NoDataPlaneAvailable { .. }
            | CoreError::DataPlaneAtDeploymentLimit { .. }
            | CoreError::ProvisioningUnavailable { .. } => ApiError::Conflict {
                reason: value.to_string(),
            },

            // Same reasoning for the catalogue. Publishing a version twice and
            // moving a release backwards are both things the caller can see and
            // correct, and each error already says which release and why.
            CoreError::ReleaseAlreadyExists { .. } | CoreError::InvalidReleaseTransition { .. } => {
                ApiError::Conflict {
                    reason: value.to_string(),
                }
            }
            CoreError::FeatureNotEnabled { .. } => ApiError::FeatureNotEnabled {
                reason: value.to_string(),
            },
            CoreError::UnknownFeature { .. }
            | CoreError::UnknownQuota { .. }
            | CoreError::ReleaseNotFound { .. }
            | CoreError::DeploymentNotFound { .. }
            | CoreError::BackupNotFound { .. }
            | CoreError::OrganisationNotFound { .. }
            | CoreError::MemberNotFound { .. } => ApiError::NotFound {
                reason: value.to_string(),
            },

            // Nothing the caller can change about the request. The archive is
            // real and they may restore it; it does not fit what it would be
            // restored onto, and the message says which half disagrees.
            CoreError::BackupNotRestorable { .. }
            | CoreError::BackupFromALaterRelease { .. }
            | CoreError::BackupLockedToPostgresMajor { .. }
            | CoreError::CutoverRefused { .. } => ApiError::Conflict {
                reason: value.to_string(),
            },

            // Not a 403: no role opens this, only a different plan does, and
            // the message names which one.
            CoreError::OfferNotOpenToPlan { .. } => ApiError::Conflict {
                reason: value.to_string(),
            },

            // A 403, and the message names the right. A refusal saying only
            // "forbidden" sends an operator looking for a role inside an
            // organisation, which is a different system answering a different
            // question.
            CoreError::MissingPlatformRight { .. } => ApiError::Forbidden {
                reason: value.to_string(),
            },

            // Not a 400 either: the plan is a real one and the caller may
            // choose it. What is in the way is the tenant, and the message
            // names it.
            | CoreError::PlanBelowWhatIsInUse { .. }
            // Not a 400: the request is well formed and the caller may ask.
            // What refuses it is the state of the cluster.
            | CoreError::DataPlaneCannotReturnToService { .. }
            | CoreError::DataPlaneCannotBeRemoved { .. } => ApiError::Conflict {
                reason: value.to_string(),
            },

            CoreError::InvalidDumpName { .. } => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::DumpNotFound { .. } => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::DeploymentNotOnSharedDatabase { .. }
            | CoreError::DeploymentNotRunning { .. }
            | CoreError::DumpRestoreInFlight { .. }
            | CoreError::NoArchiveBucket => ApiError::Conflict {
                reason: value.to_string(),
            },

            CoreError::UnknownPlatformRight { .. } => ApiError::BadRequest {
                reason: value.to_string(),
            },

            // State the caller can see and act on: an archive is on its way,
            // and the message says when it was asked for.
            CoreError::BackupAlreadyUnderway { .. } => ApiError::Conflict {
                reason: value.to_string(),
            },

            // Not a permission the caller could go and ask for: nobody holds
            // one that removes an owner. A 403 would send them looking for a
            // role that does not exist.
            CoreError::OwnerCannotBeRemoved { .. } => ApiError::Conflict {
                reason: value.to_string(),
            },

            // The caller sent a role id; which one was wrong is the only
            // thing they need, and it is in the message.
            CoreError::RoleNotInOrganisation { .. }
            | CoreError::UnknownPermissions { .. }
            | CoreError::NotAnEmail { .. } => {
                ApiError::BadRequest {
                    reason: value.to_string(),
                }
            }

            // Says nothing about which of "never existed", "was revoked" or
            // "belongs to another organisation" it is. Telling them apart
            // lets somebody holding a wrong link learn which links are real.
            CoreError::InvitationNotFound => ApiError::NotFound {
                reason: value.to_string(),
            },

            // Told apart from the one above on purpose: somebody who really
            // was invited needs to know to ask for another link rather than
            // go hunting for a typo they did not make.
            CoreError::InvitationExpired { .. }
            | CoreError::InvitationAlreadyAccepted
            | CoreError::InvitationRevoked
            | CoreError::AlreadyAMember { .. } => ApiError::Conflict {
                reason: value.to_string(),
            },

            // Forbidden rather than not-found: the link is real, and saying
            // so costs nothing -- whoever is holding it already has it. What
            // they do not get is somebody else's place.
            CoreError::InvitationAddressedToSomebodyElse => ApiError::Forbidden {
                reason: value.to_string(),
            },

            // An upgrade refused because the deployment is busy, or because the
            // target must not be installed, is state the caller can see and act
            // on. A version that is not ahead is the caller's own mistake.
            CoreError::DeploymentNotUpgradable { .. }
            | CoreError::DeploymentBusy { .. }
            | CoreError::DeploymentStopped { .. }
            | CoreError::DeploymentNotStoppable { .. }
            | CoreError::DeploymentNotStopped { .. }
            | CoreError::DeploymentOrderInFlight { .. }
            | CoreError::ReleaseNotInstallable { .. } => ApiError::Conflict {
                reason: value.to_string(),
            },
            // The cap is the server's answer to a request that was
            // understood, so it says so plainly rather than falling through
            // to a catch-all.
            CoreError::InvalidLogWindow { .. }
            | CoreError::InvalidLogSearchWindow { .. }
            | CoreError::InvalidOncallFeed { .. }
            | CoreError::InvalidChatLink { .. }
            | CoreError::InvalidIncident { .. }
            | CoreError::InvalidSchedule { .. } => {
                ApiError::BadRequest {
                    reason: value.to_string(),
                }
            }
            CoreError::Version(_) => ApiError::BadRequest {
                reason: value.to_string(),
            },

            CoreError::ClusterNotReady { .. } => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::ClusterResizeNotRecorded { .. } => ApiError::InternalServerError {
                reason: value.to_string(),
            },
            CoreError::DeploymentNameReserved { .. } | CoreError::BlueprintNotShared { .. } => {
                ApiError::Unprocessable {
                    reason: value.to_string(),
                }
            }
            CoreError::DeploymentNameTaken
            | CoreError::OrganisationLimitReached { .. } => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::Profile(_) | CoreError::Distribution(_) | CoreError::Resize(_) => {
                ApiError::Unprocessable {
                    reason: value.to_string(),
                }
            }
            CoreError::Credential(CredentialError::InUse) => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::Credential(CredentialError::NotFound { .. }) => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::Credential(
                CredentialError::MissingPermissions { .. }
                | CredentialError::ExcessPermissions { .. }
                | CredentialError::Invalid,
            ) => ApiError::Unprocessable {
                reason: value.to_string(),
            },
            CoreError::Credential(CredentialError::NotEnabled) => ApiError::ServiceUnavailable {
                reason: value.to_string(),
            },
            CoreError::Credential(CredentialError::Store(_)) => {
                tracing::error!(error = %value, "the credential store failed");

                ApiError::InternalServerError {
                    reason: "the credential store failed".to_string(),
                }
            }
            CoreError::IdentityProviderUnavailable { .. } => {
                tracing::error!(error = %value, "the identity provider failed");

                ApiError::IdentityProviderUnavailable {
                    reason: "the identity provider could not be reached to prepare the invitee's account".to_string(),
                }
            }
            CoreError::Shape(ShapeError::FleetCapReached { .. }) => ApiError::FleetCapReached {
                reason: value.to_string(),
            },
            CoreError::Shape(_) => ApiError::InvalidShape {
                reason: value.to_string(),
            },
            CoreError::Access(AccessError::TooMany { .. }) => ApiError::InvalidAccess {
                reason: value.to_string(),
            },
            CoreError::Access(AccessError::NotShared) => ApiError::AccessNotShared {
                reason: value.to_string(),
            },
            CoreError::NoDataPlaneOpenToOrganisation => ApiError::NoDataPlaneForOrganisation {
                reason: value.to_string(),
            },
            CoreError::OfferOutOfStock { .. } => ApiError::OfferOutOfStock {
                reason: value.to_string(),
            },
            CoreError::RegionNotBuildable { .. } => ApiError::RegionNotBuildable {
                reason: value.to_string(),
            },
            CoreError::Reshape(ReshapeError::TooSmall { .. }) => ApiError::ShapeTooSmall {
                reason: value.to_string(),
            },
            CoreError::Reshape(_) => ApiError::ReshapeRefused {
                reason: value.to_string(),
            },
            CoreError::Provision(_) => ApiError::BadGateway {
                reason: value.to_string(),
            },
            CoreError::OrganisationSuspended { .. } => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::Billing(
                BillingError::TierNotFound { .. }
                | BillingError::OfferNotFound { .. }
                | BillingError::NoBillingAccount
                | BillingError::StatementNotFound { .. },
            ) => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::Billing(
                BillingError::TierRequired
                | BillingError::TierNotSelectable { .. }
                | BillingError::TierDisallowsEngine { .. }
                | BillingError::TierDisallowsHosting { .. }
                | BillingError::RetiredOffer { .. }
                | BillingError::InvalidTierCode { .. }
                | BillingError::InvalidPeriod { .. }
                | BillingError::InvalidHosting { .. }
                | BillingError::InvalidBillingDetails { .. },
            ) => ApiError::Unprocessable {
                reason: value.to_string(),
            },
            CoreError::Billing(
                BillingError::AccountIncomplete
                | BillingError::NoOpenSubscription { .. }
                | BillingError::SubscriptionClosed { .. }
                | BillingError::SubscriptionEndsBeforeStart
                | BillingError::InvalidStatementTransition { .. }
                | BillingError::DatabasePlacementChange { .. }
                | BillingError::DataPlaneModeChange { .. }
                | BillingError::ClusterChange { .. }
                | BillingError::ResizeNotAvailable { .. }
                | BillingError::NoRoomToResize { .. },
            ) => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::Billing(
                BillingError::OfferCodeTaken { .. }
                | BillingError::OfferInUse { .. }
                | BillingError::OfferHasHistory { .. }
                | BillingError::OfferIsLegacy { .. },
            ) => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::Billing(
                BillingError::InvalidEventSignature | BillingError::InvalidOffer { .. },
            ) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::Billing(BillingError::CatalogueUnavailable { .. }) => {
                tracing::error!(error = %value, "the payment catalogue failed");

                ApiError::BadGateway {
                    reason: "the payment provider did not answer as expected".to_string(),
                }
            }
            CoreError::Billing(
                BillingError::Provider { .. } | BillingError::InvoiceMismatch { .. },
            ) => {
                tracing::error!(error = %value, "the payment provider failed");

                ApiError::BadGateway {
                    reason: "the payment provider did not answer as expected".to_string(),
                }
            }
            CoreError::Billing(
                BillingError::NotConfigured | BillingError::InvoiceNotRecordedYet { .. },
            ) => ApiError::ServiceUnavailable {
                reason: value.to_string(),
            },
            CoreError::Webhook(WebhookError::Invalid { .. }) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::Webhook(
                WebhookError::NotFound { .. } | WebhookError::SecretNotReceived,
            ) => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::Webhook(WebhookError::UnsupportedKind) => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::Smtp(SmtpError::Invalid { .. } | SmtpError::PasswordRequired) => {
                ApiError::BadRequest {
                    reason: value.to_string(),
                }
            }
            CoreError::Smtp(SmtpError::NotFound { .. }) => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::Smtp(SmtpError::UnsupportedKind) => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::Iam(IamError::Invalid { .. }) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::Iam(IamError::NotFound { .. }) => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::Iam(IamError::Gone { .. }) => ApiError::Gone {
                reason: value.to_string(),
            },
            CoreError::Iam(IamError::Failed { .. }) => ApiError::Unprocessable {
                reason: value.to_string(),
            },
            CoreError::Iam(IamError::UnsupportedKind) => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::Iam(IamError::TooManyRequests { .. }) => ApiError::TooManyRequests {
                reason: value.to_string(),
            },
            CoreError::Theme(ThemeError::Invalid { .. }) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::Revenue(RevenueError::Invalid { .. }) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::Activity(ActivityError::Invalid { .. }) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::ExitSurvey(ExitSurveyError::Invalid { .. }) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::ApiToken(ApiTokenError::Invalid { .. }) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::ApiToken(ApiTokenError::NameTaken { .. } | ApiTokenError::TokenLimit) => {
                ApiError::Conflict {
                    reason: value.to_string(),
                }
            }
            CoreError::ApiToken(ApiTokenError::NotFound { .. }) => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::AuthPage(AuthPageError::Invalid { .. }) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::AuthPage(AuthPageError::VersionConflict) => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::CustomDomain(CustomDomainError::Invalid { .. }) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::CustomDomain(CustomDomainError::NotFound { .. }) => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::CustomDomain(
                CustomDomainError::NameTaken { .. }
                | CustomDomainError::DomainLimit
                | CustomDomainError::NoZone,
            ) => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::CustomDomain(CustomDomainError::TooSoon { .. }) => {
                ApiError::TooManyRequests {
                    reason: value.to_string(),
                }
            }
            CoreError::PortalImage(PortalImageError::NotFound) => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::PortalImage(PortalImageError::TooLarge { .. }) => {
                ApiError::PayloadTooLarge {
                    reason: value.to_string(),
                }
            }
            CoreError::PortalImage(
                PortalImageError::Unsupported | PortalImageError::ActiveContent,
            ) => {
                ApiError::UnsupportedMediaType {
                    reason: value.to_string(),
                }
            }
            CoreError::PortalImage(PortalImageError::LimitReached { .. }) => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::PortalImage(PortalImageError::Unavailable) => {
                ApiError::ServiceUnavailable {
                    reason: value.to_string(),
                }
            }
            CoreError::Announcement(AnnouncementError::Invalid { .. }) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::Announcement(
                AnnouncementError::NotFound { .. } | AnnouncementError::ImageNotFound,
            ) => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::Announcement(AnnouncementError::ImageTooLarge { .. }) => {
                ApiError::PayloadTooLarge {
                    reason: value.to_string(),
                }
            }
            CoreError::Announcement(AnnouncementError::UnsupportedImage) => {
                ApiError::UnsupportedMediaType {
                    reason: value.to_string(),
                }
            }
            CoreError::Announcement(AnnouncementError::ImagesUnavailable) => {
                ApiError::ServiceUnavailable {
                    reason: value.to_string(),
                }
            }
            CoreError::Announcement(
                AnnouncementError::AlreadyPublished { .. } | AnnouncementError::NotPublished { .. },
            ) => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::Support(SupportError::Invalid { .. }) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::Support(SupportError::NotFound { .. }) => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::Support(
                SupportError::TicketClosed { .. }
                | SupportError::AlreadyDone { .. }
                | SupportError::NotDone { .. },
            ) => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::Agent(AgentError::InvalidCedar { .. }) => ApiError::Unprocessable {
                reason: value.to_string(),
            },
            CoreError::Agent(
                AgentError::Invalid { .. }
                | AgentError::InvalidSealingKey { .. }
                | AgentError::Server(_),
            ) => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::Agent(
                AgentError::PolicyNotFound { .. }
                | AgentError::AutonomousAgentNotFound { .. }
                | AgentError::CredentialNotFound { .. }
                | AgentError::ServerNotFound { .. },
            ) => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::Agent(AgentError::CredentialGone { .. }) => ApiError::Gone {
                reason: value.to_string(),
            },
            CoreError::Agent(
                AgentError::UnsupportedKind
                | AgentError::NotEnabled
                | AgentError::AddressUnknown
                | AgentError::TooManyAutonomousAgents { .. }
                | AgentError::ServerSlugTaken { .. },
            ) => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::Key(KeyError::ProviderUnavailable { .. }) => {
                tracing::error!(error = %value, "the key manager is not available");

                ApiError::ServiceUnavailable {
                    reason: "no key manager is available to protect this secret".to_string(),
                }
            }
            CoreError::InvalidOrganisationName { .. }
            | CoreError::InvalidOrganisationSlug { .. }
            | CoreError::InvalidOrganisationStatus { .. }
            | CoreError::InvalidPlan { .. }
            | CoreError::InvalidOffer { .. }
            | CoreError::InvalidClusterBlueprint { .. }
            | CoreError::OfferOpenedByFlag { .. }
            | CoreError::InvalidEnvironment { .. }
            | CoreError::InvalidRetention { .. }
            | CoreError::InvalidArchiveReport { .. }
            | CoreError::InvalidDeploymentResources { .. }
            | CoreError::InvalidDataPlaneCapacity => ApiError::BadRequest {
                reason: value.to_string(),
            },
            CoreError::InvalidIdentity => ApiError::Forbidden {
                reason: value.to_string(),
            },
            CoreError::OrganisationNotFoundBySlug { .. }
            | CoreError::DataPlaneNotFound { .. }
            | CoreError::LocationNotFound { .. }
            | CoreError::UpgradeRunNotFound { .. } => ApiError::NotFound {
                reason: value.to_string(),
            },
            CoreError::OrganisationSlugAlreadyExists { .. }
            | CoreError::UserOrganisationLimitReached { .. }
            | CoreError::ReleaseNotOffered { .. }
            | CoreError::UpgradeRunAlreadyConcluded { .. }
            | CoreError::LocationInUse { .. }
            | CoreError::NoBackupToVerify { .. } => ApiError::Conflict {
                reason: value.to_string(),
            },
            CoreError::DatabaseError { .. }
            | CoreError::InternalError(_)
            | CoreError::ObjectStore(_)
            | CoreError::Billing(
                BillingError::InvalidAvailability { .. }
                | BillingError::InvalidBillingUnit { .. }
                | BillingError::InvalidPaymentMethodStatus { .. }
                | BillingError::InvalidStatementStatus { .. }
                | BillingError::InvalidBillingCadence { .. }
                | BillingError::InvalidEndReason { .. }
                | BillingError::InvalidProviderReference { .. },
            )
            | CoreError::Key(
                KeyError::KeyUnavailable { .. }
                | KeyError::Refused { .. }
                | KeyError::Malformed { .. }
                | KeyError::InvalidKeyName { .. },
            ) => internal(&value),
        }
    }
}

const INTERNAL_REASON: &str = "an unexpected error occurred";

fn internal(error: &CoreError) -> ApiError {
    tracing::error!(%error, "a request failed on an internal error");

    ApiError::InternalServerError {
        reason: INTERNAL_REASON.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use autharie_core::{
        billing::Hosting,
        dataplane::value_objects::{DataPlaneMode, DeploymentResources},
        offers::{DatabasePlacement, Offer},
    };
    use axum::response::IntoResponse;

    /// The regression this replaced: every placement failure came back as
    /// "unknown error: an unexpected error occurred", so a region nothing
    /// serves was indistinguishable from a bug in the control plane.
    #[test]
    fn placement_failures_keep_their_message_and_get_a_status_that_means_something() {
        let response = ApiError::from(CoreError::UnknownRegion {
            region: "eu-west-9".to_string(),
        })
        .into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let response = ApiError::from(CoreError::NoDataPlaneAvailable {
            region: "local".to_string(),
            mode: "shared".to_string(),
        })
        .into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);

        let response = ApiError::from(CoreError::ProvisioningUnavailable {
            reason: "no provisioner".to_string(),
        })
        .into_response();
        assert_eq!(response.status(), StatusCode::CONFLICT);
    }

    #[tokio::test]
    async fn the_shape_refusals_carry_their_own_code_and_status() {
        use axum::body::to_bytes;

        for (refused, status, code) in [
            (
                CoreError::Shape(ShapeError::Volume {
                    volume_gib: 200,
                    max_volume_gib: 100,
                }),
                StatusCode::BAD_REQUEST,
                "E_INVALID_SHAPE",
            ),
            (
                CoreError::Shape(ShapeError::FleetCapReached {
                    cap: 6,
                    in_use: 5,
                    adding: 2,
                }),
                StatusCode::CONFLICT,
                "E_FLEET_CAP_REACHED",
            ),
            (
                CoreError::Reshape(ReshapeError::AlreadyPending),
                StatusCode::CONFLICT,
                "E_RESHAPE_REFUSED",
            ),
            (
                CoreError::Reshape(ReshapeError::TooSmall {
                    reason: "volume".to_string(),
                }),
                StatusCode::CONFLICT,
                "E_SHAPE_TOO_SMALL",
            ),
            (
                CoreError::Access(AccessError::TooMany {
                    max: 100,
                    given: 101,
                }),
                StatusCode::BAD_REQUEST,
                "E_INVALID_ACCESS",
            ),
            (
                CoreError::Access(AccessError::NotShared),
                StatusCode::CONFLICT,
                "E_ACCESS_NOT_SHARED",
            ),
            (
                CoreError::NoDataPlaneOpenToOrganisation,
                StatusCode::CONFLICT,
                "E_NO_DATAPLANE_FOR_ORGANISATION",
            ),
            (
                CoreError::RegionNotBuildable {
                    region: "pl-waw".to_string(),
                },
                StatusCode::UNPROCESSABLE_ENTITY,
                "E_REGION_NOT_BUILDABLE",
            ),
            (
                CoreError::OfferOutOfStock {
                    offer: autharie_core::offers::Offer::Launch,
                },
                StatusCode::CONFLICT,
                "E_OFFER_OUT_OF_STOCK",
            ),
            (
                CoreError::DataPlaneNotFound {
                    id: autharie_core::dataplane::value_objects::DataPlaneId(uuid::Uuid::nil()),
                },
                StatusCode::NOT_FOUND,
                "E_NOT_FOUND",
            ),
        ] {
            let response = ApiError::from(refused).into_response();
            assert_eq!(response.status(), status);
            let body = to_bytes(response.into_body(), usize::MAX)
                .await
                .expect("a body");
            let body: serde_json::Value = serde_json::from_slice(&body).expect("json");
            assert_eq!(body["code"], code);
        }
    }

    #[test]
    fn a_placement_failure_carries_the_reason_the_domain_wrote() {
        let error = ApiError::from(CoreError::UnknownRegion {
            region: "eu-west-9".to_string(),
        });

        assert!(
            error.to_string().contains("eu-west-9"),
            "the region must survive the conversion: {error}"
        );
    }

    /// The other half of the rule: an internal fault stays opaque. Its message
    /// may name a table, a query or a host, and none of that is the caller's.
    #[test]
    fn the_email_provider_refusals_get_the_status_that_means_something() {
        let status_of = |error: SmtpError| {
            ApiError::from(CoreError::Smtp(error))
                .into_response()
                .status()
        };

        assert_eq!(
            status_of(SmtpError::invalid("bad host")),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            status_of(SmtpError::PasswordRequired),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(
            status_of(SmtpError::NotFound {
                realm: "master".to_string()
            }),
            StatusCode::NOT_FOUND
        );
        assert_eq!(status_of(SmtpError::UnsupportedKind), StatusCode::CONFLICT);
    }

    #[test]
    fn the_iam_refusals_get_the_status_that_means_something() {
        let status_of = |error: IamError| {
            ApiError::from(CoreError::Iam(error))
                .into_response()
                .status()
        };
        let request_id = uuid::Uuid::nil();

        assert_eq!(
            status_of(IamError::invalid("bad realm")),
            StatusCode::BAD_REQUEST
        );
        assert_eq!(status_of(IamError::UnsupportedKind), StatusCode::CONFLICT);
        assert_eq!(
            status_of(IamError::TooManyRequests { max: 10 }),
            StatusCode::TOO_MANY_REQUESTS
        );
        assert_eq!(
            status_of(IamError::NotFound { request_id }),
            StatusCode::NOT_FOUND
        );
        assert_eq!(status_of(IamError::Gone { request_id }), StatusCode::GONE);
        assert_eq!(
            status_of(IamError::Failed {
                message: "too large".to_string()
            }),
            StatusCode::UNPROCESSABLE_ENTITY
        );
    }

    #[test]
    fn a_refused_theme_is_a_bad_request() {
        let status = ApiError::from(CoreError::Theme(ThemeError::invalid("colors.links: bad")))
            .into_response()
            .status();

        assert_eq!(status, StatusCode::BAD_REQUEST);
    }

    #[test]
    fn the_announcement_refusals_get_the_status_that_means_something() {
        use autharie_core::announcements::AnnouncementId;

        let id = AnnouncementId(uuid::Uuid::nil());
        let status_of = |error: AnnouncementError| {
            ApiError::from(CoreError::Announcement(error))
                .into_response()
                .status()
        };

        let invalid = AnnouncementError::Invalid {
            field: "title",
            reason: "must hold between 1 and 120 characters".to_string(),
        };
        assert!(
            ApiError::from(CoreError::Announcement(invalid.clone()))
                .to_string()
                .contains("title")
        );
        assert_eq!(status_of(invalid), StatusCode::BAD_REQUEST);
        assert_eq!(
            status_of(AnnouncementError::NotFound { id }),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            status_of(AnnouncementError::AlreadyPublished { id }),
            StatusCode::CONFLICT
        );
        assert_eq!(
            status_of(AnnouncementError::NotPublished { id }),
            StatusCode::CONFLICT
        );
        assert_eq!(
            status_of(AnnouncementError::ImageNotFound),
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            status_of(AnnouncementError::ImageTooLarge { max: 2_097_152 }),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        assert_eq!(
            status_of(AnnouncementError::UnsupportedImage),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            status_of(AnnouncementError::ImagesUnavailable),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[test]
    fn a_portal_image_is_refused_like_an_announcement_image() {
        let status_of = |error: PortalImageError| {
            ApiError::from(CoreError::PortalImage(error))
                .into_response()
                .status()
        };
        assert_eq!(status_of(PortalImageError::NotFound), StatusCode::NOT_FOUND);
        assert_eq!(
            status_of(PortalImageError::TooLarge { max: 2_097_152 }),
            StatusCode::PAYLOAD_TOO_LARGE
        );
        assert_eq!(
            status_of(PortalImageError::Unsupported),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            status_of(PortalImageError::ActiveContent),
            StatusCode::UNSUPPORTED_MEDIA_TYPE
        );
        assert_eq!(
            status_of(PortalImageError::LimitReached { max: 50 }),
            StatusCode::CONFLICT
        );
        assert_eq!(
            status_of(PortalImageError::Unavailable),
            StatusCode::SERVICE_UNAVAILABLE
        );
    }

    #[test]
    fn an_invalid_exit_survey_field_is_a_bad_request_that_names_it() {
        let error = ApiError::from(CoreError::ExitSurvey(ExitSurveyError::Invalid {
            field: "score",
            reason: "must be between 1 and 5".to_string(),
        }));

        assert!(error.to_string().contains("score"));
        assert_eq!(error.into_response().status(), StatusCode::BAD_REQUEST);
    }

    #[test]
    fn an_internal_error_does_not_leak_its_message() {
        let error = ApiError::from(CoreError::DatabaseError {
            message: "relation \"deployments\" does not exist".to_string(),
        });

        assert!(!error.to_string().contains("deployments"), "{error}");
    }

    #[test]
    fn the_customer_cloud_refusals_get_the_status_that_means_something() {
        use autharie_core::dataplane::{
            cluster_profile::ProfileError, provisioner::ProvisionError,
        };

        for (refused, expected) in [
            (
                CoreError::Profile(ProfileError::NodeRangeInvalid {
                    min_nodes: 3,
                    max_nodes: 1,
                }),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                CoreError::Credential(CredentialError::InUse),
                StatusCode::CONFLICT,
            ),
            (
                CoreError::Credential(CredentialError::NotFound {
                    id: autharie_core::dataplane::credential::CloudCredentialId(uuid::Uuid::nil()),
                }),
                StatusCode::NOT_FOUND,
            ),
            (
                CoreError::Credential(CredentialError::MissingPermissions {
                    missing: vec!["a".to_string()],
                }),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                CoreError::Credential(CredentialError::ExcessPermissions {
                    extra: vec!["b".to_string()],
                }),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                CoreError::Credential(CredentialError::Invalid),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                CoreError::Credential(CredentialError::Store("vault down".to_string())),
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
            (
                CoreError::Credential(CredentialError::NotEnabled),
                StatusCode::SERVICE_UNAVAILABLE,
            ),
            (
                CoreError::Provision(ProvisionError::QuotaExceeded),
                StatusCode::BAD_GATEWAY,
            ),
            (
                CoreError::ClusterNotReady {
                    deployment: uuid::Uuid::nil(),
                    state: "provisioning".to_string(),
                },
                StatusCode::CONFLICT,
            ),
            (
                CoreError::ClusterResizeNotRecorded {
                    deployment: uuid::Uuid::nil(),
                },
                StatusCode::INTERNAL_SERVER_ERROR,
            ),
            (
                CoreError::Resize(
                    autharie_core::dataplane::cluster_profile::ResizeError::NodeTypeChange {
                        current: "a".to_string(),
                        requested: "b".to_string(),
                    },
                ),
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
        ] {
            assert_eq!(ApiError::from(refused).into_response().status(), expected);
        }
    }

    #[test]
    fn a_refused_profile_keeps_its_message() {
        use autharie_core::dataplane::cluster_profile::ProfileError;

        let error = ApiError::from(CoreError::Profile(ProfileError::NodeTypeUnavailable {
            node_type: "gigantic".to_string(),
        }));

        assert!(error.to_string().contains("gigantic"), "{error}");
    }

    #[test]
    fn api_error_into_response_status_codes() {
        let response = ApiError::BadRequest {
            reason: "bad".to_string(),
        }
        .into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);

        let response = ApiError::TokenNotFound.into_response();
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED);

        let response = ApiError::Forbidden {
            reason: "nope".to_string(),
        }
        .into_response();
        assert_eq!(response.status(), StatusCode::FORBIDDEN);

        let response = ApiError::InternalServerError {
            reason: "boom".to_string(),
        }
        .into_response();
        assert_eq!(response.status(), StatusCode::INTERNAL_SERVER_ERROR);
    }

    #[test]
    fn core_error_maps_to_api_error() {
        let err = CoreError::FailedCreateOrganisation {
            organisation_name: "org".to_string(),
            reason: "bad".to_string(),
        };
        assert!(matches!(ApiError::from(err), ApiError::BadRequest { .. }));

        let err = CoreError::PermissionDenied {
            reason: "no".to_string(),
        };
        assert!(matches!(ApiError::from(err), ApiError::Forbidden { .. }));

        let err = CoreError::DatabaseError {
            message: "db".to_string(),
        };
        assert!(matches!(
            ApiError::from(err),
            ApiError::InternalServerError { .. }
        ));
    }

    #[test]
    fn a_database_or_internal_failure_is_a_500_that_says_nothing_of_itself() {
        for error in [
            CoreError::DatabaseError {
                message: "relation \"users\" does not exist".to_string(),
            },
            CoreError::InternalError("the outbox lost row 42".to_string()),
        ] {
            let answered = ApiError::from(error);

            let ApiError::InternalServerError { reason } = &answered else {
                panic!("expected an internal error, got {answered:?}");
            };
            assert_eq!(reason, "an unexpected error occurred");
            assert_eq!(
                answered.into_response().status(),
                StatusCode::INTERNAL_SERVER_ERROR
            );
        }
    }

    #[test]
    fn a_slug_already_taken_and_an_organisation_limit_are_told_to_the_caller() {
        let taken = ApiError::from(CoreError::OrganisationSlugAlreadyExists {
            slug: "acme".to_string(),
        });
        let ApiError::Conflict { reason } = &taken else {
            panic!("expected a conflict, got {taken:?}");
        };
        assert!(reason.contains("acme"), "{reason}");

        let full = ApiError::from(CoreError::UserOrganisationLimitReached { max: 3, current: 3 });
        let ApiError::Conflict { reason } = &full else {
            panic!("expected a conflict, got {full:?}");
        };
        assert!(reason.contains("max: 3"), "{reason}");
    }

    /// A catch-all used to turn anything unmapped into "an unexpected error
    /// occurred". That already happened once to the placement errors, and it
    /// makes a caller's own mistake look like a bug in the control plane.
    #[test]
    fn a_catalogue_error_reaches_the_caller_intact() {
        let capped = ApiError::from(CoreError::InvalidLogWindow {
            requested: 1440,
            max: 60,
        });
        assert!(matches!(capped, ApiError::BadRequest { .. }));
        assert!(capped.to_string().contains("60"), "{capped}");

        let already = ApiError::from(CoreError::ReleaseAlreadyExists {
            release: "ferriskey 26.0.1".to_string(),
        });
        assert!(
            matches!(&already, ApiError::Conflict { reason } if reason.contains("26.0.1")),
            "{already:?}"
        );

        let backwards = ApiError::from(CoreError::InvalidReleaseTransition {
            release: "ferriskey 26.0.1".to_string(),
            from: "withdrawn".to_string(),
            to: "available".to_string(),
        });
        assert!(
            matches!(&backwards, ApiError::Conflict { reason } if reason.contains("withdrawn")),
            "{backwards:?}"
        );

        let absent = ApiError::from(CoreError::ReleaseNotFound {
            release: "ferriskey 99.0.0".to_string(),
        });
        assert!(
            matches!(&absent, ApiError::NotFound { reason } if reason.contains("99.0.0")),
            "{absent:?}"
        );
    }

    /// Same reasoning as the catalogue and placement errors before it: these
    /// are things the caller can correct, and a catch-all would turn every
    /// one of them into "an unexpected error occurred".
    #[test]
    fn an_upgrade_refusal_reaches_the_caller_intact() {
        let busy = ApiError::from(CoreError::DeploymentNotUpgradable {
            deployment: uuid::Uuid::nil(),
            status: "deleting".to_string(),
        });
        assert!(
            matches!(&busy, ApiError::Conflict { reason } if reason.contains("deleting")),
            "{busy:?}"
        );

        let withdrawn = ApiError::from(CoreError::ReleaseNotInstallable {
            release: "ferriskey 25.0.0".to_string(),
            status: "withdrawn".to_string(),
        });
        assert!(
            matches!(&withdrawn, ApiError::Conflict { reason } if reason.contains("withdrawn")),
            "{withdrawn:?}"
        );

        let backwards = ApiError::from(CoreError::Version(
            autharie_core::version::VersionError::NotAhead {
                from: "26.1.0".to_string(),
                to: "26.0.1".to_string(),
            },
        ));
        assert!(
            matches!(&backwards, ApiError::BadRequest { reason } if reason.contains("downgrade")),
            "{backwards:?}"
        );

        let absent = ApiError::from(CoreError::DeploymentNotFound {
            id: uuid::Uuid::nil(),
        });
        assert!(matches!(absent, ApiError::NotFound { .. }), "{absent:?}");

        let busy = ApiError::from(CoreError::DeploymentBusy {
            deployment: uuid::Uuid::nil(),
            status: "upgrading".to_string(),
            operation: "deleted".to_string(),
        });
        assert!(
            matches!(&busy, ApiError::Conflict { reason } if reason.contains("upgrading")),
            "{busy:?}"
        );
    }

    /// The three deployment endpoints used to discard the error and answer
    /// "deployment not found" with a 400 whatever had actually happened. The
    /// domain now says which it was, and this is what carries it through.
    /// Removing an owner is refused for a reason nobody can be granted past,
    /// so it is a conflict rather than a permission problem. A 403 would send
    /// somebody looking for a role that does not exist.
    #[test]
    fn removing_an_owner_is_a_conflict_and_says_so() {
        let refused = ApiError::from(CoreError::OwnerCannotBeRemoved {
            organisation: uuid::Uuid::nil(),
        });

        let ApiError::Conflict { reason } = &refused else {
            panic!("expected a conflict, got {refused:?}");
        };
        assert!(reason.contains("owner"), "{reason}");
    }

    /// The caller sent a list of role ids; which one was wrong is the only
    /// thing they need back.
    #[test]
    fn a_role_from_elsewhere_is_a_bad_request_naming_it() {
        let role = uuid::Uuid::from_u128(7);
        let refused = ApiError::from(CoreError::RoleNotInOrganisation {
            organisation: uuid::Uuid::nil(),
            role,
        });

        let ApiError::BadRequest { reason } = &refused else {
            panic!("expected a bad request, got {refused:?}");
        };
        assert!(reason.contains(&role.to_string()), "{reason}");
    }

    #[test]
    fn somebody_who_is_not_a_member_is_not_found() {
        let absent = ApiError::from(CoreError::MemberNotFound {
            organisation: uuid::Uuid::nil(),
            user: uuid::Uuid::nil(),
        });

        assert!(matches!(absent, ApiError::NotFound { .. }), "{absent:?}");
    }

    /// A restore refused because the archive does not fit is an answer, not a
    /// fault: as a 500 it reads as the platform breaking during an outage,
    /// which is exactly when a restore is asked for.
    #[test]
    fn an_archive_that_does_not_fit_is_a_conflict_rather_than_a_fault() {
        for refused in [
            CoreError::BackupFromALaterRelease {
                backup: uuid::Uuid::nil(),
                taken_on: "keycloak 26.1.0".to_string(),
                target: "keycloak 26.0.0".to_string(),
            },
            CoreError::BackupNotRestorable {
                backup: uuid::Uuid::nil(),
                reason: "it was taken of another deployment".to_string(),
            },
        ] {
            let refused = ApiError::from(refused);

            assert_eq!(
                refused.into_response().status(),
                StatusCode::CONFLICT,
                "an archive that does not fit was not a conflict"
            );
        }
    }

    /// Asking twice is state the caller can act on -- the first archive is on
    /// its way -- rather than a fault. As a 400 with no message it reads as
    /// the request having been malformed.
    #[test]
    fn a_second_ask_while_one_is_coming_is_a_conflict_that_says_when() {
        let refused = ApiError::from(CoreError::BackupAlreadyUnderway {
            since: "2026-09-01T12:09:00Z".to_string(),
        });

        let ApiError::Conflict { reason } = refused else {
            panic!("asking twice was not a conflict");
        };
        assert!(reason.contains("12:09"), "got {reason}");
    }

    /// Reached the caller as an opaque 400 while the endpoint documented a
    /// 404, so following a stale link looked like a malformed request.
    #[test]
    fn an_organisation_nobody_has_is_not_found() {
        let absent = ApiError::from(CoreError::OrganisationNotFound {
            id: uuid::Uuid::nil(),
        });

        assert_eq!(absent.into_response().status(), StatusCode::NOT_FOUND);
    }

    #[test]
    fn an_archive_nobody_has_is_not_found() {
        let absent = ApiError::from(CoreError::BackupNotFound {
            id: uuid::Uuid::nil(),
        });

        assert_eq!(absent.into_response().status(), StatusCode::NOT_FOUND);
    }

    /// Every one of these reached the caller as a 500 "unknown error" while
    /// the endpoint documented a 403 and a 409, which is how a refusal that
    /// works reads as a platform that is broken.
    #[test]
    fn a_platform_refusal_says_which_kind_of_refusal_it_is() {
        for (refused, expected) in [
            (
                CoreError::PlanBelowWhatIsInUse {
                    plan: "starter".to_string(),
                    what: "deployments".to_string(),
                    allowed: 5,
                    in_use: 8,
                },
                StatusCode::CONFLICT,
            ),
            (
                CoreError::MissingPlatformRight {
                    right: "manage_operators".to_string(),
                },
                StatusCode::FORBIDDEN,
            ),
            (
                CoreError::UnknownPlatformRight {
                    value: "root".to_string(),
                },
                StatusCode::BAD_REQUEST,
            ),
        ] {
            let said = ApiError::from(refused);
            let carries = said.to_string();

            assert_eq!(said.into_response().status(), expected, "{carries}");
        }
    }

    #[tokio::test]
    async fn a_feature_that_is_off_is_a_403_with_its_own_code_naming_it() {
        let response = ApiError::from(CoreError::FeatureNotEnabled {
            feature: "customer_cloud".to_string(),
        })
        .into_response();

        assert_eq!(response.status(), StatusCode::FORBIDDEN);
        let bytes = axum::body::to_bytes(response.into_body(), usize::MAX)
            .await
            .expect("a body");
        let body: serde_json::Value = serde_json::from_slice(&bytes).expect("json");
        assert_eq!(body["code"], "E_FEATURE_NOT_ENABLED");
        assert!(
            body["message"]
                .as_str()
                .is_some_and(|message| message.contains("customer_cloud"))
        );
    }

    #[test]
    fn a_feature_nobody_defined_is_not_found() {
        let said = ApiError::from(CoreError::UnknownFeature {
            value: "nope".to_string(),
        });

        assert_eq!(said.into_response().status(), StatusCode::NOT_FOUND);
    }

    /// The refusal names the right. Without the name, an operator reads
    /// "forbidden" and goes looking through their organisation's roles.
    #[test]
    fn a_missing_right_is_named_in_the_refusal() {
        let refused = ApiError::from(CoreError::MissingPlatformRight {
            right: "act_on_tenant".to_string(),
        });

        let ApiError::Forbidden { reason } = refused else {
            panic!("a missing platform right was not a 403");
        };
        assert!(reason.contains("act_on_tenant"), "got {reason}");
    }

    #[test]
    fn an_invalid_search_window_is_a_bad_request_naming_the_problem() {
        let refused = ApiError::from(CoreError::InvalidLogSearchWindow {
            reason: "a search cannot span more than 30 days".to_string(),
        });

        let ApiError::BadRequest { reason } = &refused else {
            panic!("expected a bad request, got {refused:?}");
        };
        assert!(reason.contains("30 days"), "{reason}");
    }

    #[test]
    fn a_missing_deployment_is_not_found_rather_than_a_bad_request() {
        let absent = ApiError::from(CoreError::DeploymentNotFound {
            id: uuid::Uuid::nil(),
        });

        assert!(matches!(absent, ApiError::NotFound { .. }), "{absent:?}");
        assert_eq!(
            absent.into_response().status(),
            StatusCode::NOT_FOUND,
            "the caller sees 404"
        );
    }

    #[test]
    fn a_reserved_name_is_a_422_that_says_so_and_a_taken_name_is_a_409() {
        let reserved = ApiError::from(CoreError::DeploymentNameReserved {
            name: "api".to_string(),
        });
        let ApiError::Unprocessable { reason } = &reserved else {
            panic!("expected unprocessable, got {reserved:?}");
        };
        assert!(reason.contains("reserved") && reason.contains("pick another"));
        assert_eq!(
            reserved.into_response().status(),
            StatusCode::UNPROCESSABLE_ENTITY
        );

        let taken = ApiError::from(CoreError::DeploymentNameTaken);
        let ApiError::Conflict { reason } = &taken else {
            panic!("expected a conflict, got {taken:?}");
        };
        assert_eq!(reason, "this name is already used by another deployment");
    }

    #[test]
    fn stopping_or_starting_what_is_in_the_wrong_state_is_a_conflict_that_names_the_state() {
        let id = uuid::Uuid::nil();
        let stop = ApiError::from(CoreError::DeploymentNotStoppable {
            deployment: id,
            status: "pending".to_string(),
        });
        let start = ApiError::from(CoreError::DeploymentNotStopped {
            deployment: id,
            status: "successful".to_string(),
        });

        let (ApiError::Conflict { reason: stop }, ApiError::Conflict { reason: start }) =
            (&stop, &start)
        else {
            panic!("expected two conflicts, got {stop:?} and {start:?}");
        };
        assert!(stop.contains("pending"));
        assert!(start.contains("successful"));
    }

    #[test]
    fn an_order_while_another_is_unfinished_is_a_conflict_that_says_why() {
        let refused = ApiError::from(CoreError::DeploymentOrderInFlight {
            deployment: uuid::Uuid::nil(),
            reason: "an earlier order has not reached its data plane".to_string(),
        });

        let ApiError::Conflict { reason } = &refused else {
            panic!("expected a conflict, got {refused:?}");
        };
        assert!(reason.contains("has not reached its data plane"));
    }

    #[test]
    fn a_suspended_organisation_is_a_conflict_that_says_so() {
        let refused = ApiError::from(CoreError::OrganisationSuspended {
            reason: "the organisation is suspended".to_string(),
        });

        let ApiError::Conflict { reason } = &refused else {
            panic!("expected a conflict, got {refused:?}");
        };
        assert!(reason.contains("suspended"), "{reason}");
        assert_eq!(refused.into_response().status(), StatusCode::CONFLICT);
    }

    fn billing(error: BillingError) -> ApiError {
        ApiError::from(CoreError::Billing(error))
    }

    #[test]
    fn a_billing_refusal_gets_the_status_that_means_something() {
        let id = uuid::Uuid::nil();
        let cases = [
            (
                BillingError::TierNotFound {
                    code: "pro-2026".to_string(),
                },
                StatusCode::NOT_FOUND,
            ),
            (BillingError::NoBillingAccount, StatusCode::NOT_FOUND),
            (
                BillingError::StatementNotFound {
                    period: "2026-11".to_string(),
                },
                StatusCode::NOT_FOUND,
            ),
            (BillingError::TierRequired, StatusCode::UNPROCESSABLE_ENTITY),
            (
                BillingError::TierNotSelectable {
                    code: "legacy-free".to_string(),
                },
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                BillingError::TierDisallowsEngine {
                    code: "free-2026".to_string(),
                    engine: "keycloak".to_string(),
                },
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                BillingError::TierDisallowsHosting {
                    code: "free-2026".to_string(),
                    hosting: "customer_cloud".to_string(),
                },
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                BillingError::InvalidTierCode {
                    value: "Pro".to_string(),
                },
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                BillingError::InvalidPeriod {
                    value: "2026-13".to_string(),
                },
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                BillingError::InvalidHosting {
                    value: "moon".to_string(),
                },
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (
                BillingError::InvalidBillingDetails {
                    field: "email",
                    reason: "is not an address",
                },
                StatusCode::UNPROCESSABLE_ENTITY,
            ),
            (BillingError::AccountIncomplete, StatusCode::CONFLICT),
            (
                BillingError::NoOpenSubscription { deployment: id },
                StatusCode::CONFLICT,
            ),
            (
                BillingError::SubscriptionClosed { id },
                StatusCode::CONFLICT,
            ),
            (
                BillingError::SubscriptionEndsBeforeStart,
                StatusCode::CONFLICT,
            ),
            (
                BillingError::InvalidStatementTransition {
                    id,
                    from: "paid".to_string(),
                    to: "draft".to_string(),
                },
                StatusCode::CONFLICT,
            ),
            (
                BillingError::DatabasePlacementChange {
                    from: DatabasePlacement::Shared,
                    to: DatabasePlacement::Managed,
                },
                StatusCode::CONFLICT,
            ),
            (
                BillingError::DataPlaneModeChange {
                    from: DataPlaneMode::Shared,
                    to: DataPlaneMode::Dedicated,
                },
                StatusCode::CONFLICT,
            ),
            (
                BillingError::ClusterChange { to: Offer::Dev },
                StatusCode::CONFLICT,
            ),
            (
                BillingError::ResizeNotAvailable {
                    hosting: Hosting::CustomerCloud,
                },
                StatusCode::CONFLICT,
            ),
            (
                BillingError::NoRoomToResize {
                    wanted: DeploymentResources::DEFAULT,
                },
                StatusCode::CONFLICT,
            ),
            (BillingError::InvalidEventSignature, StatusCode::BAD_REQUEST),
            (
                BillingError::OfferNotFound {
                    code: "pro".to_string(),
                },
                StatusCode::NOT_FOUND,
            ),
            (
                BillingError::OfferCodeTaken {
                    code: "pro".to_string(),
                },
                StatusCode::CONFLICT,
            ),
            (
                BillingError::OfferInUse {
                    code: "pro".to_string(),
                    subscriptions: 3,
                },
                StatusCode::CONFLICT,
            ),
            (
                BillingError::OfferHasHistory {
                    code: "pro".to_string(),
                    subscriptions: 3,
                },
                StatusCode::CONFLICT,
            ),
            (
                BillingError::OfferIsLegacy {
                    code: "legacy-free".to_string(),
                },
                StatusCode::CONFLICT,
            ),
            (
                BillingError::InvalidOffer {
                    field: "name",
                    reason: "must be 1 to 100 characters",
                },
                StatusCode::BAD_REQUEST,
            ),
            (
                BillingError::CatalogueUnavailable {
                    message: "boom".to_string(),
                },
                StatusCode::BAD_GATEWAY,
            ),
            (
                BillingError::Provider {
                    reason: "card_declined".to_string(),
                },
                StatusCode::BAD_GATEWAY,
            ),
            (BillingError::NotConfigured, StatusCode::SERVICE_UNAVAILABLE),
            (
                BillingError::InvoiceNotRecordedYet {
                    invoice: "in_early".to_string(),
                },
                StatusCode::SERVICE_UNAVAILABLE,
            ),
        ];

        for (error, status) in cases {
            let message = error.to_string();
            assert_eq!(billing(error).into_response().status(), status, "{message}");
        }
    }

    #[test]
    fn a_resize_refusal_says_what_is_not_available_yet() {
        let cases = [
            (
                BillingError::DatabasePlacementChange {
                    from: DatabasePlacement::Shared,
                    to: DatabasePlacement::Managed,
                },
                "moving a deployment from a shared database to a managed one is not available yet",
            ),
            (
                BillingError::DataPlaneModeChange {
                    from: DataPlaneMode::Dedicated,
                    to: DataPlaneMode::Shared,
                },
                "moving a deployment from a dedicated data plane to a shared one is not available yet",
            ),
            (
                BillingError::ClusterChange { to: Offer::Dev },
                "moving a deployment to the cluster of the dev offer is not available yet",
            ),
            (
                BillingError::ResizeNotAvailable {
                    hosting: Hosting::SelfHosted,
                },
                "resizing a self_hosted deployment is not available yet",
            ),
            (
                BillingError::NoRoomToResize {
                    wanted: DeploymentResources {
                        cpu_millis: 2000,
                        memory_mib: 4096,
                        storage_gib: 20,
                    },
                },
                "the data plane has no room for the size of this tier: 2000 millicores of CPU, 4096 MiB of memory and 20 GiB of storage",
            ),
        ];

        for (error, message) in cases {
            let refused = billing(error);

            let ApiError::Conflict { reason } = &refused else {
                panic!("expected a conflict, got {refused:?}");
            };
            assert_eq!(reason, message);
        }
    }

    #[test]
    fn an_invoice_not_recorded_yet_asks_the_provider_to_deliver_again() {
        let early = billing(BillingError::InvoiceNotRecordedYet {
            invoice: "in_early".to_string(),
        });

        let ApiError::ServiceUnavailable { reason } = &early else {
            panic!("expected a service unavailable, got {early:?}");
        };
        assert_eq!(
            reason,
            "invoice in_early is not recorded yet, the event will be retried"
        );
    }

    #[test]
    fn a_billing_refusal_says_what_the_domain_wrote() {
        let missing = billing(BillingError::TierNotFound {
            code: "pro-2026".to_string(),
        });
        let ApiError::NotFound { reason } = &missing else {
            panic!("expected not found, got {missing:?}");
        };
        assert_eq!(reason, "tier 'pro-2026' does not exist");

        let incomplete = billing(BillingError::AccountIncomplete);
        let ApiError::Conflict { reason } = &incomplete else {
            panic!("expected a conflict, got {incomplete:?}");
        };
        assert!(reason.contains("billing account"), "{reason}");
    }

    #[test]
    fn an_identity_provider_failure_is_a_bad_gateway_with_its_own_code() {
        let response = ApiError::from(CoreError::IdentityProviderUnavailable {
            reason: "admin password rejected".to_string(),
        });

        let ApiError::IdentityProviderUnavailable { reason } = &response else {
            panic!("expected the identity provider error, got {response:?}");
        };
        assert!(!reason.contains("password"), "{reason}");
        assert_eq!(response.into_response().status(), StatusCode::BAD_GATEWAY);
    }

    #[test]
    fn a_payment_provider_failure_never_leaks_what_the_provider_said() {
        let failed = billing(BillingError::Provider {
            reason: "No such customer: cus_secret".to_string(),
        });

        let ApiError::BadGateway { reason } = &failed else {
            panic!("expected a bad gateway, got {failed:?}");
        };
        assert_eq!(reason, "the payment provider did not answer as expected");
        assert!(!failed.to_string().contains("cus_secret"), "{failed}");
    }

    #[test]
    fn the_billing_errors_nobody_can_act_on_stay_opaque() {
        for error in [
            BillingError::InvalidPaymentMethodStatus {
                value: "x".to_string(),
            },
            BillingError::InvalidStatementStatus {
                value: "x".to_string(),
            },
            BillingError::InvalidBillingCadence {
                value: "x".to_string(),
            },
            BillingError::InvalidEndReason {
                value: "x".to_string(),
            },
            BillingError::InvalidProviderReference {
                value: "cus_secret".to_string(),
            },
        ] {
            let opaque = billing(error);

            let ApiError::InternalServerError { reason } = &opaque else {
                panic!("expected an internal error, got {opaque:?}");
            };
            assert_eq!(reason, "an unexpected error occurred");
        }
    }

    #[test]
    fn the_refusals_of_a_free_deployment_say_what_is_in_the_way() {
        let cases = [(
            CoreError::OrganisationLimitReached {
                limit_type: "instances".to_string(),
                max: 1,
                current: 1,
            },
            StatusCode::CONFLICT,
            "instances",
        )];

        for (error, status, says) in cases {
            let message = error.to_string();
            assert!(message.contains(says), "{message}");
            assert_eq!(
                ApiError::from(error).into_response().status(),
                status,
                "{message}"
            );
        }
    }
}
