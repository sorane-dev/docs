// SPDX-License-Identifier: AGPL-3.0-only

//! Card evidence envelope protected by the result of a Passkey PRF evaluation.
//! Version 1 remains readable through the original password-based path.

use ring::{aead, hkdf};
use zeroize::Zeroizing;

use super::{MAX_EVIDENCE_BYTES, PASSKEY_EVIDENCE_HEADER as HEADER, Record, random};
pub(crate) const RP_ID: &str = "docs.sorane.dev";
const MAX_CREDENTIAL_ID: usize = 1024;
const SALT_LEN: usize = 32;
const NONCE_LEN: usize = 12;
const WRAPPED_KEY_LEN: usize = 32 + 16;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct Binding {
    pub credential_id: Vec<u8>,
    pub salt: [u8; SALT_LEN],
}

impl Binding {
    pub fn new(credential_id: Vec<u8>) -> Result<Self, String> {
        check_id_length(credential_id.len())?;
        Ok(Self {
            credential_id,
            salt: random()?,
        })
    }
}

fn check_id_length(len: usize) -> Result<(), String> {
    if !(1..=MAX_CREDENTIAL_ID).contains(&len) {
        return Err("Invalid Passkey credential identifier".into());
    }
    Ok(())
}

struct Envelope<'a> {
    binding: Binding,
    aad: &'a [u8],
    wrap_nonce: &'a [u8],
    content_nonce: &'a [u8],
    wrapped: &'a [u8],
    content: &'a [u8],
}

fn parse(bytes: &[u8]) -> Result<Envelope<'_>, String> {
    let malformed = || "Invalid Passkey evidence envelope".to_string();
    if !bytes.starts_with(HEADER) || bytes.len() > MAX_EVIDENCE_BYTES {
        return Err(malformed());
    }
    let id_len =
        u16::from_be_bytes(bytes.get(8..10).ok_or_else(malformed)?.try_into().unwrap()) as usize;
    check_id_length(id_len)?;
    let id_end = 10 + id_len;
    let salt_end = id_end + SALT_LEN;
    let wrap_end = salt_end + NONCE_LEN;
    let nonce_end = wrap_end + NONCE_LEN;
    let key_end = nonce_end + WRAPPED_KEY_LEN;
    if bytes.len() <= key_end + 16 {
        return Err(malformed());
    }
    Ok(Envelope {
        binding: Binding {
            credential_id: bytes[10..id_end].to_vec(),
            salt: bytes[id_end..salt_end].try_into().unwrap(),
        },
        aad: &bytes[..salt_end],
        wrap_nonce: &bytes[salt_end..wrap_end],
        content_nonce: &bytes[wrap_end..nonce_end],
        wrapped: &bytes[nonce_end..key_end],
        content: &bytes[key_end..],
    })
}

pub(crate) fn binding(bytes: &[u8]) -> Result<Binding, String> {
    Ok(parse(bytes)?.binding)
}

fn aead_key(secret: &[u8]) -> Result<aead::LessSafeKey, String> {
    aead::UnboundKey::new(&aead::AES_256_GCM, secret)
        .map(aead::LessSafeKey::new)
        .map_err(|_| "Invalid card encryption key".into())
}

fn wrapping_key(binding: &Binding, prf: &[u8; 32]) -> Result<aead::LessSafeKey, String> {
    let secret = hkdf::Salt::new(hkdf::HKDF_SHA256, &binding.salt).extract(prf);
    let info = [
        b"Sorane Docs card evidence v2/".as_slice(),
        RP_ID.as_bytes(),
        &binding.credential_id,
    ];
    let expanded = secret
        .expand(&info, &aead::AES_256_GCM)
        .map_err(|_| "Could not derive evidence wrapping key")?;
    let mut key = Zeroizing::new([0; 32]);
    expanded
        .fill(&mut *key)
        .map_err(|_| "Could not derive evidence wrapping key")?;
    aead_key(&*key)
}

pub(super) fn seal(record: &Record, binding: &Binding, prf: &[u8; 32]) -> Result<Vec<u8>, String> {
    check_id_length(binding.credential_id.len())?;
    let mut envelope = HEADER.to_vec();
    envelope.extend_from_slice(&(binding.credential_id.len() as u16).to_be_bytes());
    envelope.extend_from_slice(&binding.credential_id);
    envelope.extend_from_slice(&binding.salt);

    let data_key = Zeroizing::new(random::<32>()?);
    let mut wrapped = Zeroizing::new(data_key.to_vec());
    let wrap_nonce = random::<NONCE_LEN>()?;
    wrapping_key(binding, prf)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(wrap_nonce),
            aead::Aad::from(&envelope),
            &mut *wrapped,
        )
        .map_err(|_| "Could not wrap evidence key")?;
    let content_nonce = random::<NONCE_LEN>()?;
    envelope.extend_from_slice(&wrap_nonce);
    envelope.extend_from_slice(&content_nonce);
    envelope.extend_from_slice(&wrapped);

    let mut content = Zeroizing::new(
        serde_json::to_vec(record).map_err(|_| "Could not serialize card evidence")?,
    );
    if envelope.len() + content.len() + 16 > MAX_EVIDENCE_BYTES {
        return Err("Card evidence exceeds the supported file size".into());
    }
    aead_key(&*data_key)?
        .seal_in_place_append_tag(
            aead::Nonce::assume_unique_for_key(content_nonce),
            aead::Aad::from(&envelope),
            &mut *content,
        )
        .map_err(|_| "Could not encrypt card evidence")?;
    envelope.extend_from_slice(&content);
    Ok(envelope)
}

pub(super) fn open(bytes: &[u8], binding: &Binding, prf: &[u8; 32]) -> Result<Record, String> {
    let envelope = parse(bytes)?;
    if envelope.binding != *binding {
        return Err("The evidence file changed while waiting for the Passkey".into());
    }
    let nonce = |bytes: &[u8]| {
        aead::Nonce::try_assume_unique_for_key(bytes).map_err(|_| "Invalid evidence nonce")
    };
    let mut wrapped = Zeroizing::new(envelope.wrapped.to_vec());
    let key = wrapping_key(binding, prf)?
        .open_in_place(
            nonce(envelope.wrap_nonce)?,
            aead::Aad::from(envelope.aad),
            &mut wrapped,
        )
        .map_err(|_| "The Passkey could not unlock this evidence")?;
    let mut content = Zeroizing::new(envelope.content.to_vec());
    let plaintext = aead_key(key)?
        .open_in_place(
            nonce(envelope.content_nonce)?,
            aead::Aad::from(&bytes[..bytes.len() - envelope.content.len()]),
            &mut content,
        )
        .map_err(|_| "Damaged Passkey evidence")?;
    serde_json::from_slice(plaintext).map_err(|_| "Invalid card evidence contents".into())
}

#[cfg(target_os = "macos")]
pub(crate) mod mac {
    use std::ffi::{CStr, c_char, c_void};
    use std::path::PathBuf;

    use futures::channel::oneshot;
    use zeroize::Zeroizing;

    use super::{Binding, MAX_CREDENTIAL_ID, RP_ID, check_id_length, random};

    type Output = (Vec<u8>, Option<Zeroizing<[u8; 32]>>);
    type Sender = oneshot::Sender<Result<Output, String>>;

    unsafe extern "C" {
        fn docs_card_passkey(
            rp_id: *const c_char,
            challenge: *const u8,
            salt: *const u8,
            user: *const u8,
            credential: *const u8,
            credential_len: usize,
            context: *mut c_void,
            finished: unsafe extern "C" fn(
                *mut c_void,
                *const u8,
                usize,
                *const u8,
                usize,
                *const c_char,
            ),
        );
    }

    unsafe extern "C" fn completed(
        context: *mut c_void,
        credential: *const u8,
        credential_len: usize,
        prf: *const u8,
        prf_len: usize,
        error: *const c_char,
    ) {
        let sender = unsafe { Box::from_raw(context.cast::<Sender>()) };
        let result = if !error.is_null() {
            Err(unsafe { CStr::from_ptr(error) }
                .to_string_lossy()
                .into_owned())
        } else if credential.is_null()
            || check_id_length(credential_len).is_err()
            || !matches!(prf_len, 0 | 32)
        {
            Err("Invalid native Passkey response".into())
        } else {
            let id = unsafe { std::slice::from_raw_parts(credential, credential_len) }.to_vec();
            let secret = if prf_len == 32 && !prf.is_null() {
                let mut secret = Zeroizing::new([0; 32]);
                unsafe { std::ptr::copy_nonoverlapping(prf, secret.as_mut_ptr(), 32) };
                Some(secret)
            } else {
                None
            };
            Ok((id, secret))
        };
        let _ = sender.send(result);
    }

    // The call starts on GPUI's foreground executor. The ObjC delegate owns
    // the authorization until it reports completion on the main thread.
    async fn evaluate(id: &[u8], salt: &[u8; 32]) -> Result<Output, String> {
        #[cfg(feature = "scenarios")]
        if let Some(result) = crate::scenario::native_card_evidence::evaluate_passkey(id, salt) {
            return result.map(|(id, key)| (id, Some(key)));
        }
        let challenge = random::<32>()?;
        let user = random::<32>()?;
        let rp = std::ffi::CString::new(RP_ID).unwrap();
        let (sender, receiver) = oneshot::channel::<Result<Output, String>>();
        unsafe {
            docs_card_passkey(
                rp.as_ptr(),
                challenge.as_ptr(),
                salt.as_ptr(),
                user.as_ptr(),
                id.as_ptr(),
                id.len(),
                Box::into_raw(Box::new(sender)).cast(),
                completed,
            );
        }
        receiver
            .await
            .map_err(|_| "The Passkey request ended".to_string())?
    }

    fn credential_path() -> Result<PathBuf, String> {
        Ok(crate::app_data::base()
            .ok_or("Could not find the app data directory")?
            .join("ibisOffice")
            .join("card-evidence")
            .join("passkey-id"))
    }

    pub(crate) async fn for_new_evidence() -> Result<(Binding, Zeroizing<[u8; 32]>), String> {
        let path = credential_path()?;
        if path.exists() {
            use std::io::Read as _;
            let mut id = Vec::new();
            std::fs::File::open(&path)
                .and_then(|file| {
                    file.take((MAX_CREDENTIAL_ID + 1) as u64)
                        .read_to_end(&mut id)
                })
                .map_err(|_| "Could not read the card evidence Passkey identifier")?;
            let binding = Binding::new(id)?;
            let secret = unlock(&binding).await?;
            return Ok((binding, secret));
        }
        let salt = random()?;
        let (credential_id, secret) = evaluate(&[], &salt).await?;
        let binding = Binding {
            credential_id,
            salt,
        };
        let secret = match secret {
            Some(secret) => secret,
            // Some clients enable PRF at creation but evaluate it only upon assertion.
            None => unlock(&binding).await?,
        };
        let directory = path.parent().unwrap();
        std::fs::create_dir_all(directory).map_err(|e| e.to_string())?;
        use std::io::Write as _;
        let mut file = tempfile::NamedTempFile::new_in(directory).map_err(|e| e.to_string())?;
        file.write_all(&binding.credential_id)
            .map_err(|e| e.to_string())?;
        file.persist_noclobber(&path).map_err(|e| e.to_string())?;
        Ok((binding, secret))
    }

    pub(crate) async fn unlock(binding: &Binding) -> Result<Zeroizing<[u8; 32]>, String> {
        let (id, secret) = evaluate(&binding.credential_id, &binding.salt).await?;
        if id != binding.credential_id {
            return Err("The selected Passkey does not match the card evidence".into());
        }
        secret.ok_or("The Passkey did not provide a PRF result".into())
    }
}
