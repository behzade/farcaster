use std::{
    fs, io,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use async_channel::{Receiver, Sender};
use farcaster_pairing::{
    DeviceId, Error, RelayUrl, load_or_create_identity,
    sessions::{RelaySession, RemoteRequest, RemoteResponse, parse_relay_url},
};
use gpui::Context;

use super::{Envelope, FarcasterApp, directory, dispatch_request, paired};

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
pub(super) struct RelayListener {
    access: RelayAccess,
    updates: Option<Sender<()>>,
}

pub(in crate::app) fn saved_relay_url() -> Result<Option<RelayUrl>, Error> {
    read_relay_url(&directory()?.join("relay-url"))
}

fn read_relay_url(path: &Path) -> Result<Option<RelayUrl>, Error> {
    match fs::read_to_string(path) {
        Ok(url) => parse_relay_url(&url),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn settings_match(path: &Path, url: &RelayUrl) -> bool {
    fs::read_to_string(path).is_ok_and(|value| {
        value.trim() == url.as_str()
            || parse_relay_url(&value).is_ok_and(|saved| saved.as_ref() == Some(url))
    })
}

fn has_session_peers(base: &Path) -> bool {
    fs::read_dir(base).is_ok_and(|entries| {
        entries.filter_map(Result::ok).any(|entry| {
            let name = entry.file_name();
            name.to_str()
                .and_then(|name| {
                    name.strip_prefix("peer-")
                        .or_else(|| name.strip_prefix("machine-"))
                })
                .is_some_and(|id| id.parse::<DeviceId>().is_ok())
                && entry.file_type().is_ok_and(|file| file.is_file())
        })
    })
}

impl FarcasterApp {
    pub(in crate::app) fn relay_access(&self) -> RelayAccess {
        self.mobile_sessions.relay_listener.access.clone()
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
                let mut file = tempfile::NamedTempFile::new_in(&base)?;
                io::Write::write_all(&mut file, url.as_str().as_bytes())?;
                file.as_file().sync_all()?;
                file.persist(path).map_err(|error| error.error)?;
            }
        } else if let Err(error) = fs::remove_file(path)
            && error.kind() != io::ErrorKind::NotFound
        {
            return Err(error.into());
        }
        if url.is_some() || self.mobile_sessions.requests.is_some() {
            self.refresh_session_relay(cx);
        }
        Ok(())
    }

    pub(in crate::app) fn refresh_session_relay(&mut self, cx: &mut Context<Self>) {
        let requests = self.session_requests(cx);
        let listener = &mut self.mobile_sessions.relay_listener;
        if let Some(updates) = &listener.updates
            && updates.force_send(()).is_ok()
        {
            return;
        }
        let (send, receive) = async_channel::bounded(1);
        listener.updates = Some(send);
        let access = listener.access.clone();
        cx.background_executor()
            .spawn(async move {
                let result = farcaster_pairing::run(async move {
                    run_listener(directory()?, receive, access, requests).await
                })
                .await;
                if let Err(error) = result {
                    zlog::warn!("Farcaster relay connection: {error}");
                }
            })
            .detach();
    }
}

async fn run_listener(
    base: PathBuf,
    updates: Receiver<()>,
    access: RelayAccess,
    requests: Sender<Envelope>,
) -> Result<(), Error> {
    let settings = base.join("relay-url");
    let identity = load_or_create_identity(&base.join("device.key"))?;
    let lease = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(base.join("relay.lock"))?;
    let mut poll = tokio::time::interval(Duration::from_secs(1));
    poll.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    while !updates.is_closed() {
        if read_relay_url(&settings).is_ok_and(|url| url.is_some()) && has_session_peers(&base) {
            match lease.try_lock() {
                Ok(()) => {
                    if let Ok(Some(url)) = read_relay_url(&settings) {
                        match RelaySession::bind(identity.clone(), url.clone(), true).await {
                            Ok(relay) => {
                                serve_relay(
                                    &relay, url, &settings, &access, &updates, &requests, &mut poll,
                                )
                                .await;
                                relay.close().await;
                            }
                            Err(error) => {
                                zlog::warn!("Farcaster relay connection: {error}");
                            }
                        }
                    }
                    lease.unlock()?;
                }
                Err(fs::TryLockError::WouldBlock) => {}
                Err(fs::TryLockError::Error(error)) => return Err(error.into()),
            }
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
    if updates.is_closed() || !settings_match(settings, &url) || !has_session_peers(base) {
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
        if !settings_match(settings, &url) || !has_session_peers(base) {
            break;
        }
    }
    access.clear();
}

#[cfg(test)]
#[path = "relay_tests.rs"]
mod tests;
