//! The MCP side: newline-delimited JSON-RPC on stdio, two tools.

use crate::{
    caller::{CallMeta, Caller, ReadsParent},
    nexus::{NexusSocket, Reply},
};
use serde_json::{Value, json};
use std::io::{BufRead, Write};

const PROTOCOL_VERSION: &str = "2025-06-18";
const LINE_CAPACITY: usize = 1024 * 1024;

/// The tools this server offers, each one Nexus socket.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tool {
    Flow,
    FlowMeta,
}

impl Tool {
    fn named(name: &str) -> Option<Self> {
        match name {
            "flow" => Some(Self::Flow),
            "flow_meta" => Some(Self::FlowMeta),
            _ => None,
        }
    }

    fn catalog() -> Value {
        let schema = |example: &str| {
            json!({
                "type": "object",
                "properties": { "request": { "type": "string", "description": example } },
                "required": ["request"],
                "additionalProperties": false
            })
        };
        json!({ "tools": [
            {
                "name": "flow",
                "description": "Send one request to the Flow Nexus, written as the datom the flow command takes, and read its reply. The sender is never written: the harness names the calling thread.",
                "inputSchema": schema("One Flow Input datom, e.g. Send.{ { Psyche direction Opus } MiddleAbrupt.Notice.«The fix is landed.» }")
            },
            {
                "name": "flow_meta",
                "description": "Send one request to the Flow Nexus meta socket, written as the datom the flow-meta command takes, and read its reply.",
                "inputSchema": schema("One Flow meta Input datom, e.g. Configuration")
            }
        ]})
    }
}

pub struct Server<'a> {
    pub ordinary: &'a dyn NexusSocket,
    pub meta: &'a dyn NexusSocket,
    pub kernel: &'a dyn ReadsParent,
    initialized: bool,
}

/// One tools/call's outcome, as the model reads it.
struct ToolResult {
    text: String,
    is_error: bool,
}

impl ToolResult {
    fn value(self) -> Value {
        json!({ "content": [{ "type": "text", "text": self.text }], "isError": self.is_error })
    }
}

impl<'a> Server<'a> {
    pub fn new(ordinary: &'a dyn NexusSocket, meta: &'a dyn NexusSocket, kernel: &'a dyn ReadsParent) -> Self {
        Self { ordinary, meta, kernel, initialized: false }
    }

    fn error(id: Value, code: i64, message: &str) -> Value {
        json!({ "jsonrpc": "2.0", "id": id, "error": { "code": code, "message": message } })
    }

    /// Answers one JSON-RPC message; a notification has no answer.
    pub fn answer(&mut self, message: &Value) -> Option<Value> {
        let method = message.get("method").and_then(Value::as_str);
        let Some(id) = message.get("id").cloned() else {
            return None;
        };
        if message.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
            return Some(Self::error(id, -32600, "Invalid Request"));
        }
        let params = message.get("params").cloned().unwrap_or(Value::Null);
        let result = match method {
            Some("initialize") => {
                self.initialized = true;
                json!({
                    "protocolVersion": PROTOCOL_VERSION,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "flow-mcp", "version": env!("CARGO_PKG_VERSION") }
                })
            }
            Some("ping") => json!({}),
            _ if !self.initialized => return Some(Self::error(id, -32002, "MCP initialization is incomplete")),
            Some("tools/list") => Tool::catalog(),
            Some("tools/call") => match self.call(&params) {
                Ok(result) => result.value(),
                Err((code, text)) => return Some(Self::error(id, code, &text)),
            },
            _ => return Some(Self::error(id, -32601, "Method not found")),
        };
        Some(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
    }

    fn call(&self, params: &Value) -> Result<ToolResult, (i64, String)> {
        let name = params.get("name").and_then(Value::as_str).unwrap_or_default();
        let tool = Tool::named(name).ok_or((-32602, format!("unknown tool {name}")))?;
        let arguments = params.get("arguments").cloned().unwrap_or(Value::Null);
        let request = match arguments.as_object() {
            Some(object) if object.len() == 1 => object.get("request").and_then(Value::as_str),
            _ => None,
        }
        .ok_or((-32602, "the one argument is request, a datom string".to_owned()))?;
        let meta = params.get("_meta").cloned().unwrap_or(Value::Null);
        let caller = match CallMeta(&meta).caller(self.kernel) {
            Ok(caller) => caller,
            Err(refusal) => {
                eprintln!("flow-mcp: {tool:?} refused: {}", refusal.text());
                return Ok(ToolResult { text: refusal.text(), is_error: true });
            }
        };
        let socket = match tool {
            Tool::Flow => self.ordinary,
            Tool::FlowMeta => self.meta,
        };
        let reply = socket.call(&caller, request.to_owned());
        eprintln!("flow-mcp: {tool:?} from {} -> {reply:?}", CallerLine(&caller));
        Ok(match reply {
            Reply::Answered(text) => ToolResult { text, is_error: false },
            Reply::Unsent(text) => ToolResult { text: format!("Unsent: {text}"), is_error: true },
            Reply::Uncertain(text) => ToolResult { text: format!("Uncertain: {text}"), is_error: true },
        })
    }

    /// Serves until the harness closes stdin.
    pub fn serve(&mut self, input: impl BufRead, mut output: impl Write) -> std::io::Result<()> {
        for line in input.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            let answer = if line.len() > LINE_CAPACITY {
                Some(Self::error(Value::Null, -32600, "message exceeds 1 MiB"))
            } else {
                match serde_json::from_str::<Value>(&line) {
                    Ok(message) => self.answer(&message),
                    Err(_) => Some(Self::error(Value::Null, -32700, "Parse error")),
                }
            };
            if let Some(answer) = answer {
                writeln!(output, "{answer}")?;
                output.flush()?;
            }
        }
        Ok(())
    }
}

/// The caller, as one log line.
struct CallerLine<'a>(&'a Caller);

impl std::fmt::Display for CallerLine<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self.0 {
            Caller::Codex(thread) => write!(f, "Codex thread {} of session {}", thread.thread, thread.session),
            Caller::Claude(process) => write!(f, "Claude process {} started {}", process.pid, process.started),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::caller::KernelProcess;
    use std::cell::RefCell;

    struct Recording(RefCell<Vec<(Caller, String)>>);
    impl NexusSocket for Recording {
        fn call(&self, caller: &Caller, request: String) -> Reply {
            self.0.borrow_mut().push((caller.clone(), request));
            Reply::Answered("Sent.k7ph".into())
        }
    }
    struct Parent;
    impl ReadsParent for Parent {
        fn parent(&self) -> Result<KernelProcess, String> {
            Ok(KernelProcess { pid: 9, started: 3 })
        }
    }

    fn session(lines: &[Value]) -> (Vec<Value>, Vec<(Caller, String)>) {
        let ordinary = Recording(RefCell::new(vec![]));
        let meta = Recording(RefCell::new(vec![]));
        let mut server = Server::new(&ordinary, &meta, &Parent);
        let input = lines.iter().map(Value::to_string).collect::<Vec<_>>().join("\n");
        let mut output = vec![];
        server.serve(input.as_bytes(), &mut output).unwrap();
        let answers = String::from_utf8(output)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        (answers, ordinary.0.into_inner())
    }

    fn initialize() -> Vec<Value> {
        vec![
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}),
            json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
        ]
    }

    #[test]
    fn a_claude_call_reaches_the_nexus_with_its_parent_process() {
        let mut lines = initialize();
        lines.push(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":"flow","arguments":{"request":"Queues"},"_meta":{"claudecode/toolUseId":"toolu_1"}}}));
        let (answers, calls) = session(&lines);
        assert_eq!(calls, vec![(Caller::Claude(KernelProcess { pid: 9, started: 3 }), "Queues".into())]);
        assert_eq!(answers[1]["result"]["content"][0]["text"], "Sent.k7ph");
        assert_eq!(answers[1]["result"]["isError"], false);
    }

    #[test]
    fn an_unstamped_call_never_reaches_the_nexus() {
        let mut lines = initialize();
        lines.push(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":"flow","arguments":{"request":"Queues"}}}));
        let (answers, calls) = session(&lines);
        assert!(calls.is_empty());
        assert_eq!(answers[1]["result"]["isError"], true);
    }

    #[test]
    fn a_sender_argument_is_refused() {
        let mut lines = initialize();
        lines.push(json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{
            "name":"flow","arguments":{"request":"Queues","threadId":"forged"},"_meta":{"claudecode/toolUseId":"t"}}}));
        let (answers, calls) = session(&lines);
        assert!(calls.is_empty());
        assert_eq!(answers[1]["error"]["code"], -32602);
    }

    #[test]
    fn tools_are_listed_after_initialization_only() {
        let (answers, _) = session(&[json!({"jsonrpc":"2.0","id":1,"method":"tools/list"})]);
        assert_eq!(answers[0]["error"]["code"], -32002);
        let mut lines = initialize();
        lines.push(json!({"jsonrpc":"2.0","id":2,"method":"tools/list"}));
        let (answers, _) = session(&lines);
        assert_eq!(answers[1]["result"]["tools"].as_array().unwrap().len(), 2);
    }
}
