use std::{
    fs, io,
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use farcaster_pairing::{
    ConfirmedPeer, DeviceId, DeviceKey, Error, Peer, load_or_create_identity,
    sessions::{CheckoutCatalog, Client, Ipv4Subnet, RemoteRequest, RemoteResponse},
    storage,
};

use super::{DeviceRoute, directory, relay_control, remove_pairing_file};

static MACHINES_REVISION: AtomicU64 = AtomicU64::new(0);

pub(in crate::app) fn machines_revision() -> u64 {
    MACHINES_REVISION.load(Ordering::Acquire)
}

fn edit_machine<T>(edit: impl FnOnce(&Path) -> Result<T, Error>) -> Result<T, Error> {
    let base = directory()?;
    let lock = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(base.join("machines.lock"))?;
    lock.lock()?;
    edit(&base)
}

pub(super) fn read_machine(base: &Path, id: DeviceId) -> Result<ConfirmedPeer, Error> {
    let bytes = fs::read(base.join(format!("machine-{id}")))?;
    let peer = match storage::decode(&bytes) {
        Ok(peer) => peer,
        Err(error) => {
            // Existing pairings must survive an upgrade. Never infer a different
            // identity from a route or accept an ID that differs from the file.
            let text = std::str::from_utf8(&bytes).map_err(|_| error)?;
            if let Ok(address) = text.trim().parse::<SocketAddrV4>() {
                ConfirmedPeer::from_peer(&Peer::new(id, address)?)
            } else {
                serde_json::from_str::<ConfirmedPeer>(text).map_err(io::Error::other)?
            }
        }
    };
    peer.validate()
        .filter(|peer| peer.peer_id == id)
        .ok_or(Error::InvalidAddress)
}

fn write_machine(base: &Path, id: DeviceId, peer: &ConfirmedPeer) -> io::Result<()> {
    storage::write_synced(&base.join(format!("machine-{id}")), peer)?;
    MACHINES_REVISION.fetch_add(1, Ordering::Release);
    Ok(())
}

pub(in crate::app) fn save_machine(peer: &Peer) -> Result<(), Error> {
    edit_machine(|base| save_invite(base, peer))
}

fn save_invite(base: &Path, peer: &Peer) -> Result<(), Error> {
    let id = peer.id();
    let mut machine = match read_machine(base, id) {
        Ok(machine) => machine,
        Err(Error::Io(error)) if error.kind() == io::ErrorKind::NotFound => {
            ConfirmedPeer::from_peer(peer)
        }
        Err(error) => return Err(error),
    };
    machine.add_address(*peer.address().ip());
    Ok(write_machine(base, id, &machine)?)
}

pub(in crate::app) fn saved_machines() -> Vec<(DeviceId, ConfirmedPeer)> {
    directory()
        .and_then(|base| read_saved_machines(&base))
        .unwrap_or_default()
}

pub(super) fn read_saved_machines(base: &Path) -> io::Result<Vec<(DeviceId, ConfirmedPeer)>> {
    let mut machines = fs::read_dir(base)?
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let id = entry
                .file_name()
                .to_str()?
                .strip_prefix("machine-")?
                .parse()
                .ok()?;
            Some((id, read_machine(base, id).ok()?))
        })
        .collect::<Vec<_>>();
    machines.sort_by_key(|(_, peer)| peer.addresses[0]);
    Ok(machines)
}

pub(in crate::app) fn set_machine_address(
    id: DeviceId,
    address: Ipv4Addr,
    enabled: bool,
) -> Result<(), Error> {
    edit_machine(|base| {
        let mut machine = read_machine(base, id)?;
        if !machine.addresses.contains(&address) {
            return Err(Error::InvalidAddress);
        }
        machine.set_address_enabled(address, enabled);
        Ok(write_machine(base, id, &machine)?)
    })
}

pub(super) fn remove_machine(device: DeviceId) -> Result<(), Error> {
    edit_machine(|base| {
        remove_pairing_file(format!("machine-{device}"))?;
        MACHINES_REVISION.fetch_add(1, Ordering::Release);
        remove_pairing_file(format!("checkouts-{device}.cbor"))?;
        remove_pairing_file(format!("checkouts-{device}.json"))?;
        let prefix = format!("git-status-{device}-");
        for entry in fs::read_dir(base)?.filter_map(Result::ok) {
            if entry.file_name().to_str().is_some_and(|name| {
                name.starts_with(&prefix) && (name.ends_with(".cbor") || name.ends_with(".json"))
            }) {
                let _ = fs::remove_file(entry.path());
            }
        }
        Ok(())
    })
}

pub(in crate::app) fn cached_checkouts(base: &Path, device: DeviceId) -> Option<CheckoutCatalog> {
    storage::read(&base.join(format!("checkouts-{device}.cbor")))
        .ok()
        .flatten()
}

pub(in crate::app) fn cache_machine_data(
    device: DeviceId,
    file_name: String,
    data: &impl minicbor::Encode<()>,
) -> Result<(), Error> {
    edit_machine(|base| {
        if !base.join(format!("machine-{device}")).is_file() {
            return Ok(());
        }
        storage::write(&base.join(file_name), data)?;
        Ok(())
    })
}

fn active_subnets() -> Vec<Ipv4Subnet> {
    netdev::get_interfaces()
        .into_iter()
        .filter(|interface| interface.is_up() && interface.is_running() && !interface.is_loopback())
        .flat_map(|interface| interface.ipv4)
        .filter_map(|network| Ipv4Subnet::new(network.addr(), network.prefix_len()))
        .collect()
}

pub(in crate::app) async fn request_machine(
    id: DeviceId,
    request: RemoteRequest,
    find_address: Option<String>,
    relay: super::RelayAccess,
) -> Result<(Option<Ipv4Addr>, RemoteResponse), Error> {
    let (base, peer, key) = tokio::task::spawn_blocking(move || -> Result<_, Error> {
        let base = directory()?;
        let peer = read_machine(&base, id)?;
        let key = load_or_create_identity(&base.join("device.key"))?;
        Ok((base, peer, key))
    })
    .await
    .map_err(|error| Error::Runtime(error.to_string()))??;
    let manual = find_address
        .as_deref()
        .filter(|input| !input.trim().is_empty());
    let direct = if let Some(address) = manual {
        let route = peer.manual_route(address).ok_or(Error::InvalidAddress)?;
        Client::connect_direct(key, &route).await
    } else {
        let subnets = active_subnets();
        if find_address.is_some() && peer.addresses.iter().all(|ip| !peer.is_address_enabled(ip)) {
            Client::discover(key, id, &peer.disabled_addresses, Some(&subnets)).await
        } else {
            peer.connect_on(key, Some(&subnets)).await
        }
    };
    let checkouts = matches!(&request, RemoteRequest::ProjectCheckouts);
    let (address, response) = match direct {
        Ok(client) => (
            client.lan_address().map(|address| *address.ip()),
            client.request(request).await?,
        ),
        Err(error @ Error::Incompatible(_)) => return Err(error),
        Err(error) if manual.is_none() => {
            (None, relay.request(&base, id, request).await?.ok_or(error)?)
        }
        Err(error) => return Err(error),
    };
    match (checkouts, &response) {
        (true, RemoteResponse::ProjectCheckouts(_))
        | (false, RemoteResponse::ProjectGitStatus(_)) => {}
        _ => return Err(Error::Protocol),
    }
    tokio::task::spawn_blocking(move || {
        let route = if let Some(address) = address {
            edit_machine(|base| remember_address(base, id, address))?;
            DeviceRoute::Direct
        } else {
            read_machine(&base, id)?;
            DeviceRoute::Relay
        };
        let _ = relay_control::note_peer_activity(&base, id, route);
        Ok::<(), Error>(())
    })
    .await
    .map_err(|error| Error::Runtime(error.to_string()))??;
    Ok((address, response))
}

pub(in crate::app) async fn fetch_relay_offer(
    id: DeviceId,
    relay: super::RelayAccess,
) -> Result<String, Error> {
    let (base, peer, key) = relay_peer(id).await?;
    let subnets = active_subnets();
    let response = match peer.connect_on(key, Some(&subnets)).await {
        Ok(client) => client.request(RemoteRequest::RelayOffer).await?,
        Err(error @ Error::Incompatible(_)) => return Err(error),
        Err(error) => relay
            .request(&base, id, RemoteRequest::RelayOffer)
            .await?
            .ok_or(error)?,
    };
    recheck_relay_peer(base, id).await?;
    match response {
        RemoteResponse::RelayOffer(Some(url)) => {
            farcaster_pairing::sessions::parse_relay_url(&url)?
                .map(|url| url.to_string())
                .ok_or(Error::InvalidRelayUrl)
        }
        RemoteResponse::RelayOffer(None) => Err(unshared_offer()),
        RemoteResponse::Rejected(reason) => Err(io::Error::other(reason).into()),
        _ => Err(Error::Protocol),
    }
}

pub(in crate::app) async fn verify_relay_offer(
    id: DeviceId,
    url: String,
    access: super::RelayAccess,
) -> Result<(), Error> {
    let (base, _, key) = relay_peer(id).await?;
    let control = relay_control::RelayControl::active(&base)
        .ok_or_else(|| io::Error::other("Resume relay access on this desktop before verifying."))?;
    if relay_control::peer_paused(&base, id) {
        return Err(
            io::Error::other("Resume relay access for this machine before verifying.").into(),
        );
    }
    let url = farcaster_pairing::sessions::parse_relay_url(&url)?.ok_or(Error::InvalidRelayUrl)?;
    if super::relay::settings_match(&base.join("relay-url"), &url) {
        match access.request(&base, id, RemoteRequest::RelayOffer).await? {
            Some(RemoteResponse::RelayOffer(Some(offer)))
                if farcaster_pairing::sessions::parse_relay_url(&offer)?.as_ref() == Some(&url) => {
            }
            Some(RemoteResponse::Rejected(reason)) => return Err(io::Error::other(reason).into()),
            Some(RemoteResponse::RelayOffer(_)) => return Err(unshared_offer()),
            Some(_) => return Err(Error::Protocol),
            None => return Err(relay_settings_changed()),
        }
    } else {
        let relay = tokio::select! {
            result = farcaster_pairing::sessions::RelaySession::bind(key, url, false) => result?,
            () = control.changed() => return Err(relay_settings_changed()),
        };
        let result = tokio::select! {
            result = relay.verify_offer(id) => result,
            () = control.changed() => Err(relay_settings_changed()),
        };
        relay.close().await;
        result.map_err(|error| match error {
            Error::Denied => unshared_offer(),
            error => error,
        })?;
    }
    if !control.is_current() || relay_control::peer_paused(&base, id) {
        return Err(relay_settings_changed());
    }
    recheck_relay_peer(base, id).await
}

fn unshared_offer() -> Error {
    io::Error::other("This machine has not shared the requested relay URL.").into()
}

fn relay_settings_changed() -> Error {
    io::Error::other("Relay settings changed on this desktop. Try verifying again.").into()
}

async fn relay_peer(id: DeviceId) -> Result<(PathBuf, ConfirmedPeer, DeviceKey), Error> {
    tokio::task::spawn_blocking(move || {
        let base = directory()?;
        let peer = read_machine(&base, id)?;
        let key = load_or_create_identity(&base.join("device.key"))?;
        Ok((base, peer, key))
    })
    .await
    .map_err(|error| Error::Runtime(error.to_string()))?
}

async fn recheck_relay_peer(base: PathBuf, id: DeviceId) -> Result<(), Error> {
    tokio::task::spawn_blocking(move || read_machine(&base, id).map(|_| ()))
        .await
        .map_err(|error| Error::Runtime(error.to_string()))?
}

fn remember_address(base: &Path, id: DeviceId, address: Ipv4Addr) -> Result<(), Error> {
    let mut latest = read_machine(base, id)?;
    if !latest.is_address_enabled(&address) {
        return Err(io::Error::other("This LAN address was disabled on this desktop.").into());
    }
    if latest.add_address(address) {
        write_machine(base, id, &latest)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "machines_tests.rs"]
mod tests;
