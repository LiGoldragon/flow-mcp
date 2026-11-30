//! The translator: a request from a caller, sent to the place that runs the
//! caller's flow. A Send or Remind goes on that place's ingress under the
//! caller's Address, and nowhere else; every other request goes to that
//! place's ordinary or meta socket. Nothing is retried and nothing falls
//! back.

use crate::{
    binding::Bindings,
    caller::Caller,
    nexus::{Exchange, Nexus, Place},
};
use datom_codec::{Actualizing, Budget, Datomizable, Potential};
use protos::{Compactable, Protosizable, ReaderBudget};

/// What a request came to, as its caller reads it.
#[derive(Debug, PartialEq, Eq)]
pub enum Reply {
    /// The Nexus answered; its reply as datom text.
    Answered(String),
    /// Refused before anything reached the Nexus.
    Unsent(String),
    /// Failed after the request may have been written: its effect is
    /// unknown, and it is not sent again.
    Uncertain(String),
}

impl<T: Datomizable> From<Exchange<T>> for Reply {
    fn from(exchange: Exchange<T>) -> Self {
        match exchange {
            Exchange::Answered(output) => Self::Answered(output.datomize(vec![]).protosize().compact()),
            Exchange::Unsent(text) => Self::Unsent(text),
            Exchange::Uncertain(text) => Self::Uncertain(text),
        }
    }
}

pub struct Budgets;

impl Budgets {
    pub fn reading() -> Budget {
        Budget {
            remaining: 65_536,
            reader: ReaderBudget::try_from(65_536).expect("a constant reader budget"),
            depth: 0,
            maximum_depth: 1_024,
        }
    }
}

pub struct Translator<'a> {
    pub places: &'a [Place],
    pub nexus: &'a dyn Nexus,
}

impl Translator<'_> {
    fn bindings(&self) -> Bindings<'_> {
        Bindings { places: self.places, nexus: self.nexus }
    }

    /// An ordinary request, the datom the flow command takes.
    pub fn flow(&self, caller: &Caller, request: String) -> Reply {
        use signal_flow::Input;
        let input = match Potential::<Input>::from(request).actualize(&mut Budgets::reading()) {
            Ok(input) => input,
            Err(error) => return Reply::Unsent(format!("invalid Flow Input: {error:?}")),
        };
        if matches!(
            input,
            Input::Observe(_) | Input::ObserveSends(_) | Input::ObserveSender(_) | Input::ObserveDeliveries(_)
        ) {
            return Reply::Unsent("an Observe stream is not served by the translator".into());
        }
        let bound = match self.bindings().resolve(caller.native()) {
            Ok(bound) => bound,
            Err(refusal) => return Reply::Unsent(refusal.text()),
        };
        match input {
            Input::Send(_) | Input::Remind(_) => self.nexus.named(bound.place, &bound.address, &input).into(),
            _ => self.nexus.ordinary(bound.place, &input).into(),
        }
    }

    /// A meta request, the datom the flow-meta command takes, to the place
    /// that runs the caller's flow.
    pub fn flow_meta(&self, caller: &Caller, request: String) -> Reply {
        use meta_signal_flow::Input;
        let input = match Potential::<Input>::from(request).actualize(&mut Budgets::reading()) {
            Ok(input) => input,
            Err(error) => return Reply::Unsent(format!("invalid Flow meta Input: {error:?}")),
        };
        if input == Input::ObserveConfiguration {
            return Reply::Unsent("ObserveConfiguration streams and is not served by the translator".into());
        }
        match self.bindings().resolve(caller.native()) {
            Ok(bound) => self.nexus.meta(bound.place, &input).into(),
            Err(refusal) => Reply::Unsent(refusal.text()),
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::caller::{CodexThread, ClaudeSession, KernelProcess};
    use signal_flow::Address;
    use std::{cell::RefCell, path::PathBuf};

    /// Which socket a call reached, and what it carried.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub enum Reached {
        Ordinary(String, String),
        Meta(String, String),
        Named(String, String, String),
    }

    /// A fake set of places. Each place runs flows: (Address text, FlowId,
    /// native session); `named` answers with `ingress`.
    pub struct Places {
        pub flows: Vec<(&'static str, &'static str, &'static str, &'static str)>,
        pub ingress: fn() -> Exchange<signal_flow::Output>,
        pub reached: RefCell<Vec<Reached>>,
    }

    fn datom<T: Datomizable>(value: &T) -> String {
        value.datomize(vec![]).protosize().compact()
    }

    fn parse<T>(text: &str) -> T
    where
        Potential<T>: Actualizing<T>,
    {
        Potential::<T>::from(text.to_owned()).actualize(&mut Budgets::reading()).unwrap()
    }

    const CONFIGURATION: &str = include_str!("fixtures/configuration.datom");

    impl Nexus for Places {
        fn ordinary(&self, place: &Place, input: &signal_flow::Input) -> Exchange<signal_flow::Output> {
            use signal_flow::{Current_Data, Input, Output};
            self.reached.borrow_mut().push(Reached::Ordinary(place.name.clone(), datom(input)));
            let here = self.flows.iter().filter(|flow| flow.0 == place.name);
            match input {
                Input::Current(address) => Exchange::Answered(Output::Current(
                    here.clone()
                        .find(|flow| datom(address) == flow.1)
                        .map(|flow| Current_Data::Awake(signal_flow::FlowId(flow.2.into())))
                        .unwrap_or(Current_Data::Unknown),
                )),
                Input::ResolveRecipient(request) => match here.clone().find(|flow| flow.2 == request.0.0) {
                    Some(flow) => Exchange::Answered(parse(&format!(
                        "RecipientResolved.{{ {} {} Claude Unavailable Unavailable Unbound Active }}",
                        flow.2, flow.3
                    ))),
                    None => Exchange::Answered(parse("Refused.UnknownFlow.x")),
                },
                _ => Exchange::Answered(Output::Current(Current_Data::Asleep)),
            }
        }

        fn meta(&self, place: &Place, input: &meta_signal_flow::Input) -> Exchange<meta_signal_flow::Output> {
            use meta_signal_flow::{Input, Output};
            self.reached.borrow_mut().push(Reached::Meta(place.name.clone(), datom(input)));
            let here = self.flows.iter().filter(|flow| flow.0 == place.name).collect::<Vec<_>>();
            match input {
                Input::Configuration => {
                    let Output::Configuration(mut snapshot) = parse::<Output>(CONFIGURATION) else { unreachable!() };
                    let template = snapshot.configured_metaflows.0[0].clone();
                    snapshot.configured_metaflows.0 = here
                        .iter()
                        .map(|flow| {
                            let mut metaflow = template.clone();
                            metaflow.address = parse::<Address>(flow.1);
                            metaflow
                        })
                        .collect();
                    Exchange::Answered(Output::Configuration(snapshot))
                }
                Input::Inspect(address) => {
                    let flow = here.iter().find(|flow| datom(address) == flow.1).unwrap();
                    if flow.2.is_empty() {
                        return Exchange::Answered(Output::InspectRejected);
                    }
                    Exchange::Answered(parse(&format!(
                        "Inspected.{{ {{ {} Awake.{} [] [] }} {{ Some.{{ {} {} Claude Unavailable Unavailable Unbound Active }} None }} [] [] None Released }}",
                        flow.1, flow.2, flow.2, flow.3
                    )))
                }
                _ => Exchange::Answered(parse("Configured")),
            }
        }

        fn named(&self, place: &Place, sender: &Address, input: &signal_flow::Input) -> Exchange<signal_flow::Output> {
            self.reached.borrow_mut().push(Reached::Named(place.name.clone(), datom(sender), datom(input)));
            (self.ingress)()
        }
    }

    pub fn place(name: &str) -> Place {
        Place { name: name.into(), ordinary: PathBuf::new(), meta: PathBuf::new(), ingress: PathBuf::new() }
    }

    fn claude(session: &str) -> Caller {
        Caller::Claude(ClaudeSession { process: KernelProcess { pid: 1, started: 1 }, session: session.into() })
    }

    fn admitted() -> Exchange<signal_flow::Output> {
        Exchange::Answered(signal_flow::Output::Current(signal_flow::Current_Data::Asleep))
    }

    fn lost() -> Exchange<signal_flow::Output> {
        Exchange::Uncertain("reply unread".into())
    }

    fn places(ingress: fn() -> Exchange<signal_flow::Output>) -> Places {
        Places {
            flows: vec![
                ("next", "{ Mind flowMcp Opus }", "4eb611", "s-claude"),
                ("next", "{ Field mcpProofCodex Luna }", "53fb3d", "01a22ea5-f17b-76f0-82d9-32f53fb3dcf1"),
                ("main", "{ Mind coordinator Sol }", "aaaaaa", "s-main"),
                ("main", "{ Mind twice Sol }", "bbbbbb", "s-twice"),
                ("next", "{ Mind twice Sol }", "cccccc", "s-twice"),
                // configured, never started: Flow holds no metaflow for it
                ("next", "{ Mind neverStarted Sol }", "", ""),
            ],
            ingress,
            reached: RefCell::new(vec![]),
        }
    }

    const SEND: &str = "Send.{ { Mind pairReceiver Sol } MiddleAbrupt.Notice.pair }";

    #[test]
    fn a_send_goes_on_the_owning_places_ingress_under_the_callers_address() {
        let fake = places(admitted);
        let all = [place("main"), place("next")];
        let reply = Translator { places: &all, nexus: &fake }.flow(&claude("s-claude"), SEND.into());
        assert!(matches!(reply, Reply::Answered(_)));
        let named = fake.reached.borrow().iter().filter(|r| matches!(r, Reached::Named(..))).cloned().collect::<Vec<_>>();
        assert_eq!(named, vec![Reached::Named("next".into(), "{ Mind flowMcp Opus }".into(), SEND.into())]);
    }

    #[test]
    fn a_codex_thread_is_matched_whole() {
        let fake = places(admitted);
        let all = [place("next")];
        let caller = Caller::Codex(CodexThread { thread: "01a22ea5-f17b-76f0-82d9-32f53fb3dcf1".into() });
        let reply = Translator { places: &all, nexus: &fake }.flow(&caller, "Remind.{ { Mind pairReceiver Sol } 1 pair }".into());
        assert!(matches!(reply, Reply::Answered(_)));
        assert!(fake.reached.borrow().iter().any(|r| matches!(r, Reached::Named(_, sender, _) if sender == "{ Field mcpProofCodex Luna }")));
        let suffix = Caller::Codex(CodexThread { thread: "32f53fb3dcf1".into() });
        assert!(matches!(Translator { places: &all, nexus: &fake }.flow(&suffix, SEND.into()), Reply::Unsent(_)));
    }

    #[test]
    fn a_reading_goes_to_the_owning_places_ordinary_socket() {
        let fake = places(admitted);
        let all = [place("main"), place("next")];
        Translator { places: &all, nexus: &fake }.flow(&claude("s-main"), "Queues".into());
        let reached = fake.reached.borrow();
        assert_eq!(reached.last(), Some(&Reached::Ordinary("main".into(), "Queues".into())));
        assert!(!reached.iter().any(|r| matches!(r, Reached::Named(..))));
    }

    #[test]
    fn an_unbound_or_ambiguous_caller_sends_nothing() {
        let fake = places(admitted);
        let all = [place("main"), place("next")];
        let translator = Translator { places: &all, nexus: &fake };
        assert!(matches!(translator.flow(&claude("s-nobody"), SEND.into()), Reply::Unsent(text) if text.contains("Unbound")));
        assert!(matches!(translator.flow(&claude("s-twice"), SEND.into()), Reply::Unsent(text) if text.contains("Ambiguous")));
        assert!(!fake.reached.borrow().iter().any(|r| matches!(r, Reached::Named(..))));
    }

    #[test]
    fn a_configured_address_with_no_metaflow_is_passed_over() {
        let fake = places(admitted);
        let all = [place("next")];
        let reply = Translator { places: &all, nexus: &fake }.flow(&claude("s-claude"), SEND.into());
        assert!(matches!(reply, Reply::Answered(_)), "{reply:?}");
        assert!(fake.reached.borrow().contains(&Reached::Meta("next".into(), "Inspect.{ Mind neverStarted Sol }".into())));
    }

    #[test]
    fn an_uncertain_send_is_reported_and_never_sent_again() {
        let fake = places(lost);
        let all = [place("main"), place("next")];
        let reply = Translator { places: &all, nexus: &fake }.flow(&claude("s-claude"), SEND.into());
        assert!(matches!(reply, Reply::Uncertain(_)));
        let reached = fake.reached.borrow();
        assert_eq!(reached.iter().filter(|r| matches!(r, Reached::Named(..))).count(), 1);
        assert!(matches!(reached.last(), Some(Reached::Named(..))));
    }

    #[test]
    fn a_stream_is_refused_before_any_place_is_read() {
        let fake = places(admitted);
        let all = [place("next")];
        let reply = Translator { places: &all, nexus: &fake }.flow(&claude("s-claude"), "ObserveSends.None".into());
        assert!(matches!(reply, Reply::Unsent(_)));
        assert!(fake.reached.borrow().is_empty());
    }

    /// The private pair: the binding is faked for { Mind pairSender Sol },
    /// and each request goes through the real ingress client to the socket
    /// the pair's Nexus fixture grants to this executable. Run by hand:
    /// FLOW_PRIVATE_GRANT_SOCKET=<socket> <this test binary> --ignored --exact
    /// translator::tests::pairs_with_the_private_grant --nocapture
    #[test]
    #[ignore = "needs the private pair's Nexus fixture"]
    fn pairs_with_the_private_grant() {
        struct Pairing(Places);
        impl Nexus for Pairing {
            fn ordinary(&self, place: &Place, input: &signal_flow::Input) -> Exchange<signal_flow::Output> {
                self.0.ordinary(place, input)
            }
            fn meta(&self, place: &Place, input: &meta_signal_flow::Input) -> Exchange<meta_signal_flow::Output> {
                self.0.meta(place, input)
            }
            fn named(&self, place: &Place, sender: &Address, input: &signal_flow::Input) -> Exchange<signal_flow::Output> {
                crate::nexus::Sockets.named(place, sender, input)
            }
        }
        let socket = std::env::var("FLOW_PRIVATE_GRANT_SOCKET").expect("FLOW_PRIVATE_GRANT_SOCKET names the pair's socket");
        let pairing = Pairing(Places {
            flows: vec![("pair", "{ Mind pairSender Sol }", "fa17ed", "s-pair-sender")],
            ingress: admitted,
            reached: RefCell::new(vec![]),
        });
        let places = [Place { ingress: PathBuf::from(socket), ..place("pair") }];
        let translator = Translator { places: &places, nexus: &pairing };
        let caller = claude("s-pair-sender");
        for request in ["Send.{ { Mind pairReceiver Sol } Soft.Notice.pair }", "Remind.{ { Mind pairReceiver Sol } 1 pair }"] {
            let reply = translator.flow(&caller, request.into());
            println!("{request} -> {reply:?}");
            assert!(matches!(reply, Reply::Answered(_)), "{request} -> {reply:?}");
        }
    }
}
