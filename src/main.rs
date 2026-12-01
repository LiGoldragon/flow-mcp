//! flow-mcp: the flow tool, for the Flow Nexus's regular Signal.

use flow_mcp::{
    nexus::{Nexus, Ordinary, Undecided},
    run,
    server::Tool,
};
use std::process::ExitCode;

fn main() -> ExitCode {
    run(Tool::Flow, &Nexus::<Ordinary> { ingress: &Undecided })
}
