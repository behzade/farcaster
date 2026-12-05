pub(crate) use farcaster_mobile_core::ConfirmedPeer;

#[derive(Default)]
pub(crate) enum PairingStatus {
    #[default]
    Unpaired,
    Connecting,
    PendingApproval {
        host: String,
        verification_code: String,
    },
    Paired(ConfirmedPeer),
}

impl PairingStatus {
    pub(crate) fn is_paired(&self) -> bool {
        matches!(self, Self::Paired(_))
    }

    pub(crate) fn confirmed_peer(&self) -> Option<&ConfirmedPeer> {
        match self {
            Self::Paired(peer) => Some(peer),
            _ => None,
        }
    }
}

#[cfg(test)]
#[path = "pairing_tests.rs"]
mod tests;
