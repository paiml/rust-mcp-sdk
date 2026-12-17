//! The server's `mcp.auth` events, as spans of a renacer trace.

use jugar_probar::renacer_integration::{TraceContext, TraceSpan};
use std::path::Path;
use std::sync::{Arc, Mutex};
use tracing::field::{Field, Visit};
use tracing::subscriber::DefaultGuard;
use tracing_subscriber::layer::{Context, Layer, SubscriberExt};

/// One event: what was checked, and every field it carried.
pub struct Decision(Vec<(String, String)>);

impl Decision {
    fn field(&self, name: &str) -> &str {
        let found = self.0.iter().find(|(key, _)| key == name);
        found.map_or("", |(_, value)| value)
    }

    pub fn refused(&self) -> bool {
        self.field("decision") == "refused"
    }

    pub fn into_span(self, parent: &TraceContext) -> TraceSpan {
        let name = format!("{} {}", self.field("check"), self.field("decision"));
        let mut span = TraceSpan::with_context(name, "mcp.auth", parent.child());
        for (key, value) in self.0 {
            span.add_attribute(key, value);
        }
        span.end();
        span
    }
}

impl Visit for Decision {
    fn record_str(&mut self, field: &Field, value: &str) {
        self.0.push((field.name().to_string(), value.to_string()));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        self.0
            .push((field.name().to_string(), format!("{value:?}")));
    }
}

/// The decisions made on this thread since they were last taken.
///
/// Per thread is enough, and keeps parallel tests apart: `#[tokio::test]` runs
/// the server on the thread of the test that started it.
#[derive(Clone, Default)]
pub struct Decisions(Arc<Mutex<Vec<Decision>>>);

impl Decisions {
    pub fn record() -> (Self, DefaultGuard) {
        let decisions = Self::default();
        let subscriber = tracing_subscriber::registry().with(decisions.clone());
        (decisions, tracing::subscriber::set_default(subscriber))
    }

    pub fn take(&self) -> Vec<Decision> {
        std::mem::take(&mut *self.0.lock().unwrap())
    }
}

impl<S: tracing::Subscriber> Layer<S> for Decisions {
    fn on_event(&self, event: &tracing::Event<'_>, _: Context<'_, S>) {
        if event.metadata().target() == "mcp.auth" {
            let mut decision = Decision(Vec::new());
            event.record(&mut decision);
            self.0.lock().unwrap().push(decision);
        }
    }
}

/// Write the trace for `chrome://tracing`, unless it holds one of `secrets`.
pub fn save(test: &str, trace: &str, secrets: &[&str]) -> Result<(), Box<dyn std::error::Error>> {
    if let Some(secret) = secrets.iter().find(|secret| trace.contains(**secret)) {
        return Err(format!("{test}: the trace holds a secret: {secret}").into());
    }
    let reports = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/renacer-reports");
    std::fs::create_dir_all(&reports)?;
    Ok(std::fs::write(reports.join(format!("{test}.json")), trace)?)
}
