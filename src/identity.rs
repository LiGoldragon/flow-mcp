//! Which thread a call comes from: the harness names its session, and the
//! server shortens that identifier to the FlowId. The full identifier goes no
//! further than this module.

use serde_json::Value;

/// The environment variable Claude sets on an MCP server it starts: the
/// identifier of the session the server runs beside.
pub const CLAUDE_SESSION_VARIABLE: &str = "CLAUDE_CODE_SESSION_ID";

/// The length of a FlowId, in characters.
const FLOW_ID_LENGTH: usize = 6;

/// A thread's FlowId, as the Flow Nexus binds it to an address.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlowId(pub String);

/// A harness's identifier of a session, held only until it is shortened.
///
/// The FlowId is minted from it by the harness repository's flow-id helper
/// (`claim` in its `src/flow_id.rs`): six characters of the identifier, its
/// dashes removed, from the start for Claude and from character 23 for
/// Codex, whose thread ids begin with their time.
pub enum SessionIdentifier {
    Claude(String),
    Codex(String),
}

impl SessionIdentifier {
    const CODEX_START: usize = 23;

    /// The FlowId: six characters of the identifier, dashes removed.
    pub fn flow_id(&self) -> Result<FlowId, CallerRefusal> {
        let (identifier, start) = match self {
            Self::Claude(identifier) => (identifier, 0),
            Self::Codex(identifier) => (identifier, Self::CODEX_START),
        };
        let shortened = identifier
            .chars()
            .filter(|character| *character != '-')
            .map(|character| character.to_ascii_lowercase())
            .skip(start)
            .take(FLOW_ID_LENGTH)
            .collect::<String>();
        if shortened.len() == FLOW_ID_LENGTH && shortened.chars().all(|character| character.is_ascii_hexdigit()) {
            Ok(FlowId(shortened))
        } else {
            Err(CallerRefusal::MalformedIdentifier)
        }
    }
}

/// How this server learns its thread: Claude names its session when it
/// starts the server, Codex names the thread on every call.
pub struct Harness {
    started: Option<FlowId>,
}

impl Harness {
    /// Reads the start: a Claude session identifier, if one was given.
    pub fn at_start(claude_session: Option<String>) -> Result<Self, CallerRefusal> {
        let started = claude_session.map(|session| SessionIdentifier::Claude(session).flow_id()).transpose()?;
        Ok(Self { started })
    }

    /// The FlowId of one tools/call: the thread its `_meta` names, or else the
    /// session named at start.
    pub fn flow_id(&self, meta: &Value) -> Result<FlowId, CallerRefusal> {
        match (meta.get("threadId").and_then(Value::as_str), &self.started) {
            (Some(thread), _) => SessionIdentifier::Codex(thread.to_owned()).flow_id(),
            (None, Some(started)) => Ok(started.clone()),
            (None, None) => Err(CallerRefusal::Unnamed),
        }
    }
}

/// A call whose thread is not known; nothing of it reaches the Nexus.
#[derive(Debug, PartialEq, Eq)]
pub enum CallerRefusal {
    /// Neither a session at start nor a thread on the call.
    Unnamed,
    /// The harness's identifier holds no FlowId.
    MalformedIdentifier,
}

impl CallerRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::Unnamed => "CallerRefused.Unnamed: the harness named no session or thread; nothing was sent".into(),
            Self::MalformedIdentifier => {
                "CallerRefused.MalformedIdentifier: the harness's identifier holds no FlowId; nothing was sent".into()
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_claude_session_is_shortened_to_its_first_six_characters() {
        let harness = Harness::at_start(Some("33b43cbf-f76a-55de-a01f-76c863aee844".into())).unwrap();
        assert_eq!(harness.flow_id(&json!({})), Ok(FlowId("33b43c".into())));
    }

    #[test]
    fn a_thread_named_on_the_call_outranks_the_session_named_at_start() {
        let harness = Harness::at_start(Some("33b43cbf-f76a".into())).unwrap();
        let thread = json!({ "threadId": "019ad2f1-7c3e-7000-8a1b-c2d3e4f5a6b7" });
        assert_eq!(harness.flow_id(&thread), Ok(FlowId("3e4f5a".into())));
    }

    #[test]
    fn a_codex_call_is_named_by_its_thread() {
        let harness = Harness::at_start(None).unwrap();
        assert_eq!(
            harness.flow_id(&json!({ "threadId": "019AD2F1-7C3E-7000-8A1B-C2D3E4F5A6B7", "sessionId": "x" })),
            Ok(FlowId("3e4f5a".into()))
        );
    }

    #[test]
    fn a_call_naming_no_thread_is_refused() {
        let harness = Harness::at_start(None).unwrap();
        assert_eq!(harness.flow_id(&json!({})), Err(CallerRefusal::Unnamed));
    }

    #[test]
    fn an_identifier_holding_no_flow_id_is_refused() {
        assert!(Harness::at_start(Some("33b4".into())).is_err());
        let harness = Harness::at_start(None).unwrap();
        assert_eq!(harness.flow_id(&json!({ "threadId": "019ad2f1-7c3e" })), Err(CallerRefusal::MalformedIdentifier));
    }
}
