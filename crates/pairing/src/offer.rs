use std::{
    io,
    net::{Ipv4Addr, SocketAddr, SocketAddrV4},
    sync::{Arc, Mutex, PoisonError},
};

use iroh::{
    Endpoint,
    endpoint::{Connection, Incoming, IncomingAddr, SendStream},
};
use tokio::{
    runtime::Handle,
    time::{Instant, sleep_until, timeout},
};
use tokio_util::sync::CancellationToken;

use crate::{
    ALPN, APPROVAL_TTL, APPROVED, DENIED, DeviceId, DeviceKey, Error, IO_TIMEOUT, Invite, Peer,
    WAITING, bind_endpoint, confirmation_code, is_lan,
};

/// A device that can offer and join pairings. Each pairing has a temporary inviter
/// and joiner. Application permissions and saved peers belong to the caller.
pub struct PairingEndpoint {
    pub(crate) endpoint: Endpoint,
    address: Option<SocketAddrV4>,
    offer: Arc<Mutex<Option<Offer>>>,
    runtime: Handle,
}

struct Offer {
    invite: Invite,
    deadline: Instant,
    canceled: CancellationToken,
    pending: Option<Connection>,
}

impl Drop for Offer {
    fn drop(&mut self) {
        self.canceled.cancel();
        if let Some(connection) = self.pending.take() {
            close(&connection);
        }
    }
}

impl PairingEndpoint {
    /// Bind to a single LAN interface. Pass port zero to let the OS choose.
    pub async fn bind(identity: DeviceKey, address: SocketAddrV4) -> Result<Self, Error> {
        if !is_lan((*address.ip()).into()) {
            return Err(Error::InvalidAddress);
        }
        let endpoint = bind_endpoint(identity, address, Some(ALPN)).await?;
        let address = endpoint
            .bound_sockets()
            .into_iter()
            .find_map(|bound| match bound {
                SocketAddr::V4(bound) if bound.ip() == address.ip() => Some(bound),
                _ => None,
            })
            .ok_or(Error::InvalidAddress)?;
        Ok(Self::new(endpoint, Some(address)))
    }

    /// Join an invite using the system's IPv4 routing. An interface must be
    /// selected with `bind` before the application can offer an invite.
    pub async fn bind_outbound(identity: DeviceKey) -> Result<Self, Error> {
        let address = SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, 0);
        let endpoint = bind_endpoint(identity, address, None).await?;
        Ok(Self::new(endpoint, None))
    }

    fn new(endpoint: Endpoint, address: Option<SocketAddrV4>) -> Self {
        Self {
            endpoint,
            address,
            offer: Arc::new(Mutex::new(None)),
            runtime: Handle::current(),
        }
    }

    pub fn id(&self) -> DeviceId {
        self.endpoint.id()
    }

    /// Create a two-minute invitation, replacing any previous invitation.
    pub fn invite(&self) -> Result<Invite, Error> {
        let address = self.address.ok_or(Error::NoListeningAddress)?;
        let mut token = [0; 32];
        getrandom::fill(&mut token).map_err(|_| Error::Entropy)?;
        let invite = Invite {
            address,
            inviter_id: self.id(),
            token,
        };
        let deadline = Instant::now() + APPROVAL_TTL;
        let canceled = CancellationToken::new();
        *self.offer.lock().map_err(|_| Error::InviteUnavailable)? = Some(Offer {
            invite: invite.clone(),
            deadline,
            canceled: canceled.clone(),
            pending: None,
        });
        let offer = Arc::downgrade(&self.offer);
        let expires = invite.clone();
        self.runtime.spawn(async move {
            tokio::select! {
                _ = canceled.cancelled() => {}
                _ = sleep_until(deadline) => {
                    if let Some(offer) = offer.upgrade() {
                        cancel(&offer, &expires);
                    }
                }
            }
        });
        Ok(invite)
    }

    /// Cancel this invitation even if the application no longer polls its accept loop.
    pub fn cancel_invite(&self, invite: &Invite) {
        cancel(&self.offer, invite);
    }

    /// Run one accept loop for this invitation. On success, display the code and
    /// ask the user to compare it with the joiner's code before approving.
    pub async fn accept_pairing(&self, invite: &Invite) -> Result<PendingApproval, Error> {
        let (deadline, canceled) = {
            let current = self.offer.lock().map_err(|_| Error::InviteUnavailable)?;
            let offer = current
                .as_ref()
                .filter(|offer| offer.invite.accepts(&invite.token))
                .ok_or(Error::InviteUnavailable)?;
            (offer.deadline, offer.canceled.clone())
        };
        tokio::select! {
            biased;
            _ = canceled.cancelled() => Err(Error::InviteUnavailable),
            _ = sleep_until(deadline) => Err(Error::InviteUnavailable),
            result = self.accept_candidate(invite) => result,
        }
    }

    fn reserve(
        &self,
        invite: &Invite,
        token: &[u8; 32],
        connection: &Connection,
    ) -> Result<(), Error> {
        let mut current = self.offer.lock().map_err(|_| Error::InviteUnavailable)?;
        let offer = current.as_mut().ok_or(Error::InviteUnavailable)?;
        if !offer.invite.accepts(&invite.token)
            || !offer.invite.accepts(token)
            || offer.deadline <= Instant::now()
            || offer.pending.is_some()
        {
            return Err(Error::InviteUnavailable);
        }
        offer.pending = Some(connection.clone());
        Ok(())
    }

    async fn accept_candidate(&self, invite: &Invite) -> Result<PendingApproval, Error> {
        loop {
            let incoming = self.endpoint.accept().await.ok_or(Error::Connection)?;
            let IncomingAddr::Ip(SocketAddr::V4(source)) = incoming.remote_addr() else {
                incoming.ignore();
                continue;
            };
            if !is_lan((*source.ip()).into()) {
                incoming.ignore();
                continue;
            }
            if !incoming.remote_addr_validated() {
                let _ = incoming.retry();
                continue;
            }
            if let Ok(Ok(pending)) =
                timeout(IO_TIMEOUT, self.receive_offer(invite, incoming, source)).await
            {
                return Ok(pending);
            }
        }
    }

    async fn receive_offer(
        &self,
        invite: &Invite,
        incoming: Incoming,
        source: SocketAddrV4,
    ) -> Result<PendingApproval, Error> {
        let connection = incoming.await.map_err(|_| Error::Connection)?;
        let id = connection.remote_id();
        if id == self.id() {
            return Err(Error::SameDevice);
        }
        let peer = Peer::new(id, source)?;
        let (send, mut receive) = connection
            .accept_bi()
            .await
            .map_err(|_| Error::Connection)?;
        let token: [u8; 32] = receive
            .read_to_end(32)
            .await
            .map_err(|_| Error::Protocol)?
            .try_into()
            .map_err(|_| Error::Protocol)?;
        let code = confirmation_code(&connection)?;
        self.reserve(invite, &token, &connection)?;
        let mut pending = PendingApproval {
            connection,
            code,
            peer,
            send,
            offer: self.offer.clone(),
        };
        pending
            .send
            .write_all(&[WAITING])
            .await
            .map_err(|_| Error::Connection)?;
        Ok(pending)
    }

    pub async fn close(&self) {
        *self.offer.lock().unwrap_or_else(PoisonError::into_inner) = None;
        self.endpoint.close().await;
    }
}

impl Drop for PairingEndpoint {
    fn drop(&mut self) {
        *self.offer.lock().unwrap_or_else(PoisonError::into_inner) = None;
    }
}

pub struct PendingApproval {
    connection: Connection,
    code: String,
    peer: Peer,
    send: SendStream,
    offer: Arc<Mutex<Option<Offer>>>,
}

impl PendingApproval {
    pub fn code(&self) -> &str {
        &self.code
    }

    pub fn peer_id(&self) -> DeviceId {
        self.peer.id()
    }

    /// Consume the invitation and approve this device after the user confirms the codes match.
    pub async fn approve(self) -> Result<Peer, Error> {
        self.approve_with(|_| Ok(())).await
    }

    /// Record the approved peer before telling the joiner that pairing succeeded.
    pub async fn approve_with(
        mut self,
        save: impl FnOnce(&Peer) -> io::Result<()>,
    ) -> Result<Peer, Error> {
        self.consume_invite()?;
        if let Err(error) = save(&self.peer) {
            self.send_decision(DENIED).await;
            return Err(error.into());
        }
        self.send_decision(APPROVED).await;
        Ok(self.peer.clone())
    }

    pub async fn deny(mut self) -> Result<(), Error> {
        self.consume_invite()?;
        self.send_decision(DENIED).await;
        Ok(())
    }

    fn consume_invite(&self) -> Result<(), Error> {
        let mut current = self.offer.lock().map_err(|_| Error::InviteUnavailable)?;
        let offer = current
            .as_mut()
            .filter(|offer| self.matches(offer))
            .ok_or(Error::InviteUnavailable)?;
        if offer.deadline <= Instant::now() || self.connection.close_reason().is_some() {
            *current = None;
            return Err(Error::InviteUnavailable);
        }
        offer.pending.take();
        *current = None;
        Ok(())
    }

    fn matches(&self, offer: &Offer) -> bool {
        offer
            .pending
            .as_ref()
            .is_some_and(|connection| connection.stable_id() == self.connection.stable_id())
    }

    async fn send_decision(&mut self, status: u8) {
        let _ = timeout(IO_TIMEOUT, async {
            self.send.write_all(&[status]).await.ok()?;
            self.send.finish().ok()?;
            self.send.stopped().await.ok()
        })
        .await;
    }
}

impl Drop for PendingApproval {
    fn drop(&mut self) {
        close(&self.connection);
        let mut current = self.offer.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(offer) = current.as_mut()
            && self.matches(offer)
        {
            offer.pending = None;
        }
    }
}

fn cancel(current: &Mutex<Option<Offer>>, invite: &Invite) {
    let mut current = current.lock().unwrap_or_else(PoisonError::into_inner);
    if current
        .as_ref()
        .is_some_and(|offer| offer.invite.accepts(&invite.token))
    {
        *current = None;
    }
}

fn close(connection: &Connection) {
    connection.close(0u32.into(), b"");
}
