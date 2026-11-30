//! The two Flow Nexus sockets, ordinary and meta: a request is read from its
//! datom text, sent after the contract greeting, and its one reply returned
//! as datom text.

use crate::caller::Caller;
use datom_codec::{Actualizing, Budget, Datomizable, Potential};
use protos::{Compactable, Protosizable, ReaderBudget};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::PathBuf,
    time::Duration,
};

const FRAME_CAPACITY: usize = 1024 * 1024;

/// What one call to a Nexus socket came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    /// The Nexus answered; its reply as datom text.
    Answered(String),
    /// Refused before anything reached the Nexus.
    Unsent(String),
    /// Failed after the request may have been written: its effect is
    /// unknown, and it is not to be retried blindly.
    Uncertain(String),
}

pub struct Budgets;

impl Budgets {
    fn reading() -> Budget {
        Budget {
            remaining: 65_536,
            reader: ReaderBudget::try_from(65_536).expect("a constant reader budget"),
            depth: 0,
            maximum_depth: 1_024,
        }
    }
}

/// A length-framed Unix socket peer.
trait Frames {
    fn write_frame(&mut self, bytes: &[u8]) -> std::io::Result<()>;
    fn read_frame(&mut self) -> Result<Vec<u8>, String>;
}

impl Frames for UnixStream {
    fn write_frame(&mut self, bytes: &[u8]) -> std::io::Result<()> {
        self.write_all(&(bytes.len() as u32).to_be_bytes())?;
        self.write_all(bytes)
    }

    fn read_frame(&mut self) -> Result<Vec<u8>, String> {
        let mut length = [0; 4];
        self.read_exact(&mut length).map_err(|e| e.to_string())?;
        let length = u32::from_be_bytes(length) as usize;
        if length > FRAME_CAPACITY {
            return Err("Signal frame exceeds 1 MiB".into());
        }
        let mut frame = vec![0; length];
        self.read_exact(&mut frame).map_err(|e| e.to_string())?;
        Ok(frame)
    }
}

/// One Nexus socket and the contract spoken on it, called for one caller.
pub trait NexusSocket {
    fn call(&self, caller: &Caller, request: String) -> Reply;
}

pub struct OrdinarySocket {
    pub path: PathBuf,
}

pub struct MetaSocket {
    pub path: PathBuf,
}

/// Opens a connection with time limits, so a silent Nexus cannot hold the
/// server for ever.
fn connect(path: &PathBuf) -> Result<UnixStream, String> {
    let peer = UnixStream::connect(path).map_err(|e| format!("{}: {e}", path.display()))?;
    peer.set_read_timeout(Some(Duration::from_secs(60))).map_err(|e| e.to_string())?;
    peer.set_write_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
    Ok(peer)
}

impl OrdinarySocket {
    fn streams(input: &signal_flow::Input) -> bool {
        use signal_flow::Input;
        matches!(
            input,
            Input::Observe(_) | Input::ObserveSends(_) | Input::ObserveSender(_) | Input::ObserveDeliveries(_)
        )
    }

    /// Until the Nexus takes a caller-attested send, it names the sender from
    /// this server's own process: a Claude thread's server runs in its
    /// thread's pane, a Codex thread's server is shared and names no thread.
    /// A request whose sender the Nexus would take as Unbound is refused here
    /// rather than sent so.
    fn unattributable(caller: &Caller, input: &signal_flow::Input) -> Option<String> {
        use signal_flow::Input;
        match (caller, input) {
            (Caller::Codex(_), Input::Send(_) | Input::Remind(_)) => Some(
                "CallerRefused.NotAttestable: the Flow Nexus does not yet take a Codex thread's sender from this server; nothing was sent".into(),
            ),
            _ => None,
        }
    }

    fn greet(peer: &mut UnixStream) -> Result<(), String> {
        use signal_flow::{Contracted, HandshakeReceipt, Input};
        let greeting = rkyv::to_bytes::<rkyv::rancor::Error>(&Input::greeting()).map_err(|e| e.to_string())?;
        peer.write_frame(&greeting).map_err(|e| e.to_string())?;
        let receipt = rkyv::from_bytes::<HandshakeReceipt, rkyv::rancor::Error>(&peer.read_frame()?)
            .map_err(|e| format!("ordinary greeting unreadable: {e}"))?;
        match receipt {
            HandshakeReceipt::Greeted(digest) if digest == Input::contract_digest() => Ok(()),
            receipt => Err(format!("ordinary greeting refused: {receipt:?}")),
        }
    }
}

impl NexusSocket for OrdinarySocket {
    fn call(&self, caller: &Caller, request: String) -> Reply {
        let input = match Potential::<signal_flow::Input>::from(request).actualize(&mut Budgets::reading()) {
            Ok(input) => input,
            Err(error) => return Reply::Unsent(format!("invalid Flow Input: {error:?}")),
        };
        if Self::streams(&input) {
            return Reply::Unsent("an Observe stream is not served by this tool; use the flow command".into());
        }
        if let Some(refusal) = Self::unattributable(caller, &input) {
            return Reply::Unsent(refusal);
        }
        let mut peer = match connect(&self.path) {
            Ok(peer) => peer,
            Err(error) => return Reply::Unsent(format!("Flow Nexus unreachable: {error}")),
        };
        if let Err(error) = Self::greet(&mut peer) {
            return Reply::Unsent(error);
        }
        let bytes = match rkyv::to_bytes::<rkyv::rancor::Error>(&input) {
            Ok(bytes) => bytes,
            Err(error) => return Reply::Unsent(error.to_string()),
        };
        if let Err(error) = peer.write_frame(&bytes) {
            return Reply::Uncertain(format!("request write failed; its effect is unknown: {error}"));
        }
        match peer
            .read_frame()
            .and_then(|frame| rkyv::from_bytes::<signal_flow::Output, rkyv::rancor::Error>(&frame).map_err(|e| e.to_string()))
        {
            Ok(output) => Reply::Answered(output.datomize(vec![]).protosize().compact()),
            Err(error) => Reply::Uncertain(format!("reply unread; the request's effect is unknown: {error}")),
        }
    }
}

impl MetaSocket {
    fn greet(peer: &mut UnixStream) -> Result<(), String> {
        use meta_signal_flow::Input;
        use signal::{Contracted, HandshakeReceipt};
        let greeting = Input::greeting();
        let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&greeting).map_err(|e| e.to_string())?;
        peer.write_frame(&bytes).map_err(|e| e.to_string())?;
        let receipt = rkyv::from_bytes::<HandshakeReceipt, rkyv::rancor::Error>(&peer.read_frame()?)
            .map_err(|e| format!("meta greeting unreadable: {e}"))?;
        match receipt {
            HandshakeReceipt::Greeted(digest) if digest == greeting.contract_digest => Ok(()),
            receipt => Err(format!("meta greeting refused: {receipt:?}")),
        }
    }
}

impl NexusSocket for MetaSocket {
    /// A meta request names no sender; its caller is not consulted.
    fn call(&self, _caller: &Caller, request: String) -> Reply {
        let input = match Potential::<meta_signal_flow::Input>::from(request).actualize(&mut Budgets::reading()) {
            Ok(input) => input,
            Err(error) => return Reply::Unsent(format!("invalid Flow meta Input: {error:?}")),
        };
        if input == meta_signal_flow::Input::ObserveConfiguration {
            return Reply::Unsent("ObserveConfiguration streams and is not served by this tool".into());
        }
        let mut peer = match connect(&self.path) {
            Ok(peer) => peer,
            Err(error) => return Reply::Unsent(format!("Flow Nexus meta socket unreachable: {error}")),
        };
        if let Err(error) = Self::greet(&mut peer) {
            return Reply::Unsent(error);
        }
        let bytes = match rkyv::to_bytes::<rkyv::rancor::Error>(&input) {
            Ok(bytes) => bytes,
            Err(error) => return Reply::Unsent(error.to_string()),
        };
        if let Err(error) = peer.write_frame(&bytes) {
            return Reply::Uncertain(format!("request write failed; its effect is unknown: {error}"));
        }
        match peer
            .read_frame()
            .and_then(|frame| rkyv::from_bytes::<meta_signal_flow::Output, rkyv::rancor::Error>(&frame).map_err(|e| e.to_string()))
        {
            Ok(output) => Reply::Answered(output.datomize(vec![]).protosize().compact()),
            Err(error) => Reply::Uncertain(format!("reply unread; the request's effect is unknown: {error}")),
        }
    }
}
