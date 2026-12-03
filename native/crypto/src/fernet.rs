
use aes::cipher::{block_padding::Pkcs7, BlockDecryptMut, BlockEncryptMut, KeyIvInit};
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use base64::Engine;
use hmac::{Hmac, Mac};
use sha2::Sha256;
use subtle::ConstantTimeEq;

type HmacSha256 = Hmac<Sha256>;
type Aes128CbcEnc = cbc::Encryptor<aes::Aes128>;
type Aes128CbcDec = cbc::Decryptor<aes::Aes128>;

#[derive(Debug, thiserror::Error)]
pub enum FernetError {
    #[error("invalid_token: неверный формат токена")]
    Malformed,
    #[error("invalid_token: неверная версия токена")]
    BadVersion,
    #[error("invalid_token: неверный ключ или токен повреждён")]
    BadSignature,
    #[error("invalid_token: длина токена меньше минимума")]
    TooShort,
}

fn b64_decode(s: &str) -> Result<Vec<u8>, FernetError> {
    URL_SAFE_NO_PAD
        .decode(s.trim().trim_end_matches('='))
        .map_err(|_| FernetError::Malformed)
}

pub struct Fernet {
    signing_key: [u8; 16],
    encryption_key: [u8; 16],
}

impl Fernet {
        pub fn new(key: &str) -> Result<Fernet, FernetError> {
        let raw = b64_decode(key)?;
        if raw.len() != 32 {
            return Err(FernetError::Malformed);
        }
        let mut signing_key = [0u8; 16];
        let mut encryption_key = [0u8; 16];
        signing_key.copy_from_slice(&raw[..16]);
        encryption_key.copy_from_slice(&raw[16..]);
        Ok(Fernet {
            signing_key,
            encryption_key,
        })
    }

    fn hmac(&self, data: &[u8]) -> [u8; 32] {
        let mut mac = <HmacSha256 as Mac>::new_from_slice(&self.signing_key)
            .expect("HMAC принимает ключ любого размера");
        mac.update(data);
        mac.finalize().into_bytes().into()
    }

    pub fn encrypt(&self, plaintext: &[u8]) -> String {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        self.encrypt_at_time(plaintext, now)
    }

        pub fn encrypt_at_time(&self, plaintext: &[u8], ts: u64) -> String {
        let mut iv = [0u8; 16];
        getrandom_fill(&mut iv);

        let ciphertext = <Aes128CbcEnc as KeyIvInit>::new_from_slices(&self.encryption_key, &iv)
            .expect("AES-128 ключ и IV ровно 16 байт")
            .encrypt_padded_vec_mut::<Pkcs7>(plaintext);

        let mut body = Vec::with_capacity(1 + 8 + 16 + ciphertext.len());
        body.push(0x80);
        body.extend_from_slice(&ts.to_be_bytes());
        body.extend_from_slice(&iv);
        body.extend_from_slice(&ciphertext);
        let mac = self.hmac(&body);

        let mut token_bytes = body;
        token_bytes.extend_from_slice(&mac);
                let mut token = URL_SAFE_NO_PAD.encode(&token_bytes);
        while token.len() % 4 != 0 {
            token.push('=');
        }
        token
    }

    pub fn decrypt(&self, token: &str) -> Result<Vec<u8>, FernetError> {
        let bytes = b64_decode(token)?;
                if bytes.len() < 73 {
            return Err(FernetError::TooShort);
        }
        if bytes[0] != 0x80 {
            return Err(FernetError::BadVersion);
        }
        let (body, mac) = bytes.split_at(bytes.len() - 32);
        let expected = self.hmac(body);
        if expected.ct_eq(mac).unwrap_u8() != 1 {
            return Err(FernetError::BadSignature);
        }
        let iv = &body[9..25];
        let ciphertext = &body[25..];

        <Aes128CbcDec as KeyIvInit>::new_from_slices(&self.encryption_key, iv)
            .map_err(|_| FernetError::Malformed)?
            .decrypt_padded_vec_mut::<Pkcs7>(ciphertext)
            .map_err(|_| FernetError::BadSignature)
    }
}

pub fn generate_key() -> String {
    let mut raw = [0u8; 32];
    getrandom_fill(&mut raw);
    let mut out = URL_SAFE_NO_PAD.encode(raw);
    while out.len() % 4 != 0 {
        out.push('=');
    }
    out
}

fn getrandom_fill(buf: &mut [u8]) {
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn SystemFunction036(random_buffer: *mut u8, random_buffer_length: u32) -> u8;
    }
    if buf.is_empty() {
        return;
    }
        let ok =
        unsafe { SystemFunction036(buf.as_mut_ptr(), buf.len().min(u32::MAX as usize) as u32) };
    assert_eq!(ok, 1, "RtlGenRandom failed");
}
