//! Reports operations to an OpenTelemetry collector, as OTLP traces in JSON
//! over HTTP. Off unless an endpoint is configured.
//!
//! Reports say what ran, for which changeset and agent, how long it took and how
//! it ended. They hold no paths, labels, messages or file contents. They are
//! sent from a thread of their own, and dropped if the collector cannot keep up:
//! no operation ever waits for them or fails because of them.

use crate::history::Actor;
use crate::store::Landing;
use crate::{Error, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::time::SystemTime;

/// Where to send reports.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TelemetryOptions {
    /// The collector's base address, such as `http://localhost:4318`. Reports
    /// go to `/v1/traces` below it.
    pub endpoint: String,
    /// Sent with every request, for access tokens.
    #[serde(default)]
    pub headers: BTreeMap<String, String>,
    /// The name reports carry. Defaults to `agent-changeset`.
    #[serde(default = "service_name")]
    pub service_name: String,
}

fn service_name() -> String {
    "agent-changeset".into()
}

impl TelemetryOptions {
    pub fn new(endpoint: impl Into<String>) -> Self {
        TelemetryOptions { endpoint: endpoint.into(), headers: BTreeMap::new(), service_name: service_name() }
    }
}

impl std::fmt::Debug for TelemetryOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // Header values are secrets.
        f.debug_struct("TelemetryOptions")
            .field("endpoint", &self.endpoint)
            .field("headers", &self.headers.keys())
            .field("service_name", &self.service_name)
            .finish()
    }
}

/// What there is to report about one operation.
pub(crate) struct Note {
    #[cfg_attr(not(feature = "telemetry"), allow(dead_code))]
    name: &'static str,
    #[cfg_attr(not(feature = "telemetry"), allow(dead_code))]
    start: SystemTime,
    texts: Vec<(&'static str, String)>,
    counts: Vec<(&'static str, usize)>,
    error: Option<&'static str>,
}

impl Note {
    pub fn start(name: &'static str, changeset: Option<&str>) -> Note {
        let texts = changeset.map(|id| ("agent_changeset.id", id.to_string())).into_iter().collect();
        Note { name, start: SystemTime::now(), texts, counts: Vec::new(), error: None }
    }

    /// Replaces an agent named before.
    pub fn agent(&mut self, actor: Option<&Actor>) {
        self.texts.retain(|(name, _)| *name != "agent_changeset.agent");
        self.texts.extend(actor.map(|actor| ("agent_changeset.agent", actor.agent.clone())));
    }

    pub fn outcome(&mut self, outcome: &str) {
        self.texts.push(("agent_changeset.outcome", outcome.into()));
    }

    pub fn files(&mut self, count: usize) {
        self.counts.push(("agent_changeset.files", count));
    }

    pub fn conflicts(&mut self, count: usize) {
        self.counts.push(("agent_changeset.conflicts", count));
    }

    pub fn landing(&mut self, landing: &Landing) {
        match landing {
            Landing::Landed(landed) => {
                self.outcome("landed");
                self.files(landed.changes.len());
            }
            Landing::ProjectChanged(_) => self.outcome("project_changed"),
            Landing::NeedsApproval(_) => self.outcome("needs_approval"),
        }
    }

    pub fn end(mut self, error: Option<&Error>) -> Note {
        // Messages can hold paths; codes cannot.
        self.error = error.map(Error::code);
        self
    }
}

#[cfg(not(feature = "telemetry"))]
pub(crate) struct Telemetry;

#[cfg(not(feature = "telemetry"))]
impl Telemetry {
    pub fn start(_: &TelemetryOptions) -> Result<Telemetry> {
        Err(Error::InvalidOptions("this build has no telemetry".into()))
    }

    pub fn send(&self, _: Note) {}
}

#[cfg(feature = "telemetry")]
pub(crate) use sending::Telemetry;

#[cfg(feature = "telemetry")]
mod sending {
    use super::*;
    use serde_json::{json, Value};
    use std::sync::mpsc::{sync_channel, Receiver, RecvTimeoutError, SyncSender};
    use std::time::{Duration, Instant, UNIX_EPOCH};

    const QUEUE: usize = 1024;
    const BATCH: usize = 256;
    const PAUSE: Duration = Duration::from_secs(1);
    /// How long closing the store waits for the last reports.
    const LAST: Duration = Duration::from_secs(2);

    pub(crate) struct Telemetry {
        queue: Option<SyncSender<Value>>,
        done: std::sync::Mutex<Receiver<()>>,
    }

    fn nanos(time: SystemTime) -> String {
        time.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos().to_string()
    }

    fn span(note: Note) -> Value {
        let mut attributes: Vec<Value> =
            note.texts.into_iter().map(|(key, text)| json!({ "key": key, "value": { "stringValue": text } })).collect();
        attributes.extend(
            note.counts.iter().map(|(key, count)| json!({ "key": key, "value": { "intValue": count.to_string() } })),
        );
        let mut status = json!({});
        if let Some(code) = note.error {
            attributes.push(json!({ "key": "error.type", "value": { "stringValue": code } }));
            status = json!({ "code": 2, "message": code });
        }
        let mut unique = crate::land::new_id().into_bytes();
        unique.extend(std::ptr::from_ref(&attributes).addr().to_ne_bytes());
        let id = crate::fsx::hash(&mut unique.as_slice()).expect("reading memory does not fail");
        json!({
            "traceId": id[..32],
            "spanId": id[32..48],
            "name": format!("agent_changeset.{}", note.name),
            "kind": 1,
            "startTimeUnixNano": nanos(note.start),
            "endTimeUnixNano": nanos(SystemTime::now().max(note.start)),
            "attributes": attributes,
            "status": status,
        })
    }

    impl Telemetry {
        pub fn start(options: &TelemetryOptions) -> Result<Telemetry> {
            let bad = |reason: String| Error::InvalidOptions(format!("telemetry: {reason}"));
            let address = format!("{}/v1/traces", options.endpoint.trim_end_matches('/'));
            let uri: ureq::http::Uri = address.parse().map_err(|e| bad(format!("the endpoint: {e}")))?;
            if !matches!(uri.scheme_str(), Some("http" | "https")) {
                return Err(bad("the endpoint must start with http:// or https://".into()));
            }
            for (name, value) in &options.headers {
                let fine = ureq::http::HeaderName::try_from(name).is_ok()
                    && ureq::http::HeaderValue::try_from(value).is_ok();
                if !fine {
                    return Err(bad(format!("the header {name:?} is not valid")));
                }
            }
            // By default the client would look for a proxy in environment
            // variables, and a redirect could carry the headers elsewhere.
            let agent = ureq::Agent::new_with_config(
                ureq::Agent::config_builder()
                    .proxy(None)
                    .max_redirects(0)
                    .timeout_global(Some(Duration::from_secs(10)))
                    .build(),
            );
            let options = options.clone();
            let (queue, reports) = sync_channel::<Value>(QUEUE);
            let (finished, done) = sync_channel(1);
            std::thread::Builder::new()
                .name("agent-changeset telemetry".into())
                .spawn(move || {
                    let mut open = true;
                    while open {
                        let Ok(first) = reports.recv() else { break };
                        let mut spans = vec![first];
                        let until = Instant::now() + PAUSE;
                        while spans.len() < BATCH {
                            match reports.recv_timeout(until.saturating_duration_since(Instant::now())) {
                                Ok(span) => spans.push(span),
                                Err(RecvTimeoutError::Timeout) => break,
                                Err(RecvTimeoutError::Disconnected) => {
                                    open = false;
                                    break;
                                }
                            }
                        }
                        let body = json!({ "resourceSpans": [{
                            "resource": { "attributes": [
                                { "key": "service.name", "value": { "stringValue": options.service_name } }
                            ] },
                            "scopeSpans": [{
                                "scope": { "name": "agent-changeset", "version": env!("CARGO_PKG_VERSION") },
                                "spans": spans,
                            }],
                        }] });
                        let mut request = agent.post(&address).header("content-type", "application/json");
                        for (name, value) in &options.headers {
                            request = request.header(name, value);
                        }
                        let _ = request.send(body.to_string());
                    }
                    let _ = finished.send(());
                })
                .map_err(|source| Error::Io { context: "start telemetry".into(), source })?;
            Ok(Telemetry { queue: Some(queue), done: std::sync::Mutex::new(done) })
        }

        pub fn send(&self, note: Note) {
            if let Some(queue) = &self.queue {
                let _ = queue.try_send(span(note));
            }
        }
    }

    impl Drop for Telemetry {
        fn drop(&mut self) {
            drop(self.queue.take());
            let _ = self.done.get_mut().map(|done| done.recv_timeout(LAST));
        }
    }
}
