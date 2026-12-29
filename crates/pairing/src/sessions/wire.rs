//! The TLS application protocol selects a compatible session schema. Keep
//! indexes stable. New optional fields may be ignored, new behavior must use
//! a new operation. Incompatible required-field changes need a new ALPN.

use iroh::{
    Endpoint, EndpointAddr,
    endpoint::{ConnectOptions, Connection},
};
use minicbor::{Decode, Decoder, Encode};

use super::{
    DeviceId, Error, IO_TIMEOUT, MAX_ATTACHMENTS_REQUEST_BYTES, MAX_RESPONSE_BYTES, MachineKey,
    RemoteRequest, RemoteResponse, Request, Response,
};

pub(crate) const ALPN: &[u8] = b"farcaster/sessions/3";
pub(crate) const LEGACY_ALPN: &[u8] = b"farcaster/sessions/2";
// Installed v2 clients can display only a JSON rejection. Never decode or
// execute an operation on a connection that negotiated this protocol.
pub(super) const LEGACY_REJECTION: &[u8] =
    br#"{"Rejected":"Update Farcaster on this device to connect to the paired desktop."}"#;

#[derive(Clone, Copy, Debug, Eq, PartialEq, Encode, Decode, thiserror::Error)]
pub enum Update {
    #[n(0)]
    #[error("Update Farcaster on this device to connect to the paired desktop.")]
    Client,
    #[n(1)]
    #[error("Update Farcaster on the paired desktop to connect.")]
    Server,
    #[n(2)]
    #[error("Update Farcaster on the paired desktop to use this feature.")]
    ServerForFeature,
    #[n(3)]
    #[error("Update Farcaster on this device to use this feature.")]
    ClientForFeature,
}

impl Update {
    pub fn on_server(self) -> bool {
        matches!(self, Self::Server | Self::ServerForFeature)
    }

    pub fn blocks_connection(self) -> bool {
        matches!(self, Self::Client | Self::Server)
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Encode, Decode, thiserror::Error)]
pub enum Rejection {
    #[n(0)]
    #[error("{0}")]
    Message(#[n(0)] String),
    #[n(1)]
    #[error("This session is no longer available.")]
    SessionMissing,
    #[n(2)]
    #[error("This message has already been submitted.")]
    AlreadySubmitted,
    #[n(3)]
    #[error("Delivery is unknown. Check the transcript before sending again.")]
    DeliveryUnknown,
    #[n(4)]
    #[error("The desktop did not finish the request in time.")]
    TimedOut,
    #[n(5)]
    #[error("The paired device could not read this request.")]
    InvalidRequest,
    #[n(6)]
    #[error("The data exceeds the paired device's size limit.")]
    TooLarge,
    #[n(7)]
    #[error("The paired device does not support this request.")]
    Unsupported,
}

impl Rejection {
    pub fn delivery_uncertain(&self) -> bool {
        matches!(
            self,
            Self::AlreadySubmitted | Self::DeliveryUnknown | Self::TimedOut
        )
    }
}

impl From<String> for Rejection {
    fn from(message: String) -> Self {
        Self::Message(message)
    }
}

impl From<&str> for Rejection {
    fn from(message: &str) -> Self {
        Self::Message(message.to_owned())
    }
}

pub(super) async fn connect(
    endpoint: &Endpoint,
    target: &EndpointAddr,
) -> Result<Connection, Error> {
    let options = ConnectOptions::new().with_additional_alpns(vec![LEGACY_ALPN.to_vec()]);
    let connection = tokio::time::timeout(IO_TIMEOUT, async {
        endpoint
            .connect_with_opts(target.clone(), ALPN, options)
            .await
            .map_err(|_| Error::Connection)?
            .await
            .map_err(|_| Error::Connection)
    })
    .await
    .map_err(|_| Error::Timeout)??;
    match connection.alpn() {
        ALPN => Ok(connection),
        LEGACY_ALPN => {
            connection.close(0u32.into(), b"incompatible session protocol");
            Err(Error::Incompatible(Update::Server))
        }
        _ => Err(Error::Protocol),
    }
}

// Only local keys cross the wire. The QUIC connection supplies their owner,
// including for nested fields such as both sides of a sidebar move.
impl<T: Encode<()>> Encode<DeviceId> for MachineKey<T> {
    fn encode<W: minicbor::encode::Write>(
        &self,
        encoder: &mut minicbor::Encoder<W>,
        machine: &mut DeviceId,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        if self.machine != *machine {
            return Err(minicbor::encode::Error::message(
                "key belongs to another machine",
            ));
        }
        encoder.encode(&self.local)?;
        Ok(())
    }
}

impl<'b, T: Decode<'b, ()>> Decode<'b, DeviceId> for MachineKey<T> {
    fn decode(
        decoder: &mut Decoder<'b>,
        machine: &mut DeviceId,
    ) -> Result<Self, minicbor::decode::Error> {
        Ok(Self::new(*machine, decoder.decode()?))
    }
}

pub(super) fn encode_remote(
    mut machine: DeviceId,
    request: &RemoteRequest,
) -> Result<Vec<u8>, Error> {
    let bytes = minicbor::to_vec_with(request, &mut machine).map_err(|_| Error::Protocol)?;
    request
        .validate(bytes.len(), |id| id.local)
        .map_err(|_| Error::Protocol)?;
    Ok(bytes)
}

pub(super) fn decode_request(bytes: &[u8]) -> Result<Request, Rejection> {
    if bytes.len() > MAX_ATTACHMENTS_REQUEST_BYTES {
        return Err(Rejection::TooLarge);
    }
    let request: Request = message(bytes, &mut ())?;
    request.validate(bytes.len(), |id| *id)?;
    Ok(request)
}

// Decode exactly one complete message. An unknown operation in a well-formed
// envelope is distinct from a truncated, malformed or oversized stream.
fn message<'b, C, T: Decode<'b, C>>(bytes: &'b [u8], context: &mut C) -> Result<T, Rejection> {
    let mut header = Decoder::new(bytes);
    if !matches!(header.array(), Ok(Some(2))) || !variant_header(&mut header) {
        return Err(Rejection::InvalidRequest);
    }
    let mut decoder = Decoder::new(bytes);
    match decoder.decode_with(context) {
        Ok(value) if decoder.position() == bytes.len() => Ok(value),
        Err(error) if error.is_unknown_variant() => {
            // Derive reports the tag's position, including for a required
            // nested operation. A future tag still has the same envelope.
            let mut check = Decoder::new(bytes);
            if let Some(tag) = error.position().and_then(|pos| bytes.get(pos..))
                && variant_header(&mut Decoder::new(tag))
                && check.skip().is_ok()
                && check.position() == bytes.len()
            {
                return Err(Rejection::Unsupported);
            }
            Err(Rejection::InvalidRequest)
        }
        _ => Err(Rejection::InvalidRequest),
    }
}

fn variant_header(decoder: &mut Decoder<'_>) -> bool {
    decoder.u32().is_ok() && matches!(decoder.array(), Ok(Some(_)))
}

// Uncompressed messages are CBOR arrays. Zero cannot begin such an array.
// A compressed frame carries its exact decoded length as a big-endian
// u32. That bounds the single output allocation and lets us require EOF.
const DEFLATE: u8 = 0;
const FRAME_OVERHEAD: usize = 1 + size_of::<u32>();

fn inflate(frame: &[u8]) -> Result<Vec<u8>, Error> {
    use miniz_oxide::inflate::{
        TINFLStatus,
        core::{DecompressorOxide, decompress, inflate_flags},
    };
    let (length, compressed) = frame.split_first_chunk::<4>().ok_or(Error::Protocol)?;
    let size = u32::from_be_bytes(*length) as usize;
    if size == 0 || size > MAX_RESPONSE_BYTES {
        return Err(Error::Protocol);
    }
    let mut bytes = vec![0; size];
    let (status, consumed, produced) = decompress(
        &mut Box::<DecompressorOxide>::default(),
        compressed,
        &mut bytes,
        0,
        inflate_flags::TINFL_FLAG_USING_NON_WRAPPING_OUTPUT_BUF,
    );
    if status != TINFLStatus::Done || consumed != compressed.len() || produced != size {
        return Err(Error::Protocol);
    }
    Ok(bytes)
}

pub(super) fn decode_remote(mut machine: DeviceId, bytes: &[u8]) -> Result<RemoteResponse, Error> {
    response(bytes, &mut machine)
}

#[cfg(test)]
pub(super) fn decode_response(bytes: &[u8]) -> Result<Response, Error> {
    response(bytes, &mut ())
}

fn response<C, T: for<'b> Decode<'b, C>>(bytes: &[u8], context: &mut C) -> Result<T, Error> {
    if bytes.len() > MAX_RESPONSE_BYTES {
        return Err(Error::Protocol);
    }
    let expanded;
    let payload = if let Some(frame) = bytes.strip_prefix(&[DEFLATE]) {
        expanded = inflate(frame)?;
        expanded.as_slice()
    } else {
        bytes
    };
    message(payload, context).map_err(|why| match why {
        Rejection::Unsupported => Error::Incompatible(Update::ClientForFeature),
        _ => Error::Protocol,
    })
}

pub(super) fn encode_response(response: &Response) -> Vec<u8> {
    let bytes = match minicbor::to_vec(response) {
        Ok(frame) if frame.len() <= MAX_RESPONSE_BYTES => frame,
        _ => {
            return minicbor::to_vec(Response::Rejected(Rejection::TooLarge))
                .expect("fixed rejection encodes to a Vec");
        }
    };
    let compress = match response {
        Response::TranscriptDelta(_) => bytes.len() >= 160,
        Response::Transcript { .. } => bytes.len() >= 512,
        Response::Catalog { .. } => bytes.len() >= 4096,
        _ => false,
    };
    if compress {
        let mut frame = miniz_oxide::deflate::compress_to_vec(&bytes, 1);
        if frame.len() + FRAME_OVERHEAD < bytes.len() {
            frame.splice(
                ..0,
                std::iter::once(DEFLATE).chain((bytes.len() as u32).to_be_bytes()),
            );
            return frame;
        }
    }
    bytes
}

#[cfg(test)]
#[path = "wire_tests.rs"]
mod tests;
