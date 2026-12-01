use std::net::{Ipv4Addr, SocketAddrV4};

use farcaster_pairing::Peer;
use serde::{Deserialize, Serialize};

/// The address and public key returned by a completed pairing.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub(crate) struct ConfirmedPeer {
    pub(crate) host: String,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) previous_addresses: Vec<Ipv4Addr>,
    pub(crate) peer_id: String,
    #[serde(default)]
    pub(crate) name: String,
    #[serde(default)]
    pub(crate) alias: String,
}

impl ConfirmedPeer {
    pub(crate) fn from_peer(peer: &Peer) -> Self {
        Self {
            host: peer.address().to_string(),
            previous_addresses: Vec::new(),
            peer_id: peer.id().to_string(),
            alias: String::new(),
            name: String::new(),
        }
    }

    pub(crate) fn validate(self) -> Option<Self> {
        Peer::new(self.peer_id.parse().ok()?, self.host.parse().ok()?).ok()?;
        Some(self)
    }

    pub(crate) fn device_id(&self) -> Option<farcaster_pairing::DeviceId> {
        self.peer_id.parse().ok()
    }

    pub(crate) fn label(&self) -> String {
        if !self.alias.is_empty() {
            self.alias.clone()
        } else if !self.name.is_empty() {
            self.name.clone()
        } else {
            format!("Machine {}", self.short_peer_id())
        }
    }

    pub(super) fn route(&self) -> Option<Peer> {
        let mut addr = self.host.parse::<std::net::SocketAddrV4>().ok()?;
        addr.set_port(farcaster_pairing::sessions::SESSION_PORT);
        Peer::new(self.peer_id.parse().ok()?, addr).ok()
    }

    pub(super) fn remember_address(&mut self, address: SocketAddrV4) {
        if let Ok(previous) = self.host.parse::<SocketAddrV4>()
            && previous.ip() != address.ip()
        {
            self.previous_addresses
                .retain(|ip| ip != previous.ip() && ip != address.ip());
            self.previous_addresses.insert(0, *previous.ip());
            self.previous_addresses.truncate(4);
        }
        self.host = address.to_string();
    }

    pub(super) fn manual_route(&self, input: &str) -> Option<Peer> {
        use farcaster_pairing::sessions::{PAIRING_PORT, SESSION_PORT};

        let input = input.trim();
        let ip = input.parse::<Ipv4Addr>().ok().or_else(|| {
            let addr = input.parse::<SocketAddrV4>().ok()?;
            matches!(addr.port(), PAIRING_PORT | SESSION_PORT).then_some(*addr.ip())
        })?;
        Peer::new(self.device_id()?, SocketAddrV4::new(ip, SESSION_PORT)).ok()
    }

    pub(crate) fn short_peer_id(&self) -> String {
        let peer_id = &self.peer_id;
        if peer_id.len() <= 12 {
            return peer_id.clone();
        }
        format!("{}…{}", &peer_id[..6], &peer_id[peer_id.len() - 4..])
    }
}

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
