use std::{
    fs, io,
    net::{Ipv4Addr, SocketAddrV4},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_channel::{Receiver, Sender};
use farcaster_pairing::{
    DeviceId, DeviceKey, Error, Peer, RelayUrl, load_or_create_identity,
    sessions::{RelaySession, RemoteRequest, RemoteResponse, SESSION_PORT, parse_relay_url},
};
use gpui::Context;

use super::{Envelope, FarcasterApp, directory, dispatch_request, paired, save_peer, serve_lan};

#[path = "relay_ipc.rs"]
mod ipc;

#[derive(Clone, Default)]
pub(in crate::app) struct RelayAccess(Arc<Mutex<Option<ActiveRelay>>>);

struct ActiveRelay {
    session: RelaySession,
    settings: PathBuf,
    url: RelayUrl,
}

impl RelayAccess {
    fn session(&self) -> Option<RelaySession> {
        let active = self.0.lock().ok()?;
        let active = active.as_ref()?;
        settings_match(&active.settings, &active.url).then(|| active.session.clone())
    }

    pub(super) async fn request(
        &self,
        base: &Path,
        device: DeviceId,
        request: RemoteRequest,
    ) -> Result<Option<RemoteResponse>, Error> {
        let Some(url) = read_relay_url(&base.join("relay-url"))? else {
            return Ok(None);
        };
        let response = match self.session() {
            Some(relay) => relay.connect(device).await?.request(request).await?,
            None => ipc::request(base, device, request).await?,
        };
        if !settings_match(&base.join("relay-url"), &url) {
            return Err(Error::Connection);
        }
        Ok(Some(response))
    }

    fn clear(&self) {
        if let Ok(mut active) = self.0.lock() {
            *active = None;
        }
    }
}

#[derive(Default)]
pub(super) struct DeviceListener {
    access: RelayAccess,
    updates: Option<Sender<()>>,
    reserved_lease: Arc<Mutex<Option<fs::File>>>,
}

pub(in crate::app) struct DevicePairing {
    updates: Sender<()>,
    reserved_lease: Arc<Mutex<Option<fs::File>>>,
}

impl DevicePairing {
    pub(in crate::app) fn save(&self, base: &Path, peer: &Peer) -> io::Result<()> {
        let mut reserved = self
            .reserved_lease
            .lock()
            .map_err(|_| io::Error::other("Device listener state is unavailable"))?;
        // Keep the first published pairing with the app that approved it.
        let lease = if reserved.is_none() {
            try_claim_listener(base)?
        } else {
            None
        };
        save_peer(base, peer)?;
        if lease.is_some() {
            *reserved = lease;
        }
        if self.updates.force_send(()).is_err() {
            reserved.take();
        }
        Ok(())
    }
}

pub(in crate::app) fn saved_relay_url() -> Result<Option<RelayUrl>, Error> {
    read_relay_url(&directory()?.join("relay-url"))
}

pub(in crate::app) fn offered_relay(device: DeviceId) -> Result<Option<String>, Error> {
    let base = directory()?;
    if !paired(&base, device) {
        return Ok(None);
    }
    let Some(url) = read_relay_url(&base.join("relay-url"))? else {
        return Ok(None);
    };
    let shared = read_relay_url(&base.join(format!("relay-offer-{device}")))?;
    Ok(shared
        .filter(|shared| *shared == url)
        .map(|url| url.to_string()))
}

pub(in crate::app) fn share_relay(device: DeviceId, enabled: bool) -> Result<(), Error> {
    let base = directory()?;
    let path = base.join(format!("relay-offer-{device}"));
    if enabled {
        if !paired(&base, device) {
            return Err(Error::Denied);
        }
        let url = read_relay_url(&base.join("relay-url"))?.ok_or(Error::InvalidRelayUrl)?;
        write_relay_url(&base, &path, &url)?;
    } else if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        return Err(error.into());
    }
    Ok(())
}

fn write_relay_url(base: &Path, path: &Path, url: &RelayUrl) -> io::Result<()> {
    let mut file = tempfile::NamedTempFile::new_in(base)?;
    io::Write::write_all(&mut file, url.as_str().as_bytes())?;
    file.as_file().sync_all()?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn read_relay_url(path: &Path) -> Result<Option<RelayUrl>, Error> {
    match fs::read_to_string(path) {
        Ok(url) => parse_relay_url(&url),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub(super) fn settings_match(path: &Path, url: &RelayUrl) -> bool {
    fs::read_to_string(path).is_ok_and(|value| {
        value.trim() == url.as_str()
            || parse_relay_url(&value).is_ok_and(|saved| saved.as_ref() == Some(url))
    })
}

fn has_pairing(base: &Path, prefixes: &[&str]) -> bool {
    fs::read_dir(base).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            let name = entry.file_name();
            name.to_str()
                .and_then(|name| {
                    prefixes
                        .iter()
                        .find_map(|prefix| name.strip_prefix(*prefix))
                })
                .is_some_and(|id| id.parse::<DeviceId>().is_ok())
                && entry.file_type().is_ok_and(|file| file.is_file())
        })
    })
}

impl FarcasterApp {
    pub(in crate::app) fn device_pairing(&mut self, cx: &mut Context<Self>) -> DevicePairing {
        let updates = self.refresh_device_listener(cx);
        DevicePairing {
            updates,
            reserved_lease: self.mobile_sessions.listener.reserved_lease.clone(),
        }
    }

    pub(in crate::app) fn relay_access(&self) -> RelayAccess {
        self.mobile_sessions.listener.access.clone()
    }

    pub(in crate::app) fn set_session_relay(
        &mut self,
        input: &str,
        cx: &mut Context<Self>,
    ) -> Result<(), Error> {
        let url = parse_relay_url(input)?;
        let base = directory()?;
        let path = base.join("relay-url");
        if let Some(url) = &url {
            if !settings_match(&path, url) {
                write_relay_url(&base, &path, url)?;
            }
        } else if let Err(error) = fs::remove_file(path)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error.into());
        }
        self.refresh_device_listener(cx);
        Ok(())
    }

    pub(in crate::app) fn refresh_device_listener(&mut self, cx: &mut Context<Self>) -> Sender<()> {
        let requests = self.session_requests(cx);
        let listener = &mut self.mobile_sessions.listener;
        if let Some(updates) = &listener.updates
            && updates.force_send(()).is_ok()
        {
            return updates.clone();
        }
        let (send, receive) = async_channel::bounded(1);
        listener.updates = Some(send.clone());
        let access = listener.access.clone();
        let reserved_lease = listener.reserved_lease.clone();
        cx.background_executor()
            .spawn(async move {
                let result = farcaster_pairing::run(async move {
                    run_listener(
                        directory()?,
                        SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, SESSION_PORT),
                        receive,
                        access,
                        requests,
                        reserved_lease,
                    )
                    .await
                })
                .await;
                if let Err(error) = result {
                    zlog::warn!("Farcaster device listener: {error}");
                }
            })
            .detach();
        send
    }
}

async fn run_listener(
    base: PathBuf,
    address: SocketAddrV4,
    updates: Receiver<()>,
    access: RelayAccess,
    requests: Sender<Envelope>,
    reserved_lease: Arc<Mutex<Option<fs::File>>>,
) -> Result<(), Error> {
    let settings = base.join("relay-url");
    let mut poll = tokio::time::interval(Duration::from_secs(1));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    while !updates.is_closed() {
        let reserved = reserved_lease
            .lock()
            .map_err(|_| io::Error::other("Device listener state is unavailable"))?
            .take();
        let lease = match reserved {
            Some(lease) => Some(lease),
            None if has_pairing(&base, &["peer-"]) || relay_needed(&base, &settings) => {
                try_claim_listener(&base)?
            }
            None => None,
        };
        if let Some(lease) = lease {
            match load_or_create_identity(&base.join("device.key")) {
                Ok(identity) => {
                    // Both transports must reach the same app runtime for live session commands.
                    tokio::select! {
                        () = watch_lan(&base, address, &identity, &requests) => {}
                        () = watch_relay(&base, &settings, &identity, &access, &updates, &requests, &mut poll) => {}
                    }
                }
                Err(error) => {
                    zlog::warn!("Farcaster device identity: {error}");
                }
            }
            drop(lease);
        }
        tokio::select! {
            _ = poll.tick() => {}
            update = updates.recv() => {
                if update.is_err() {
                    break;
                }
            }
        }
    }
    Ok(())
}

fn try_claim_listener(base: &Path) -> io::Result<Option<fs::File>> {
    let lease = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(base.join("relay.lock"))?;
    match lease.try_lock() {
        Ok(()) => Ok(Some(lease)),
        Err(fs::TryLockError::WouldBlock) => Ok(None),
        Err(fs::TryLockError::Error(error)) => Err(error),
    }
}

fn relay_needed(base: &Path, settings: &Path) -> bool {
    read_relay_url(settings).is_ok_and(|url| url.is_some())
        && has_pairing(base, &["peer-", "machine-"])
}

async fn watch_lan(
    base: &Path,
    address: SocketAddrV4,
    identity: &DeviceKey,
    requests: &Sender<Envelope>,
) {
    loop {
        if !requests.is_closed() && has_pairing(base, &["peer-"]) {
            tokio::select! {
                result = serve_lan(base.to_owned(), address, identity.clone(), requests.clone()) => {
                    if let Err(error) = result {
                        zlog::warn!("Farcaster device connection: {error}");
                    }
                }
                () = async {
                    while has_pairing(base, &["peer-"]) {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                } => {}
            }
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn watch_relay(
    base: &Path,
    settings: &Path,
    identity: &DeviceKey,
    access: &RelayAccess,
    updates: &Receiver<()>,
    requests: &Sender<Envelope>,
    poll: &mut tokio::time::Interval,
) {
    while !updates.is_closed() {
        if let Ok(Some(url)) = read_relay_url(settings)
            && has_pairing(base, &["peer-", "machine-"])
        {
            match RelaySession::bind(identity.clone(), url.clone(), true).await {
                Ok(relay) => {
                    serve_relay(&relay, url, settings, access, updates, requests, poll).await;
                    relay.close().await;
                }
                Err(error) => {
                    zlog::warn!("Farcaster relay connection: {error}");
                }
            }
        } else if !has_pairing(base, &["peer-"]) {
            break;
        }
        tokio::select! {
            _ = poll.tick() => {}
            update = updates.recv() => {
                if update.is_err() {
                    break;
                }
            }
        }
    }
}

async fn serve_relay(
    relay: &RelaySession,
    url: RelayUrl,
    settings: &Path,
    access: &RelayAccess,
    updates: &Receiver<()>,
    requests: &Sender<Envelope>,
    poll: &mut tokio::time::Interval,
) {
    let base = settings.parent().expect("relay settings have a parent");
    if updates.is_closed()
        || !settings_match(settings, &url)
        || !has_pairing(base, &["peer-", "machine-"])
    {
        return;
    }
    if let Ok(mut active) = access.0.lock() {
        *active = Some(ActiveRelay {
            session: relay.clone(),
            settings: settings.to_owned(),
            url: url.clone(),
        });
    }
    let proxy = ipc::serve(base, relay, settings, &url);
    tokio::pin!(proxy);
    let paired_path = base.to_owned();
    let config_file = settings.to_owned();
    let configured_url = url.clone();
    let requests = requests.clone();
    let serve = relay.serve(
        move |device| paired(&paired_path, device) && settings_match(&config_file, &configured_url),
        move |device, request| dispatch_request(requests.clone(), device, request),
    );
    tokio::pin!(serve);
    loop {
        tokio::select! {
            _ = &mut proxy => {}
            result = &mut serve => {
                if let Err(error) = result {
                    zlog::warn!("Farcaster relay connection: {error}");
                }
                break;
            }
            update = updates.recv() => {
                if update.is_err() {
                    break;
                }
            }
            _ = poll.tick() => {}
        }
        if !settings_match(settings, &url) || !has_pairing(base, &["peer-", "machine-"]) {
            break;
        }
    }
    access.clear();
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod tests;
