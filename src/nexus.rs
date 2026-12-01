//! The Flow Nexus, as this server reaches it: a request is read from its
//! datom text, wrapped with the caller's FlowId, carried to the Nexus, and
//! its one reply returned as datom text.
//!
//! How a FromFlowId reaches the Nexus, its socket and its greeting, is not
//! yet decided; until it is, the one ingress is `Undecided`, which sends
//! nothing.

use crate::identity::FlowId;
use datom_codec::{Actualizing, Budget, Potential};
use protos::ReaderBudget;

/// What one call to the Nexus came to.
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

/// One input of a Nexus Signal, with the FlowId of the thread it comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FromFlowId<Input> {
    pub flow_id: FlowId,
    pub input: Input,
}

/// A Signal this server carries: the regular one or the meta one.
pub trait Contract {
    type Input;
    /// The Input's name, for a refusal.
    const NAME: &'static str;
    /// An input answered by a stream, which one tool call cannot return.
    fn streams(input: &Self::Input) -> bool;
    fn read(text: String) -> Result<Self::Input, String>;
}

pub struct Ordinary;
pub struct Meta;

fn reading_budget() -> Budget {
    Budget {
        remaining: 65_536,
        reader: ReaderBudget::try_from(65_536).expect("a constant reader budget"),
        depth: 0,
        maximum_depth: 1_024,
    }
}

impl Contract for Ordinary {
    type Input = signal_flow::Input;
    const NAME: &'static str = "Flow Input";

    fn streams(input: &Self::Input) -> bool {
        use signal_flow::Input;
        matches!(
            input,
            Input::Observe(_) | Input::ObserveSends(_) | Input::ObserveSender(_) | Input::ObserveDeliveries(_)
        )
    }

    fn read(text: String) -> Result<Self::Input, String> {
        Potential::<Self::Input>::from(text).actualize(&mut reading_budget()).map_err(|error| format!("{error:?}"))
    }
}

impl Contract for Meta {
    type Input = meta_signal_flow::Input;
    const NAME: &'static str = "Flow meta Input";

    fn streams(input: &Self::Input) -> bool {
        *input == meta_signal_flow::Input::ObserveConfiguration
    }

    fn read(text: String) -> Result<Self::Input, String> {
        Potential::<Self::Input>::from(text).actualize(&mut reading_budget()).map_err(|error| format!("{error:?}"))
    }
}

/// The way a FromFlowId reaches the Nexus and its reply comes back.
pub trait Ingress<C: Contract> {
    fn carry(&self, request: FromFlowId<C::Input>) -> Reply;
}

/// The ingress before the wire is decided: nothing is sent.
pub struct Undecided;

impl<C: Contract> Ingress<C> for Undecided {
    fn carry(&self, _request: FromFlowId<C::Input>) -> Reply {
        Reply::Unsent("the Flow Nexus takes no FromFlowId yet; nothing was sent".into())
    }
}

/// One Nexus Signal, reached through one ingress.
pub struct Nexus<'a, C: Contract> {
    pub ingress: &'a dyn Ingress<C>,
}

/// A Nexus as the server calls it: a request's text, from one FlowId.
pub trait NexusCall {
    fn call(&self, flow_id: FlowId, request: String) -> Reply;
}

impl<C: Contract> NexusCall for Nexus<'_, C> {
    fn call(&self, flow_id: FlowId, request: String) -> Reply {
        let input = match C::read(request) {
            Ok(input) => input,
            Err(error) => return Reply::Unsent(format!("invalid {}: {error}", C::NAME)),
        };
        if C::streams(&input) {
            return Reply::Unsent("a stream is not served by this tool; nothing was sent".into());
        }
        self.ingress.carry(FromFlowId { flow_id, input })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    struct Recording(RefCell<Vec<FromFlowId<signal_flow::Input>>>);

    impl Ingress<Ordinary> for Recording {
        fn carry(&self, request: FromFlowId<signal_flow::Input>) -> Reply {
            self.0.borrow_mut().push(request);
            Reply::Answered("Sent.k7ph".into())
        }
    }

    #[test]
    fn a_request_is_carried_inside_its_flow_id() {
        let ingress = Recording(RefCell::new(vec![]));
        let nexus = Nexus::<Ordinary> { ingress: &ingress };
        let reply = nexus.call(
            FlowId("33b43c".into()),
            "Send.{ { Psyche direction Opus } MiddleAbrupt.Notice.«The fix is landed.» }".into(),
        );
        assert_eq!(reply, Reply::Answered("Sent.k7ph".into()));
        let carried = ingress.0.into_inner();
        assert_eq!(carried.len(), 1);
        assert_eq!(carried[0].flow_id, FlowId("33b43c".into()));
        assert!(matches!(carried[0].input, signal_flow::Input::Send(_)));
    }

    #[test]
    fn an_unreadable_request_is_not_carried() {
        let ingress = Recording(RefCell::new(vec![]));
        let nexus = Nexus::<Ordinary> { ingress: &ingress };
        assert!(matches!(nexus.call(FlowId("33b43c".into()), "Send.{".into()), Reply::Unsent(_)));
        assert!(ingress.0.into_inner().is_empty());
    }

    #[test]
    fn the_undecided_ingress_sends_nothing() {
        let nexus = Nexus::<Meta> { ingress: &Undecided };
        assert!(matches!(nexus.call(FlowId("33b43c".into()), "Configuration".into()), Reply::Unsent(_)));
    }
}
