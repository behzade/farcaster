//! Farcaster's LAN pairing protocol. Drive the network futures on a Tokio runtime.

#[cfg(target_os = "android")]
mod android_resolver;
mod identity;
mod invite;
mod join;
mod offer;
mod peer;
mod qr;
pub mod sessions;
pub mod storage;

use std::{
    future::Future,
    io,
    net::{IpAddr, Ipv4Addr, SocketAddrV4},
    sync::LazyLock,
    time::Duration,
};

use iroh::{
    Endpoint,
    endpoint::{Connection, NetReportConfig, PortmapperConfig, QuicTransportConfig, presets},
};

pub use identity::load_or_create_identity;
pub use invite::Invite;
pub use iroh::RelayUrl;
#[cfg(target_os = "android")]
pub use iroh::dns::install_android_jni_context;
pub use iroh::{EndpointId as DeviceId, SecretKey as DeviceKey};
pub use join::PendingConfirmation;
pub use offer::{PairingEndpoint, PendingApproval};
pub use peer::ConfirmedPeer;
pub use qr::QrMatrix;

const ALPN: &[u8] = b"farcaster/pair/1";
const APPROVAL_TTL: Duration = Duration::from_secs(120);
const IO_TIMEOUT: Duration = Duration::from_secs(5);
const WAITING: u8 = 1;
const APPROVED: u8 = 2;
const DENIED: u8 = 3;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("Invalid Farcaster pairing QR")]
    InvalidInvite,
    #[error("Pairing needs a private or link-local IPv4 address")]
    InvalidAddress,
    #[error("An invite needs a private LAN listening address")]
    NoListeningAddress,
    #[error("A device cannot pair with its own identity")]
    SameDevice,
    #[error("Could not generate a random pairing key")]
    Entropy,
    #[error("Could not bind a LAN socket: {0}")]
    Bind(String),
    #[error("This pairing invite expired or was canceled")]
    InviteUnavailable,
    #[error("The inviting device declined this pairing request")]
    Denied,
    #[error("The pairing connection timed out")]
    Timeout,
    #[error("The pairing connection closed")]
    Connection,
    #[error("Enter an HTTPS relay URL without credentials, a query, or a fragment")]
    InvalidRelayUrl,
    #[error(transparent)]
    Incompatible(sessions::Update),
    #[error("The peer sent an invalid pairing message")]
    Protocol,
    #[error("Pairing could not access local state: {0}")]
    Io(#[from] io::Error),
    #[error("The pairing task stopped: {0}")]
    Runtime(String),
}

impl Error {
    /// An unsupported action on an otherwise compatible connection leaves
    /// all other streams usable.
    pub fn connection_failed(&self) -> bool {
        match self {
            Self::Connection | Self::Timeout => true,
            Self::Incompatible(update) => update.blocks_connection(),
            _ => false,
        }
    }
}

/// An authenticated device ID and the direct address seen during pairing.
/// The address is a route hint and can change across connections or restarts.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Peer {
    id: DeviceId,
    address: SocketAddrV4,
}

impl Peer {
    pub fn new(id: DeviceId, address: SocketAddrV4) -> Result<Self, Error> {
        if address.port() == 0 || !is_lan((*address.ip()).into()) {
            return Err(Error::InvalidAddress);
        }
        Ok(Self { id, address })
    }

    pub fn id(&self) -> DeviceId {
        self.id
    }

    pub fn address(&self) -> SocketAddrV4 {
        self.address
    }
}

pub fn runtime() -> io::Result<tokio::runtime::Runtime> {
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(1)
        .thread_name("farcaster-pairing")
        .enable_all()
        .build()
}

/// Run pairing I/O from a UI executor. Dropping the returned future cancels the operation.
pub async fn run<T: Send + 'static>(
    operation: impl Future<Output = Result<T, Error>> + Send + 'static,
) -> Result<T, Error> {
    static RUNTIME: LazyLock<io::Result<tokio::runtime::Runtime>> = LazyLock::new(runtime);
    let runtime = RUNTIME
        .as_ref()
        .map_err(|error| Error::Runtime(error.to_string()))?;
    tokio_util::task::AbortOnDropHandle::new(runtime.spawn(operation))
        .await
        .map_err(|error| Error::Runtime(error.to_string()))?
}

async fn bind_endpoint(
    identity: DeviceKey,
    address: SocketAddrV4,
    alpn: Option<&[u8]>,
) -> Result<Endpoint, Error> {
    bind_session_endpoint(identity, Some(address), alpn, None).await
}

async fn bind_session_endpoint(
    identity: DeviceKey,
    address: Option<SocketAddrV4>,
    alpn: Option<&[u8]>,
    relay: Option<RelayUrl>,
) -> Result<Endpoint, Error> {
    let alpns = match alpn {
        Some(sessions::ALPN) => vec![sessions::ALPN.to_vec(), sessions::LEGACY_ALPN.to_vec()],
        _ => alpn.into_iter().map(<[u8]>::to_vec).collect(),
    };
    let transport = QuicTransportConfig::builder()
        .max_concurrent_bidi_streams(u32::from(alpn.is_some()).into())
        .max_concurrent_uni_streams(0u32.into())
        .datagram_receive_buffer_size(None)
        .keep_alive_interval(Duration::from_secs(10));
    // Let the listener ping just before the phone's 5 s path timer. Each
    // received packet resets that timer, avoiding simultaneous idle pings.
    let transport = if alpn == Some(sessions::ALPN) {
        transport.default_path_keep_alive_interval(Duration::from_millis(4_900))
    } else {
        transport
    }
    .build();
    let mut net_report = NetReportConfig::minimal();
    net_report.https_probes = relay.is_some();
    #[cfg(target_os = "android")]
    let has_relay = relay.is_some();
    let builder = Endpoint::builder(presets::Minimal)
        .relay_mode(relay.map_or(iroh::RelayMode::Disabled, |url| {
            iroh::RelayMode::custom([url])
        }))
        .portmapper_config(PortmapperConfig::Disabled)
        .net_report_config(net_report)
        .max_tls_tickets(0)
        .clear_ip_transports();
    #[cfg(target_os = "android")]
    let builder = if has_relay {
        builder.dns_resolver(iroh::dns::DnsResolver::custom(
            android_resolver::SystemResolver,
        ))
    } else {
        builder
    };
    let builder = match address {
        Some(address) => builder
            .bind_addr(address)
            .map_err(|err| Error::Bind(err.to_string()))?,
        None => builder,
    };
    builder
        .secret_key(identity)
        .alpns(alpns)
        .transport_config(transport)
        .bind()
        .await
        .map_err(|err| Error::Bind(err.to_string()))
}

fn is_lan(ip: IpAddr) -> bool {
    let IpAddr::V4(ip) = ip else { return false };
    ip.is_private()
        || ip.is_link_local()
        || (cfg!(any(test, feature = "test-support")) && ip == Ipv4Addr::LOCALHOST)
}

fn confirmation_code(connection: &Connection) -> Result<String, Error> {
    let mut material = [0; 4];
    connection
        .export_keying_material(
            &mut material,
            b"EXPORTER-Farcaster-Pairing-Confirmation-v1",
            &[],
        )
        .map_err(|_| Error::Protocol)?;
    Ok(format!("{:06}", u32::from_be_bytes(material) % 1_000_000))
}

#[cfg(test)]
#[path = "pairing_tests.rs"]
mod tests;
