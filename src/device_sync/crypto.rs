use argon2::{Algorithm, Argon2, Params, Version};
use base64::{engine::general_purpose::STANDARD_NO_PAD, Engine};
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

const AAD: &[u8] = b"mdmail device sync v1: API keys";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Envelope {
    salt: String,
    nonce: String,
    ciphertext: String,
}

pub(super) fn random<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0; N];
    getrandom::fill(&mut bytes).map_err(|_| "The system random number generator failed.")?;
    Ok(bytes)
}

fn decode<const N: usize>(text: &str) -> Result<[u8; N], String> {
    STANDARD_NO_PAD
        .decode(text)
        .ok()
        .and_then(|bytes| bytes.try_into().ok())
        .ok_or_else(|| "The encrypted keys have an invalid header.".into())
}

fn key_bytes(passphrase: &str, salt: &[u8; 16]) -> Result<Zeroizing<[u8; 32]>, String> {
    let params = Params::new(64 * 1024, 3, 1, Some(32)).expect("fixed Argon2 parameters");
    let mut key = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, key.as_mut())
        .map_err(|_| "Could not derive the sync encryption key.")?;
    Ok(key)
}

fn derive(passphrase: &str, salt: &[u8; 16]) -> Result<LessSafeKey, String> {
    let key = key_bytes(passphrase, salt)?;
    UnboundKey::new(&AES_256_GCM, key.as_ref())
        .map(LessSafeKey::new)
        .map_err(|_| "Could not initialize sync encryption.".into())
}

#[test]
fn sync_key_stays_compatible_with_argon2_0_5_3() {
    // Argon2id v19, 64 MiB, three passes, one lane. Keep this vector independent
    // of sealing and opening: both could change together and still round-trip.
    let expected: [u8; 32] = [174, 13, 17, 233, 201, 131, 74, 55, 36, 140, 95, 247, 220, 6, 6, 167, 69, 204, 79, 12, 111, 72, 71, 247, 219, 191, 103, 138, 19, 134, 65, 73];
    let key = key_bytes("mdmail interoperability fixture", b"0123456789abcdef").unwrap();
    assert!(*key == expected, "sync key derivation changed");
}

impl Envelope {
    pub(super) fn seal(value: &super::Items, passphrase: &str) -> Result<Self, String> {
        let salt = random::<16>()?;
        let nonce = random::<12>()?;
        let key = derive(passphrase, &salt)?;
        let mut bytes = Zeroizing::new(serde_json::to_vec(value).map_err(|e| e.to_string())?);
        key.seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(AAD),
            &mut *bytes,
        )
        .map_err(|_| "Could not encrypt the API keys.")?;
        Ok(Self {
            salt: STANDARD_NO_PAD.encode(salt),
            nonce: STANDARD_NO_PAD.encode(nonce),
            ciphertext: STANDARD_NO_PAD.encode(bytes.as_slice()),
        })
    }

    pub(super) fn open(&self, passphrase: &str) -> Result<super::Items, String> {
        let salt = decode(&self.salt)?;
        let nonce = decode(&self.nonce)?;
        if self.ciphertext.len() > 32 * 1024 {
            return Err("The encrypted keys exceed the size limit.".into());
        }
        let mut bytes = Zeroizing::new(
            STANDARD_NO_PAD
                .decode(&self.ciphertext)
                .map_err(|_| "The encrypted keys are invalid.")?,
        );
        let data = derive(passphrase, &salt)?
            .open_in_place(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(AAD),
                &mut bytes,
            )
            .map_err(|_| "The passphrase did not unlock these API keys.")?;
        serde_json::from_slice(data)
            .map_err(|_| "The encrypted keys have an invalid format.".into())
    }
}

#[test]
fn encrypts_authenticates_and_rotates_without_exposing_keys() {
    let mut keys = super::Items::new();
    keys.insert(
        "openai".into(),
        super::Record {
            stamp: super::Stamp(1, "device".into()),
            value: Some(serde_json::json!("secret-api-value")),
        },
    );
    let passphrase = "a temporary phrase for the test";
    let first = Envelope::seal(&keys, passphrase).unwrap();
    assert!(!serde_json::to_string(&first)
        .unwrap()
        .contains("secret-api-value"));
    assert_eq!(first.open(passphrase).unwrap(), keys);
    assert!(first.open("incorrect").is_err());
    let mut corrupt = first.clone();
    corrupt.ciphertext.replace_range(..4, "aaaa");
    assert!(corrupt.open(passphrase).is_err());
    let next = Envelope::seal(
        &first.open(passphrase).unwrap(),
        "a different temporary phrase",
    )
    .unwrap();
    assert_ne!(next.nonce, first.nonce);
    assert_eq!(next.open("a different temporary phrase").unwrap(), keys);
}
