//! The bridge between `xyz.ekido.app.Core` (Kotlin) and the shared Rust core. Each function does one thing and answers null
//! when it can't, so nothing in here can crash the app.

use std::{fs::File, io::BufReader};

use ekido_devices_core::{files, signing::Identity};
use jni::{
    objects::{JByteArray, JClass, JString},
    sys::{jboolean, jbyteArray, jlong, jstring},
    JNIEnv,
};

fn identity(env: &JNIEnv, seed: &JByteArray) -> Option<Identity> {
    let seed: [u8; 32] = env.convert_byte_array(seed).ok()?.try_into().ok()?;
    Some(Identity::from_seed(&seed))
}

fn text(env: &JNIEnv, value: Option<String>) -> jstring {
    value
        .and_then(|v| env.new_string(v).ok())
        .map_or(std::ptr::null_mut(), JString::into_raw)
}

/// 32 random bytes. The app encrypts them with a key from the Android Keystore before it writes them down.
#[no_mangle]
pub extern "system" fn Java_xyz_ekido_app_Core_newSeed(env: JNIEnv, _: JClass) -> jbyteArray {
    Identity::create()
        .ok()
        .and_then(|me| env.byte_array_from_slice(&me.seed()).ok())
        .map_or(std::ptr::null_mut(), JByteArray::into_raw)
}

#[no_mangle]
pub extern "system" fn Java_xyz_ekido_app_Core_publicKey(
    env: JNIEnv,
    _: JClass,
    seed: JByteArray,
) -> jstring {
    let key = identity(&env, &seed).map(|me| me.public_key());
    text(&env, key)
}

/// The nonce and the signature, with a space between them.
#[no_mangle]
pub extern "system" fn Java_xyz_ekido_app_Core_sign(
    mut env: JNIEnv,
    _: JClass,
    seed: JByteArray,
    method: JString,
    path: JString,
    time: jlong,
    body: JByteArray,
) -> jstring {
    let signed = (|| {
        let me = identity(&env, &seed)?;
        let method: String = env.get_string(&method).ok()?.into();
        let path: String = env.get_string(&path).ok()?.into();
        let body = env.convert_byte_array(&body).ok()?;
        let signed = me.sign(&method, &path, time, &body).ok()?;
        Some(format!("{} {}", signed.nonce, signed.signature))
    })();
    text(&env, signed)
}

/// Whether a downloaded model is exactly the file the server named.
#[no_mangle]
pub extern "system" fn Java_xyz_ekido_app_Core_fileMatches(
    mut env: JNIEnv,
    _: JClass,
    path: JString,
    sha256: JString,
    bytes: jlong,
) -> jboolean {
    let matches = (|| {
        let path: String = env.get_string(&path).ok()?.into();
        let sha256: String = env.get_string(&sha256).ok()?.into();
        let file = BufReader::new(File::open(path).ok()?);
        files::matches(file, &sha256, u64::try_from(bytes).ok()?).ok()
    })();
    jboolean::from(matches.unwrap_or(false))
}
