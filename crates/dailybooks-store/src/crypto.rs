//! 机密加解密。
//!
//! - 密钥文件：`config::key_path()`，32 字节随机数，权限 600，已存在则复用；
//! - 算法：AES-256-GCM（`ring`）；
//! - 密文格式：`"DBv3"`（4 字节魔数）+ 12 字节 nonce + ciphertext + 16 字节 tag；
//! - 落库：把上述二进制再做标准 base64，按 ASCII 字节存进 `BLOB` 列。

use base64::engine::general_purpose::{STANDARD, URL_SAFE};
use base64::Engine as _;
use ring::aead::{Aad, LessSafeKey, Nonce, UnboundKey, AES_256_GCM, NONCE_LEN};
use ring::rand::{SecureRandom, SystemRandom};
use std::fs::OpenOptions;
use std::io::{ErrorKind, Write};
use std::path::Path;

use crate::{StoreError, StoreResult};

/// 密文魔数。
pub const MAGIC: &[u8; 4] = b"DBv3";
/// 密钥长度（AES-256）。
pub const KEY_LEN: usize = 32;
/// GCM tag 长度。
const TAG_LEN: usize = 16;

/// 读取或创建密钥文件，返回 32 字节密钥。
///
/// - 文件已存在：读取并校验；长度不是 32 字节（也兼容 44 字符 base64 文本）时返回错误，
///   **不会覆盖**已存在的密钥文件（否则已加密的数据就解不开了）；
/// - 不存在：用系统随机源生成 32 字节，权限 600 写出。
pub fn load_or_create_key(path: &Path) -> StoreResult<[u8; KEY_LEN]> {
    match std::fs::read(path) {
        Ok(bytes) => {
            dailybooks_core::config::harden(path);
            parse_key_bytes(&bytes)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut key = [0u8; KEY_LEN];
            SystemRandom::new()
                .fill(&mut key)
                .map_err(|_| StoreError::Crypto("生成随机密钥失败".to_string()))?;
            match create_key_file(path, &key) {
                Ok(()) => {
                    dailybooks_core::config::harden(path);
                    Ok(key)
                }
                Err(err) if err.kind() == ErrorKind::AlreadyExists => {
                    // 并发创建：另一个进程先写出了密钥，直接读它的。
                    let bytes = std::fs::read(path)?;
                    dailybooks_core::config::harden(path);
                    parse_key_bytes(&bytes)
                }
                Err(err) => Err(err.into()),
            }
        }
        Err(err) => Err(err.into()),
    }
}

fn create_key_file(path: &Path, key: &[u8; KEY_LEN]) -> std::io::Result<()> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(path)?;
    file.write_all(key)?;
    file.sync_all()?;
    Ok(())
}

/// 解析密钥文件内容：优先按原始 32 字节；否则尝试 base64 文本（32 字节明文）。
fn parse_key_bytes(bytes: &[u8]) -> StoreResult<[u8; KEY_LEN]> {
    if bytes.len() == KEY_LEN {
        let mut key = [0u8; KEY_LEN];
        key.copy_from_slice(bytes);
        return Ok(key);
    }
    if let Ok(text) = std::str::from_utf8(bytes) {
        let text = text.trim();
        for decoded in [STANDARD.decode(text), URL_SAFE.decode(text)].into_iter() {
            if let Ok(raw) = decoded {
                if raw.len() == KEY_LEN {
                    let mut key = [0u8; KEY_LEN];
                    key.copy_from_slice(&raw);
                    return Ok(key);
                }
            }
        }
    }
    Err(StoreError::Crypto(format!(
        "密钥文件损坏：期望 {KEY_LEN} 字节随机密钥，实际 {} 字节",
        bytes.len()
    )))
}

/// 校验密文长度并切出 nonce / 密文+tag。
fn split_token(token: &[u8]) -> StoreResult<([u8; NONCE_LEN], &[u8])> {
    if token.len() < MAGIC.len() + NONCE_LEN + TAG_LEN {
        return Err(StoreError::Crypto(format!(
            "密文太短：{} 字节",
            token.len()
        )));
    }
    if &token[..MAGIC.len()] != MAGIC {
        return Err(StoreError::Crypto("密文魔数不是 DBv3".to_string()));
    }
    let mut nonce = [0u8; NONCE_LEN];
    nonce.copy_from_slice(&token[MAGIC.len()..MAGIC.len() + NONCE_LEN]);
    Ok((nonce, &token[MAGIC.len() + NONCE_LEN..]))
}

fn aead_key(key: &[u8; KEY_LEN]) -> StoreResult<LessSafeKey> {
    let unbound = UnboundKey::new(&AES_256_GCM, key)
        .map_err(|_| StoreError::Crypto("初始化 AES-256-GCM 密钥失败".to_string()))?;
    Ok(LessSafeKey::new(unbound))
}

/// 用给定密钥加密，返回原始密文：`"DBv3" + 12B nonce + ciphertext + tag`。
pub fn encrypt_raw_with_key(key: &[u8; KEY_LEN], plaintext: &str) -> StoreResult<Vec<u8>> {
    let aead = aead_key(key)?;
    let mut nonce = [0u8; NONCE_LEN];
    SystemRandom::new()
        .fill(&mut nonce)
        .map_err(|_| StoreError::Crypto("生成 nonce 失败".to_string()))?;
    // ring 0.17 的 seal_in_place_append_tag 支持 Vec：原地加密并在末尾追加 tag。
    let mut in_out = plaintext.as_bytes().to_vec();
    aead.seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::empty(),
        &mut in_out,
    )
    .map_err(|_| StoreError::Crypto("加密失败".to_string()))?;
    let mut out = Vec::with_capacity(MAGIC.len() + NONCE_LEN + in_out.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&nonce);
    out.extend_from_slice(&in_out);
    Ok(out)
}

/// 用给定密钥解密原始密文。
pub fn decrypt_raw_with_key(key: &[u8; KEY_LEN], token: &[u8]) -> StoreResult<String> {
    let (nonce, ct) = split_token(token)?;
    let aead = aead_key(key)?;
    let mut in_out = ct.to_vec();
    let plaintext = aead
        .open_in_place(
            Nonce::assume_unique_for_key(nonce),
            Aad::empty(),
            &mut in_out,
        )
        .map_err(|_| StoreError::Crypto("解密失败：密钥不对或密文被篡改".to_string()))?;
    String::from_utf8(plaintext.to_vec())
        .map_err(|_| StoreError::Crypto("解密结果不是合法的 UTF-8".to_string()))
}

/// 读取/创建默认密钥文件并加密（原始密文）。
pub fn encrypt_raw(plaintext: &str) -> StoreResult<Vec<u8>> {
    let key = load_or_create_key(&dailybooks_core::config::key_path())?;
    encrypt_raw_with_key(&key, plaintext)
}

/// 用指定路径的密钥加密（服务层按自己的数据目录传密钥路径，不依赖进程环境变量）。
pub fn encrypt_with_key_path(plaintext: &str, key_path: &Path) -> StoreResult<Vec<u8>> {
    let key = load_or_create_key(key_path)?;
    encrypt_raw_with_key(&key, plaintext)
}

/// 用指定路径的密钥解密（不会凭空生成新密钥）。
pub fn decrypt_with_key_path(token: &[u8], key_path: &Path) -> StoreResult<String> {
    let key = load_existing_key_at(key_path)?;
    decrypt_blob_with_key(&key, token)
}

/// 仅读取已存在的密钥文件（解密时用，不会凭空生成新密钥）。
fn load_existing_key() -> StoreResult<[u8; KEY_LEN]> {
    load_existing_key_at(&dailybooks_core::config::key_path())
}

fn load_existing_key_at(path: &Path) -> StoreResult<[u8; KEY_LEN]> {
    match std::fs::read(path) {
        Ok(bytes) => {
            dailybooks_core::config::harden(&path);
            parse_key_bytes(&bytes)
        }
        Err(err) if err.kind() == ErrorKind::NotFound => Err(StoreError::Crypto(
            "密钥文件不存在，无法解密已保存的密文".to_string(),
        )),
        Err(err) => Err(err.into()),
    }
}

/// 读取密钥文件并解密（原始密文）。
pub fn decrypt_raw(token: &[u8]) -> StoreResult<String> {
    let key = load_existing_key()?;
    decrypt_raw_with_key(&key, token)
}

/// 加密并编码成 base64 字节（存 `BLOB` 列用）。
pub fn encrypt(plaintext: &str) -> StoreResult<Vec<u8>> {
    let raw = encrypt_raw(plaintext)?;
    Ok(STANDARD.encode(raw).into_bytes())
}

/// 解密 `BLOB` 列里的密文；同时兼容原始二进制（直接以 `DBv3` 开头）和 base64 文本。
pub fn decrypt(blob: &[u8]) -> StoreResult<String> {
    let key = load_existing_key()?;
    decrypt_blob_with_key(&key, blob)
}

fn decrypt_blob_with_key(key: &[u8; KEY_LEN], blob: &[u8]) -> StoreResult<String> {
    let raw = if blob.starts_with(MAGIC) {
        blob.to_vec()
    } else {
        let text = std::str::from_utf8(blob)
            .map_err(|_| StoreError::Crypto("密文既不是 DBv3 二进制也不是合法 base64".to_string()))?;
        STANDARD
            .decode(text.trim())
            .map_err(|_| StoreError::Crypto("密文 base64 解码失败".to_string()))?
    };
    decrypt_raw_with_key(key, &raw)
}

/// 幂等加密工具（给内部用）：用显式密钥加密再存 base64。
pub fn encrypt_with_key(key: &[u8; KEY_LEN], plaintext: &str) -> StoreResult<Vec<u8>> {
    Ok(STANDARD
        .encode(encrypt_raw_with_key(key, plaintext)?)
        .into_bytes())
}

/// 给前端看的脱敏串：前 3 位 + `****` + 后 4 位；太短（≤7）整串打码；空串返回空串。
pub fn mask(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.is_empty() {
        return String::new();
    }
    if chars.len() <= 7 {
        return "*".repeat(chars.len());
    }
    let head: String = chars[..3].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}****{tail}")
}

/// `mask` 的别名，方便旧代码命名习惯。
pub fn mask_secret(secret: &str) -> String {
    mask(secret)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_key(seed: u8) -> [u8; KEY_LEN] {
        let mut key = [0u8; KEY_LEN];
        for (i, b) in key.iter_mut().enumerate() {
            *b = seed.wrapping_add(i as u8);
        }
        key
    }

    #[test]
    fn raw_roundtrip_and_format() {
        let key = test_key(7);
        let plain = "user@example.com / 超长密码·with symbols !@#$%";
        let token = encrypt_raw_with_key(&key, plain).unwrap();
        assert_eq!(&token[..4], b"DBv3");
        assert_eq!(token.len(), 4 + 12 + plain.as_bytes().len() + 16);
        assert!(!token.windows(plain.len()).any(|w| w == plain.as_bytes()));
        assert_eq!(decrypt_raw_with_key(&key, &token).unwrap(), plain);

        // 同一明文两次加密 nonce 不同
        let token2 = encrypt_raw_with_key(&key, plain).unwrap();
        assert_ne!(token, token2);
    }

    #[test]
    fn tamper_and_wrong_key_fail() {
        let key = test_key(1);
        let token = encrypt_raw_with_key(&key, "secret-value").unwrap();
        // 篡改密文（最后一个字节是 tag 的一部分）
        let mut bad = token.clone();
        let last = bad.len() - 1;
        bad[last] ^= 0x01;
        assert!(decrypt_raw_with_key(&key, &bad).is_err());

        // 篡改 nonce
        let mut bad_nonce = token.clone();
        bad_nonce[4] ^= 0x80;
        assert!(decrypt_raw_with_key(&key, &bad_nonce).is_err());

        // 错误密钥
        let other = test_key(99);
        assert!(decrypt_raw_with_key(&other, &token).is_err());

        // 魔数/长度不对
        assert!(decrypt_raw_with_key(&key, b"not-a-token").is_err());
        assert!(decrypt_raw_with_key(&key, b"DBv3short").is_err());
    }

    #[test]
    fn blob_base64_roundtrip_and_tamper() {
        let key = test_key(3);
        let blob = encrypt_with_key(&key, "中文密钥 abc").unwrap();
        // BLOB 存的是 base64 ASCII，解码后是 DBv3 二进制
        let decoded = STANDARD.decode(&blob).unwrap();
        assert_eq!(&decoded[..4], b"DBv3");
        assert_eq!(decrypt_blob_with_key(&key, &blob).unwrap(), "中文密钥 abc");

        // 篡改 base64 字符
        let mut bad = blob.clone();
        let mid = bad.len() / 2;
        bad[mid] = if bad[mid] == b'A' { b'B' } else { b'A' };
        assert!(decrypt_blob_with_key(&key, &bad).is_err());

        // 兼容直接存原始二进制
        assert_eq!(
            decrypt_blob_with_key(&key, &decoded).unwrap(),
            "中文密钥 abc"
        );
    }

    #[test]
    fn mask_shape() {
        assert_eq!(mask(""), "");
        assert_eq!(mask("abc"), "***");
        assert_eq!(mask("sk-1234567890abcdef"), "sk-****cdef");
        assert_eq!(mask("中文密钥abcdefg"), "中文密****defg");
    }

    #[test]
    fn key_file_created_reused_and_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("sub").join("secret.key");
        let k1 = load_or_create_key(&path).unwrap();
        assert!(path.exists());
        assert_eq!(std::fs::read(&path).unwrap().len(), KEY_LEN);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600, "密钥文件权限应为 600");
        }
        let k2 = load_or_create_key(&path).unwrap();
        assert_eq!(k1, k2, "已存在的密钥文件必须复用");

        // 损坏的密钥文件不能被覆盖
        let bad_path = dir.path().join("bad.key");
        std::fs::write(&bad_path, b"short").unwrap();
        assert!(load_or_create_key(&bad_path).is_err());
        assert_eq!(std::fs::read(&bad_path).unwrap(), b"short");
    }

    #[test]
    fn key_file_accepts_base64_text() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("b64.key");
        let raw = test_key(42);
        std::fs::write(&path, STANDARD.encode(raw)).unwrap();
        assert_eq!(load_or_create_key(&path).unwrap(), raw);
    }
}
