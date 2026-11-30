//! flow-mcp: the Flow translator. It finds the calling thread wholly in the
//! client, a Claude thread by the kernel's process tree, a Codex thread by
//! the full thread id its app-server stamps on the MCP call, finds the place
//! that runs that thread's flow, and sends as that flow's Address.
//!
//!     flow-mcp mcp       PLACE...           the MCP server, on stdio
//!     flow-mcp flow      PLACE... DATOM     one ordinary request
//!     flow-mcp flow-meta PLACE... DATOM     one meta request
//!
//!     PLACE is --place NAME ORDINARY-SOCKET META-SOCKET INGRESS-SOCKET
//!
//! No environment variable decides anything.

mod binding;
mod caller;
mod nexus;
mod server;
mod translator;

use caller::{CommandCaller, ProcFilesystem};
use nexus::{Place, Sockets};
use server::{Server, Tool};
use std::{env, io, path::PathBuf, process::ExitCode};
use translator::{Reply, Translator};

const USAGE: &str = "usage: flow-mcp (mcp | flow DATOM | flow-meta DATOM), each with one or more \
                     --place NAME ORDINARY-SOCKET META-SOCKET INGRESS-SOCKET";

/// What the command line asks for.
enum Command {
    Mcp,
    Flow(String),
    FlowMeta(String),
}

struct Arguments {
    command: Command,
    places: Vec<Place>,
}

impl Arguments {
    fn read(mut arguments: impl Iterator<Item = String>) -> Result<Self, String> {
        let mode = arguments.next().ok_or(USAGE)?;
        let mut places = vec![];
        let mut rest = vec![];
        while let Some(argument) = arguments.next() {
            if argument == "--place" {
                let mut field = || arguments.next().ok_or(USAGE.to_owned());
                places.push(Place {
                    name: field()?,
                    ordinary: PathBuf::from(field()?),
                    meta: PathBuf::from(field()?),
                    ingress: PathBuf::from(field()?),
                });
            } else {
                rest.push(argument);
            }
        }
        if places.is_empty() {
            return Err(USAGE.into());
        }
        let command = match (mode.as_str(), rest.as_slice()) {
            ("mcp", []) => Command::Mcp,
            ("flow", [datom]) => Command::Flow(datom.clone()),
            ("flow-meta", [datom]) => Command::FlowMeta(datom.clone()),
            _ => return Err(USAGE.into()),
        };
        Ok(Self { command, places })
    }
}

fn main() -> ExitCode {
    let arguments = match Arguments::read(env::args().skip(1)) {
        Ok(arguments) => arguments,
        Err(usage) => {
            eprintln!("{usage}");
            return ExitCode::from(2);
        }
    };
    let translator = Translator { places: &arguments.places, nexus: &Sockets };
    let request = match arguments.command {
        Command::Mcp => {
            let mut server = Server::new(&translator, &ProcFilesystem);
            return match server.serve(io::stdin().lock(), io::stdout().lock()) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("flow-mcp: {error}");
                    ExitCode::FAILURE
                }
            };
        }
        Command::Flow(datom) => (Tool::Flow, datom),
        Command::FlowMeta(datom) => (Tool::FlowMeta, datom),
    };
    let caller = match CommandCaller(&ProcFilesystem).caller() {
        Ok(caller) => caller,
        Err(refusal) => {
            eprintln!("{}", refusal.text());
            return ExitCode::FAILURE;
        }
    };
    let reply = match request {
        (Tool::Flow, datom) => translator.flow(&caller, datom),
        (Tool::FlowMeta, datom) => translator.flow_meta(&caller, datom),
    };
    match reply {
        Reply::Answered(text) => {
            println!("{text}");
            ExitCode::SUCCESS
        }
        Reply::Unsent(text) => {
            eprintln!("Unsent: {text}");
            ExitCode::FAILURE
        }
        Reply::Uncertain(text) => {
            eprintln!("Uncertain: {text}");
            ExitCode::from(3)
        }
    }
}
