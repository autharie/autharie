use std::{sync::Arc, time::Duration};

use autharie_core::{
    CoreError,
    signals::notification::{SignalNotification, SignalNotificationService},
};
use chrono::{DateTime, Utc};
use tokio::time::interval;
use tracing::{error, info, instrument, warn};

use crate::{shutdown::Passes, signal_notifier::DiscordNotifier, state::AppState};

const EVERY: Duration = Duration::from_secs(15);

pub async fn run_signal_notifications(state: AppState, notifier: Arc<DiscordNotifier>) {
    let mut passes = Passes::new(interval(EVERY));

    while passes.next().await {
        deliver_signal_notifications_once(&state, &notifier).await;
    }
}

pub async fn deliver_due<S: SignalNotificationService>(
    service: &S,
    notifier: &DiscordNotifier,
    now: DateTime<Utc>,
) -> Result<usize, CoreError> {
    let notifications = service.claim_due_signal_notifications(now).await?;
    let handled = notifications.len();

    for notification in &notifications {
        if let Err(err) = deliver_one(service, notifier, notification, now).await {
            error!(%err, notification = %notification.id, "failed to record a signal notification");
        }
    }

    Ok(handled)
}

async fn deliver_one<S: SignalNotificationService>(
    service: &S,
    notifier: &DiscordNotifier,
    notification: &SignalNotification,
    now: DateTime<Utc>,
) -> Result<(), CoreError> {
    match notifier.deliver(notification).await {
        Ok(()) => {
            service
                .mark_signal_notification_sent(notification.id, now)
                .await
        }
        Err(failure) => {
            warn!(
                notification = %notification.id,
                attempts = notification.attempts + 1,
                %failure,
                "signal notification failed"
            );
            service
                .reschedule_signal_notification(notification, &failure, now)
                .await
        }
    }
}

#[instrument(name = "signal_notification_delivery", skip_all, fields(otel.kind = "internal"))]
async fn deliver_signal_notifications_once(state: &AppState, notifier: &DiscordNotifier) {
    match deliver_due(&state.service, notifier, Utc::now()).await {
        Ok(0) => {}
        Ok(handled) => info!(handled, "handled signal notifications"),
        Err(err) => error!(%err, "failed to deliver signal notifications"),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use autharie_core::signals::{
        SignalKind,
        notification::{DeliveryFailure, SignalNotificationId, Transition},
    };
    use autharie_egress::{GuardedClient, Policy, Settings};
    use axum::{Router, routing::post};
    use tokio::net::TcpListener;
    use uuid::Uuid;

    use super::*;
    use crate::signal_notifier::Mention;

    #[derive(Default)]
    struct Recorder {
        due: Vec<SignalNotification>,
        sent: Mutex<Vec<SignalNotificationId>>,
        rescheduled: Mutex<Vec<(SignalNotificationId, DeliveryFailure)>>,
    }

    impl SignalNotificationService for Recorder {
        async fn claim_due_signal_notifications(
            &self,
            _now: DateTime<Utc>,
        ) -> Result<Vec<SignalNotification>, CoreError> {
            Ok(self.due.clone())
        }

        async fn mark_signal_notification_sent(
            &self,
            id: SignalNotificationId,
            _at: DateTime<Utc>,
        ) -> Result<(), CoreError> {
            self.sent.lock().unwrap().push(id);
            Ok(())
        }

        async fn reschedule_signal_notification(
            &self,
            notification: &SignalNotification,
            failure: &DeliveryFailure,
            _now: DateTime<Utc>,
        ) -> Result<(), CoreError> {
            self.rescheduled
                .lock()
                .unwrap()
                .push((notification.id, failure.clone()));
            Ok(())
        }
    }

    fn due() -> SignalNotification {
        SignalNotification {
            id: SignalNotificationId(Uuid::new_v4()),
            transition: Transition::Opened,
            attempts: 0,
            kind: SignalKind::DeploymentUnreachable,
            message: "Deployment demo did not respond".to_string(),
            opened_at: Utc::now(),
            closed_at: None,
        }
    }

    async fn notifier(status: u16) -> DiscordNotifier {
        let app = Router::new().route(
            "/hook",
            post(move || async move { axum::http::StatusCode::from_u16(status).unwrap() }),
        );
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/hook", listener.local_addr().unwrap());
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let client = GuardedClient::with(
            autharie_egress::SystemLookup,
            Policy::local_testing(),
            Settings::default(),
        )
        .unwrap();
        DiscordNotifier::with(client, &url, "Autharie", Mention::Here)
    }

    #[tokio::test]
    async fn a_delivered_notification_is_marked_sent() {
        let service = Recorder {
            due: vec![due()],
            ..Recorder::default()
        };

        let handled = deliver_due(&service, &notifier(204).await, Utc::now())
            .await
            .unwrap();

        assert_eq!(handled, 1);
        assert_eq!(*service.sent.lock().unwrap(), [service.due[0].id]);
        assert!(service.rescheduled.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn a_refused_notification_is_rescheduled_with_the_reason() {
        let service = Recorder {
            due: vec![due()],
            ..Recorder::default()
        };

        deliver_due(&service, &notifier(500).await, Utc::now())
            .await
            .unwrap();

        assert!(service.sent.lock().unwrap().is_empty());
        assert_eq!(
            *service.rescheduled.lock().unwrap(),
            [(
                service.due[0].id,
                DeliveryFailure::Failed("the endpoint answered 500".to_string())
            )]
        );
    }
}
