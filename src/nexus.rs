//! A place's three sockets: ordinary, meta, and the translator ingress, where
//! a request travels under the sender this translator names. Each call is
//! one connection: the contract greeting, the request, its one reply.

use signal_flow::{Address, Contracted, HandshakeReceipt};
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    path::{Path, PathBuf},
    time::Duration,
};

const FRAME_CAPACITY: usize = 1024 * 1024;

/// One Nexus place: a running version and its sockets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub name: String,
    pub ordinary: PathBuf,
    pub meta: PathBuf,
    pub ingress: PathBuf,
}

/// What one exchange with a socket came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Exchange<T> {
    /// The Nexus answered.
    Answered(T),
    /// Nothing of the request was written.
    Unsent(String),
    /// The request may have been written and its effect is unknown. It is
    /// never sent again, here or anywhere.
    Uncertain(String),
}

/// A length-framed Unix socket peer, as signal frames it.
pub trait Frames {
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
            return Err(format!("frame of {length} bytes exceeds {FRAME_CAPACITY}"));
        }
        let mut frame = vec![0; length];
        self.read_exact(&mut frame).map_err(|e| e.to_string())?;
        Ok(frame)
    }
}

/// The sockets of the places, as the translator uses them.
pub trait Nexus {
    fn ordinary(&self, place: &Place, input: &signal_flow::Input) -> Exchange<signal_flow::Output>;
    fn meta(&self, place: &Place, input: &meta_signal_flow::Input) -> Exchange<meta_signal_flow::Output>;
    /// A Send or Remind under the sender this translator names, on the
    /// place's ingress alone.
    fn named(&self, place: &Place, sender: &Address, input: &signal_flow::Input) -> Exchange<signal_flow::Output>;
}

/// The real sockets.
pub struct Sockets;

/// One open connection, greeted.
struct Connection(UnixStream);

impl Connection {
    fn open(path: &Path) -> Result<UnixStream, String> {
        let peer = UnixStream::connect(path).map_err(|e| format!("{}: {e}", path.display()))?;
        peer.set_read_timeout(Some(Duration::from_secs(60))).map_err(|e| e.to_string())?;
        peer.set_write_timeout(Some(Duration::from_secs(10))).map_err(|e| e.to_string())?;
        Ok(peer)
    }

    /// Opens and greets with the ordinary contract. Nothing of a request is
    /// written yet, so every failure here is Unsent.
    fn ordinary(path: &Path) -> Result<Self, String> {
        use signal_flow::Input;
        let mut peer = Self::open(path)?;
        let greeting = rkyv::to_bytes::<rkyv::rancor::Error>(&Input::greeting()).map_err(|e| e.to_string())?;
        peer.write_frame(&greeting).map_err(|e| e.to_string())?;
        match Self::receipt(&mut peer)? {
            HandshakeReceipt::Greeted(digest) if digest == Input::contract_digest() => Ok(Self(peer)),
            receipt => Err(format!("ordinary greeting refused: {receipt:?}")),
        }
    }

    fn meta(path: &Path) -> Result<Self, String> {
        use meta_signal_flow::Input;
        let mut peer = Self::open(path)?;
        let greeting = Input::greeting();
        let bytes = rkyv::to_bytes::<rkyv::rancor::Error>(&greeting).map_err(|e| e.to_string())?;
        peer.write_frame(&bytes).map_err(|e| e.to_string())?;
        match Self::receipt(&mut peer)? {
            HandshakeReceipt::Greeted(digest) if digest == greeting.contract_digest => Ok(Self(peer)),
            receipt => Err(format!("meta greeting refused: {receipt:?}")),
        }
    }

    fn receipt(peer: &mut UnixStream) -> Result<HandshakeReceipt, String> {
        rkyv::from_bytes::<HandshakeReceipt, rkyv::rancor::Error>(&peer.read_frame()?)
            .map_err(|e| format!("greeting receipt unreadable: {e}"))
    }

    /// Writes the request's frames, then reads its one reply. A failure
    /// before the first byte of the request is Unsent; any later failure
    /// is Uncertain.
    fn exchange<Output>(mut self, frames: &[Vec<u8>]) -> Exchange<Output>
    where
        Output: rkyv::Archive,
        Output::Archived: for<'a> rkyv::bytecheck::CheckBytes<rkyv::api::high::HighValidator<'a, rkyv::rancor::Error>>
            + rkyv::Deserialize<Output, rkyv::api::high::HighDeserializer<rkyv::rancor::Error>>,
    {
        for frame in frames {
            if let Err(error) = self.0.write_frame(frame) {
                return Exchange::Uncertain(format!("request write failed; its effect is unknown: {error}"));
            }
        }
        match self
            .0
            .read_frame()
            .and_then(|frame| rkyv::from_bytes::<Output, rkyv::rancor::Error>(&frame).map_err(|e| e.to_string()))
        {
            Ok(output) => Exchange::Answered(output),
            Err(error) => Exchange::Uncertain(format!("reply unread; the request's effect is unknown: {error}")),
        }
    }
}

/// The frames of a request: each value archived alone, as signal archives it.
pub struct RequestFrames;

impl RequestFrames {
    pub fn ordinary(input: &signal_flow::Input) -> Result<Vec<Vec<u8>>, String> {
        Ok(vec![Self::archive(input)?])
    }

    /// The sender Address, then the unchanged Input.
    pub fn named(sender: &Address, input: &signal_flow::Input) -> Result<Vec<Vec<u8>>, String> {
        Ok(vec![Self::archive(sender)?, Self::archive(input)?])
    }

    fn archive<T>(value: &T) -> Result<Vec<u8>, String>
    where
        T: for<'a> rkyv::Serialize<rkyv::api::high::HighSerializer<rkyv::util::AlignedVec, rkyv::ser::allocator::ArenaHandle<'a>, rkyv::rancor::Error>>,
    {
        rkyv::to_bytes::<rkyv::rancor::Error>(value).map(|bytes| bytes.to_vec()).map_err(|e| e.to_string())
    }
}

impl Nexus for Sockets {
    fn ordinary(&self, place: &Place, input: &signal_flow::Input) -> Exchange<signal_flow::Output> {
        let frames = match RequestFrames::ordinary(input) {
            Ok(frames) => frames,
            Err(error) => return Exchange::Unsent(error),
        };
        match Connection::ordinary(&place.ordinary) {
            Ok(connection) => connection.exchange(&frames),
            Err(error) => Exchange::Unsent(format!("place {}: {error}", place.name)),
        }
    }

    fn meta(&self, place: &Place, input: &meta_signal_flow::Input) -> Exchange<meta_signal_flow::Output> {
        let frame = match rkyv::to_bytes::<rkyv::rancor::Error>(input) {
            Ok(bytes) => bytes.to_vec(),
            Err(error) => return Exchange::Unsent(error.to_string()),
        };
        match Connection::meta(&place.meta) {
            Ok(connection) => connection.exchange(&[frame]),
            Err(error) => Exchange::Unsent(format!("place {} meta: {error}", place.name)),
        }
    }

    fn named(&self, place: &Place, sender: &Address, input: &signal_flow::Input) -> Exchange<signal_flow::Output> {
        let frames = match RequestFrames::named(sender, input) {
            Ok(frames) => frames,
            Err(error) => return Exchange::Unsent(error),
        };
        match Connection::ordinary(&place.ingress) {
            Ok(connection) => connection.exchange(&frames),
            Err(error) => Exchange::Unsent(format!("place {} ingress: {error}", place.name)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{os::unix::net::UnixListener, thread};

    fn place(directory: &Path) -> Place {
        Place {
            name: "test".into(),
            ordinary: directory.join("ordinary.sock"),
            meta: directory.join("meta.sock"),
            ingress: directory.join("ingress.sock"),
        }
    }

    fn scratch() -> PathBuf {
        let directory = std::env::temp_dir().join(format!("flow-mcp-test-{}-{:?}", std::process::id(), thread::current().id()));
        std::fs::create_dir_all(&directory).unwrap();
        directory
    }

    fn sender() -> Address {
        use signal_flow::{Aspect, Model, Topic};
        Address { aspect: Aspect::Mind, topic: Topic("flowMcp".into()), model: Model::Opus }
    }

    fn send() -> signal_flow::Input {
        use datom_codec::{Actualizing, Potential};
        Potential::<signal_flow::Input>::from("Send.{ { Psyche direction Opus } MiddleAbrupt.Notice.«landed» }".to_owned())
            .actualize(&mut crate::translator::Budgets::reading())
            .unwrap()
    }

    /// A fake ingress: greets, keeps every frame it reads, answers `reply`
    /// or hangs up when `reply` is None.
    fn ingress(path: PathBuf, frames: usize, reply: Option<signal_flow::Output>) -> thread::JoinHandle<(usize, Vec<Vec<u8>>)> {
        let listener = UnixListener::bind(&path).unwrap();
        listener.set_nonblocking(false).unwrap();
        thread::spawn(move || {
            let (mut peer, _) = listener.accept().unwrap();
            let greeting = peer.read_frame().unwrap();
            let receipt = HandshakeReceipt::Greeted(signal_flow::Input::contract_digest());
            peer.write_frame(&rkyv::to_bytes::<rkyv::rancor::Error>(&receipt).unwrap()).unwrap();
            let mut read = vec![greeting];
            for _ in 0..frames {
                read.push(peer.read_frame().unwrap());
            }
            if let Some(reply) = reply {
                peer.write_frame(&rkyv::to_bytes::<rkyv::rancor::Error>(&reply).unwrap()).unwrap();
            }
            drop(peer);
            listener.set_nonblocking(true).unwrap();
            let later = listener.accept().is_ok() as usize;
            (later, read)
        })
    }

    #[test]
    fn a_named_request_is_the_greeting_the_address_and_the_unchanged_input() {
        let directory = scratch();
        let place = place(&directory);
        let reply = signal_flow::Output::Current(signal_flow::Current_Data::Asleep);
        let fake = ingress(place.ingress.clone(), 2, Some(reply.clone()));
        let answer = Sockets.named(&place, &sender(), &send());
        let (_, frames) = fake.join().unwrap();
        assert_eq!(answer, Exchange::Answered(reply));
        assert_eq!(frames[0], rkyv::to_bytes::<rkyv::rancor::Error>(&signal_flow::Input::greeting()).unwrap().to_vec());
        assert_eq!(frames[1], rkyv::to_bytes::<rkyv::rancor::Error>(&sender()).unwrap().to_vec());
        assert_eq!(frames[2], rkyv::to_bytes::<rkyv::rancor::Error>(&send()).unwrap().to_vec());
        assert_eq!(frames[2], RequestFrames::ordinary(&send()).unwrap()[0]);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn a_reply_lost_after_the_write_is_uncertain_and_never_resent() {
        let directory = scratch();
        let place = place(&directory);
        let fake = ingress(place.ingress.clone(), 2, None);
        let answer = Sockets.named(&place, &sender(), &send());
        let (later_connections, _) = fake.join().unwrap();
        assert!(matches!(answer, Exchange::Uncertain(_)));
        assert_eq!(later_connections, 0);
        assert!(!place.ordinary.exists());
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn an_absent_ingress_is_unsent_and_nothing_else_is_tried() {
        let directory = scratch();
        let place = place(&directory);
        assert!(matches!(Sockets.named(&place, &sender(), &send()), Exchange::Unsent(_)));
        std::fs::remove_dir_all(directory).unwrap();
    }
}
