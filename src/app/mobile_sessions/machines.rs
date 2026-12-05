use std::{
    fs, io,
    net::{Ipv4Addr, SocketAddrV4},
    path::Path,
    sync::{
        Mutex,
        atomic::{AtomicU64, Ordering},
    },
};

use farcaster_pairing::{
    ConfirmedPeer, DeviceId, Error, Peer, load_or_create_identity,
    sessions::{Client, Ipv4Subnet, RemoteRequest, RemoteResponse},
};

use super::{directory, remove_pairing_file};

static MACHINES: Mutex<()> = Mutex::new(());
static MACHINES_REVISION: AtomicU64 = AtomicU64::new(0);

pub(in crate::app) fn machines_revision() -> u64 {
    MACHINES_REVISION.load(Ordering::Acquire)
}

fn edit_machine<T>(edit: impl FnOnce() -> Result<T, Error>) -> Result<T, Error> {
    let _guard = MACHINES
        .lock()
        .map_err(|error| Error::Runtime(error.to_string()))?;
    edit()
}

fn read_machine(base: &Path, id: DeviceId) -> Result<ConfirmedPeer, Error> {
    let contents = fs::read_to_string(base.join(format!("machine-{id}")))?;
    let peer = if let Ok(address) = contents.trim().parse::<SocketAddrV4>() {
        ConfirmedPeer::from_peer(&Peer::new(id, address)?)
    } else {
        serde_json::from_str::<ConfirmedPeer>(&contents).map_err(io::Error::other)?
    };
    peer.validate()
        .filter(|peer| peer.device_id() == Some(id))
        .ok_or(Error::InvalidAddress)
}

fn write_machine(base: &Path, id: DeviceId, peer: &ConfirmedPeer) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(base)?;
    serde_json::to_writer(&mut file, peer).map_err(io::Error::other)?;
    file.as_file().sync_all()?;
    file.persist(base.join(format!("machine-{id}")))?;
    MACHINES_REVISION.fetch_add(1, Ordering::Release);
    Ok(())
}

pub(in crate::app) fn save_machine(peer: &Peer) -> Result<(), Error> {
    edit_machine(|| save_invite(&directory()?, peer))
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
    let Ok(base) = directory() else {
        return Vec::new();
    };
    let Ok(entries) = fs::read_dir(&base) else {
        return Vec::new();
    };
    let mut machines = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let id = entry
                .file_name()
                .to_str()?
                .strip_prefix("machine-")?
                .parse()
                .ok()?;
            Some((id, read_machine(&base, id).ok()?))
        })
        .collect::<Vec<_>>();
    machines.sort_by_key(|(_, peer)| peer.addresses[0]);
    machines
}

pub(in crate::app) fn set_machine_address(
    id: DeviceId,
    address: Ipv4Addr,
    enabled: bool,
) -> Result<(), Error> {
    edit_machine(|| {
        let base = directory()?;
        let mut machine = read_machine(&base, id)?;
        if !machine.addresses.contains(&address) {
            return Err(Error::InvalidAddress);
        }
        machine.set_address_enabled(address, enabled);
        Ok(write_machine(&base, id, &machine)?)
    })
}

pub(in crate::app) fn forget_machine(device: DeviceId) -> Result<(), Error> {
    edit_machine(|| {
        remove_pairing_file(format!("checkouts-{device}.json"))?;
        remove_pairing_file(format!("machine-{device}"))?;
        MACHINES_REVISION.fetch_add(1, Ordering::Release);
        let prefix = format!("git-status-{device}-");
        for entry in fs::read_dir(directory()?)?.filter_map(Result::ok) {
            if entry
                .file_name()
                .to_str()
                .is_some_and(|name| name.starts_with(&prefix) && name.ends_with(".json"))
            {
                let _ = fs::remove_file(entry.path());
            }
        }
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
) -> Result<(Ipv4Addr, RemoteResponse), Error> {
    let base = directory()?;
    let peer = read_machine(&base, id)?;
    let key = load_or_create_identity(&base.join("device.key"))?;
    let client = if let Some(address) = find_address
        .as_deref()
        .filter(|input| !input.trim().is_empty())
    {
        let route = peer.manual_route(address).ok_or(Error::InvalidAddress)?;
        Client::connect_direct(key, &route).await?
    } else {
        let subnets = active_subnets();
        if find_address.is_some() && peer.addresses.iter().all(|ip| !peer.is_address_enabled(ip)) {
            Client::discover(key, id, &peer.disabled_addresses, Some(&subnets)).await?
        } else {
            peer.connect_on(key, Some(&subnets)).await?
        }
    };
    let checkouts = matches!(&request, RemoteRequest::ProjectCheckouts);
    let response = client.request(request).await?;
    match (checkouts, &response) {
        (true, RemoteResponse::ProjectCheckouts(_))
        | (false, RemoteResponse::ProjectGitStatus(_)) => {}
        _ => return Err(Error::Protocol),
    }
    let address = *client.lan_address().ok_or(Error::Protocol)?.ip();
    edit_machine(|| remember_address(&base, id, address))?;
    Ok((address, response))
}

fn remember_address(base: &Path, id: DeviceId, address: Ipv4Addr) -> Result<(), Error> {
    let mut latest = read_machine(base, id)?;
    if !latest.is_address_enabled(&address) {
        return Err(Error::Denied);
    }
    if latest.add_address(address) {
        write_machine(base, id, &latest)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "machines_tests.rs"]
mod tests;
