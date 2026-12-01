//! 加密层：Argon2id 派生密钥 + XChaCha20-Poly1305 认证加密
//!
//! 采用两级密钥，改密码时不用重写全部数据：
//!
//! ```text
//! 用户密码 --Argon2id(salt)--> KEK --解封--> DEK --解密--> 节点/附件
//!                                 |
//!                     wrapped_dek 存在库的 meta 表里
//! ```
//!
//! * DEK（数据密钥）随机生成，真正用来加密正文与附件；
//! * KEK（口令密钥）由密码派生，只用来包裹 DEK；
//! * 改密码 = 换 salt、重新包裹 DEK，O(1)，不碰数据。
//!
//! 首次加密 / 取消加密才需要整库重写（见 `Library::set_password`）。

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::aead::{Aead, KeyInit};
use chacha20poly1305::{Key, XChaCha20Poly1305, XNonce};
use serde::{Deserialize, Serialize};

pub type Result<T> = std::result::Result<T, String>;

/// 用于验证密码是否正确的固定明文
const CHECK_PLAIN: &[u8] = b"inkbase::vault::check::v1";

/// 每条密文的格式：24 字节随机 nonce + 密文（含 16 字节认证标签）
const NONCE_LEN: usize = 24;

/// Argon2id 默认参数：约 32MB 内存、3 轮迭代。麒麟 ARM 上约 0.2~0.4 秒。
pub const KDF_M: u32 = 32768;
pub const KDF_T: u32 = 3;
pub const KDF_P: u32 = 1;

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct KdfParams {
    /// 十六进制编码的盐（16 字节）
    pub salt: String,
    pub m: u32,
    pub t: u32,
    pub p: u32,
}

impl KdfParams {
    pub fn new() -> Self {
        Self {
            salt: to_hex(&rand_bytes(16)),
            m: KDF_M,
            t: KDF_T,
            p: KDF_P,
        }
    }
}

pub fn rand_bytes(n: usize) -> Vec<u8> {
    let mut buf = vec![0u8; n];
    // 极少数环境拿不到系统熵源时退回时间戳混合，仍然可用（只是随机性变差）
    if getrandom::getrandom(&mut buf).is_err() {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0x9E37_79B9_7F4A_7C15);
        let mut x = seed | 1;
        for b in buf.iter_mut() {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            *b = (x & 0xff) as u8;
        }
    }
    buf
}

pub fn to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(HEX[(b >> 4) as usize] as char);
        s.push(HEX[(b & 0x0f) as usize] as char);
    }
    s
}

pub fn from_hex(s: &str) -> Option<Vec<u8>> {
    let s = s.trim();
    if s.len() % 2 != 0 {
        return None;
    }
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(s.len() / 2);
    let val = |c: u8| -> Option<u8> {
        match c {
            b'0'..=b'9' => Some(c - b'0'),
            b'a'..=b'f' => Some(c - b'a' + 10),
            b'A'..=b'F' => Some(c - b'A' + 10),
            _ => None,
        }
    };
    for pair in bytes.chunks(2) {
        out.push((val(pair[0])? << 4) | val(pair[1])?);
    }
    Some(out)
}

/// 由密码与参数派生 32 字节密钥（KEK）
fn derive_key(password: &str, params: &KdfParams) -> Result<[u8; 32]> {
    let salt = from_hex(&params.salt).ok_or("密钥参数损坏：salt 非法")?;
    if salt.len() < 8 {
        return Err("密钥参数损坏：salt 过短".into());
    }
    let p = Params::new(params.m, params.t, params.p, Some(32))
        .map_err(|e| format!("密钥参数非法：{}", e))?;
    let a2 = Argon2::new(Algorithm::Argon2id, Version::V0x13, p);
    let mut out = [0u8; 32];
    a2.hash_password_into(password.as_bytes(), &salt, &mut out)
        .map_err(|e| format!("密钥派生失败：{}", e))?;
    Ok(out)
}

fn seal_with(key: &[u8; 32], plain: &[u8]) -> Result<Vec<u8>> {
    let cipher = XChaCha20Poly1305::new(Key::from_slice(key));
    let nonce_bytes = rand_bytes(NONCE_LEN);
    let nonce = XNonce::from_slice(&nonce_bytes);
    let ct = cipher
        .encrypt(nonce, plain)
        .map_err(|_| "加密失败".to_string())?;
    let mut out = Vec::with_capacity(NONCE_LEN + ct.len());
    out.extend_from_slice(&nonce_bytes);
    out.extend_from_slice(&ct);
    Ok(out)
}

fn open_with(key: &[u8; 32], blob: &[u8]) -> Result<Vec<u8>> {
    if blob.len() <= NONCE_LEN {
        return Err("密文长度异常".into());
    }
    let (nonce_bytes, ct) = blob.split_at(NONCE_LEN);
    let cipher = XChaCha20Poly1305::new(Key::from_slice(key));
    cipher
        .decrypt(XNonce::from_slice(nonce_bytes), ct)
        .map_err(|_| "解密失败（密码错误或数据损坏）".to_string())
}

/// 已解锁的库密钥
pub struct Vault {
    dek: [u8; 32],
    pub params: KdfParams,
}

impl Vault {
    /// 首次设置密码：随机生成 DEK，用密码派生的 KEK 包裹
    /// 返回 (Vault, wrapped_dek)
    pub fn create(password: &str) -> Result<(Self, Vec<u8>)> {
        let mut dek = [0u8; 32];
        dek.copy_from_slice(&rand_bytes(32));
        let params = KdfParams::new();
        let kek = derive_key(password, &params)?;
        let wrapped = seal_with(&kek, &dek)?;
        Ok((
            Self {
                dek,
                params: params.clone(),
            },
            wrapped,
        ))
    }

    /// 用密码解封 DEK
    pub fn unlock(password: &str, params: &KdfParams, wrapped_dek: &[u8]) -> Result<Self> {
        let kek = derive_key(password, params)?;
        let dek = open_with(&kek, wrapped_dek).map_err(|_| "密码错误".to_string())?;
        if dek.len() != 32 {
            return Err("密钥数据损坏".into());
        }
        let mut k = [0u8; 32];
        k.copy_from_slice(&dek);
        Ok(Self {
            dek: k,
            params: params.clone(),
        })
    }

    /// 换密码：新 salt、重新包裹同一个 DEK。不触碰任何数据。
    /// 返回 (新的参数, 新的 wrapped_dek)
    pub fn rewrap(&self, new_password: &str) -> Result<(KdfParams, Vec<u8>)> {
        let params = KdfParams::new();
        let kek = derive_key(new_password, &params)?;
        let wrapped = seal_with(&kek, &self.dek)?;
        Ok((params, wrapped))
    }

    pub fn seal(&self, plain: &[u8]) -> Result<Vec<u8>> {
        seal_with(&self.dek, plain)
    }

    pub fn open(&self, blob: &[u8]) -> Result<Vec<u8>> {
        open_with(&self.dek, blob)
    }

    /// 密码校验块：能解开说明 DEK 正确
    pub fn check_blob(&self) -> Result<Vec<u8>> {
        self.seal(CHECK_PLAIN)
    }

    pub fn verify_check(&self, blob: &[u8]) -> bool {
        matches!(self.open(blob), Ok(v) if v == CHECK_PLAIN)
    }
}

/// 给用户看的算法说明
pub fn algo_note() -> &'static str {
    "Argon2id（32MB / 3 轮）+ XChaCha20-Poly1305 认证加密"
}
