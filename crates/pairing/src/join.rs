use iroh::{
    EndpointAddr,
    endpoint::{Connection, RecvStream},
};
use tokio::time::timeout;

use crate::{
    ALPN, APPROVAL_TTL, APPROVED, DENIED, Error, IO_TIMEOUT, Invite, PairingEndpoint, Peer,
    WAITING, confirmation_code,
};

impl PairingEndpoint {
    pub async fn begin_pairing(&self, invite: &Invite) -> Result<PendingConfirmation, Error> {
        if invite.inviter_id == self.id() {
            return Err(Error::SameDevice);
        }
        timeout(IO_TIMEOUT, self.connect_and_send(invite))
            .await
            .map_err(|_| Error::Timeout)?
    }

    async fn connect_and_send(&self, invite: &Invite) -> Result<PendingConfirmation, Error> {
        let target = EndpointAddr::new(invite.inviter_id).with_ip_addr(invite.address.into());
        // connect() completes mutual TLS and verifies the scanned identity before sending the token.
        let connection = self
            .endpoint
            .connect(target, ALPN)
            .await
            .map_err(|_| Error::Connection)?;
        let (mut send, mut receive) = connection.open_bi().await.map_err(|_| Error::Connection)?;
        send.write_all(&invite.token)
            .await
            .map_err(|_| Error::Connection)?;
        send.finish().map_err(|_| Error::Connection)?;
        let mut status = [0];
        receive
            .read_exact(&mut status)
            .await
            .map_err(|_| Error::Connection)?;
        if status != [WAITING] {
            return Err(Error::Protocol);
        }
        let code = confirmation_code(&connection)?;
        let peer = Peer::new(connection.remote_id(), invite.address)?;
        Ok(PendingConfirmation {
            connection,
            code,
            receive,
            peer,
        })
    }
}

pub struct PendingConfirmation {
    connection: Connection,
    code: String,
    receive: RecvStream,
    peer: Peer,
}

impl PendingConfirmation {
    pub fn code(&self) -> &str {
        &self.code
    }

    pub async fn finish(mut self) -> Result<Peer, Error> {
        let mut status = [0];
        timeout(
            APPROVAL_TTL + IO_TIMEOUT,
            self.receive.read_exact(&mut status),
        )
        .await
        .map_err(|_| Error::Timeout)?
        .map_err(|_| Error::Connection)?;
        match status[0] {
            APPROVED => Ok(self.peer.clone()),
            DENIED => Err(Error::Denied),
            _ => Err(Error::Protocol),
        }
    }
}

impl Drop for PendingConfirmation {
    fn drop(&mut self) {
        self.connection.close(0u32.into(), b"");
    }
}
