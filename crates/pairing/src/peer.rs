use std::net::{Ipv4Addr, SocketAddrV4};

use crate::{
    DeviceId, DeviceKey, Error, Peer,
    sessions::{Client, Ipv4Subnet, SESSION_PORT},
};
use serde::{Deserialize, Serialize};

/// A paired identity and the LAN addresses at which it can be reached.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(from = "SavedPeer")]
pub struct ConfirmedPeer {
    pub addresses: Vec<Ipv4Addr>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub disabled_addresses: Vec<Ipv4Addr>,
    pub peer_id: String,
    pub name: String,
    pub alias: String,
}

#[derive(Deserialize)]
struct SavedPeer {
    #[serde(default)]
    addresses: Vec<Ipv4Addr>,
    host: Option<String>,
    #[serde(default)]
    previous_addresses: Vec<Ipv4Addr>,
    #[serde(default)]
    disabled_addresses: Vec<Ipv4Addr>,
    peer_id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    alias: String,
}

impl From<SavedPeer> for ConfirmedPeer {
    fn from(saved: SavedPeer) -> Self {
        let mut addresses = saved.addresses;
        addresses.extend(
            saved
                .host
                .and_then(|host| host.parse::<SocketAddrV4>().ok())
                .map(|host| *host.ip()),
        );
        addresses.extend(saved.previous_addresses);
        Self {
            addresses,
            disabled_addresses: saved.disabled_addresses,
            peer_id: saved.peer_id,
            name: saved.name,
            alias: saved.alias,
        }
    }
}

impl ConfirmedPeer {
    pub fn from_peer(peer: &Peer) -> Self {
        Self {
            addresses: vec![*peer.address().ip()],
            disabled_addresses: Vec::new(),
            peer_id: peer.id().to_string(),
            alias: String::new(),
            name: String::new(),
        }
    }

    pub fn validate(mut self) -> Option<Self> {
        let id = self.device_id()?;
        let mut seen = std::collections::HashSet::new();
        self.addresses.retain(|ip| {
            Peer::new(id, SocketAddrV4::new(*ip, SESSION_PORT)).is_ok() && seen.insert(*ip)
        });
        self.disabled_addresses.retain(|ip| seen.remove(ip));
        (!self.addresses.is_empty()).then_some(self)
    }

    pub fn device_id(&self) -> Option<DeviceId> {
        self.peer_id.parse().ok()
    }

    pub fn label(&self) -> String {
        if !self.alias.is_empty() {
            self.alias.clone()
        } else if !self.name.is_empty() {
            self.name.clone()
        } else {
            format!("Machine {}", self.short_peer_id())
        }
    }

    fn routes(&self) -> Vec<Peer> {
        let Some(id) = self.device_id() else {
            return Vec::new();
        };
        self.addresses
            .iter()
            .filter(|ip| self.is_address_enabled(ip))
            .filter_map(|ip| Peer::new(id, SocketAddrV4::new(*ip, SESSION_PORT)).ok())
            .collect()
    }

    pub async fn connect(&self, identity: DeviceKey) -> Result<Client, Error> {
        self.connect_on(identity, None).await
    }

    pub async fn connect_on(
        &self,
        identity: DeviceKey,
        network: Option<&[Ipv4Subnet]>,
    ) -> Result<Client, Error> {
        Client::connect_routes(identity, &self.routes(), &self.disabled_addresses, network).await
    }

    pub fn is_address_enabled(&self, address: &Ipv4Addr) -> bool {
        !self.disabled_addresses.contains(address)
    }

    pub fn set_address_enabled(&mut self, address: Ipv4Addr, enabled: bool) {
        if enabled {
            self.disabled_addresses.retain(|ip| *ip != address);
        } else if self.is_address_enabled(&address) {
            self.disabled_addresses.push(address);
        }
    }

    pub fn add_address(&mut self, address: Ipv4Addr) -> bool {
        if self.addresses.contains(&address) {
            return false;
        }
        self.addresses.push(address);
        true
    }

    pub fn manual_route(&self, input: &str) -> Option<Peer> {
        let ip = Self::address_from_input(input)?;
        if !self.is_address_enabled(&ip) {
            return None;
        }
        Peer::new(self.device_id()?, SocketAddrV4::new(ip, SESSION_PORT)).ok()
    }

    pub fn address_from_input(input: &str) -> Option<Ipv4Addr> {
        use crate::sessions::PAIRING_PORT;

        let input = input.trim();
        input.parse::<Ipv4Addr>().ok().or_else(|| {
            let addr = input.parse::<SocketAddrV4>().ok()?;
            matches!(addr.port(), PAIRING_PORT | SESSION_PORT).then_some(*addr.ip())
        })
    }

    pub fn short_peer_id(&self) -> String {
        let peer_id = &self.peer_id;
        if peer_id.len() <= 12 {
            return peer_id.clone();
        }
        format!("{}…{}", &peer_id[..6], &peer_id[peer_id.len() - 4..])
    }
}
