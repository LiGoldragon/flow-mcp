//! Which thread a call comes from: the FlowId the harness gives, taken whole
//! as it stands. The Nexus resolves its binding, or answers UnknownFlow.

use serde_json::Value;

/// The variable Flow exports to a thread it launches, and so to every MCP
/// server that thread's harness starts: the thread's FlowId.
pub const FLOW_ID_VARIABLE: &str = "FLOW_ID";

/// A thread's FlowId, as the Flow Nexus binds it to an address. It is never
/// shortened: a FlowId lengthened on a collision is sent at its full length.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowId(pub String);

/// How this server learns its thread.
pub struct Harness {
    /// The FlowId the harness gave the server when it started it.
    started: Option<FlowId>,
}

impl Harness {
    pub fn at_start(flow_id: Option<String>) -> Self {
        Self { started: flow_id.filter(|flow_id| !flow_id.is_empty()).map(FlowId) }
    }

    /// The FlowId of one tools/call.
    ///
    /// A call stamped with a Codex thread is refused: that stamp is a native
    /// thread identifier, not a FlowId, and one Codex server may serve several
    /// threads, so the FlowId given at start may not be its caller's.
    pub fn flow_id(&self, meta: &Value) -> Result<FlowId, CallerRefusal> {
        match (meta.get("threadId"), &self.started) {
            (Some(_), _) => Err(CallerRefusal::CodexThread),
            (None, Some(started)) => Ok(started.clone()),
            (None, None) => Err(CallerRefusal::Unnamed),
        }
    }
}

/// A call whose thread is not known; nothing of it reaches the Nexus.
#[derive(Debug, PartialEq, Eq)]
pub enum CallerRefusal {
    /// The harness gave no FlowId.
    Unnamed,
    /// A Codex thread, whose FlowId the harness does not give.
    CodexThread,
}

impl CallerRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::Unnamed => "CallerRefused.Unnamed: the harness gave no FlowId; nothing was sent".into(),
            Self::CodexThread => {
                "CallerRefused.CodexThread: a Codex thread's FlowId is not yet given to this server; nothing was sent".into()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn the_flow_id_given_at_start_is_sent_whole() {
        let harness = Harness::at_start(Some("33b43c".into()));
        assert_eq!(harness.flow_id(&json!({ "claudecode/toolUseId": "t" })), Ok(FlowId("33b43c".into())));
    }

    #[test]
    fn a_lengthened_flow_id_is_never_shortened() {
        let harness = Harness::at_start(Some("33b43cb".into()));
        assert_eq!(harness.flow_id(&json!({})), Ok(FlowId("33b43cb".into())));
    }

    #[test]
    fn a_codex_thread_is_refused() {
        let harness = Harness::at_start(Some("33b43c".into()));
        let call = json!({ "threadId": "019ad2f1-7c3e-7000-8a1b-c2d3e4f5a6b7" });
        assert_eq!(harness.flow_id(&call), Err(CallerRefusal::CodexThread));
    }

    #[test]
    fn a_server_given_no_flow_id_refuses() {
        assert_eq!(Harness::at_start(None).flow_id(&json!({})), Err(CallerRefusal::Unnamed));
        assert_eq!(Harness::at_start(Some(String::new())).flow_id(&json!({})), Err(CallerRefusal::Unnamed));
    }
}
