//! Core inbox loopback. Never enters history, JetStream storage or terminal delivery.
use async_nats::{header::NATS_EXPECTED_STREAM, Client, HeaderMap, Message};
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use vega_api::ApiError;

const WAIT: Duration = Duration::from_secs(4);
// Worker startup between subscribing and the first loop turn can take a minute
// under load. A probe in that window says "not ready"; after it, it is a failure.
const STARTUP: Duration = Duration::from_secs(180);
// A stream name cannot contain '*', so no stream can accept this publication.
const NO_STREAM: &str = "*";
static CURRENT: Mutex<Option<Weak<Loopback>>> = Mutex::new(None);

pub struct Loopback {
    client: Client,
    host: String,
    can_publish: bool,
    attached: Instant,
    serving: AtomicBool,
    pending: Mutex<HashMap<String, oneshot::Sender<()>>>,
}

/// Held only while the real inbox subscription is served. No extra subscription.
pub fn attach(client: Client, host: &str, can_publish: bool) -> Arc<Loopback> {
    let active = Arc::new(Loopback {
        client,
        host: host.into(),
        can_publish,
        attached: Instant::now(),
        serving: AtomicBool::new(false),
        pending: Mutex::new(HashMap::new()),
    });
    *CURRENT.lock().unwrap() = Some(Arc::downgrade(&active));
    active
}

fn error(code: &str, message: &str) -> ApiError {
    ApiError {
        code: code.into(),
        message: message.into(),
        hint: "inspect `vega post relay status --json`; retry `vega post relay check`".into(),
    }
}

struct Pending<'a>(&'a Loopback, String);
impl Drop for Pending<'_> {
    fn drop(&mut self) {
        self.0.pending.lock().unwrap().remove(&self.1);
    }
}

impl Loopback {
    fn subject(&self, nonce: &str) -> String {
        crate::inbox_subject(
            &self.host,
            &format!("{}{nonce}", crate::DELIVERY_PROBE_PANE_PREFIX),
            &self.host,
        )
    }

    async fn probe(&self, wait: Duration) -> Result<Value, ApiError> {
        let nonce = nuid::next().to_string();
        let (tx, rx) = oneshot::channel();
        {
            let mut pending = self.pending.lock().unwrap();
            if pending.len() >= 16 {
                return Err(error("busy", "too many delivery probes"));
            }
            pending.insert(nonce.clone(), tx);
        }
        // Drop removes the waiter on success, timeout, cancellation or publish error.
        let _pending = Pending(self, nonce.clone());
        let mut headers = HeaderMap::new();
        headers.insert(NATS_EXPECTED_STREAM, NO_STREAM);
        let result = tokio::time::timeout(wait, async {
            // Same broker connection, ACL and inbox subject shape as mail. No reply
            // subject, history publication, ack consumer or retry is needed.
            self.client
                .publish_with_headers(self.subject(&nonce), headers, nonce.into())
                .await
                .map_err(|_| error("delivery_failed", "delivery probe publish failed"))?;
            rx.await
                .map_err(|_| error("delivery_failed", "delivery loop ended"))
        })
        .await
        .map_err(|_| error("delivery_timeout", "delivery probe timed out after 4 s"))?;
        result?;
        Ok(
            json!({"supported":true,"detail":"broker inbox subscription observed loopback (no storage or terminal input)"}),
        )
    }

    /// The delivery loop calls this each turn, before it waits for mail.
    pub fn serving(&self) {
        self.serving.store(true, Ordering::Relaxed);
    }

    /// `Some(reply)` while the loop has not served its first turn.
    fn starting(&self, grace: Duration) -> Option<Result<Value, ApiError>> {
        if self.serving.load(Ordering::Relaxed) {
            return None;
        }
        let age = self.attached.elapsed();
        Some(if age < grace {
            Ok(json!({"supported":false,"detail":format!(
                "not ready: delivery loop is starting ({} s since broker setup)", age.as_secs())}))
        } else {
            Err(error("delivery_not_ready", "delivery loop did not start within 180 s"))
        })
    }

    /// Called first on the real delivery subscription, before any mail handling.
    pub fn seen(&self, msg: &Message) -> bool {
        let Some(pane) = msg.subject.split('.').nth(3) else {
            return false;
        };
        if !pane.starts_with(crate::DELIVERY_PROBE_PANE_PREFIX) {
            return false;
        }
        let nonce = pane
            .strip_prefix(crate::DELIVERY_PROBE_PANE_PREFIX)
            .unwrap();
        if msg.subject.as_str() == self.subject(nonce)
            && msg.payload.as_ref() == nonce.as_bytes()
            && msg
                .headers
                .as_ref()
                .and_then(|h| h.get(NATS_EXPECTED_STREAM))
                .is_some_and(|h| h.as_str() == NO_STREAM)
        {
            if let Some(tx) = self.pending.lock().unwrap().remove(nonce) {
                let _ = tx.send(());
            }
        }
        // Unmatched, expired and malformed probes are always discarded too.
        true
    }
}

pub async fn run() -> Result<Value, ApiError> {
    let active = CURRENT.lock().unwrap().as_ref().and_then(Weak::upgrade);
    let Some(active) = active else {
        return Ok(
            json!({"supported":false,"detail":"not supported: broker delivery loop is not active (local or quiesced mode)"}),
        );
    };
    if !active.can_publish {
        return Ok(
            json!({"supported":false,"detail":"not supported: inbox-only host cannot publish a loopback"}),
        );
    }
    if let Some(reply) = active.starting(STARTUP) {
        return reply;
    }
    active.probe(WAIT).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures_util::StreamExt;

    async fn assert_clean(js: &async_nats::jetstream::Context) {
        for name in ["VEGA_INBOX_testhost", "VEGA_INBOX_other", "VEGA_HISTORY"] {
            let mut stream = js.get_stream(name).await.unwrap();
            let state = &stream.info().await.unwrap().state;
            assert_eq!(state.messages, 0, "{name}");
            assert_eq!(state.last_sequence, 0, "{name}");
            assert_eq!(state.consumer_count, 0, "{name}");
        }
        let names: Vec<_> = js.stream_names().collect::<Vec<_>>().await;
        assert_eq!(names.len(), 3, "probe creates no scratch stream");
    }

    // Real broker, production API and production delivery intercept. The only
    // delivery worker here consumes this subscription; no mux or UI is started.
    #[test]
    fn broker_loopback_pass_timeout_and_cancellation_leave_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (host_seed, host_key) = crate::registry_read_test::user();
        // Use the production host ACL: no stream create/delete/update/purge rights.
        // Only the test's provisioning connection is unrestricted.
        let authorization = crate::auth::render(
            &[crate::auth::Entry {
                host: "testhost".into(),
                key: host_key,
            }],
            None,
            &[],
            &[],
            None,
            &[],
            &[],
            &[],
            None,
            &[],
            None,
        );
        let authorization = authorization.replace(
            "  users: [",
            "  users: [\n    {user: fixture, password: fixture},",
        );
        let (_broker, url) = crate::registry_read_test::start(dir.path(), &authorization);
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let provisioner = async_nats::ConnectOptions::with_user_and_password(
                "fixture".into(),
                "fixture".into(),
            )
            .connect(&url)
            .await
            .unwrap();
            let js = async_nats::jetstream::new(provisioner.clone());
            js.create_stream(crate::stream_config("testhost"))
                .await
                .unwrap();
            js.create_stream(crate::stream_config("other"))
                .await
                .unwrap();
            js.create_stream(crate::history::config()).await.unwrap();
            let client =
                crate::registry_read_test::connect(&url, &host_seed, "_INBOX_testhost").await;
            // Same subscription as serve(), plus an old foreign vegad's subscription.
            let mut sub = client.subscribe("vega.inbox.testhost.>").await.unwrap();
            let mut foreign = provisioner.subscribe("vega.inbox.other.>").await.unwrap();
            client.flush().await.unwrap();
            provisioner.flush().await.unwrap();
            let active = attach(client.clone(), "testhost", true);
            // Before the loop's first turn: not ready inside the window, a failure after it.
            let early = active.starting(Duration::from_secs(60)).unwrap().unwrap();
            assert_eq!(early["supported"], false);
            assert!(early["detail"].as_str().unwrap().starts_with("not ready: "));
            let late = active.starting(Duration::ZERO).unwrap().unwrap_err();
            assert_eq!(late.code, "delivery_not_ready");
            assert_eq!(run().await.unwrap()["supported"], false);
            active.serving();
            assert!(active.starting(Duration::ZERO).is_none());
            let path = dir.path().join("vegad.sock");
            let _api = crate::api::start_model_server(
                &path,
                Default::default(),
                "test".into(),
                || ("connected".into(), None, None),
                false,
                Default::default(),
                dir.path().into(),
            )
            .unwrap();
            let call = |path: std::path::PathBuf| {
                tokio::task::spawn_blocking(move || {
                    let mut c = vega_api::Client::connect_until(
                        &path,
                        std::time::Instant::now() + Duration::from_secs(5),
                    )
                    .unwrap();
                    c.call("delivery.probe", json!({}))
                })
            };
            let pass = call(path.clone());
            let msg = tokio::time::timeout(WAIT, sub.next())
                .await
                .unwrap()
                .unwrap();
            assert!(
                crate::parse_subject(&msg.subject).is_none(),
                "mail readers reject reserved recipients"
            );
            let mut malformed = msg.clone();
            malformed.payload = "unrelated".into();
            assert!(active.seen(&malformed));
            assert_eq!(active.pending.lock().unwrap().len(), 1);
            assert!(active.seen(&msg));
            assert_eq!(pass.await.unwrap().unwrap()["supported"], true);
            assert!(active.pending.lock().unwrap().is_empty());
            assert_clean(&js).await;

            // Stop observing the inbox while the API and broker remain healthy.
            let timeout = call(path.clone());
            let late = tokio::time::timeout(WAIT, sub.next())
                .await
                .unwrap()
                .unwrap();
            let error = timeout.await.unwrap().unwrap_err().to_string();
            assert!(error.contains("delivery_timeout"), "{error}");
            assert!(active.pending.lock().unwrap().is_empty());
            assert!(active.seen(&late), "expired probe is discarded");
            assert_clean(&js).await;

            let cancelled_active = active.clone();
            let cancelled = tokio::spawn(async move { cancelled_active.probe(WAIT).await });
            let late = tokio::time::timeout(WAIT, sub.next())
                .await
                .unwrap()
                .unwrap();
            cancelled.abort();
            assert!(cancelled.await.unwrap_err().is_cancelled());
            assert!(active.pending.lock().unwrap().is_empty());
            assert!(active.seen(&late));
            assert!(
                tokio::time::timeout(Duration::from_millis(100), foreign.next())
                    .await
                    .is_err(),
                "foreign vegads never receive the probe"
            );
            // Flush + stream info establish that the broker processed all three
            // publications. No purge/delete/consumer cleanup is needed even on timeout.
            client.flush().await.unwrap();
            assert_clean(&js).await;
            let read_only = attach(client.clone(), "testhost", false);
            assert_eq!(run().await.unwrap()["supported"], false);
            drop(read_only);
            assert_eq!(run().await.unwrap()["supported"], false);
            assert!(
                tokio::time::timeout(Duration::from_millis(100), sub.next())
                    .await
                    .is_err(),
                "unsupported probes publish nothing"
            );
        });
    }
}
