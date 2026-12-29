//! The editor, outbox and session protocol share the same bounded attachments.
use std::sync::Arc;

use minicbor::{Decode, Encode};

use super::{MAX_FILE_BYTES, MAX_IMAGE_BYTES, VOICE_PART_BYTES};

#[derive(Clone, Eq, PartialEq, Encode, Decode)]
pub enum Upload {
    #[n(0)]
    Image(#[cbor(n(0), decode_with = "decode_image")] ImageAttachment),
    #[n(1)]
    File(#[cbor(n(0), decode_with = "decode_file")] FileUpload),
}

// A saved upload and a peer request must meet the same constraints.
fn decode_image<C>(
    decoder: &mut minicbor::Decoder<'_>,
    ctx: &mut C,
) -> Result<ImageAttachment, minicbor::decode::Error> {
    let image: ImageAttachment = decoder.decode_with(ctx)?;
    if !valid_jpeg(image.bytes()) {
        return Err(minicbor::decode::Error::message("invalid JPEG"));
    }
    Ok(image)
}

fn decode_file<C>(
    decoder: &mut minicbor::Decoder<'_>,
    ctx: &mut C,
) -> Result<FileUpload, minicbor::decode::Error> {
    let file: FileUpload = decoder.decode_with(ctx)?;
    if file.name.chars().count() > 128 || (file.inline && !file.can_inline()) {
        return Err(minicbor::decode::Error::message("invalid file attachment"));
    }
    Ok(file)
}

// Check counts and byte lengths before allocating from a peer's frame.
pub(super) fn decode_attachments<'b, C>(
    decoder: &mut minicbor::Decoder<'b>,
    ctx: &mut C,
) -> Result<Vec<Upload>, minicbor::decode::Error> {
    let Some(count @ 0..=2) = decoder.array()? else {
        return Err(minicbor::decode::Error::message("invalid attachment count"));
    };
    (0..count).map(|_| decoder.decode_with(ctx)).collect()
}

pub(super) fn decode_voice<C>(
    decoder: &mut minicbor::Decoder<'_>,
    _: &mut C,
) -> Result<Vec<u8>, minicbor::decode::Error> {
    let bytes = decoder.bytes()?;
    if bytes.len() > VOICE_PART_BYTES {
        return Err(minicbor::decode::Error::message("voice part too large"));
    }
    Ok(bytes.to_vec())
}

#[derive(Clone, Eq, PartialEq, Encode, Decode)]
pub struct FileUpload {
    #[n(0)]
    name: String,
    #[n(1)]
    data: Payload<MAX_FILE_BYTES>,
    #[n(2)]
    inline: bool,
}

#[derive(Clone, Eq, PartialEq, Encode, Decode)]
pub struct ImageAttachment {
    #[n(0)]
    data: Payload<MAX_IMAGE_BYTES>,
    #[n(1)]
    inline: bool,
}

// The outbox and the editor often own the same attachment. Check the bound
// on the borrowed slice before allocating a second copy of the input frame.
#[derive(Clone, Eq, PartialEq)]
struct Payload<const LIMIT: usize>(Arc<[u8]>);

impl<C, const LIMIT: usize> Encode<C> for Payload<LIMIT> {
    fn encode<W: minicbor::encode::Write>(
        &self,
        encoder: &mut minicbor::Encoder<W>,
        _: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        encoder.bytes(&self.0)?;
        Ok(())
    }
}

impl<'b, C, const LIMIT: usize> Decode<'b, C> for Payload<LIMIT> {
    fn decode(
        decoder: &mut minicbor::Decoder<'b>,
        _: &mut C,
    ) -> Result<Self, minicbor::decode::Error> {
        let bytes = decoder.bytes()?;
        if bytes.len() > LIMIT {
            return Err(minicbor::decode::Error::message("attachment too large"));
        }
        Ok(Self(bytes.into()))
    }
}

impl FileUpload {
    pub fn new(name: &str, bytes: &[u8]) -> Option<Self> {
        (bytes.len() <= MAX_FILE_BYTES).then(|| Self {
            name: name.chars().take(128).collect(),
            data: Payload(bytes.into()),
            inline: false,
        })
    }

    fn can_inline(&self) -> bool {
        !self.bytes().contains(&0) && std::str::from_utf8(self.bytes()).is_ok()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn bytes(&self) -> &[u8] {
        &self.data.0
    }
}

impl ImageAttachment {
    pub fn jpeg(bytes: &[u8]) -> Option<Self> {
        (bytes.len() <= MAX_IMAGE_BYTES && valid_jpeg(bytes)).then(|| Self {
            data: Payload(bytes.into()),
            inline: false,
        })
    }

    pub fn bytes(&self) -> &[u8] {
        &self.data.0
    }
}

fn valid_jpeg(bytes: &[u8]) -> bool {
    bytes.len() >= 4 && bytes.starts_with(&[0xff, 0xd8]) && bytes.ends_with(&[0xff, 0xd9])
}

impl Upload {
    pub fn inline(&self) -> bool {
        match self {
            Self::Image(image) => image.inline,
            Self::File(file) => file.inline,
        }
    }

    pub fn can_inline(&self) -> bool {
        match self {
            Self::Image(_) => true,
            Self::File(file) => file.can_inline(),
        }
    }

    pub fn toggle_inline(&mut self) -> bool {
        if !self.can_inline() {
            return false;
        }
        let inline = match self {
            Self::Image(image) => &mut image.inline,
            Self::File(file) => &mut file.inline,
        };
        *inline = !*inline;
        true
    }
}

#[cfg(test)]
#[path = "upload_tests.rs"]
mod tests;
