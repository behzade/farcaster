use jni::{
    EnvUnowned,
    errors::LogErrorAndDefault,
    objects::{JClass, JObject},
    refs::Reference as _,
    sys::jboolean,
};
use std::sync::OnceLock;

// The JVM resolves this symbol, and iroh requires raw JNI handles.
#[allow(unsafe_code)]
#[unsafe(no_mangle)]
extern "system" fn Java_io_github_behzade_farcaster_mobile_AndroidDns_initialize<'local>(
    mut env: EnvUnowned<'local>,
    _class: JClass<'local>,
    application: JObject<'local>,
) -> jboolean {
    static INITIALIZED: OnceLock<()> = OnceLock::new();
    env.with_env(|env| -> jni::errors::Result<jboolean> {
        if application.is_null() {
            return Ok(false);
        }
        if INITIALIZED.get().is_none() {
            let vm = env.get_java_vm()?;
            let application = env.new_global_ref(&application)?;
            INITIALIZED.get_or_init(|| {
                // iroh keeps these pointers for the lifetime of the Android process.
                unsafe {
                    farcaster_pairing::install_android_jni_context(
                        vm.get_raw().cast(),
                        application.into_raw().cast(),
                    );
                }
            });
        }
        Ok(true)
    })
    .resolve::<LogErrorAndDefault>()
}
