use std::{
    ffi::OsStr,
    fs,
    io::{self, Write},
    os::unix::{
        ffi::OsStrExt,
        fs::{MetadataExt, PermissionsExt},
    },
    path::{Path, PathBuf},
    time::Duration,
};

use farcaster_pairing::{
    DeviceId, Error, RelayUrl,
    sessions::{
        CheckoutCatalog, ProjectGitStatus, ProjectId, RelaySession, RemoteRequest, RemoteResponse,
        Update,
    },
    storage,
};
use minicbor::{Decode, Encode};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{UnixListener, UnixStream},
    task::JoinSet,
    time::timeout,
};

use super::{super::machines::read_machine, RelayControl, settings_match};

const REGISTRATION: &str = "relay-socket";
const REQUEST_BYTES: u64 = 4096;
const RESPONSE_BYTES: u64 = 4 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Encode, Decode)]
struct Call {
    #[cbor(n(0), with = "storage::device_id")]
    device: DeviceId,
    #[n(1)]
    query: Query,
}

#[derive(Clone, Copy, Encode, Decode)]
enum Query {
    #[n(0)]
    Checkouts,
    #[n(1)]
    GitStatus {
        #[n(0)]
        project: ProjectId,
    },
    #[n(2)]
    RelayOffer,
}

#[derive(Encode, Decode)]
enum Reply {
    #[n(0)]
    Checkouts(#[n(0)] CheckoutCatalog),
    #[n(1)]
    GitStatus(#[n(0)] ProjectGitStatus),
    #[n(2)]
    RelayOffer(#[n(0)] Option<String>),
    #[n(3)]
    Update(#[n(0)] Update),
}

struct Registration {
    file: PathBuf,
    _socket_directory: tempfile::TempDir,
}

impl Drop for Registration {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.file);
    }
}

pub(super) async fn request(
    base: &Path,
    device: DeviceId,
    request: RemoteRequest,
) -> Result<RemoteResponse, Error> {
    let query = match request {
        RemoteRequest::ProjectCheckouts => Query::Checkouts,
        RemoteRequest::ProjectGitStatus { project } => Query::GitStatus { project },
        RemoteRequest::RelayOffer => Query::RelayOffer,
        _ => return Err(Error::Protocol),
    };
    timeout(TIMEOUT, async {
        let owner = base.metadata()?.uid();
        let address = fs::read(base.join(REGISTRATION)).map_err(|_| Error::Connection)?;
        let mut stream = UnixStream::connect(Path::new(OsStr::from_bytes(&address)))
            .await
            .map_err(|_| Error::Connection)?;
        if stream.peer_cred()?.uid() != owner {
            return Err(Error::Denied);
        }
        let bytes = minicbor::to_vec(Call { device, query }).map_err(|_| Error::Protocol)?;
        stream.write_all(&bytes).await?;
        stream.shutdown().await?;
        let mut reply = Vec::new();
        stream
            .take(RESPONSE_BYTES + 1)
            .read_to_end(&mut reply)
            .await?;
        if reply.is_empty() || reply.len() as u64 > RESPONSE_BYTES {
            return Err(Error::Connection);
        }
        let reply = storage::decode(&reply).map_err(|_| Error::Protocol)?;
        match (query, reply) {
            (_, Reply::Update(update)) => Err(Error::Incompatible(update)),
            (Query::Checkouts, Reply::Checkouts(catalog)) => {
                Ok(RemoteResponse::ProjectCheckouts(catalog))
            }
            (Query::GitStatus { .. }, Reply::GitStatus(report)) => {
                Ok(RemoteResponse::ProjectGitStatus(report))
            }
            (Query::RelayOffer, Reply::RelayOffer(offer)) => Ok(RemoteResponse::RelayOffer(offer)),
            _ => Err(Error::Protocol),
        }
    })
    .await
    .map_err(|_| Error::Timeout)?
}

pub(super) async fn serve(
    base: &Path,
    relay: &RelaySession,
    settings: &Path,
    url: &RelayUrl,
    control: &RelayControl,
) {
    loop {
        if let Err(error) = serve_socket(base, relay, settings, url, control).await {
            zlog::warn!("Farcaster local relay socket: {error}");
        }
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
}

async fn serve_socket(
    base: &Path,
    relay: &RelaySession,
    settings: &Path,
    url: &RelayUrl,
    control: &RelayControl,
) -> io::Result<()> {
    let owner = base.metadata()?.uid();
    // Keep the socket in a short, private path even with a long app data path.
    // The desktop lease serializes replacement of the registration file.
    let socket_directory = tempfile::Builder::new()
        .prefix("fc-relay-")
        .permissions(fs::Permissions::from_mode(0o700))
        .tempdir()?;
    let path = socket_directory.path().join("relay.sock");
    let listener = UnixListener::bind(&path)?;
    let file = base.join(REGISTRATION);
    let mut address = tempfile::NamedTempFile::new_in(base)?;
    address.write_all(path.as_os_str().as_bytes())?;
    address.persist(&file).map_err(|error| error.error)?;
    let _registration = Registration {
        file,
        _socket_directory: socket_directory,
    };
    let mut requests = JoinSet::new();
    loop {
        tokio::select! {
            stream = listener.accept(), if requests.len() < 16 => {
                let stream = stream?.0;
                if !stream.peer_cred().is_ok_and(|credentials| credentials.uid() == owner) {
                    continue;
                }
                let (base, relay, settings, url, control) = (
                    base.to_owned(), relay.clone(), settings.to_owned(), url.clone(), control.clone()
                );
                requests.spawn(async move {
                    let _ = timeout(TIMEOUT, respond(stream, &base, &relay, &settings, &url, &control)).await;
                });
            }
            _ = requests.join_next(), if !requests.is_empty() => {}
        }
    }
}

async fn respond(
    mut stream: UnixStream,
    base: &Path,
    relay: &RelaySession,
    settings: &Path,
    url: &RelayUrl,
    control: &RelayControl,
) -> Result<(), Error> {
    let mut bytes = Vec::new();
    (&mut stream)
        .take(REQUEST_BYTES + 1)
        .read_to_end(&mut bytes)
        .await?;
    if bytes.len() as u64 > REQUEST_BYTES {
        return Err(Error::Protocol);
    }
    let Call { device, query } = storage::decode(&bytes).map_err(|_| Error::Protocol)?;
    check_peer(base, settings, url, control, device).await?;
    let request = match &query {
        Query::Checkouts => RemoteRequest::ProjectCheckouts,
        Query::GitStatus { project } => RemoteRequest::ProjectGitStatus { project: *project },
        Query::RelayOffer => RemoteRequest::RelayOffer,
    };
    let response = async { relay.connect(device).await?.request(request).await }.await;
    check_peer(base, settings, url, control, device).await?;
    control.note_activity(url);
    let response = match (query, response) {
        (_, Err(Error::Incompatible(update))) => Reply::Update(update),
        (_, Err(error)) => return Err(error),
        (Query::Checkouts, Ok(RemoteResponse::ProjectCheckouts(catalog))) => {
            Reply::Checkouts(catalog)
        }
        (Query::GitStatus { .. }, Ok(RemoteResponse::ProjectGitStatus(report))) => {
            Reply::GitStatus(report)
        }
        (Query::RelayOffer, Ok(RemoteResponse::RelayOffer(offer))) => Reply::RelayOffer(offer),
        _ => return Err(Error::Protocol),
    };
    let reply = minicbor::to_vec(&response).map_err(|_| Error::Protocol)?;
    if reply.len() as u64 > RESPONSE_BYTES {
        return Err(Error::Protocol);
    }
    stream.write_all(&reply).await?;
    Ok(())
}

async fn check_peer(
    base: &Path,
    settings: &Path,
    url: &RelayUrl,
    control: &RelayControl,
    device: DeviceId,
) -> Result<(), Error> {
    let (base, settings, url, control) = (
        base.to_owned(),
        settings.to_owned(),
        url.clone(),
        control.clone(),
    );
    tokio::task::spawn_blocking(move || {
        if !control.is_current()
            || super::relay_control::peer_paused(&base, device)
            || !settings_match(&settings, &url)
        {
            return Err(Error::Denied);
        }
        read_machine(&base, device)?;
        Ok(())
    })
    .await
    .map_err(|error| Error::Runtime(error.to_string()))?
}
