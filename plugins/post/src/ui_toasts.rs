//! Small, bounded projection for the built-in herdr-app toast capability.
use crate::{read_model, ui_registry};
use serde_json::{json, Value};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Instant,
};
use tokio::sync::oneshot;

const LIMIT: usize = 32;
const TTL_MS: u64 = 4_000;
type Reply = oneshot::Sender<ui_registry::Result>;

struct Pending {
    row: Value,
    until: u64,
    reply: Reply,
}
#[derive(Default)]
struct Queue {
    pending: BTreeMap<String, Pending>,
    published: Option<Value>,
}
impl Queue {
    fn prune(&mut self, now: u64) {
        self.pending.retain(|_, p| p.until > now);
    }
    fn insert(
        &mut self,
        params: &Value,
        now: u64,
        wall: u64,
    ) -> Result<(String, oneshot::Receiver<ui_registry::Result>), vega_api::ApiError> {
        self.prune(now);
        if self.pending.len() >= LIMIT {
            return Err(ui_registry::unavailable());
        }
        let title = params
            .get("title")
            .map_or(Some("vega"), Value::as_str)
            .filter(|s| s.len() <= 256)
            .ok_or_else(|| ui_registry::invalid("title must be a string of at most 256 bytes"))?;
        let text = params
            .get("text")
            .or_else(|| params.get("body"))
            .map_or(Some(""), Value::as_str)
            .filter(|s| s.len() <= 4096)
            .ok_or_else(|| {
                ui_registry::invalid("text/body must be a string of at most 4096 bytes")
            })?;
        if title.trim().is_empty() && text.trim().is_empty() {
            return Err(ui_registry::invalid("toast needs a title or text"));
        }
        let class = params
            .get("class")
            .map_or(Some("info"), Value::as_str)
            .filter(|s| matches!(*s, "info" | "success" | "warning" | "error"))
            .ok_or_else(|| ui_registry::invalid("class must be info, success, warning or error"))?;
        let id = nuid::next().to_string();
        let (reply, receive) = oneshot::channel();
        self.pending.insert(id.clone(), Pending {
            row: json!({"id":id,"title":title,"text":text,"class":class,"expires_at_ms":wall+TTL_MS}),
            until: now + TTL_MS,
            reply,
        });
        Ok((id, receive))
    }
    fn publish(
        &mut self,
        write: impl FnOnce(&Value) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        let value =
            json!({"schema":1,"toasts":self.pending.values().map(|p| &p.row).collect::<Vec<_>>()});
        // Never create a file for an idle/disabled adapter, or replace it for a
        // duplicate acknowledgement or unchanged queue.
        if (self.published.is_none() && self.pending.is_empty())
            || self.published.as_ref() == Some(&value)
        {
            return Ok(());
        }
        write(&value)?;
        self.published = Some(value);
        Ok(())
    }
}

pub struct Projection {
    root: PathBuf,
    model: read_model::Shared,
    queue: Mutex<Queue>,
    epoch: Instant,
}
impl Projection {
    pub fn new(root: PathBuf, model: read_model::Shared) -> Self {
        Self {
            root,
            model,
            queue: Mutex::new(Queue::default()),
            epoch: Instant::now(),
        }
    }
    fn now(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }
    fn write(&self, queue: &mut Queue) -> std::io::Result<()> {
        queue
            .publish(|value| read_model::write_projection(&self.root.join("ui/toasts.json"), value))
    }
    pub async fn deliver(self: Arc<Self>, params: Value) -> ui_registry::Result {
        if !self.model.toast_reader() {
            return Err(ui_registry::unavailable());
        }
        let deadline = tokio::time::Instant::now() + ui_registry::WAIT;
        let enqueue = self.clone();
        let runtime = tokio::runtime::Handle::current();
        let started = self.now();
        let wall = crate::now_ms() as u64;
        let receive = tokio::task::spawn_blocking(move || {
            let mut queue = enqueue.queue.lock().unwrap();
            if !enqueue.model.toast_reader() || enqueue.now() >= started + TTL_MS {
                return Err(ui_registry::unavailable());
            }
            let (id, receive) = queue.insert(&params, started, wall)?;
            // Install expiry before writing, so even cancellation during a slow
            // filesystem write cannot leave an orphan in the queue.
            let cleanup = enqueue.clone();
            let expired_id = id.clone();
            runtime.spawn(async move {
                tokio::time::sleep_until(deadline).await;
                let _ = tokio::task::spawn_blocking(move || {
                    let mut queue = cleanup.queue.lock().unwrap();
                    queue.pending.remove(&expired_id);
                    queue.prune(cleanup.now());
                    if let Err(e) = cleanup.write(&mut queue) {
                        crate::log(&format!("toast expiry: {e}"));
                    }
                })
                .await;
            });
            if enqueue.write(&mut queue).is_err() {
                queue.pending.remove(&id);
                return Err(ui_registry::unavailable());
            }
            Ok(receive)
        })
        .await
        .map_err(|_| ui_registry::unavailable())??;
        tokio::time::timeout_at(deadline, receive)
            .await
            .ok()
            .and_then(Result::ok)
            .unwrap_or_else(|| Err(ui_registry::unavailable()))
    }
    pub fn ack(&self, params: &Value) -> ui_registry::Result {
        let ids = params["ids"]
            .as_array()
            .filter(|a| a.len() <= LIMIT)
            .ok_or_else(|| ui_registry::invalid("ids must be an array of at most 32 toast IDs"))?;
        if ids
            .iter()
            .any(|id| id.as_str().is_none_or(|s| s.is_empty() || s.len() > 128))
        {
            return Err(ui_registry::invalid(
                "toast IDs must be nonempty strings of at most 128 bytes",
            ));
        }
        let mut queue = self.queue.lock().unwrap();
        queue.prune(self.now());
        let mut removed = BTreeMap::new();
        for id in ids.iter().filter_map(Value::as_str) {
            if let Some(p) = queue.pending.remove(id) {
                removed.insert(id.to_owned(), p);
            }
        }
        if self.write(&mut queue).is_err() {
            queue.pending.extend(removed);
            return Err(ui_registry::unavailable());
        }
        let acknowledged = removed.len();
        for (id, pending) in removed {
            let _ = pending.reply.send(Ok(json!({"ok":true,"id":id})));
        }
        Ok(json!({"acknowledged":acknowledged}))
    }
}

#[cfg(test)]
#[path = "ui_toasts_test.rs"]
mod tests;
