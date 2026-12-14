//! The key service of phones made before KeyMint: Keymaster 3.0, a hardware
//! service reached over the hardware driver. It does what KeyMint does with
//! a key the secure world wrapped, with calls laid out the older way: the
//! parameters go as a run of structures, an operation is a number rather
//! than an object, and the note a screen lock answers with goes among the
//! parameters, written out as the secure world wrote it.
//!
//! Android's keystore2 speaks to such a service through a layer that
//! marks every key blob it hands out with a prefix of its own; the secure
//! world knows nothing of it, so it is taken off before a blob goes there.

// The calls and answers serve the phone's own driver and the host tests.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

use crate::token::Token;
use anyhow::{bail, Context, Result};
use skyward_binder::hidl::{Answer, Message};

/// The service, as it registers with the directory of hardware services.
pub const HARDWARE_SERVICE: &str = "android.hardware.keymaster@3.0::IKeymasterDevice";
const INSTANCE: &str = "default";

/// The methods, numbered as the interface declares them.
const GET_HARDWARE_FEATURES: u32 = 1;
const GET_KEY_CHARACTERISTICS: u32 = 5;
const UPGRADE_KEY: u32 = 8;
const BEGIN: u32 = 12;
const UPDATE: u32 = 13;
const FINISH: u32 = 14;
const ABORT: u32 = 15;

/// A parameter is a tag, a number, and a run of bytes, in 32 bytes: the
/// number at 8 and the run's frame at 16. The key's characteristics are two
/// runs of parameters, the second's frame at 16.
const PARAMETER_BYTES: usize = 32;
const PARAMETER_VALUE: usize = 8;
const PARAMETER_BLOB: usize = 16;
const CHARACTERISTICS_BYTES: usize = 32;

/// What keystore2's layer puts in front of a key blob: seven letters, then
/// whether the key is the secure world's or one the layer made itself.
const COMPAT_MAGIC: &[u8; 7] = b"pKMblob";
const COMPAT_PREFIX: usize = 8;
const COMPAT_SECURE_WORLD: u8 = 0;
const COMPAT_SOFTWARE: u8 = 1;

/// The key service's way of saying the key was made under an older build of
/// the phone's own firmware and has to be renewed before it will be used.
pub const KEY_REQUIRES_UPGRADE: i32 = -62;

const PURPOSE_DECRYPT: u32 = 1;
const BLOCK_MODE_GCM: u64 = 32;
const PADDING_NONE: u64 = 1;

/// The tags, as KeyMint numbers them too.
const TAG_KIND: u32 = 0xF000_0000;
const KIND_ULONG: u32 = 0x5000_0000;
const KIND_ULONG_REP: u32 = 0xA000_0000;
const KIND_DATE: u32 = 0x6000_0000;
const KIND_BYTES: u32 = 0x9000_0000;
const KIND_BIGNUM: u32 = 0x8000_0000;
const TAG_BLOCK_MODE: u32 = 0x2000_0004;
const TAG_PADDING: u32 = 0x2000_0006;
const TAG_MAC_LENGTH: u32 = 0x3000_03EB;
const TAG_APPLICATION_ID: u32 = 0x9000_0259;
const TAG_NONCE: u32 = 0x9000_03E9;
const TAG_AUTH_TOKEN: u32 = 0x9000_03EA;

/// What the key service answered other than success, by its own number.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Refused(pub i32);

impl std::fmt::Display for Refused {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the key service answered with its error {}", self.0)
    }
}

impl std::error::Error for Refused {}

/// The number the key service refused with, where `e` is such a refusal.
pub fn refused_with(e: &anyhow::Error) -> Option<i32> {
    e.chain().find_map(|c| c.downcast_ref::<Refused>()).map(|r| r.0)
}

/// A key blob as the secure world knows it: with the prefix keystore2's
/// layer puts in front taken off, where it is there.
pub fn unprefixed(blob: &[u8]) -> Result<&[u8]> {
    if blob.len() < COMPAT_PREFIX || &blob[..COMPAT_MAGIC.len()] != COMPAT_MAGIC {
        return Ok(blob);
    }
    match blob[COMPAT_MAGIC.len()] {
        COMPAT_SECURE_WORLD => Ok(&blob[COMPAT_PREFIX..]),
        COMPAT_SOFTWARE => bail!("the key is one keystore2 made in software, which the secure world cannot use"),
        other => bail!("the key carries keystore2's prefix with the kind {other}, which Skyward does not know"),
    }
}

/// A parameter: its tag, its number, and its bytes.
struct Parameter {
    tag: u32,
    value: u64,
    blob: Vec<u8>,
}

impl Parameter {
    fn number(tag: u32, value: u64) -> Parameter {
        Parameter { tag, value, blob: Vec::new() }
    }

    fn bytes(tag: u32, blob: &[u8]) -> Parameter {
        Parameter { tag, value: 0, blob: blob.to_vec() }
    }
}

/// Write a run of parameters.
fn parameters(call: &mut Message, params: Vec<Parameter>) {
    let elements = params
        .into_iter()
        .map(|p| {
            let mut fixed = vec![0; PARAMETER_BYTES];
            fixed[0..4].copy_from_slice(&p.tag.to_le_bytes());
            fixed[PARAMETER_VALUE..PARAMETER_VALUE + 8].copy_from_slice(&p.value.to_le_bytes());
            (fixed, vec![(PARAMETER_BLOB, p.blob)])
        })
        .collect();
    call.structs(PARAMETER_BYTES, elements);
}

/// Read a run of parameters whose frame has been read, `count` long, as
/// tags and the number or length that came with each.
fn read_parameters(read: &mut Answer, count: usize) -> Result<Vec<(i32, i64)>> {
    let mut out = Vec::with_capacity(count);
    for (fixed, runs) in read.structs_counted(PARAMETER_BYTES, count, &[PARAMETER_BLOB])? {
        let tag = u32::from_le_bytes(fixed[0..4].try_into().expect("four bytes"));
        let value = u64::from_le_bytes(fixed[PARAMETER_VALUE..PARAMETER_VALUE + 8].try_into().expect("eight bytes"));
        let value = match tag & TAG_KIND {
            KIND_ULONG | KIND_ULONG_REP | KIND_DATE => value as i64,
            KIND_BYTES | KIND_BIGNUM => runs[0].len() as i64,
            _ => value as u32 as i32 as i64,
        };
        out.push((tag as i32, value));
    }
    Ok(out)
}

/// Step over a run of parameters, frame and all.
fn skip_parameters(read: &mut Answer) -> Result<()> {
    read.structs(PARAMETER_BYTES, &[PARAMETER_BLOB]).map(|_| ())
}

/// What the key service has to be told to use an AES-GCM key, as
/// [`crate::keymint`] tells KeyMint, with the note the screen lock gave
/// where the key is guarded by it.
fn gcm_parameters(app_id: &[u8], nonce: &[u8], note: Option<&Token>) -> Vec<Parameter> {
    let mut params = vec![
        Parameter::number(TAG_BLOCK_MODE, BLOCK_MODE_GCM),
        Parameter::number(TAG_PADDING, PADDING_NONE),
        Parameter::number(TAG_MAC_LENGTH, 128),
    ];
    if !app_id.is_empty() {
        params.push(Parameter::bytes(TAG_APPLICATION_ID, app_id));
    }
    params.push(Parameter::bytes(TAG_NONCE, nonce));
    if let Some(note) = note {
        params.push(Parameter::bytes(TAG_AUTH_TOKEN, &note.to_bytes()));
    }
    params
}

/// Whether the key service took the call, then whether it did what it was
/// asked: a refusal fails as the [`Refused`] it is.
fn answered(read: &mut Answer, what: &str) -> Result<()> {
    read.status().with_context(|| what.to_string())?;
    let error = read.i32().with_context(|| format!("{what}: read what the key service answered"))?;
    if error != 0 {
        return Err(anyhow::Error::new(Refused(error)).context(what.to_string()));
    }
    Ok(())
}

/// What the phone's key service says about itself.
pub struct Features {
    pub secure: bool,
    pub name: String,
    pub author: String,
}

#[cfg(target_os = "android")]
pub use device::Keymaster3;

#[cfg(target_os = "android")]
mod device {
    use super::*;
    use skyward_binder::driver::{Binder, Handle};

    /// The phone's key service of the older kind, as this program talks to
    /// it.
    pub struct Keymaster3<'a> {
        device: Handle<'a>,
    }

    impl<'a> Keymaster3<'a> {
        /// Reach the running key service through the hardware driver, or
        /// none where nothing has registered it.
        pub fn find(hardware: &'a Binder) -> Result<Option<Keymaster3<'a>>> {
            Ok(skyward_binder::hidl::find(hardware, HARDWARE_SERVICE, INSTANCE)?.map(|device| Keymaster3 { device }))
        }

        pub fn features(&self) -> Result<Features> {
            let reply = self.device.transact(GET_HARDWARE_FEATURES, &Message::call(HARDWARE_SERVICE)).context("ask the key service about itself")?;
            let mut read = Answer::new(reply.bytes());
            read.status().context("ask the key service about itself")?;
            let secure = read.bool()?;
            for _ in 0..4 {
                read.bool()?;
            }
            let text = |read: &mut Answer| -> Result<String> { Ok(String::from_utf8_lossy(read.bytes()?.trim_suffix(&[0])).into_owned()) };
            Ok(Features { secure, name: text(&mut read)?, author: text(&mut read)? })
        }

        /// What the key service says a key may be used for: each entry is a
        /// tag and the number or length that came with it, those the
        /// secure world enforces after those the service only says.
        pub fn authorizations(&self, key_blob: &[u8], app_id: &[u8]) -> Result<Vec<(i32, i64)>> {
            let mut call = Message::call(HARDWARE_SERVICE);
            call.bytes(unprefixed(key_blob)?);
            call.bytes(app_id);
            call.bytes(&[]);
            let what = "ask what the key may be used for";
            let reply = self.device.transact(GET_KEY_CHARACTERISTICS, &call).context(what)?;
            let mut read = Answer::new(reply.bytes());
            answered(&mut read, what)?;
            let characteristics = read.pointed_any().context("read the key's characteristics")?;
            if characteristics.len() < CHARACTERISTICS_BYTES {
                bail!("the key service answered {} bytes of characteristics", characteristics.len());
            }
            let count = |at: usize| u32::from_le_bytes(characteristics[at + 8..at + 12].try_into().expect("four bytes")) as usize;
            let (software, secure) = (count(0), count(16));
            let mut out = read_parameters(&mut read, software)?;
            out.extend(read_parameters(&mut read, secure)?);
            Ok(out)
        }

        /// Undo an AES-GCM encryption the key service did with `key_blob`,
        /// as [`crate::keymint::KeyMint::gcm_decrypt`] does.
        pub fn gcm_decrypt(&self, key_blob: &[u8], app_id: &[u8], nonce: &[u8], body: &[u8], note: Option<&Token>) -> Result<Vec<u8>> {
            let key_blob = unprefixed(key_blob)?;
            let operation = match self.begin(key_blob, app_id, nonce, note) {
                Ok(operation) => operation,
                Err(e) if refused_with(&e) == Some(KEY_REQUIRES_UPGRADE) => {
                    // As with KeyMint, the key is renewed for the firmware
                    // running now and the one on disk is left as it is.
                    let renewed = self.upgrade(key_blob, gcm_parameters(app_id, nonce, None)).context("renew the key for the firmware running now")?;
                    self.begin(&renewed, app_id, nonce, note)?
                }
                Err(e) => return Err(e),
            };
            let decrypted = (|| -> Result<Vec<u8>> {
                let mut out = Vec::new();
                let mut rest = body;
                while !rest.is_empty() {
                    let (taken, given) = self.update(operation, rest, note)?;
                    if taken == 0 {
                        bail!("the key service took none of the {} bytes left to decrypt", rest.len());
                    }
                    out.extend_from_slice(&given);
                    rest = &rest[taken.min(rest.len())..];
                }
                out.extend_from_slice(&self.finish(operation, note)?);
                Ok(out)
            })();
            if decrypted.is_err() {
                // An operation that failed part way is let go of, so the
                // secure world does not keep its room taken.
                let _ = self.abort(operation);
            }
            decrypted
        }

        /// Whether the secure world will unwrap the key at all, as
        /// [`crate::keymint::KeyMint::usable`] tells.
        pub fn usable(&self, key_blob: &[u8], app_id: &[u8]) -> Result<()> {
            let operation = self.begin(unprefixed(key_blob)?, app_id, &[0; 12], None)?;
            self.abort(operation)
        }

        fn begin(&self, key_blob: &[u8], app_id: &[u8], nonce: &[u8], note: Option<&Token>) -> Result<u64> {
            let mut call = Message::call(HARDWARE_SERVICE);
            call.u32(PURPOSE_DECRYPT);
            call.bytes(key_blob);
            parameters(&mut call, gcm_parameters(app_id, nonce, note));
            let what = "start a decryption";
            let reply = self.device.transact(BEGIN, &call).context(what)?;
            let mut read = Answer::new(reply.bytes());
            answered(&mut read, what)?;
            skip_parameters(&mut read).context("read the parameters the decryption came back with")?;
            read.u64().context("read which decryption the key service opened")
        }

        fn upgrade(&self, key_blob: &[u8], params: Vec<Parameter>) -> Result<Vec<u8>> {
            let mut call = Message::call(HARDWARE_SERVICE);
            call.bytes(key_blob);
            parameters(&mut call, params);
            let what = "renew the key";
            let reply = self.device.transact(UPGRADE_KEY, &call).context(what)?;
            let mut read = Answer::new(reply.bytes());
            answered(&mut read, what)?;
            Ok(read.bytes().context("read the renewed key")?.to_vec())
        }

        /// Feed the decryption, and give how much of `input` it took and
        /// what it gave back.
        fn update(&self, operation: u64, input: &[u8], note: Option<&Token>) -> Result<(usize, Vec<u8>)> {
            let mut call = Message::call(HARDWARE_SERVICE);
            call.u64(operation);
            parameters(&mut call, note.map(|n| vec![Parameter::bytes(TAG_AUTH_TOKEN, &n.to_bytes())]).unwrap_or_default());
            call.bytes(input);
            let what = "feed the decryption";
            let reply = self.device.transact(UPDATE, &call).context(what)?;
            let mut read = Answer::new(reply.bytes());
            answered(&mut read, what)?;
            let taken = read.u32().context("read how much the decryption took")? as usize;
            skip_parameters(&mut read)?;
            Ok((taken, read.bytes().context("read what the decryption gave back")?.to_vec()))
        }

        fn finish(&self, operation: u64, note: Option<&Token>) -> Result<Vec<u8>> {
            let mut call = Message::call(HARDWARE_SERVICE);
            call.u64(operation);
            parameters(&mut call, note.map(|n| vec![Parameter::bytes(TAG_AUTH_TOKEN, &n.to_bytes())]).unwrap_or_default());
            call.bytes(&[]);
            call.bytes(&[]);
            let what = "close the decryption, which is where a wrong key is refused";
            let reply = self.device.transact(FINISH, &call).context(what)?;
            let mut read = Answer::new(reply.bytes());
            answered(&mut read, what)?;
            skip_parameters(&mut read)?;
            Ok(read.bytes().context("read what the decryption ended with")?.to_vec())
        }

        fn abort(&self, operation: u64) -> Result<()> {
            let mut call = Message::call(HARDWARE_SERVICE);
            call.u64(operation);
            let what = "drop the decryption";
            let reply = self.device.transact(ABORT, &call).context(what)?;
            answered(&mut Answer::new(reply.bytes()), what)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keystore2s_prefix_comes_off_a_key_the_secure_world_made() {
        let mut blob = b"pKMblob\0".to_vec();
        blob.extend_from_slice(b"DKMK1234");
        assert_eq!(unprefixed(&blob).unwrap(), b"DKMK1234");
        assert_eq!(unprefixed(b"DKMK1234").unwrap(), b"DKMK1234", "a blob without it is the secure world's as it is");
        blob[7] = COMPAT_SOFTWARE;
        assert!(unprefixed(&blob).is_err(), "a key made in software is not the secure world's");
        blob[7] = 9;
        assert!(unprefixed(&blob).is_err());
    }

    #[test]
    fn a_gcm_key_is_named_with_what_it_is_bound_to_and_the_note_where_there_is_one() {
        let tags = |p: &[Parameter]| p.iter().map(|p| p.tag).collect::<Vec<_>>();
        let plain = gcm_parameters(&[], &[1; 12], None);
        assert_eq!(tags(&plain), [TAG_BLOCK_MODE, TAG_PADDING, TAG_MAC_LENGTH, TAG_NONCE], "an empty binding is not named");
        let note = Token { challenge: 0, user: 1, authenticator: 2, kind: 1, when: 3, mac: vec![0; 32] };
        let bound = gcm_parameters(b"app", &[1; 12], Some(&note));
        assert_eq!(tags(&bound), [TAG_BLOCK_MODE, TAG_PADDING, TAG_MAC_LENGTH, TAG_APPLICATION_ID, TAG_NONCE, TAG_AUTH_TOKEN]);
        assert_eq!(bound[5].blob.len(), 69, "the note goes whole, as the secure world wrote it");
    }

    #[test]
    fn a_refusal_is_told_apart_by_its_number() {
        let e = anyhow::Error::new(Refused(KEY_REQUIRES_UPGRADE)).context("start a decryption");
        assert_eq!(refused_with(&e), Some(KEY_REQUIRES_UPGRADE));
        assert_eq!(refused_with(&anyhow::anyhow!("other")), None);
    }
}
