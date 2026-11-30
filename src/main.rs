//! flow-mcp: the Flow Nexus's flow and flow-meta requests as MCP tools, on
//! stdio. Run as `flow-mcp <ordinary-socket> <meta-socket>`: the sockets are
//! named by the harness's MCP configuration, and the caller of each tool by
//! the harness's stamp on the call or the kernel's parent process; no
//! environment variable decides either.

mod caller;
mod nexus;
mod server;

use caller::ProcFilesystem;
use nexus::{MetaSocket, OrdinarySocket};
use server::Server;
use std::{env, io, path::PathBuf, process::ExitCode};

fn main() -> ExitCode {
    let arguments = env::args().skip(1).collect::<Vec<_>>();
    let [ordinary, meta] = arguments.as_slice() else {
        eprintln!("usage: flow-mcp <ordinary-socket> <meta-socket>");
        return ExitCode::from(2);
    };
    let ordinary = OrdinarySocket { path: PathBuf::from(ordinary) };
    let meta = MetaSocket { path: PathBuf::from(meta) };
    let mut server = Server::new(&ordinary, &meta, &ProcFilesystem);
    match server.serve(io::stdin().lock(), io::stdout().lock()) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("flow-mcp: {error}");
            ExitCode::FAILURE
        }
    }
}
