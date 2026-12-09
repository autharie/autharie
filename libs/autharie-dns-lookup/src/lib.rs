use std::{
    sync::{Arc, OnceLock},
    time::Duration,
};

use autharie_domain::custom_domains::ports::{DomainResolver, LookupError};
use hickory_resolver::{
    TokioResolver,
    net::{DnsError, NetError, NoRecords},
    proto::{
        op::ResponseCode,
        rr::{RData, RecordType},
    },
};

pub const LOOKUP_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Clone, Default)]
pub struct HickoryDomainResolver {
    resolver: Arc<OnceLock<Option<TokioResolver>>>,
}

impl HickoryDomainResolver {
    pub fn new() -> Self {
        Self::default()
    }

    fn resolver(&self) -> Option<&TokioResolver> {
        self.resolver
            .get_or_init(|| match TokioResolver::builder_tokio() {
                Ok(mut builder) => {
                    builder.options_mut().timeout = LOOKUP_TIMEOUT;
                    builder.options_mut().attempts = 1;
                    builder.options_mut().cache_size = 0;
                    builder.options_mut().positive_max_ttl = Some(Duration::ZERO);
                    builder.options_mut().negative_max_ttl = Some(Duration::ZERO);
                    builder.build().inspect_err(|error| {
                        tracing::warn!(%error, "the DNS resolver could not be built: custom domains cannot be verified");
                    }).ok()
                }
                Err(error) => {
                    tracing::warn!(%error, "the system DNS configuration could not be read: custom domains cannot be verified");
                    None
                }
            })
            .as_ref()
    }

    async fn lookup(&self, name: &str, record_type: RecordType) -> Result<Vec<RData>, LookupError> {
        let resolver = self.resolver().ok_or_else(|| LookupError::Failed {
            reason: "no DNS configuration".to_string(),
        })?;

        let answered = tokio::time::timeout(
            LOOKUP_TIMEOUT,
            resolver.lookup(format!("{}.", name.trim_end_matches('.')), record_type),
        )
        .await
        .map_err(|_| LookupError::Timeout)?;

        match answered {
            Ok(lookup) => Ok(lookup
                .answers()
                .iter()
                .filter(|record| record.record_type() == record_type)
                .map(|record| record.data.clone())
                .collect()),
            Err(error) if is_absent(&error) => Ok(Vec::new()),
            Err(error) if is_timeout(&error) => Err(LookupError::Timeout),
            Err(error) => Err(LookupError::Failed {
                reason: error.to_string(),
            }),
        }
    }
}

fn is_absent(error: &NetError) -> bool {
    matches!(
        error,
        NetError::Dns(DnsError::NoRecordsFound(NoRecords {
            response_code: ResponseCode::NXDomain | ResponseCode::NoError,
            ..
        }))
    )
}

fn is_timeout(error: &NetError) -> bool {
    matches!(error, NetError::Timeout)
}

pub fn txt_value(segments: &[Box<[u8]>]) -> String {
    let bytes: Vec<u8> = segments
        .iter()
        .flat_map(|segment| segment.iter().copied())
        .collect();

    String::from_utf8_lossy(&bytes).into_owned()
}

impl DomainResolver for HickoryDomainResolver {
    async fn txt(&self, name: &str) -> Result<Vec<String>, LookupError> {
        Ok(self
            .lookup(name, RecordType::TXT)
            .await?
            .into_iter()
            .filter_map(|data| match data {
                RData::TXT(txt) => Some(txt_value(&txt.txt_data)),
                _ => None,
            })
            .collect())
    }

    async fn cname(&self, name: &str) -> Result<Option<String>, LookupError> {
        Ok(self
            .lookup(name, RecordType::CNAME)
            .await?
            .into_iter()
            .find_map(|data| match data {
                RData::CNAME(cname) => Some(cname.0.to_utf8()),
                _ => None,
            }))
    }
}

#[cfg(test)]
mod tests {
    use hickory_resolver::proto::op::Query;

    use super::*;

    fn no_records(response_code: ResponseCode) -> NetError {
        NetError::Dns(DnsError::NoRecordsFound(NoRecords::new(
            Query::default(),
            response_code,
        )))
    }

    #[test]
    fn only_nxdomain_and_noerror_mean_the_record_is_absent() {
        assert!(is_absent(&no_records(ResponseCode::NXDomain)));
        assert!(is_absent(&no_records(ResponseCode::NoError)));
        assert!(!is_absent(&no_records(ResponseCode::ServFail)));
        assert!(!is_absent(&no_records(ResponseCode::Refused)));
    }

    #[test]
    fn only_a_timeout_reads_as_the_dns_not_answering() {
        assert!(is_timeout(&NetError::Timeout));
        assert!(!is_timeout(&no_records(ResponseCode::ServFail)));
    }

    #[test]
    fn a_txt_record_split_in_segments_reads_as_one_value() {
        let segments: Vec<Box<[u8]>> =
            vec![b"autharie-verify=ab".to_vec().into(), b"cd".to_vec().into()];

        assert_eq!(txt_value(&segments), "autharie-verify=abcd");
    }

    #[test]
    fn the_lookup_gives_up_after_five_seconds() {
        assert_eq!(LOOKUP_TIMEOUT, Duration::from_secs(5));
    }
}
