use autharie_domain::dataplane::value_objects::DataPlaneId;
use serde_json::Value;

use crate::{error::ApiError, http::Session, layout::Layout};

const STATUS_DELETED: &str = "deleted";
const STATUS_DELETING: &str = "deleting";
const PAGE_SIZE: &str = "100";

enum Check {
    Tag(String),
    Field(&'static str, String),
}

/// The resources of one kind that belong to one data plane. The checks are
/// applied to every item received: a filter the provider ignores would
/// otherwise hand over the resources of someone else.
pub(crate) struct Listing {
    path: String,
    key: &'static str,
    query: Vec<(&'static str, String)>,
    checks: Vec<Check>,
}

pub(crate) fn plane_tag(id: &DataPlaneId) -> String {
    format!("data-plane-{id}")
}

impl Listing {
    fn tagged(path: String, key: &'static str, id: &DataPlaneId) -> Self {
        Self {
            path,
            key,
            query: Vec::new(),
            checks: vec![Check::Tag(plane_tag(id))],
        }
    }

    fn with(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.query.push((name, value.into()));
        self
    }

    pub(crate) fn private_networks(
        session: &Session<'_>,
        layout: &Layout,
        id: &DataPlaneId,
    ) -> Self {
        Self::tagged(layout.private_networks(), "private_networks", id)
            .with("project_id", &session.project_id)
            .with("tags", plane_tag(id))
            .with("page_size", PAGE_SIZE)
    }

    pub(crate) fn gateway_ips(session: &Session<'_>, layout: &Layout, id: &DataPlaneId) -> Self {
        Self::tagged(layout.gateway_ips(), "ips", id)
            .with("project_id", &session.project_id)
            .with("tags", plane_tag(id))
            .with("page_size", PAGE_SIZE)
    }

    pub(crate) fn gateways(session: &Session<'_>, layout: &Layout, id: &DataPlaneId) -> Self {
        Self::tagged(layout.gateways(), "gateways", id)
            .with("project_id", &session.project_id)
            .with("tags", plane_tag(id))
            .with("page_size", PAGE_SIZE)
    }

    pub(crate) fn security_groups(
        session: &Session<'_>,
        layout: &Layout,
        id: &DataPlaneId,
    ) -> Self {
        Self::tagged(layout.security_groups(), "security_groups", id)
            .with("project", &session.project_id)
            .with("tags", plane_tag(id))
            .with("per_page", PAGE_SIZE)
    }

    pub(crate) fn clusters(session: &Session<'_>, layout: &Layout, id: &DataPlaneId) -> Self {
        Self::tagged(layout.clusters(), "clusters", id)
            .with("project_id", &session.project_id)
            .with("name", format!("autharie-{id}"))
            .with("page_size", PAGE_SIZE)
    }

    pub(crate) fn pools(layout: &Layout, cluster_id: &str, id: &DataPlaneId) -> Self {
        Self::tagged(layout.pools(cluster_id), "pools", id).with("page_size", PAGE_SIZE)
    }

    pub(crate) fn gateway_networks(layout: &Layout, gateway_id: &str) -> Self {
        Self {
            path: layout.gateway_networks(),
            key: "gateway_networks",
            query: vec![
                ("gateway_ids", gateway_id.to_string()),
                ("page_size", PAGE_SIZE.to_string()),
            ],
            checks: vec![Check::Field("gateway_id", gateway_id.to_string())],
        }
    }

    pub(crate) fn named(mut self, name: &str) -> Self {
        self.checks.push(Check::Field("name", name.to_string()));
        self
    }

    pub(crate) async fn fetch(&self, session: &Session<'_>) -> Result<Vec<Value>, ApiError> {
        let query: Vec<(&str, &str)> = self
            .query
            .iter()
            .map(|(name, value)| (*name, value.as_str()))
            .collect();
        let mut page: Value = session.get(&self.path, &query).await?;
        let Some(Value::Array(items)) = page.get_mut(self.key).map(Value::take) else {
            return Err(ApiError::Decode(format!("no {} in the answer", self.key)));
        };
        Ok(items
            .into_iter()
            .filter(|item| self.accepts(item))
            .collect())
    }

    fn accepts(&self, item: &Value) -> bool {
        let leaving = matches!(
            item["status"].as_str(),
            Some(STATUS_DELETED | STATUS_DELETING)
        );
        !leaving
            && self.checks.iter().all(|check| match check {
                Check::Tag(tag) => item["tags"]
                    .as_array()
                    .is_some_and(|tags| tags.iter().any(|found| found == tag.as_str())),
                Check::Field(name, value) => item[*name] == value.as_str(),
            })
    }
}
