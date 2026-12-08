pub fn decode<'local>(
    mut env: ::jni::EnvUnowned<'local>,
    frame: ::jni::objects::JByteArray<'local>,
    width: i32,
    height: i32,
) -> ::jni::objects::JString<'local> {
    use ::jni::objects::JString;
    use std::cell::RefCell;

    thread_local! {
        static QR_DECODER: RefCell<quircs::Quirc> = RefCell::default();
    }

    env.with_env(|env| -> ::jni::errors::Result<JString<'local>> {
        if width <= 0 || height <= 0 || i64::from(width) * i64::from(height) > 1280 * 960 {
            return Ok(JString::default());
        }
        let bytes = env.convert_byte_array(&frame)?;
        let Some(luma) = bytes.get(..width as usize * height as usize) else {
            return Ok(JString::default());
        };
        let uri = QR_DECODER.with_borrow_mut(|decoder| {
            decoder
                .identify(width as usize, height as usize, luma)
                .filter_map(|code| code.ok()?.decode().ok())
                .filter_map(|decoded| String::from_utf8(decoded.payload).ok())
                .find(|text| farcaster_pairing::Invite::from_uri(text).is_ok())
        });
        match uri {
            Some(uri) => env.new_string(uri),
            None => Ok(JString::default()),
        }
    })
    .resolve::<::jni::errors::LogErrorAndDefault>()
}

#[cfg(feature = "bindings")]
// The JVM resolves this native method by its exported symbol.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_behzade_farcaster_mobile_PairingScannerActivity_nativeDecodePairingQr<
    'local,
>(
    env: ::jni::EnvUnowned<'local>,
    _class: ::jni::objects::JClass<'local>,
    frame: ::jni::objects::JByteArray<'local>,
    width: i32,
    height: i32,
) -> ::jni::objects::JString<'local> {
    decode(env, frame, width, height)
}
