use std::{fmt, net::SocketAddrV4};

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use subtle::ConstantTimeEq;

use crate::{DeviceId, Error, is_lan};

const PREFIX: &str = "farcaster://pair?v=1&host=";
const MAX_URI_LEN: usize = 160;

#[derive(Clone)]
pub struct Invite {
    pub(crate) address: SocketAddrV4,
    pub(crate) inviter_id: DeviceId,
    pub(crate) token: [u8; 32],
}

impl Invite {
    pub fn from_uri(uri: &str) -> Result<Self, Error> {
        if uri.len() > MAX_URI_LEN {
            return Err(Error::InvalidInvite);
        }
        let (address, credentials) = uri
            .strip_prefix(PREFIX)
            .and_then(|body| body.split_once("&peer="))
            .ok_or(Error::InvalidInvite)?;
        let (peer, token) = credentials
            .split_once("&key=")
            .ok_or(Error::InvalidInvite)?;
        let address: SocketAddrV4 = address.parse().map_err(|_| Error::InvalidInvite)?;
        if address.port() == 0 || !is_lan((*address.ip()).into()) {
            return Err(Error::InvalidAddress);
        }
        let inviter_id =
            DeviceId::from_bytes(&decode_key(peer)?).map_err(|_| Error::InvalidInvite)?;
        Ok(Self {
            address,
            inviter_id,
            token: decode_key(token)?,
        })
    }

    /// The returned string is a credential. Keep it out of logs and saved state.
    pub fn to_uri(&self) -> String {
        let peer = URL_SAFE_NO_PAD.encode(self.inviter_id.as_bytes());
        let token = URL_SAFE_NO_PAD.encode(self.token);
        format!("{PREFIX}{}&peer={peer}&key={token}", self.address)
    }

    pub fn address(&self) -> SocketAddrV4 {
        self.address
    }

    pub fn inviter_id(&self) -> DeviceId {
        self.inviter_id
    }

    pub(crate) fn accepts(&self, token: &[u8; 32]) -> bool {
        bool::from(self.token.ct_eq(token))
    }
}

impl fmt::Debug for Invite {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.debug_struct("Invite").finish_non_exhaustive()
    }
}

fn decode_key(encoded: &str) -> Result<[u8; 32], Error> {
    if encoded.len() != 43 {
        return Err(Error::InvalidInvite);
    }
    let mut key = [0; 32];
    if URL_SAFE_NO_PAD
        .decode_slice(encoded, &mut key)
        .map_err(|_| Error::InvalidInvite)?
        != key.len()
    {
        return Err(Error::InvalidInvite);
    }
    Ok(key)
}
