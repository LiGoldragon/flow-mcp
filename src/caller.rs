//! The caller of a tool, as the harness stamped it or the kernel reports it.
//! Nothing the model writes, and no environment variable, names it.

use serde_json::Value;
use std::fs;

/// A process as the kernel names it: its id and its start time, so a reused
/// id is a different process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelProcess {
    pub pid: u32,
    pub started: u64,
}

/// A Codex thread as the Codex app-server stamps it on the call: the root
/// session and the calling thread, which is the root's own id for a root
/// thread and its own for a subagent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexThread {
    pub session: String,
    pub thread: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caller {
    /// Codex stamps the thread on every tools/call, in `_meta`.
    Codex(CodexThread),
    /// Claude Code stamps no session on the call; the caller is the Claude
    /// process this server is the child of, matched by the Nexus against the
    /// process it launched for that thread.
    Claude(KernelProcess),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallerRefusal {
    /// The call carries no harness stamp this server knows.
    MissingIdentity,
    /// A Claude call whose parent process the kernel does not name.
    ParentUnreadable(String),
}

impl CallerRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::MissingIdentity => "CallerRefused.MissingIdentity: the call carries no harness stamp naming its thread".into(),
            Self::ParentUnreadable(error) => format!("CallerRefused.ParentUnreadable: {error}"),
        }
    }
}

/// Reads the parent of this process from the kernel.
pub trait ReadsParent {
    fn parent(&self) -> Result<KernelProcess, String>;
}

pub struct ProcFilesystem;

impl ReadsParent for ProcFilesystem {
    fn parent(&self) -> Result<KernelProcess, String> {
        let pid = std::os::unix::process::parent_id();
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).map_err(|e| e.to_string())?;
        Ok(KernelProcess { pid, started: StatLine(&stat).start_time()? })
    }
}

/// One `/proc/<pid>/stat` line.
pub struct StatLine<'a>(pub &'a str);

impl StatLine<'_> {
    /// The start time, field 22, counted after the command name, which is
    /// parenthesized and may hold spaces.
    pub fn start_time(&self) -> Result<u64, String> {
        let after = self.0.rsplit_once(')').ok_or("stat line without command")?.1;
        after
            .split_whitespace()
            .nth(19)
            .ok_or("stat line without start time")?
            .parse()
            .map_err(|e: std::num::ParseIntError| e.to_string())
    }
}

/// The `_meta` of one tools/call.
pub struct CallMeta<'a>(pub &'a Value);

impl CallMeta<'_> {
    fn text(&self, key: &str) -> Option<String> {
        self.0.get(key).and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_owned)
    }

    pub fn caller(&self, kernel: &dyn ReadsParent) -> Result<Caller, CallerRefusal> {
        if let (Some(session), Some(thread)) = (self.text("sessionId"), self.text("threadId")) {
            return Ok(Caller::Codex(CodexThread { session, thread }));
        }
        if self.text("claudecode/toolUseId").is_some() {
            return kernel.parent().map(Caller::Claude).map_err(CallerRefusal::ParentUnreadable);
        }
        Err(CallerRefusal::MissingIdentity)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    struct Parent;
    impl ReadsParent for Parent {
        fn parent(&self) -> Result<KernelProcess, String> {
            Ok(KernelProcess { pid: 42, started: 7 })
        }
    }

    #[test]
    fn codex_stamp_names_the_thread() {
        let meta = json!({"threadId":"t","sessionId":"s","callId":"c"});
        assert_eq!(
            CallMeta(&meta).caller(&Parent),
            Ok(Caller::Codex(CodexThread { session: "s".into(), thread: "t".into() }))
        );
    }

    #[test]
    fn claude_stamp_names_the_parent_process() {
        let meta = json!({"claudecode/toolUseId":"toolu_1","progressToken":1});
        assert_eq!(CallMeta(&meta).caller(&Parent), Ok(Caller::Claude(KernelProcess { pid: 42, started: 7 })));
    }

    #[test]
    fn an_unstamped_call_is_refused() {
        assert_eq!(CallMeta(&json!({})).caller(&Parent), Err(CallerRefusal::MissingIdentity));
        assert_eq!(CallMeta(&json!({"threadId":""})).caller(&Parent), Err(CallerRefusal::MissingIdentity));
    }

    #[test]
    fn start_time_survives_a_command_with_spaces() {
        let line = "123 (a b) S 1 123 123 0 -1 4194560 100 0 0 0 1 2 0 0 20 0 1 0 98765 1000 10";
        assert_eq!(StatLine(line).start_time(), Ok(98765));
    }

    #[test]
    fn this_process_parent_is_read() {
        let parent = ProcFilesystem.parent().unwrap();
        assert_eq!(parent.pid, std::os::unix::process::parent_id());
        assert!(parent.started > 0);
    }
}
