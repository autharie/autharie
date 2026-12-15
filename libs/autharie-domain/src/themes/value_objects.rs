use super::ThemeError;
use crate::webhooks::WebhookRealm;

pub type ThemeRealm = WebhookRealm;

pub fn parse_realm(value: &str) -> Result<ThemeRealm, ThemeError> {
    WebhookRealm::parse(value).map_err(|error| ThemeError::invalid(error.to_string()))
}
