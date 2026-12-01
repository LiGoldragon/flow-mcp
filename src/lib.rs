//! flow MCP: one MCP server beside each thread, started by its harness. The
//! thread calls its one tool with a flow datom; the server sends it to the
//! Flow Nexus inside a FromFlowId carrying the thread's FlowId, and returns
//! the answer as a datom. flow-meta MCP does the same for the meta Signal.

pub mod identity;
pub mod nexus;
pub mod server;

use identity::{CLAUDE_SESSION_VARIABLE, Harness};
use nexus::NexusCall;
use server::{Server, Tool};
use std::{env, io, process::ExitCode};

/// Serves one tool on stdio until the harness closes it.
pub fn run(tool: Tool, nexus: &dyn NexusCall) -> ExitCode {
    let name = tool.name();
    let harness = match Harness::at_start(env::var(CLAUDE_SESSION_VARIABLE).ok()) {
        Ok(harness) => harness,
        Err(refusal) => {
            eprintln!("{name}: {}", refusal.text());
            return ExitCode::FAILURE;
        }
    };
    let mut server = Server::new(tool, nexus, harness);
    match server.serve(io::stdin().lock(), io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("{name}: {error}");
            ExitCode::FAILURE
        }
    }
}
