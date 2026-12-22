use std::time::Duration;

use autharie_core::{
    CoreError,
    oncall::paging::{PagingSteps, TickReport, tick},
};
use chrono::{DateTime, Utc};
use tokio::time::interval;
use tracing::{error, info, instrument};

use crate::{shutdown::Passes, state::AppState};

const EVERY: Duration = Duration::from_secs(30);

pub async fn run_oncall_paging(state: AppState) {
    let mut passes = Passes::new(interval(EVERY));

    while passes.next().await {
        page_tick(&state).await;
    }
}

pub async fn page_once<S: PagingSteps>(
    service: &S,
    now: DateTime<Utc>,
) -> Result<TickReport, CoreError> {
    tick(service, now).await
}

#[instrument(name = "oncall_paging", skip_all, fields(otel.kind = "internal"))]
async fn page_tick(state: &AppState) {
    match page_once(&state.service, Utc::now()).await {
        Ok(report) => {
            if report.opened + report.escalated + report.settled > 0 || report.handover {
                info!(
                    opened = report.opened,
                    escalated = report.escalated,
                    settled = report.settled,
                    handover = report.handover,
                    "paged the on-call"
                );
            }
        }
        Err(err) => error!(%err, "failed to page the on-call"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use autharie_core::oncall::paging::{PageId, PageReason, PagingPlan};
    use uuid::Uuid;

    use super::*;

    #[derive(Default)]
    struct Steps {
        plan: PagingPlan,
        calls: Mutex<Vec<String>>,
    }

    impl Steps {
        fn note(&self, call: &str) {
            self.calls.lock().unwrap().push(call.to_string());
        }
    }

    impl PagingSteps for Steps {
        async fn plan(&self, _: DateTime<Utc>) -> Result<PagingPlan, CoreError> {
            self.note("plan");
            Ok(self.plan.clone())
        }

        async fn settle(&self, _: PageId, _: DateTime<Utc>) -> Result<bool, CoreError> {
            self.note("settle");
            Ok(true)
        }

        async fn open(&self, _: PageReason, _: DateTime<Utc>) -> Result<bool, CoreError> {
            self.note("open");
            Ok(true)
        }

        async fn escalate(&self, _: PageId, _: DateTime<Utc>) -> Result<bool, CoreError> {
            self.note("escalate");
            Err(CoreError::InternalError("one page fails".to_string()))
        }

        async fn announce_handover(&self, _: DateTime<Utc>) -> Result<bool, CoreError> {
            self.note("handover");
            Ok(true)
        }
    }

    #[tokio::test]
    async fn a_failing_page_does_not_hold_the_others_back() {
        let steps = Steps {
            plan: PagingPlan {
                rotation_saved: true,
                settle: vec![PageId(Uuid::new_v4())],
                open: vec![],
                escalate: vec![PageId(Uuid::new_v4()), PageId(Uuid::new_v4())],
            },
            ..Steps::default()
        };

        let report = page_once(&steps, Utc::now()).await.unwrap();

        assert_eq!(report.settled, 1);
        assert_eq!(report.escalated, 0);
        assert_eq!(report.failures, 2);
        assert!(report.handover);
        assert_eq!(
            *steps.calls.lock().unwrap(),
            ["plan", "settle", "escalate", "escalate", "handover"]
        );
    }

    #[tokio::test]
    async fn without_a_rotation_the_tick_stops_after_planning() {
        let steps = Steps::default();

        let report = page_once(&steps, Utc::now()).await.unwrap();

        assert!(!report.rotation_saved);
        assert_eq!(*steps.calls.lock().unwrap(), ["plan"]);
    }
}
