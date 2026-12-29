//! S/MIME (CMS EnvelopedData, RFC 5652) decryption for encrypted-at-rest
//! messages. Stalwart's "encryption at rest" stores a whole message as an
//! `application/pkcs7-mime; smime-type=enveloped-data` part (usually named
//! `smime.p7m`); the reader must decrypt that part and re-parse the inner MIME
//! before it can show anything.
//!
//! The crypto is a straight port of the proven standalone spike (a read-only
//! proof against openssl-generated blobs). Everything here treats input as
//! untrusted and returns clear `String` errors that never contain key
//! material; a failed decrypt leaves the message exactly as the server sent it
//! (no text, the `smime.p7m` attachment still listed).

use base64::Engine as _;
use cbc::Decryptor;
use cipher::{block_padding::Pkcs7, BlockDecryptMut, KeyIvInit};
use cms::content_info::ContentInfo;
use cms::enveloped_data::{EnvelopedData, KeyTransRecipientInfo, RecipientIdentifier, RecipientInfo};
#[cfg(all(target_os = "macos", not(test)))]
use std::sync::OnceLock;
use der::asn1::ObjectIdentifier;
use der::{Decode, Encode, EncodePem as _};
use rsa::pkcs1::{DecodeRsaPrivateKey, DecodeRsaPublicKey};
use rsa::pkcs8::{DecodePrivateKey, EncodePrivateKey, EncryptedPrivateKeyInfo, LineEnding};
use rsa::traits::PublicKeyParts;
use rsa::{Oaep, Pkcs1v15Encrypt, RsaPrivateKey};
use serde_json::{json, Value};
use sha1::Sha1;
use sha2_0_10::{Digest, Sha256, Sha384, Sha512};
use x509_cert::Certificate;

use crate::jmap::Client;

// ---- OIDs ------------------------------------------------------------------

const OID_ENVELOPED_DATA: &str = "1.2.840.113549.1.7.3";
const OID_RSA_ENCRYPTION: &str = "1.2.840.113549.1.1.1";
const OID_RSAES_OAEP: &str = "1.2.840.113549.1.1.7";
const OID_AES128_CBC: &str = "2.16.840.1.101.3.4.1.2";
const OID_AES256_CBC: &str = "2.16.840.1.101.3.4.1.42";
const OID_SHA1: &str = "1.3.14.3.2.26";
const OID_SHA256: &str = "2.16.840.1.101.3.4.2.1";
const OID_SHA384: &str = "2.16.840.1.101.3.4.2.2";
const OID_SHA512: &str = "2.16.840.1.101.3.4.2.3";

fn oid(s: &str) -> ObjectIdentifier {
    s.parse().expect("static OID must parse")
}

/// RFC 4055 OAEP params (`RSASSA-PSS`-style, the `RSAES-OAEP` algorithm identifier's
/// parameters). Decoded only when the parameters are non-empty: an empty `SEQUENCE`
/// means "all defaults" (SHA-1).
#[derive(der::Sequence)]
struct OaepParams {
    #[asn1(context_specific = "0", tag_mode = "EXPLICIT", optional = "true")]
    hash: Option<spki::AlgorithmIdentifierOwned>,
    #[asn1(context_specific = "1", tag_mode = "EXPLICIT", optional = "true")]
    mgf: Option<spki::AlgorithmIdentifierOwned>,
    #[asn1(context_specific = "2", tag_mode = "EXPLICIT", optional = "true")]
    p_source: Option<spki::AlgorithmIdentifierOwned>,
}

// ---- key / cert loading ----------------------------------------------------

/// The base64 body of the first PEM block whose BEGIN line contains `label`
/// ("CERTIFICATE", "PRIVATE KEY", "ENCRYPTED PRIVATE KEY"). Text around the block
/// is ignored: `openssl pkcs12 -clcerts/-nocerts` writes "Bag Attributes",
/// "friendlyName", "localKeyID" and "Key Attributes" lines before the PEM.
fn pem_body(text: &str, label: &str) -> Option<String> {
    let mut lines = text.lines();
    while let Some(l) = lines.next() {
        let t = l.trim();
        if t.starts_with("-----BEGIN") && t.ends_with("-----") && t.contains(label) {
            let mut b64 = String::new();
            for l in lines.by_ref() {
                let t = l.trim();
                if t.starts_with("-----END") {
                    return Some(b64);
                }
                b64.push_str(t);
            }
            return None;
        }
    }
    None
}

/// Parse a certificate from DER, or from a PEM-armoured `-----BEGIN CERTIFICATE-----`.
pub fn certificate(pem_or_der: &[u8]) -> Result<Certificate, String> {
    let text = String::from_utf8_lossy(pem_or_der);
    let der: Vec<u8> = if text.contains("-----BEGIN") {
        let b64 = pem_body(&text, "CERTIFICATE").ok_or("certificate: no PEM CERTIFICATE block found")?;
        base64::engine::general_purpose::STANDARD
            .decode(b64.as_bytes())
            .map_err(|e| format!("certificate base64: {e}"))?
    } else {
        pem_or_der.to_vec()
    };
    Certificate::from_der(&der).map_err(|e| format!("certificate DER: {e}"))
}

/// Parse an RSA private key from PEM (PKCS#8 `BEGIN PRIVATE KEY` or PKCS#1
/// `BEGIN RSA PRIVATE KEY`) or from the raw DER of either. Errors never echo
/// the key bytes.
pub fn private_key(pem_or_der: &[u8]) -> Result<RsaPrivateKey, String> {
    let text = String::from_utf8_lossy(pem_or_der);
    if text.contains("-----BEGIN") {
        let b64 = pem_body(&text, "PRIVATE KEY").ok_or("private key: no PEM PRIVATE KEY block found")?;
        let der = base64::engine::general_purpose::STANDARD
            .decode(b64.as_bytes())
            .map_err(|e| format!("private key base64: {e}"))?;
        if let Ok(k) = RsaPrivateKey::from_pkcs8_der(&der) {
            return Ok(k);
        }
        if let Ok(k) = RsaPrivateKey::from_pkcs1_der(&der) {
            return Ok(k);
        }
        return Err("private key is neither PKCS#8 nor PKCS#1 PEM".into());
    }
    if let Ok(k) = RsaPrivateKey::from_pkcs8_der(pem_or_der) {
        return Ok(k);
    }
    if let Ok(k) = RsaPrivateKey::from_pkcs1_der(pem_or_der) {
        return Ok(k);
    }
    Err("private key is neither PKCS#8 nor PKCS#1 DER".into())
}

// ---- pkcs7-mime input decoding ----------------------------------------------

/// Read a pkcs7-mime blob that is raw DER, base64, PEM-armoured base64, or a full
/// MIME `application/pkcs7-mime` message (headers + base64 body), returning the DER.
pub fn read_pkcs7(input: &[u8]) -> Result<Vec<u8>, String> {
    // 1. Straight DER.
    if ContentInfo::from_der(input).is_ok() {
        return Ok(input.to_vec());
    }
    let text = String::from_utf8_lossy(input);
    // 2. Base64 with optional PEM armour: drop `-----` lines and whitespace.
    let armour_stripped: String = text
        .lines()
        .filter(|l| !l.trim_start().starts_with("-----"))
        .map(|l| l.trim())
        .collect();
    // 3. Full MIME message: the base64 body after the header/body blank line.
    let mime_body = ["\r\n\r\n", "\n\n"]
        .iter()
        .find_map(|sep| text.find(sep).map(|p| &text[p + sep.len()..]))
        .map(|b| b.lines().map(|l| l.trim()).collect::<String>())
        .unwrap_or_default();

    for candidate in [armour_stripped.as_str(), mime_body.as_str()] {
        if candidate.is_empty() {
            continue;
        }
        if let Ok(der) = base64::engine::general_purpose::STANDARD.decode(candidate.as_bytes()) {
            if ContentInfo::from_der(&der).is_ok() {
                return Ok(der);
            }
        }
    }
    Err("not a CMS pkcs7-mime blob (neither DER nor base64)".into())
}

// ---- crypto -----------------------------------------------------------------

/// RFC 5280 §4.2.1.2 method (1): SHA-1 over the subjectPublicKey BIT STRING value.
fn subject_key_identifier(cert: &Certificate) -> Vec<u8> {
    Sha1::digest(
        cert.tbs_certificate
            .subject_public_key_info
            .subject_public_key
            .raw_bytes(),
    )
    .to_vec()
}

fn names_equal(a: &x509_cert::name::Name, b: &x509_cert::name::Name) -> bool {
    a.to_der().ok() == b.to_der().ok()
}

/// Find the `KeyTransRecipientInfo` that matches our certificate, by
/// `issuerAndSerialNumber` (default) or `subjectKeyIdentifier`.
fn find_recipient<'a>(env: &'a EnvelopedData, cert: &Certificate) -> Result<&'a KeyTransRecipientInfo, String> {
    let ski = subject_key_identifier(cert);
    for ri in env.recip_infos.0.iter() {
        let RecipientInfo::Ktri(ktri) = ri else { continue };
        match &ktri.rid {
            RecipientIdentifier::IssuerAndSerialNumber(iasn) => {
                if iasn.serial_number == cert.tbs_certificate.serial_number
                    && names_equal(&iasn.issuer, &cert.tbs_certificate.issuer)
                {
                    return Ok(ktri);
                }
            }
            RecipientIdentifier::SubjectKeyIdentifier(ski_ri) => {
                if ski_ri.0.as_bytes() == ski.as_slice() {
                    return Ok(ktri);
                }
            }
        }
    }
    Err("no recipient info matches the supplied certificate".into())
}

/// Recover the content-encryption key by unwrapping `enc_key` with RSA
/// (PKCS#1 v1.5 `rsaEncryption`, or RSAES-OAEP).
fn unwrap_cek(
    key: &RsaPrivateKey,
    key_alg: &ObjectIdentifier,
    key_alg_params: Option<&der::Any>,
    enc_key: &[u8],
) -> Result<Vec<u8>, String> {
    if key_alg == &oid(OID_RSA_ENCRYPTION) {
        // PKCS#1 v1.5 (rsaEncryption). params are NULL or absent.
        return key
            .decrypt(Pkcs1v15Encrypt, enc_key)
            .map_err(|e| format!("RSA PKCS#1 v1.5 unwrap: {e}"));
    }
    if key_alg == &oid(OID_RSAES_OAEP) {
        // Default (empty params) = SHA-1; otherwise read the hash OID.
        let hash_oid = match key_alg_params {
            None => oid(OID_SHA1),
            Some(p) => {
                let params = OaepParams::from_der(&p.to_der().map_err(|e| e.to_string())?)
                    .map_err(|e| format!("OAEP params: {e}"))?;
                params.hash.map(|h| h.oid).unwrap_or_else(|| oid(OID_SHA1))
            }
        };
        let out = if hash_oid == oid(OID_SHA1) {
            key.decrypt(Oaep::new::<Sha1>(), enc_key)
        } else if hash_oid == oid(OID_SHA256) {
            key.decrypt(Oaep::new::<Sha256>(), enc_key)
        } else if hash_oid == oid(OID_SHA384) {
            key.decrypt(Oaep::new::<Sha384>(), enc_key)
        } else if hash_oid == oid(OID_SHA512) {
            key.decrypt(Oaep::new::<Sha512>(), enc_key)
        } else {
            return Err(format!("unsupported OAEP hash {hash_oid}"));
        };
        return out.map_err(|e| format!("RSA OAEP unwrap: {e}"));
    }
    Err(format!("unsupported key-encryption algorithm {key_alg}"))
}

/// AES-CBC decrypt the content (PKCS#7 padding), dispatching on the OID.
fn decrypt_content(alg: &ObjectIdentifier, cek: &[u8], iv: &[u8], ct: &[u8]) -> Result<Vec<u8>, String> {
    if alg == &oid(OID_AES128_CBC) {
        Decryptor::<aes::Aes128>::new_from_slices(cek, iv)
            .map_err(|e| format!("AES-128 key/iv: {e}"))?
            .decrypt_padded_vec_mut::<Pkcs7>(ct)
            .map_err(|e| format!("AES-128-CBC: {e}"))
    } else if alg == &oid(OID_AES256_CBC) {
        Decryptor::<aes::Aes256>::new_from_slices(cek, iv)
            .map_err(|e| format!("AES-256 key/iv: {e}"))?
            .decrypt_padded_vec_mut::<Pkcs7>(ct)
            .map_err(|e| format!("AES-256-CBC: {e}"))
    } else {
        Err(format!("unsupported content-encryption algorithm {alg}"))
    }
}

/// Decrypt a CMS EnvelopedData `pkcs7-mime` blob (DER, base64, PEM or a full MIME
/// message) with the recipient certificate and RSA private key, returning the
/// inner MIME bytes.
pub fn decrypt(p7m: &[u8], cert: &Certificate, key: &RsaPrivateKey) -> Result<Vec<u8>, String> {
    let der = read_pkcs7(p7m)?;
    let ci = ContentInfo::from_der(&der).map_err(|e| format!("CMS ContentInfo: {e}"))?;
    if ci.content_type != oid(OID_ENVELOPED_DATA) {
        return Err(format!("not an EnvelopedData ContentInfo (contentType = {})", ci.content_type));
    }
    // `content` is [0] EXPLICIT wrapping the EnvelopedData SEQUENCE; re-encode the
    // full TLV so `EnvelopedData::from_der` sees the SEQUENCE tag (see spike NOTES).
    let env = EnvelopedData::from_der(&ci.content.to_der().map_err(|e| e.to_string())?)
        .map_err(|e| format!("EnvelopedData DER: {e}"))?;

    let ktri = find_recipient(&env, cert)?;
    let enc_alg = &ktri.key_enc_alg;
    let cek = unwrap_cek(key, &enc_alg.oid, enc_alg.parameters.as_ref(), ktri.enc_key.as_bytes())?;

    let eci = &env.encrypted_content;
    let content_alg = &eci.content_enc_alg;
    // The AES-CBC IV lives in the contentEncryptionAlgorithm parameters (OCTET STRING).
    let iv = content_alg
        .parameters
        .as_ref()
        .map(|p| p.value().to_vec())
        .ok_or("content-encryption algorithm missing IV parameters")?;
    let ct = eci
        .encrypted_content
        .as_ref()
        .ok_or("detached content not supported (encryptedContent absent)")?;

    decrypt_content(&content_alg.oid, &cek, &iv, ct.as_bytes())
}

// ---- key / cert store -------------------------------------------------------

/// A recipient certificate + RSA private key pair, loaded once and never logged.
#[derive(Clone)]
pub struct Key {
    pub cert: Certificate,
    pub key: RsaPrivateKey,
}

/// Environment overrides: paths to a PEM certificate and PEM private key. Both must
/// be set; they win over every stored copy (scripted runs, tests).
pub const CERT_ENV: &str = "MDMAIL_SMIME_CERT";
pub const KEY_ENV: &str = "MDMAIL_SMIME_KEY";

/// The keystore entry names (`secrets.rs`: macOS Keychain, Windows Credential
/// Manager, Linux Secret Service — one pair per profile). The values are PEM text;
/// they never touch mdmail's disk files and are never logged.
pub const SECRET_CERT: &str = "smime-cert";
pub const SECRET_KEY: &str = "smime-key";

/// What Settings shows about the configured certificate.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CertInfo {
    /// "Common Name <e-mail>" (either may be absent).
    pub subject: String,
    /// `notAfter`, as `YYYY-MM-DD` (UTC).
    pub not_after: String,
    /// `notAfter` is already in the past.
    pub expired: bool,
}

/// Resolve the key/cert: the keystore entries first (what Settings imports), then the
/// env override, then `config_dir()/smime/{cert,key}.pem`. `None` when nothing is
/// configured or a pair does not parse (the reader then simply does not decrypt).
fn resolve() -> Option<Key> {
    if let (Some(c), Some(k)) = (crate::secrets::get(SECRET_CERT), crate::secrets::get(SECRET_KEY)) {
        if let Ok(pair) = pair_of(c.as_bytes(), k.as_bytes()) {
            return Some(pair);
        }
    }
    // macOS: no key imported in mdmail, so use the login Keychain's S/MIME identity —
    // the same certificate and private key Apple Mail reads with.
    #[cfg(all(target_os = "macos", not(test)))]
    if let Some(pair) = keychain_identity() {
        return Some(pair);
    }
    if let (Ok(c), Ok(k)) = (std::env::var(CERT_ENV), std::env::var(KEY_ENV)) {
        if !c.is_empty() && !k.is_empty() {
            let (Ok(cb), Ok(kb)) = (std::fs::read(&c), std::fs::read(&k)) else { return None };
            if let Ok(pair) = pair_of(&cb, &kb) {
                return Some(pair);
            }
        }
    }
    let dir = crate::config_dir().join("smime");
    let (Ok(cb), Ok(kb)) = (std::fs::read(dir.join("cert.pem")), std::fs::read(dir.join("key.pem"))) else {
        return None;
    };
    pair_of(&cb, &kb).ok()
}

/// The loaded key/cert, resolved fresh on every call (no process-lifetime cache), so
/// an import or removal in Settings applies without a restart. `None` when nothing is
/// configured or the stored pair does not parse.
pub fn load() -> Option<Key> {
    resolve()
}

/// A stored pair is always plain PEM (the keystore is the protection).
fn pair_of(cert_bytes: &[u8], key_bytes: &[u8]) -> Result<Key, String> {
    let cert = certificate(cert_bytes)?;
    let key = unlock_key(key_bytes, None)?;
    check_pair(&cert, &key)?;
    Ok(Key { cert, key })
}


/// The subject's e-mail address attribute (1.2.840.113549.1.9.1), else a CN that looks like one.
fn email_of(cert: &Certificate) -> Option<String> {
    const OID_CN: &str = "2.5.4.3";
    const OID_EMAIL: &str = "1.2.840.113549.1.9.1";
    let mut cn = None;
    for rdn in &cert.tbs_certificate.subject.0 {
        for atv in rdn.0.iter() {
            if atv.oid == oid(OID_EMAIL) {
                if let Some(e) = attr_text(atv) {
                    return Some(e);
                }
            } else if atv.oid == oid(OID_CN) && cn.is_none() {
                cn = attr_text(atv);
            }
        }
    }
    cn.filter(|c| c.contains('@'))
}

/// Whether a Keychain certificate is an S/MIME (mail) identity rather than a code-signing one:
/// Extended Key Usage (2.5.29.37) listing emailProtection (1.3.6.1.5.5.7.3.4) says yes; an
/// EKU without it (Code Signing, the mdmail Dev / QuakeTerm Dev identities) says no; no EKU
/// at all is accepted when the subject carries an e-mail address.
fn is_smime_cert(cert: &Certificate) -> bool {
    const OID_EKU: &str = "2.5.29.37";
    // DER TLVs of emailProtection and codeSigning
    const EMAIL_PROTECTION: &[u8] = &[0x06, 0x08, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x04];
    const CODE_SIGNING: &[u8] = &[0x06, 0x08, 0x2b, 0x06, 0x01, 0x05, 0x05, 0x07, 0x03, 0x03];
    for ext in cert.tbs_certificate.extensions.iter().flatten() {
        if ext.extn_id == oid(OID_EKU) {
            let v = ext.extn_value.as_bytes();
            let has = |pat: &[u8]| v.windows(pat.len()).any(|w| w == pat);
            if has(EMAIL_PROTECTION) {
                return true;
            }
            if has(CODE_SIGNING) {
                return false;
            }
            return false;
        }
    }
    email_of(cert).is_some()
}

/// macOS: the S/MIME identity already in the login Keychain (the one Apple Mail uses).
/// With no key imported in mdmail's own keystore, mdmail reads that identity through
/// the Security framework: the certificate from SecIdentityCopyCertificate and the
/// RSA private key from SecIdentityCopyPrivateKey -> SecKeyCopyExternalRepresentation
/// (PKCS#1 DER for RSA). Reading the private key makes macOS ask the user once
/// ("mdmail wants to access the key"); the mdmail Dev-signed app remembers the answer.
/// Cached for the process (first successful read, or first refusal).
#[cfg(all(target_os = "macos", not(test)))]
fn keychain_identity() -> Option<Key> {
    static IDENTITY: OnceLock<Option<Key>> = OnceLock::new();
    IDENTITY.get_or_init(read_keychain_identity).clone()
}

#[cfg(all(target_os = "macos", not(test)))]
fn read_keychain_identity() -> Option<Key> {
    use security_framework::item::{ItemClass, ItemSearchOptions, Limit, Reference, SearchResult};
    let results = ItemSearchOptions::new()
        .class(ItemClass::identity())
        .load_refs(true)
        .limit(Limit::All)
        .search()
        .ok()?;
    for result in results {
        let SearchResult::Ref(Reference::Identity(identity)) = result else { continue };
        let Ok(cert_ref) = identity.certificate() else { continue };
        let Ok(cert) = certificate(&cert_ref.to_der()) else { continue };
        // the code-signing identities (mdmail Dev, QuakeTerm Dev) are Keychain identities
        // too: only read the private key of an actual S/MIME certificate (that read is
        // what asks the user for permission).
        if !is_smime_cert(&cert) {
            continue;
        }
        let Ok(sec_key) = identity.private_key() else { continue };
        let Some(ext) = sec_key.external_representation() else { continue };
        let bytes = ext.bytes();
        let key = RsaPrivateKey::from_pkcs1_der(bytes).ok().or_else(|| RsaPrivateKey::from_pkcs8_der(bytes).ok());
        let Some(key) = key else { continue };
        if check_pair(&cert, &key).is_ok() {
            return Some(Key { cert, key });
        }
    }
    None
}

/// Parse the private key (PKCS#8 or PKCS#1, PEM or DER). A passphrase-encrypted
/// PKCS#8 key (`BEGIN ENCRYPTED PRIVATE KEY`) needs `passphrase`. Errors name the
/// problem, never the key material.
fn unlock_key(key_bytes: &[u8], passphrase: Option<&str>) -> Result<RsaPrivateKey, String> {
    let text = String::from_utf8_lossy(key_bytes);
    if !text.contains("-----BEGIN ENCRYPTED PRIVATE KEY-----") {
        return private_key(key_bytes);
    }
    let Some(pass) = passphrase.filter(|p| !p.is_empty()) else {
        return Err("this key is passphrase-protected: enter its passphrase".into());
    };
    let b64 = pem_body(&text, "ENCRYPTED PRIVATE KEY").ok_or("encrypted key: no PEM ENCRYPTED PRIVATE KEY block found")?;
    let der = base64::engine::general_purpose::STANDARD
        .decode(b64.as_bytes())
        .map_err(|e| format!("encrypted key base64: {e}"))?;
    let enc = EncryptedPrivateKeyInfo::from_der(&der).map_err(|e| format!("encrypted key DER: {e}"))?;
    let doc = enc.decrypt(pass.as_bytes()).map_err(|_| "wrong passphrase for this key".to_string())?;
    RsaPrivateKey::from_pkcs8_der(doc.as_bytes()).map_err(|e| format!("private key DER: {e}"))
}

/// The key must belong to the certificate; importing a mismatched pair would only
/// fail later, silently, on every message.
fn check_pair(cert: &Certificate, key: &RsaPrivateKey) -> Result<(), String> {
    let spki = &cert.tbs_certificate.subject_public_key_info;
    let cert_pub = rsa::RsaPublicKey::from_pkcs1_der(spki.subject_public_key.raw_bytes())
        .map_err(|e| format!("certificate public key: {e}"))?;
    if cert_pub.n() != key.to_public_key().n() || cert_pub.e() != key.to_public_key().e() {
        return Err("the private key does not match this certificate".into());
    }
    Ok(())
}

fn attr_text(atv: &x509_cert::attr::AttributeTypeAndValue) -> Option<String> {
    use der::asn1::{Ia5String, PrintableString, Utf8StringRef};
    if let Ok(s) = atv.value.decode_as::<Utf8StringRef>() {
        return Some(s.as_str().to_string());
    }
    if let Ok(s) = atv.value.decode_as::<PrintableString>() {
        return Some(s.as_str().to_string());
    }
    if let Ok(s) = atv.value.decode_as::<Ia5String>() {
        return Some(s.as_str().to_string());
    }
    None
}

/// "CN <email>" from the certificate subject (email is what an S/MIME sender sees).
fn subject_of(cert: &Certificate) -> String {
    const OID_CN: &str = "2.5.4.3";
    const OID_EMAIL: &str = "1.2.840.113549.1.9.1";
    let (mut cn, mut email) = (None, None);
    for rdn in &cert.tbs_certificate.subject.0 {
        for atv in rdn.0.iter() {
            if atv.oid == oid(OID_CN) && cn.is_none() {
                cn = attr_text(atv);
            } else if atv.oid == oid(OID_EMAIL) && email.is_none() {
                email = attr_text(atv);
            }
        }
    }
    match (cn, email) {
        (Some(c), Some(e)) => format!("{c} <{e}>"),
        (None, Some(e)) => e,
        (Some(c), None) => c,
        (None, None) => "(no subject)".into(),
    }
}

/// Howard Hinnant's `civil_from_days`, UTC.
fn ymd_from_unix(secs: i64) -> (i64, u32, u32) {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = (if mp < 10 { mp + 3 } else { mp - 9 }) as u32;
    (y + i64::from(m <= 2), m, d)
}

fn cert_info(cert: &Certificate) -> Result<CertInfo, String> {
    let secs = cert
        .tbs_certificate
        .validity
        .not_after
        .to_unix_duration()
        .as_secs() as i64;
    let (y, m, d) = ymd_from_unix(secs);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    Ok(CertInfo {
        subject: subject_of(cert),
        not_after: format!("{y:04}-{m:02}-{d:02}"),
        expired: secs <= now,
    })
}

fn store_pair(pair: &Key) -> Result<CertInfo, String> {
    let cert_pem = pair.cert.to_pem(LineEnding::LF).map_err(|e| format!("certificate PEM: {e}"))?;
    let key_pem = pair.key.to_pkcs8_pem(LineEnding::LF).map_err(|e| format!("private key PEM: {e}"))?;
    if !crate::secrets::set(SECRET_CERT, &cert_pem) || !crate::secrets::set(SECRET_KEY, key_pem.as_str()) {
        return Err("the system keystore refused the key".into());
    }
    cert_info(&pair.cert)
}

/// Import a certificate (PEM or DER) and its RSA private key (PKCS#8 or PKCS#1 PEM,
/// or DER; `passphrase` unlocks a `BEGIN ENCRYPTED PRIVATE KEY`). The pair is checked
/// against each other, stored in the keystore and used from the next message on. Key
/// material is never logged.
pub fn import_pem(cert_bytes: &[u8], key_bytes: &[u8], passphrase: Option<&str>) -> Result<CertInfo, String> {
    let cert = certificate(cert_bytes)?;
    let key = unlock_key(key_bytes, passphrase)?;
    check_pair(&cert, &key)?;
    store_pair(&Key { cert, key })
}

/// Forget the stored key (removes the keystore entries) and stop decrypting at once.
/// An env or file override, if one is in force, still applies.
pub fn clear_key() {
    crate::secrets::delete(SECRET_CERT);
    crate::secrets::delete(SECRET_KEY);
}

/// Whether a key imported through Settings is in the keystore.
pub fn stored() -> bool {
    crate::secrets::exists(SECRET_CERT) && crate::secrets::exists(SECRET_KEY)
}

/// The configured certificate as Settings shows it (`None` when no usable key is set).
pub fn info() -> Option<CertInfo> {
    cert_info(&load()?.cert).ok()
}

/// Decrypt `p7m` with the configured key, if any (no key and a failed decrypt are the
/// same `None` here: the reader leaves the message as the server sent it either way).
pub fn decrypt_stored(p7m: &[u8]) -> Option<Vec<u8>> {
    let key = load()?;
    decrypt(p7m, &key.cert, &key.key).ok()
}

// ---- message-path wiring ----------------------------------------------------

/// The field where a decrypted message keeps the inner MIME's attachments (display
/// only: the inner parts have no JMAP blob ids, so `attachments` keeps the server's
/// `smime.p7m` for forward/export, mirroring `tnef::SHOWN_FIELD`).
pub const SHOWN_FIELD: &str = "_smimeAttachments";

/// The reader downloads and parses a pkcs7-mime part only up to this size.
const MAX_P7M_BYTES: usize = 16 * 1024 * 1024;

fn is_p7m_part(a: &Value) -> bool {
    let name = a["name"].as_str().unwrap_or("").to_ascii_lowercase();
    let mime = a["type"].as_str().unwrap_or("").to_ascii_lowercase();
    name == "smime.p7m" || mime == "application/pkcs7-mime" || mime == "application/x-pkcs7-mime"
}

/// Whether a message carries an `application/pkcs7-mime` part (enveloped-data). The
/// server derives `attachments` from `bodyStructure`, but walk both to be safe.
pub fn is_encrypted(m: &Value) -> bool {
    m["attachments"].as_array().is_some_and(|a| a.iter().any(is_p7m_part))
        || body_structure_has_p7m(&m["bodyStructure"])
}

fn body_structure_has_p7m(part: &Value) -> bool {
    if is_p7m_part(part) {
        return true;
    }
    part["subParts"]
        .as_array()
        .into_iter()
        .flatten()
        .any(body_structure_has_p7m)
}

/// One file found inside the decrypted inner MIME.
#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    pub name: String,
    pub mime: String,
    pub data: Vec<u8>,
}

/// A `cid:`-referenced inline part of the decrypted inner MIME.
#[derive(Debug, Clone, PartialEq)]
struct Inline {
    cid: String,
    mime: String,
    data: Vec<u8>,
}

/// The inner MIME of a decrypted message, in the shapes the reader already renders.
struct Decoded {
    text: Option<String>,
    html: Option<String>,
    attachments: Vec<Attachment>,
    inline: Vec<Inline>,
}

/// Re-parse the decrypted inner MIME with `mail-parser`, picking out the text and
/// HTML bodies, the (fetchable) attachments and the inline parts the HTML refers to
/// by `cid:`. Mirrors the assistant's `message_preview` part walk so the same crate
/// version is used the same way.
fn decode_inner(inner: &[u8]) -> Option<Decoded> {
    use mail_parser::MessageParser;
    let message = MessageParser::new().parse(inner)?;
    let mut out = Decoded { text: None, html: None, attachments: Vec::new(), inline: Vec::new() };
    collect_part(message.root_part(), &mut out);
    Some(out)
}

fn collect_part(part: mail_parser::MessagePart<'_>, out: &mut Decoded) {
    let headers = part.headers();
    if part.has_problems()
        || headers.all("Content-Type").count() > 1
        || (headers.get("Content-Type").is_some() && part.content_type().is_none())
    {
        return;
    }
    let mime = part
        .content_type()
        .and_then(|t| t.subtype().map(|s| format!("{}/{}", t.ctype(), s)))
        .unwrap_or_else(|| if part.is_text() { "text/plain".into() } else { "application/octet-stream".into() });
    let attachment = part.is_attachment() || part.attachment_name().is_some() || part.is_message();
    if !attachment && part.is_multipart() {
        for child in part.children() {
            collect_part(child, out);
        }
    } else if !attachment && (mime.eq_ignore_ascii_case("text/plain") || mime.eq_ignore_ascii_case("text/html")) {
        if let Some(text) = part.text() {
            if mime.eq_ignore_ascii_case("text/html") {
                if out.html.is_none() {
                    out.html = Some(text.to_string());
                }
            } else if out.text.is_none() {
                out.text = Some(text.to_string());
            }
        }
    } else {
        let data = part.decoded().into_owned();
        let cid = part.content_id().map(str::to_string);
        // a cid-referenced inline image is resolved into the HTML body, not listed
        // as a download (a named image attachment is kept as an attachment)
        if let Some(cid) = cid.filter(|_| mime.starts_with("image/") && part.attachment_name().is_none()) {
            out.inline.push(Inline { cid, mime, data });
        } else {
            let name = part.attachment_name().unwrap_or("attachment").to_string();
            out.attachments.push(Attachment { name, mime, data });
        }
    }
}

/// Replace `cid:` references in the decrypted HTML body with data: URIs of the
/// decrypted inner parts. Mirrors `inline_cid_images` for normal messages, but the
/// parts have no JMAP blob ids: they are resolved from the inner MIME itself.
fn resolve_inline_cids(html: &str, inline: &[Inline]) -> String {
    use base64::Engine as _;
    let _mode = crate::compose::RichEditorScope::for_mode(crate::compose::configured_editor_mode());
    let refs = crate::rte::html::cid_references(html);
    if refs.is_empty() {
        return html.to_string();
    }
    let mut out = html.to_string();
    for img in inline {
        let cid = crate::rte::html::content_id(&img.cid);
        if !refs.iter().any(|r| r == cid) {
            continue;
        }
        let mime = if img.mime.eq_ignore_ascii_case("application/octet-stream") {
            match crate::compose::raster_mime(&img.data) {
                Some(m) => m,
                None => continue,
            }
        } else {
            img.mime.as_str()
        };
        let uri = format!("data:{mime};base64,{}", base64::engine::general_purpose::STANDARD.encode(&img.data));
        out = crate::rte::html::replace_cid(&out, cid, &uri);
    }
    out
}

/// Rebuild the reader's body shapes (`textBody`/`htmlBody`/`bodyValues`) and the
/// display attachment list from the decrypted inner MIME. `bodyValues` values carry
/// the same `isTruncated`/`isEncodingProblem` keys the server returns.
fn apply(message: &mut Value, blob: &str, decoded: Decoded) {
    let Decoded { text, html, attachments, inline } = decoded;
    let mut values = serde_json::Map::new();
    if let Some(text) = text {
        message["textBody"] = json!([{"partId": "smime-text", "type": "text/plain"}]);
        values.insert(
            "smime-text".into(),
            json!({"value": text, "isTruncated": false, "isEncodingProblem": false}),
        );
    }
    if let Some(html) = html {
        let html = resolve_inline_cids(&html, &inline);
        message["htmlBody"] = json!([{"partId": "smime-html", "type": "text/html"}]);
        values.insert(
            "smime-html".into(),
            json!({"value": html, "isTruncated": false, "isEncodingProblem": false}),
        );
    }
    if !values.is_empty() {
        message["bodyValues"] = Value::Object(values);
    }
    if !attachments.is_empty() {
        let list: Vec<Value> = attachments
            .into_iter()
            .enumerate()
            .map(|(i, a)| {
                let mut v = json!({"name": a.name, "type": a.mime, "size": a.data.len(), "disposition": "attachment"});
                v["smime"] = json!({"parent": blob, "index": i});
                v
            })
            .collect();
        message[SHOWN_FIELD] = Value::Array(list);
    }
}

/// Decrypt an encrypted-at-rest message on the caller's worker, replacing its empty
/// body with the inner MIME's. Any failure (no key, download error, not decryptable,
/// unparseable inner) leaves `message` untouched — the reader keeps showing the old
/// "no text, smime.p7m attachment" state.
pub fn expand_message(c: &Client, message: &mut Value) {
    if !is_encrypted(message) {
        return;
    }
    let Some(blob) = message["blobId"].as_str().filter(|b| !b.is_empty()).map(str::to_string) else {
        return;
    };
    let Ok(bytes) = c.download_capped(&c.account, &blob, "application/pkcs7-mime", MAX_P7M_BYTES) else {
        return;
    };
    let Some(inner) = decrypt_stored(&bytes) else { return };
    let Some(decoded) = decode_inner(&inner) else { return };
    apply(message, &blob, decoded);
}

// ---- attachment fetch -------------------------------------------------------

/// The bytes of a listed attachment: a file inside a decrypted S/MIME message is
/// decrypted from its parent again (the parent is capped); anything else is a plain
/// download. Mirrors `tnef::fetch`.
pub fn fetch(c: &Client, a: &Value) -> Result<Vec<u8>, String> {
    Batch::default().fetch(c, a)
}

/// Fetches listed attachments, downloading and decrypting each encrypted message once
/// however many of its files are asked for (mirrors `tnef::Batch`: one download, one
/// decrypt, one parse per message).
#[derive(Default)]
pub struct Batch {
    parents: std::collections::HashMap<String, Result<Vec<Attachment>, String>>,
}

impl Batch {
    pub fn fetch(&mut self, c: &Client, a: &Value) -> Result<Vec<u8>, String> {
        self.fetch_with(a, |blob| download(c, blob), |a| {
            let name = a["name"].as_str().unwrap_or("attachment");
            c.download(a["blobId"].as_str().unwrap_or(""), name, a["type"].as_str().unwrap_or(""))
        })
    }

    fn fetch_with(
        &mut self,
        a: &Value,
        parent: impl FnOnce(&str) -> Result<Vec<u8>, String>,
        plain: impl FnOnce(&Value) -> Result<Vec<u8>, String>,
    ) -> Result<Vec<u8>, String> {
        let Some(s) = a.get("smime") else { return plain(a) };
        let blob = s["parent"].as_str().unwrap_or("").to_string();
        let files = self.parents.entry(blob.clone()).or_insert_with(|| {
            parent(&blob).and_then(|raw| {
                let inner = decrypt_stored(&raw)
                    .ok_or_else(|| "The message could not be decrypted.".to_string())?;
                decode_inner(&inner)
                    .map(|d| d.attachments)
                    .ok_or_else(|| "The decrypted message could not be read.".to_string())
            })
        });
        let idx = s["index"].as_u64().unwrap_or(u64::MAX) as usize;
        match files {
            Ok(files) => files
                .get(idx)
                .map(|f| f.data.clone())
                .ok_or_else(|| "The attachment is no longer in the message.".into()),
            Err(e) => Err(e.clone()),
        }
    }
}

fn download(c: &Client, blob: &str) -> Result<Vec<u8>, String> {
    c.download_capped(&c.account, blob, "application/pkcs7-mime", MAX_P7M_BYTES)
}

/// The S/MIME key store is process-global; tests that touch it take turns (including the
/// Settings section test in `security.rs`).
#[cfg(test)]
static STORE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

#[cfg(test)]
pub(crate) fn test_store_lock() -> std::sync::MutexGuard<'static, ()> {
    STORE_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    fn test_cert() -> Certificate {
        certificate(include_bytes!("../tests/fixtures/smime/cert.pem")).unwrap()
    }

    fn test_key() -> RsaPrivateKey {
        private_key(include_bytes!("../tests/fixtures/smime/key.pem")).unwrap()
    }

    fn dec(p7m: &'static [u8]) -> Result<Vec<u8>, String> {
        decrypt(p7m, &test_cert(), &test_key())
    }

    #[test]
    fn decrypts_aes128_issuer_and_serial_der() {
        assert_eq!(
            dec(include_bytes!("../tests/fixtures/smime/m_128_iss.p7m")).unwrap(),
            include_bytes!("../tests/fixtures/smime/multipart.eml")
        );
    }

    #[test]
    fn decrypts_aes256_issuer_and_serial_der() {
        assert_eq!(
            dec(include_bytes!("../tests/fixtures/smime/m_256_iss.p7m")).unwrap(),
            include_bytes!("../tests/fixtures/smime/multipart.eml")
        );
    }

    #[test]
    fn decrypts_subject_key_identifier_der() {
        assert_eq!(
            dec(include_bytes!("../tests/fixtures/smime/m_128_kid.p7m")).unwrap(),
            include_bytes!("../tests/fixtures/smime/multipart.eml")
        );
    }

    #[test]
    fn decrypts_binary_attachment() {
        assert_eq!(
            dec(include_bytes!("../tests/fixtures/smime/a_256_iss.p7m")).unwrap(),
            include_bytes!("../tests/fixtures/smime/attach.eml")
        );
    }

    #[test]
    fn decrypts_pem_armoured_input() {
        assert_eq!(
            dec(include_bytes!("../tests/fixtures/smime/m_128_iss.pem")).unwrap(),
            include_bytes!("../tests/fixtures/smime/multipart.eml")
        );
    }

    #[test]
    fn decrypts_full_mime_input() {
        assert_eq!(
            dec(include_bytes!("../tests/fixtures/smime/m_128_iss.smime")).unwrap(),
            include_bytes!("../tests/fixtures/smime/multipart.eml")
        );
    }

    #[test]
    fn decrypts_with_pkcs1_key() {
        let key = private_key(include_bytes!("../tests/fixtures/smime/key_pkcs1.pem")).unwrap();
        assert_eq!(
            decrypt(include_bytes!("../tests/fixtures/smime/m_128_iss.p7m"), &test_cert(), &key).unwrap(),
            include_bytes!("../tests/fixtures/smime/multipart.eml")
        );
    }

    #[test]
    fn wrong_certificate_fails_gracefully() {
        let other = certificate(include_bytes!("../tests/fixtures/smime/other_cert.pem")).unwrap();
        let err = decrypt(include_bytes!("../tests/fixtures/smime/m_128_iss.p7m"), &other, &test_key()).unwrap_err();
        assert!(err.contains("no recipient info"), "{err}");
    }

    #[test]
    fn rejects_a_non_pkcs7_input() {
        assert!(dec(include_bytes!("../tests/fixtures/smime/multipart.eml")).is_err());
    }

    #[test]
    fn read_pkcs7_rejects_garbage() {
        assert!(read_pkcs7(b"this is not a pkcs7 blob").is_err());
    }

    #[test]
    fn decode_inner_reads_text_and_html_bodies() {
        let d = decode_inner(include_bytes!("../tests/fixtures/smime/multipart.eml")).unwrap();
        assert_eq!(d.text.as_deref().unwrap().trim(), "Hello plain world.");
        assert!(d.html.as_deref().unwrap().contains("<b>html</b>"));
        assert!(d.attachments.is_empty());
    }

    #[test]
    fn decode_inner_lists_attachments() {
        let d = decode_inner(include_bytes!("../tests/fixtures/smime/attach.eml")).unwrap();
        assert_eq!(d.text.as_deref().unwrap().trim(), "See attached.");
        assert_eq!(d.attachments.len(), 1);
        assert_eq!(d.attachments[0].name, "blob.bin");
        assert_eq!(d.attachments[0].mime, "application/octet-stream");
        assert_eq!(d.attachments[0].data, b"attachment-bytes-0123456789abcdef");
    }

    #[test]
    fn decode_inner_resolves_inline_cid_images() {
        let eml = b"From: alice@example.test\r\n\
To: bob@example.test\r\n\
Subject: inline image\r\n\
MIME-Version: 1.0\r\n\
Content-Type: multipart/related; boundary=\"REL_1\"\r\n\
\r\n\
--REL_1\r\n\
Content-Type: text/html; charset=utf-8\r\n\
\r\n\
<html><body><img src=\"cid:logo@example.test\"></body></html>\r\n\
\r\n\
--REL_1\r\n\
Content-Type: image/png\r\n\
Content-Transfer-Encoding: base64\r\n\
Content-ID: <logo@example.test>\r\n\
Content-Disposition: inline\r\n\
\r\n\
AAECAwQ=\r\n\
--REL_1--\r\n";
        let d = decode_inner(eml).unwrap();
        assert!(d.text.is_none());
        assert!(d.html.as_deref().unwrap().contains("cid:logo@example.test"));
        assert!(d.attachments.is_empty(), "an inline image is not an attachment");
        assert_eq!(d.inline.len(), 1);
        assert_eq!(d.inline[0].cid, "logo@example.test");
        assert_eq!(d.inline[0].mime, "image/png");
        assert_eq!(d.inline[0].data, [0, 1, 2, 3, 4]);
        let resolved = resolve_inline_cids(d.html.as_deref().unwrap(), &d.inline);
        assert!(resolved.contains("data:image/png;base64,AAECAwQ="), "{resolved}");
        assert!(!resolved.contains("cid:logo@example.test"));
    }

    #[test]
    fn detects_an_encrypted_message() {
        let encrypted = json!({
            "blobId": "B1",
            "textBody": [],
            "htmlBody": [],
            "bodyValues": {},
            "attachments": [
                {"name": "smime.p7m", "type": "application/pkcs7-mime", "blobId": "P1", "size": 806}
            ]
        });
        assert!(is_encrypted(&encrypted));
        let plain = json!({"attachments": [{"name": "report.pdf", "type": "application/pdf", "blobId": "P2"}]});
        assert!(!is_encrypted(&plain));
    }

    #[test]
    fn detects_an_encrypted_body_structure() {
        let m = json!({
            "bodyStructure": {
                "type": "application/pkcs7-mime",
                "name": "smime.p7m",
                "partId": "1",
                "blobId": "P1"
            }
        });
        assert!(is_encrypted(&m));
    }

    // ---- key store (the in-memory secrets backend under cfg(test)) -------------


    /// `MDMAIL_SMIME_CERT`/`_KEY` set in the environment is a fallback after the store.
    fn env_override() -> bool {
        std::env::var_os(CERT_ENV).is_some() || std::env::var_os(KEY_ENV).is_some()
    }

    #[test]
    fn import_stores_the_key_and_decrypts_with_it() {
        let _g = test_store_lock();
        if env_override() {
            return;
        }
        clear_key();
        assert!(info().is_none());
        assert!(!stored());
        let i = import_pem(
            include_bytes!("../tests/fixtures/smime/cert.pem"),
            include_bytes!("../tests/fixtures/smime/key.pem"),
            None,
        )
        .unwrap();
        assert_eq!(i.subject, "mdmail smime test");
        assert_eq!(i.not_after.len(), 10);
        assert!(!i.expired);
        assert!(stored());
        assert_eq!(info().as_ref(), Some(&i));
        assert_eq!(
            decrypt_stored(include_bytes!("../tests/fixtures/smime/a_256_iss.p7m")).unwrap(),
            include_bytes!("../tests/fixtures/smime/attach.eml")
        );
        clear_key();
        assert!(info().is_none());
        assert!(!stored());
        assert!(decrypt_stored(include_bytes!("../tests/fixtures/smime/a_256_iss.p7m")).is_none());
    }

    #[test]
    fn import_rejects_a_key_that_does_not_match_the_certificate() {
        let err = import_pem(
            include_bytes!("../tests/fixtures/smime/cert.pem"),
            include_bytes!("../tests/fixtures/smime/other_key.pem"),
            None,
        )
        .unwrap_err();
        assert!(err.contains("does not match"), "{err}");
    }

    #[test]
    fn import_unlocks_a_passphrase_protected_key() {
        let _g = test_store_lock();
        let cert = include_bytes!("../tests/fixtures/smime/cert.pem");
        let key = include_bytes!("../tests/fixtures/smime/key_enc.pem");
        let err = import_pem(cert, key, None).unwrap_err();
        assert!(err.contains("passphrase-protected"), "{err}");
        let err = import_pem(cert, key, Some("not the passphrase")).unwrap_err();
        assert!(err.contains("wrong passphrase"), "{err}");
        if env_override() {
            return;
        }
        let i = import_pem(cert, key, Some("smime-fixture")).unwrap();
        assert_eq!(i.subject, "mdmail smime test");
        clear_key();
    }

    #[test]
    fn import_unlocks_a_3des_sha1_key() {
        let _g = test_store_lock();
        if env_override() {
            return;
        }
        // macOS / LibreSSL `openssl pkcs12 -nocerts` writes PBES2 3DES-CBC with PBKDF2's
        // PRF omitted (= HMAC-SHA1): needs the pkcs8 "sha1-insecure" feature.
        let i = import_pem(
            include_bytes!("../tests/fixtures/smime/cert.pem"),
            include_bytes!("../tests/fixtures/smime/key_3des_sha1.pem"),
            Some("smime-fixture"),
        )
        .unwrap();
        assert_eq!(i.subject, "mdmail smime test");
        clear_key();
    }

    #[test]
    fn import_accepts_pem_with_openssl_bag_attributes() {
        let _g = test_store_lock();
        if env_override() {
            return;
        }
        // what `openssl pkcs12 -clcerts -nokeys` / `-nocerts` write before the PEM
        let mut cert = b"Bag Attributes\n    friendlyName: x\n    localKeyID: 01 02\n".to_vec();
        cert.extend_from_slice(include_bytes!("../tests/fixtures/smime/cert.pem"));
        let mut key = b"Bag Attributes\n    localKeyID: 01 02\nKey Attributes: <No Attributes>\n".to_vec();
        key.extend_from_slice(include_bytes!("../tests/fixtures/smime/key_enc.pem"));
        let i = import_pem(&cert, &key, Some("smime-fixture")).unwrap();
        assert_eq!(i.subject, "mdmail smime test");
        clear_key();
    }

    #[test]
    fn import_accepts_a_pkcs1_key_and_a_der_certificate() {
        let _g = test_store_lock();
        if env_override() {
            return;
        }
        let cert = certificate(include_bytes!("../tests/fixtures/smime/cert.pem")).unwrap();
        let der = cert.to_der().unwrap();
        let i = import_pem(&der, include_bytes!("../tests/fixtures/smime/key_pkcs1.pem"), None).unwrap();
        assert_eq!(i.subject, "mdmail smime test");
        clear_key();
    }

    /// Download all of a decrypted message's files decrypts and parses it once.
    #[test]
    fn a_batch_decrypts_each_message_once() {
        let _g = test_store_lock();
        if env_override() {
            return;
        }
        clear_key();
        import_pem(
            include_bytes!("../tests/fixtures/smime/cert.pem"),
            include_bytes!("../tests/fixtures/smime/key.pem"),
            None,
        )
        .unwrap();
        let encrypted = include_bytes!("../tests/fixtures/smime/a_256_iss.p7m").to_vec();
        let mut batch = Batch::default();
        let downloads = std::cell::Cell::new(0);
        let parent = |_: &str| {
            downloads.set(downloads.get() + 1);
            Ok(encrypted.clone())
        };
        let file = |i: usize| json!({"name": "blob.bin", "smime": {"parent": "P", "index": i}});
        assert_eq!(
            batch.fetch_with(&file(0), parent, |_| panic!("not a plain file")).unwrap(),
            b"attachment-bytes-0123456789abcdef".to_vec()
        );
        assert_eq!(downloads.get(), 1);
        // a failed parent is not asked for again in the same batch either
        let mut failing = Batch::default();
        let tries = std::cell::Cell::new(0);
        for _ in 0..3 {
            assert!(failing
                .fetch_with(&file(0), |_| { tries.set(tries.get() + 1); Err("offline".into()) }, |_| panic!())
                .is_err());
        }
        assert_eq!(tries.get(), 1);
        // anything else is a plain download
        assert_eq!(
            batch.fetch_with(&json!({"blobId": "b"}), |_| panic!("no parent"), |_| Ok(b"x".to_vec())).unwrap(),
            b"x".to_vec()
        );
        clear_key();
    }
}
