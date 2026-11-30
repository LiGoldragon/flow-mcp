//! Where a caller's native session stands: the one place, Address and flow
//! whose recorded native session is exactly the caller's. Read per call
//! from what each place already answers, and confirmed before it is used.

use crate::nexus::{Exchange, Nexus, Place};
use signal_flow::{Address, FlowId};

/// The caller's flow, found and confirmed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Bound<'a> {
    pub place: &'a Place,
    pub address: Address,
    pub flow: FlowId,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BindingRefusal {
    /// No place records a live flow on this native session.
    Unbound(String),
    /// More than one does.
    Ambiguous(String, Vec<String>),
    /// A place could not be read, so a match there cannot be ruled out.
    Unreadable(String, String),
    /// The flow found is no longer the Address's current flow on that
    /// native session.
    NotCurrent(String),
}

impl BindingRefusal {
    pub fn text(&self) -> String {
        match self {
            Self::Unbound(native) => format!("CallerRefused.Unbound: no place runs a flow on native session {native}"),
            Self::Ambiguous(native, places) => {
                format!("CallerRefused.Ambiguous: native session {native} is bound in places {}", places.join(", "))
            }
            Self::Unreadable(place, error) => format!("CallerRefused.PlaceUnreadable: place {place}: {error}"),
            Self::NotCurrent(native) => format!("CallerRefused.NotCurrent: the flow on native session {native} is no longer current"),
        }
    }
}

/// The places, read for a binding.
pub struct Bindings<'a> {
    pub places: &'a [Place],
    pub nexus: &'a dyn Nexus,
}

impl<'a> Bindings<'a> {
    /// The one place, Address and flow on exactly this native session.
    pub fn resolve(&self, native: &str) -> Result<Bound<'a>, BindingRefusal> {
        let mut found = vec![];
        for place in self.places {
            found.extend(self.in_place(place, native)?);
        }
        match found.len() {
            0 => Err(BindingRefusal::Unbound(native.to_owned())),
            1 => {
                let bound = found.remove(0);
                self.confirm(&bound, native)?;
                Ok(bound)
            }
            _ => Err(BindingRefusal::Ambiguous(native.to_owned(), found.iter().map(|b| b.place.name.clone()).collect())),
        }
    }

    fn unreadable<T: std::fmt::Debug>(place: &Place, exchange: T) -> BindingRefusal {
        BindingRefusal::Unreadable(place.name.clone(), format!("{exchange:?}"))
    }

    /// Every permaflow of the place whose bound flow runs on this session.
    fn in_place(&self, place: &'a Place, native: &str) -> Result<Vec<Bound<'a>>, BindingRefusal> {
        use meta_signal_flow::{Input, Output};
        let addresses = match self.nexus.meta(place, &Input::Configuration) {
            Exchange::Answered(Output::Configuration(snapshot)) => {
                snapshot.configured_metaflows.0.into_iter().map(|metaflow| metaflow.address).collect::<Vec<_>>()
            }
            other => return Err(Self::unreadable(place, other)),
        };
        let mut found = vec![];
        for address in addresses {
            match self.nexus.meta(place, &Input::Inspect(address.clone())) {
                Exchange::Answered(Output::Inspected(inspected)) => {
                    if let Some(node) = inspected.binding.flow_node_option
                        && node.session_id.0 == native
                    {
                        found.push(Bound { place, address, flow: node.flow_id });
                    }
                }
                // Flow holds no metaflow for this configured Address: it has
                // never run a flow, so it runs none on this session.
                Exchange::Answered(Output::InspectRejected) => {}
                other => return Err(Self::unreadable(place, other)),
            }
        }
        Ok(found)
    }

    /// The Address's current flow is the one found, and that flow's
    /// recorded native session is the caller's.
    fn confirm(&self, bound: &Bound, native: &str) -> Result<(), BindingRefusal> {
        use signal_flow::{Current_Data, Input, Output, RecipientResolutionRequest};
        let not_current = || BindingRefusal::NotCurrent(native.to_owned());
        match self.nexus.ordinary(bound.place, &Input::Current(bound.address.clone())) {
            Exchange::Answered(Output::Current(Current_Data::Awake(flow))) if flow == bound.flow => {}
            Exchange::Answered(Output::Current(_)) => return Err(not_current()),
            other => return Err(Self::unreadable(bound.place, other)),
        }
        match self
            .nexus
            .ordinary(bound.place, &Input::ResolveRecipient(RecipientResolutionRequest(bound.flow.clone())))
        {
            Exchange::Answered(Output::RecipientResolved(node)) if node.session_id.0 == native && node.flow_id == bound.flow => Ok(()),
            Exchange::Answered(_) => Err(not_current()),
            other => Err(Self::unreadable(bound.place, other)),
        }
    }
}
