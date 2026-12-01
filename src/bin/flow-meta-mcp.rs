//! flow-meta-mcp: the flow_meta tool, for the Flow Nexus's meta Signal.

use flow_mcp::{
    nexus::{Meta, Nexus, Undecided},
    run,
    server::Tool,
};
use std::process::ExitCode;

fn main() -> ExitCode {
    run(Tool::FlowMeta, &Nexus::<Meta> { ingress: &Undecided })
}
