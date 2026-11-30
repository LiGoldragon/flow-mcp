//! The caller of a request, found wholly in the client: a Claude thread by
//! the kernel's process tree, a Codex thread by the full thread id its
//! app-server stamps on the MCP call. Nothing the model writes, and no
//! environment variable, names it.

use serde_json::Value;
use std::{fs, path::PathBuf};

/// A process as the kernel names it: its id and its start time, so a reused
/// id is a different process.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KernelProcess {
    pub pid: u32,
    pub started: u64,
}

/// A Claude thread: the Claude process Flow launched, and the native session
/// it was launched on.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaudeSession {
    pub process: KernelProcess,
    pub session: String,
}

/// A Codex thread as its app-server stamps it on the call, whole.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodexThread {
    pub thread: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Caller {
    Claude(ClaudeSession),
    Codex(CodexThread),
}

impl Caller {
    /// The native session id the Nexus records for the thread, whole.
    pub fn native(&self) -> &str {
        match self {
            Self::Claude(claude) => &claude.session,
            Self::Codex(codex) => &codex.thread,
        }
    }
}

impl std::fmt::Display for Caller {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Claude(claude) => write!(
                f,
                "Claude session {} (process {} started {})",
                claude.session, claude.process.pid, claude.process.started
            ),
            Self::Codex(codex) => write!(f, "Codex thread {}", codex.thread),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CallerRefusal {
    /// The call carries no harness stamp this server knows.
    MissingIdentity,
    /// No Claude process is among this process's ancestors.
    NoClaudeAncestor,
    /// The nearest Claude ancestor was not launched on a named session.
    ClaudeWithoutSession(u32),
    /// A Codex stamp reached a server whose parent is not a Codex app-server,
    /// so the stamp may have been written by anyone.
    CodexStampUnvouched(u32),
    /// The kernel did not answer.
    ProcessUnreadable(String),
}

impl CallerRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::MissingIdentity => "CallerRefused.MissingIdentity: the call carries no harness stamp naming its thread".into(),
            Self::NoClaudeAncestor => "CallerRefused.NoThread: no Claude thread is among this process's ancestors".into(),
            Self::ClaudeWithoutSession(pid) => {
                format!("CallerRefused.NoThread: the nearest Claude, process {pid}, was not launched on a named session")
            }
            Self::CodexStampUnvouched(parent) => {
                format!("CallerRefused.Unvouched: a Codex stamp reached this server from process {parent}, which is no Codex app-server")
            }
            Self::ProcessUnreadable(error) => format!("CallerRefused.ProcessUnreadable: {error}"),
        }
    }
}

/// What the kernel says of a process.
pub trait Kernel {
    fn own_parent(&self) -> u32;
    fn parent_of(&self, pid: u32) -> Result<u32, String>;
    fn started(&self, pid: u32) -> Result<u64, String>;
    fn executable(&self, pid: u32) -> Result<PathBuf, String>;
    fn arguments(&self, pid: u32) -> Result<Vec<String>, String>;
}

pub struct ProcFilesystem;

impl ProcFilesystem {
    fn stat(pid: u32) -> Result<String, String> {
        fs::read_to_string(format!("/proc/{pid}/stat")).map_err(|e| format!("/proc/{pid}/stat: {e}"))
    }
}

impl Kernel for ProcFilesystem {
    fn own_parent(&self) -> u32 {
        std::os::unix::process::parent_id()
    }

    fn parent_of(&self, pid: u32) -> Result<u32, String> {
        StatLine(&Self::stat(pid)?).field(4)
    }

    fn started(&self, pid: u32) -> Result<u64, String> {
        StatLine(&Self::stat(pid)?).field(22)
    }

    fn executable(&self, pid: u32) -> Result<PathBuf, String> {
        fs::read_link(format!("/proc/{pid}/exe")).map_err(|e| format!("/proc/{pid}/exe: {e}"))
    }

    fn arguments(&self, pid: u32) -> Result<Vec<String>, String> {
        let bytes = fs::read(format!("/proc/{pid}/cmdline")).map_err(|e| format!("/proc/{pid}/cmdline: {e}"))?;
        Ok(bytes
            .split(|byte| *byte == 0)
            .filter(|argument| !argument.is_empty())
            .map(|argument| String::from_utf8_lossy(argument).into_owned())
            .collect())
    }
}

/// One `/proc/<pid>/stat` line.
pub struct StatLine<'a>(pub &'a str);

impl StatLine<'_> {
    /// A numbered field, as proc(5) counts them. The command name, field 2,
    /// is parenthesized and may hold spaces, so fields are counted after it.
    pub fn field<T: std::str::FromStr>(&self, number: usize) -> Result<T, String> {
        let after = self.0.rsplit_once(')').ok_or("stat line without command")?.1;
        after
            .split_whitespace()
            .nth(number - 3)
            .ok_or(format!("stat line without field {number}"))?
            .parse()
            .map_err(|_| format!("stat field {number} unreadable"))
    }
}

/// The Claude Code process, as its executable and launch arguments show it.
struct ClaudeProcess<'a> {
    executable: &'a PathBuf,
    arguments: &'a [String],
}

impl ClaudeProcess<'_> {
    fn is_claude(&self) -> bool {
        self.executable.to_string_lossy().contains("-claude-code-")
    }

    /// The session Flow launched it on, `--session-id`, or restarted it on,
    /// `--resume`.
    fn session(&self) -> Option<String> {
        let mut arguments = self.arguments.iter();
        while let Some(argument) = arguments.next() {
            for flag in ["--session-id", "--resume"] {
                if argument == flag {
                    return arguments.next().filter(|value| !value.is_empty()).cloned();
                }
                if let Some(value) = argument.strip_prefix(flag).and_then(|rest| rest.strip_prefix('=')) {
                    return (!value.is_empty()).then(|| value.to_owned());
                }
            }
        }
        None
    }
}

/// The ancestry of a process, read from the kernel.
pub struct ProcessTree<'a>(pub &'a dyn Kernel);

impl ProcessTree<'_> {
    const DEPTH: usize = 64;

    /// The nearest Claude ancestor at or above `pid`, and its session.
    pub fn claude_from(&self, mut pid: u32) -> Result<ClaudeSession, CallerRefusal> {
        let unreadable = CallerRefusal::ProcessUnreadable;
        for _ in 0..Self::DEPTH {
            if pid <= 1 {
                break;
            }
            let executable = self.0.executable(pid).map_err(unreadable)?;
            let arguments = self.0.arguments(pid).map_err(unreadable)?;
            let process = ClaudeProcess { executable: &executable, arguments: &arguments };
            if process.is_claude() {
                let session = process.session().ok_or(CallerRefusal::ClaudeWithoutSession(pid))?;
                let started = self.0.started(pid).map_err(unreadable)?;
                return Ok(ClaudeSession { process: KernelProcess { pid, started }, session });
            }
            pid = self.0.parent_of(pid).map_err(unreadable)?;
        }
        Err(CallerRefusal::NoClaudeAncestor)
    }

    /// Whether `pid` is a Codex app-server, the process that spawns a
    /// thread's MCP servers and stamps its calls.
    pub fn is_codex_app_server(&self, pid: u32) -> bool {
        let named_codex = self
            .0
            .executable(pid)
            .map(|path| path.file_name().is_some_and(|name| name == "codex"))
            .unwrap_or(false);
        let arguments = self.0.arguments(pid).unwrap_or_default();
        named_codex
            && arguments.get(1).map(String::as_str) == Some("app-server")
            && arguments.get(2).map(String::as_str) != Some("proxy")
    }
}

/// The `_meta` of one MCP tools/call.
pub struct CallMeta<'a>(pub &'a Value);

impl CallMeta<'_> {
    fn text(&self, key: &str) -> Option<&str> {
        self.0.get(key).and_then(Value::as_str).filter(|value| !value.is_empty())
    }

    /// The caller of an MCP call: a Codex stamp vouched for by the
    /// app-server parent, or, under Claude, the Claude this server descends
    /// from.
    pub fn caller(&self, kernel: &dyn Kernel) -> Result<Caller, CallerRefusal> {
        let tree = ProcessTree(kernel);
        let parent = kernel.own_parent();
        if let Some(thread) = self.text("threadId") {
            return if tree.is_codex_app_server(parent) {
                Ok(Caller::Codex(CodexThread { thread: thread.to_owned() }))
            } else {
                Err(CallerRefusal::CodexStampUnvouched(parent))
            };
        }
        if self.text("claudecode/toolUseId").is_some() {
            return tree.claude_from(parent).map(Caller::Claude);
        }
        Err(CallerRefusal::MissingIdentity)
    }
}

/// The caller of a command run from a shell: the Claude it descends from. A
/// Codex shell has no stamp and is refused; Codex speaks through MCP.
pub struct CommandCaller<'a>(pub &'a dyn Kernel);

impl CommandCaller<'_> {
    pub fn caller(&self) -> Result<Caller, CallerRefusal> {
        ProcessTree(self.0).claude_from(self.0.own_parent()).map(Caller::Claude)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use serde_json::json;
    use std::collections::HashMap;

    /// A process table: pid to (parent, start, executable, arguments).
    pub struct Table {
        pub own_parent: u32,
        pub processes: HashMap<u32, (u32, u64, &'static str, Vec<&'static str>)>,
    }

    impl Kernel for Table {
        fn own_parent(&self) -> u32 {
            self.own_parent
        }
        fn parent_of(&self, pid: u32) -> Result<u32, String> {
            self.processes.get(&pid).map(|p| p.0).ok_or(format!("no process {pid}"))
        }
        fn started(&self, pid: u32) -> Result<u64, String> {
            self.processes.get(&pid).map(|p| p.1).ok_or(format!("no process {pid}"))
        }
        fn executable(&self, pid: u32) -> Result<PathBuf, String> {
            self.processes.get(&pid).map(|p| PathBuf::from(p.2)).ok_or(format!("no process {pid}"))
        }
        fn arguments(&self, pid: u32) -> Result<Vec<String>, String> {
            self.processes
                .get(&pid)
                .map(|p| p.3.iter().map(|a| a.to_string()).collect())
                .ok_or(format!("no process {pid}"))
        }
    }

    const CLAUDE: &str = "/nix/store/vy7c-claude-code-2.1.331/bin/.claude-wrapped";
    const SHELL: &str = "/run/current-system/sw/bin/zsh";
    const CODEX: &str = "/nix/store/9w5p-codex-plain-0.171.0/bin/codex";

    /// A Claude thread at 100 on session s-1, its shell at 200, a headless
    /// Claude at 300 under that shell with no session, and its shell at 400.
    pub fn claude_tree(own_parent: u32) -> Table {
        Table {
            own_parent,
            processes: HashMap::from([
                (100, (50, 7, CLAUDE, vec!["claude", "--name", "x", "--session-id", "s-1"])),
                (200, (100, 8, SHELL, vec!["zsh", "-c", "flow"])),
                (300, (200, 9, CLAUDE, vec!["claude", "-p", "hi"])),
                (400, (300, 10, SHELL, vec!["zsh"])),
                (50, (1, 1, SHELL, vec!["herdr"])),
            ]),
        }
    }

    fn codex_tree(own_parent: u32) -> Table {
        Table {
            own_parent,
            processes: HashMap::from([
                (10, (1, 1, CODEX, vec![CODEX, "app-server", "--listen", "unix://x"])),
                (20, (10, 2, SHELL, vec!["zsh", "-c", "flow-mcp"])),
                (30, (1, 3, CODEX, vec![CODEX, "app-server", "proxy", "--sock", "x"])),
            ]),
        }
    }

    #[test]
    fn a_claude_call_names_the_session_its_claude_was_launched_on() {
        let meta = json!({"claudecode/toolUseId":"toolu_1"});
        let caller = CallMeta(&meta).caller(&claude_tree(100)).unwrap();
        assert_eq!(caller, Caller::Claude(ClaudeSession { process: KernelProcess { pid: 100, started: 7 }, session: "s-1".into() }));
    }

    #[test]
    fn a_command_walks_up_through_its_shell_to_its_claude() {
        assert_eq!(CommandCaller(&claude_tree(200)).caller().unwrap().native(), "s-1");
    }

    #[test]
    fn the_nearest_claude_is_the_caller_and_a_sessionless_one_is_refused() {
        assert_eq!(CommandCaller(&claude_tree(400)).caller(), Err(CallerRefusal::ClaudeWithoutSession(300)));
    }

    #[test]
    fn a_resumed_claude_names_its_resumed_session() {
        let mut table = claude_tree(100);
        table.processes.insert(100, (50, 7, CLAUDE, vec!["claude", "--resume=s-2"]));
        assert_eq!(CommandCaller(&table).caller().unwrap().native(), "s-2");
    }

    #[test]
    fn a_command_with_no_claude_above_it_is_refused() {
        assert_eq!(CommandCaller(&codex_tree(20)).caller(), Err(CallerRefusal::NoClaudeAncestor));
    }

    #[test]
    fn a_codex_stamp_is_taken_whole_from_its_app_server() {
        let meta = json!({"threadId":"01a22ea5-f17b-76f0-82d9-32f53fb3dcf1","sessionId":"root"});
        let caller = CallMeta(&meta).caller(&codex_tree(10)).unwrap();
        assert_eq!(caller.native(), "01a22ea5-f17b-76f0-82d9-32f53fb3dcf1");
    }

    #[test]
    fn a_codex_stamp_from_a_shell_or_a_proxy_is_refused() {
        let meta = json!({"threadId":"t"});
        assert_eq!(CallMeta(&meta).caller(&codex_tree(20)), Err(CallerRefusal::CodexStampUnvouched(20)));
        assert_eq!(CallMeta(&meta).caller(&codex_tree(30)), Err(CallerRefusal::CodexStampUnvouched(30)));
    }

    #[test]
    fn an_unstamped_call_is_refused() {
        assert_eq!(CallMeta(&json!({"threadId":""})).caller(&claude_tree(100)), Err(CallerRefusal::MissingIdentity));
    }

    #[test]
    fn stat_fields_survive_a_command_with_spaces() {
        let line = "42 (a b) S 7 1 1 0 -1 0 0 0 0 0 0 0 0 0 20 0 1 0 987654 0";
        assert_eq!(StatLine(line).field::<u32>(4), Ok(7));
        assert_eq!(StatLine(line).field::<u64>(22), Ok(987654));
    }

    #[test]
    fn this_process_is_read_from_the_kernel() {
        let parent = ProcFilesystem.own_parent();
        assert!(ProcFilesystem.started(parent).unwrap() > 0);
        assert!(!ProcFilesystem.arguments(std::process::id()).unwrap().is_empty());
    }
}
