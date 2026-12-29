//! One typed CBOR value per file. Replace the file only after the write succeeds.
use std::{
    fs,
    io::{self, Write as _},
    path::Path,
};

use minicbor::{Decode, Encode, encode::write::Writer};

pub fn read<T: for<'b> Decode<'b, ()>>(path: &Path) -> io::Result<Option<T>> {
    let bytes = match fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(error),
    };
    decode(&bytes).map(Some)
}

pub fn decode<'b, T: Decode<'b, ()>>(bytes: &'b [u8]) -> io::Result<T> {
    let mut decoder = minicbor::Decoder::new(bytes);
    let value = decoder
        .decode()
        .map_err(|error| io::Error::new(io::ErrorKind::InvalidData, error))?;
    if decoder.position() != bytes.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "trailing data in saved record",
        ));
    }
    Ok(value)
}

pub fn remove(path: &Path) -> io::Result<()> {
    match fs::remove_file(path) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        result => result,
    }
}

pub fn write(path: &Path, value: &(impl Encode<()> + ?Sized)) -> io::Result<()> {
    replace(path, value, false)
}

pub fn write_synced(path: &Path, value: &(impl Encode<()> + ?Sized)) -> io::Result<()> {
    replace(path, value, true)
}

fn replace(path: &Path, value: &(impl Encode<()> + ?Sized), sync: bool) -> io::Result<()> {
    let directory = path.parent().ok_or(io::ErrorKind::InvalidInput)?;
    let mut temporary = tempfile::NamedTempFile::new_in(directory)?;
    {
        let mut writer = io::BufWriter::new(&mut temporary);
        minicbor::encode(value, Writer::new(&mut writer)).map_err(io::Error::other)?;
        writer.flush()?;
    }
    if sync {
        temporary.as_file().sync_all()?;
    }
    temporary.persist(path)?;
    Ok(())
}

pub mod device_id {
    use crate::DeviceId;

    pub fn encode<C, W: minicbor::encode::Write>(
        id: &DeviceId,
        encoder: &mut minicbor::Encoder<W>,
        _: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        encoder.bytes(id.as_bytes())?;
        Ok(())
    }

    pub fn decode<C>(
        decoder: &mut minicbor::Decoder<'_>,
        _: &mut C,
    ) -> Result<DeviceId, minicbor::decode::Error> {
        let invalid = || minicbor::decode::Error::message("invalid device ID");
        let bytes = decoder.bytes()?.try_into().map_err(|_| invalid())?;
        DeviceId::from_bytes(bytes).map_err(|_| invalid())
    }

    pub mod optional {
        use super::DeviceId;

        pub fn encode<C, W: minicbor::encode::Write>(
            id: &Option<DeviceId>,
            encoder: &mut minicbor::Encoder<W>,
            ctx: &mut C,
        ) -> Result<(), minicbor::encode::Error<W::Error>> {
            match id {
                Some(id) => super::encode(id, encoder, ctx),
                None => encoder.null().map(|_| ()),
            }
        }

        pub fn decode<C>(
            decoder: &mut minicbor::Decoder<'_>,
            ctx: &mut C,
        ) -> Result<Option<DeviceId>, minicbor::decode::Error> {
            if decoder.datatype()? == minicbor::data::Type::Null {
                decoder.null()?;
                Ok(None)
            } else {
                super::decode(decoder, ctx).map(Some)
            }
        }
    }
}

// Unlike a QUIC connection, a saved record has no implicit owner.
pub mod session_id {
    use crate::{DeviceId, sessions::MachineSessionId};
    use minicbor::{Decode, Decoder, Encode, Encoder, encode::Write};

    #[derive(Encode, Decode)]
    struct Saved(
        #[cbor(n(0), with = "super::device_id")] DeviceId,
        #[n(1)] i64,
    );

    pub fn encode<C, W: Write>(
        id: &MachineSessionId,
        encoder: &mut Encoder<W>,
        ctx: &mut C,
    ) -> Result<(), minicbor::encode::Error<W::Error>> {
        Saved(id.machine, id.local).encode(encoder, ctx)
    }

    pub fn decode<C>(
        decoder: &mut Decoder<'_>,
        ctx: &mut C,
    ) -> Result<MachineSessionId, minicbor::decode::Error> {
        let Saved(machine, local) = Saved::decode(decoder, ctx)?;
        Ok(MachineSessionId::new(machine, local))
    }

    pub mod optional {
        use super::*;

        pub fn encode<C, W: Write>(
            id: &Option<MachineSessionId>,
            encoder: &mut Encoder<W>,
            ctx: &mut C,
        ) -> Result<(), minicbor::encode::Error<W::Error>> {
            id.map(|id| Saved(id.machine, id.local))
                .encode(encoder, ctx)
        }

        pub fn decode<C>(
            decoder: &mut Decoder<'_>,
            ctx: &mut C,
        ) -> Result<Option<MachineSessionId>, minicbor::decode::Error> {
            Ok(Option::<Saved>::decode(decoder, ctx)?
                .map(|Saved(machine, local)| MachineSessionId::new(machine, local)))
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
#[path = "storage_tests.rs"]
mod tests;
