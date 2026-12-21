use crate::error::CoreError;
// 云盘登录加密纯函数单点（对齐 Mobile lib/src/cloud/providers/http_login_support.dart）。
//
// 三端登录链路复用：天翼（189）RSA-PKCS1 hex、139 mcloud RSA-PKCS1 b64、
// 139 encryptMsg AES-128-ECB-PKCS7 b64、天翼 encryptConf pubKey（X.509 SPKI
// DER）手写 ASN.1 解析。基准 Dart 实现无固定输入输出向量（无单测），本模块
// 按算法构造已知向量（FIPS-197 AES、Mersenne 素数 RSA 自解密回环）做对照。
//
// 与 Dart 的行为差异（有意保持一致，便于回环替换）：
// - parse_spki_public_key 不剥离 INTEGER 的前导 0x00 字节（Dart 原样拼接，
//   hex 前导 "00" 对 BigInt/from_str_radix 解析无影响）；
// - rsa_pkcs1 加密填充字节来自系统随机源（Dart pointycastle 亦为随机），
//   无法产出固定密文，测试以「用测试私钥解密回环 + EM 结构断言」验证。

use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use num_bigint::BigUint;

/// 十六进制字符串 → BigUint（容忍奇数长度/前导零，Dart BigInt.parse 同语义）。
fn biguint_from_hex(s: &str) -> Result<BigUint, CoreError> {
    let s = s.trim();
    if s.is_empty() || !s.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(CoreError::from("RSA 公钥参数格式错误".to_string()));
    }
    let padded = if s.len() % 2 == 1 {
        format!("0{s}")
    } else {
        s.to_string()
    };
    let bytes: Vec<u8> = (0..padded.len() / 2)
        .map(|i| u8::from_str_radix(&padded[i * 2..i * 2 + 2], 16))
        .collect::<Result<_, _>>()
        .map_err(|_| "RSA 公钥参数格式错误".to_string())?;
    Ok(BigUint::from_bytes_be(&bytes))
}

// ── RSA PKCS#1 v1.5 公钥加密 ─────────────────────────────

/// RSA PKCS#1 v1.5 加密：EM = 0x00 || 0x02 || PS(≥8 非零随机) || 0x00 || msg，
/// 输出与模数等长（大端）。
fn rsa_pkcs1_encrypt(
    plain: &[u8],
    modulus_hex: &str,
    exponent_hex: &str,
) -> Result<Vec<u8>, CoreError> {
    let n = biguint_from_hex(modulus_hex)?;
    let e = biguint_from_hex(exponent_hex)?;
    if n <= BigUint::from(1u8) || e == BigUint::from(0u8) {
        return Err(CoreError::from("RSA 公钥参数非法".to_string()));
    }
    let k = (n.bits() as usize).div_ceil(8);
    // PKCS#1 v1.5 最小填充长度：至少 8 字节 PS + 3 字节固定头。
    if plain.len() > k.saturating_sub(11) {
        return Err(CoreError::from("RSA 明文过长".to_string()));
    }
    let ps_len = k - 3 - plain.len();
    let mut em = Vec::with_capacity(k);
    em.push(0x00);
    em.push(0x02);
    // 非零随机填充（拒绝式采样）。
    let mut rng = vec![0u8; ps_len * 2];
    getrandom::fill(&mut rng).map_err(|_| "随机源不可用".to_string())?;
    for &b in rng.iter() {
        if em.len() - 2 >= ps_len {
            break;
        }
        if b != 0 {
            em.push(b);
        }
    }
    if em.len() - 2 < ps_len {
        return Err(CoreError::from("随机源熵不足".to_string()));
    }
    em.push(0x00);
    em.extend_from_slice(plain);

    let m = BigUint::from_bytes_be(&em);
    let c = m.modpow(&e, &n);
    let mut out = c.to_bytes_be();
    if out.len() < k {
        let mut padded = vec![0u8; k - out.len()];
        padded.extend_from_slice(&out);
        out = padded;
    }
    Ok(out)
}

/// RSA PKCS#1 v1.5 公钥加密，hex 输出（对齐 Dart rsaPkcs1Hex，天翼 logbox 用）。
pub fn rsa_pkcs1_encrypt_hex(
    plain: &str,
    modulus_hex: &str,
    exponent_hex: &str,
) -> Result<String, CoreError> {
    rsa_pkcs1_encrypt(plain.as_bytes(), modulus_hex, exponent_hex)
        .map(|b| b.iter().map(|x| format!("{x:02x}")).collect())
}

/// RSA PKCS#1 v1.5 公钥加密，base64 输出（对齐 Dart rsaPkcs1B64，139 mcloud-skey 用）。
pub fn rsa_pkcs1_encrypt_b64(
    plain: &str,
    modulus_hex: &str,
    exponent_hex: &str,
) -> Result<String, CoreError> {
    rsa_pkcs1_encrypt(plain.as_bytes(), modulus_hex, exponent_hex).map(|b| B64.encode(b))
}

// ── AES-ECB PKCS#7 ───────────────────────────────────────

/// AES-ECB + PKCS#7 加密（key 16/24/32 字节）。对齐 Dart
/// aesEcbPkcs7B64（PaddedBlockCipherImpl(PKCS7Padding(), ECBBlockCipher)）。
pub fn aes_ecb_pkcs7_encrypt(key: &[u8], data: &[u8]) -> Result<Vec<u8>, CoreError> {
    use aes::cipher::generic_array::GenericArray;
    use aes::cipher::{BlockEncrypt, KeyInit};
    if !matches!(key.len(), 16 | 24 | 32) {
        return Err(CoreError::from(
            "AES 密钥长度必须为 16/24/32 字节".to_string(),
        ));
    }
    fn ecb_encrypt<C: BlockEncrypt + KeyInit>(key: &[u8], data: &mut [u8]) {
        let cipher = C::new_from_slice(key).expect("AES-ECB key length is validated by the caller");
        for chunk in data.as_chunks_mut::<16>().0 {
            cipher.encrypt_block(GenericArray::from_mut_slice(chunk));
        }
    }
    // PKCS#7：pad_len ∈ 1..=16（数据整块对齐时补整块）。
    let pad_len = 16 - (data.len() % 16);
    let mut buf = data.to_vec();
    buf.extend(std::iter::repeat_n(pad_len as u8, pad_len));
    match key.len() {
        16 => ecb_encrypt::<aes::Aes128>(key, &mut buf),
        24 => ecb_encrypt::<aes::Aes192>(key, &mut buf),
        _ => ecb_encrypt::<aes::Aes256>(key, &mut buf),
    }
    Ok(buf)
}

/// AES-128-ECB PKCS#7 加密（base64 输出，key 为 UTF-8 字符串；139 encryptMsg 用）。
pub fn aes_ecb_pkcs7_encrypt_b64(plain: &str, key: &str) -> Result<String, CoreError> {
    aes_ecb_pkcs7_encrypt(key.as_bytes(), plain.as_bytes()).map(|b| B64.encode(b))
}

// ── X.509 SubjectPublicKeyInfo（DER）手写解析 ────────────

/// 极简 DER TLV 读取：返回 (tag, content_start, content_end)，移动 `pos` 越过
/// 整个元素。支持长形式长度编码。
fn der_item(d: &[u8], pos: &mut usize) -> Option<(u8, usize, usize)> {
    if *pos + 2 > d.len() {
        return None;
    }
    let tag = d[*pos];
    *pos += 1;
    let mut len = d[*pos] as usize;
    *pos += 1;
    if len & 0x80 != 0 {
        let nb = len & 0x7f;
        if nb == 0 || nb > 4 || *pos + nb > d.len() {
            return None;
        }
        len = 0;
        for i in 0..nb {
            len = (len << 8) | d[*pos + i] as usize;
        }
        *pos += nb;
    }
    if *pos + len > d.len() {
        return None;
    }
    let (start, end) = (*pos, *pos + len);
    *pos = end;
    Some((tag, start, end))
}

/// 解析 base64 编码的 X.509 SubjectPublicKeyInfo（天翼 encryptConf pubKey），
/// 返回 (modulus_hex, exponent_hex)。与 Dart parseSpki 逐行对齐：不剥离
/// INTEGER 前导 0x00，BIT STRING 首字节（未用位数，RSA 恒为 0）跳过。
pub fn parse_spki_public_key(b64_key: &str) -> Option<(String, String)> {
    let d = B64.decode(b64_key.trim()).ok()?;
    let mut pos = 0usize;
    // 外层 SEQUENCE
    let top = der_item(&d, &mut pos)?;
    if top.0 != 0x30 {
        return None;
    }
    // 子项从外层内容起点重新定位（Dart 同款：pos = top.$2）
    pos = top.1;
    // AlgorithmIdentifier（SEQUENCE）
    let alg = der_item(&d, &mut pos)?;
    if alg.0 != 0x30 {
        return None;
    }
    // BIT STRING
    let bit = der_item(&d, &mut pos)?;
    if bit.0 != 0x03 {
        return None;
    }
    if bit.2 - bit.1 < 1 {
        return None;
    }
    // BIT STRING 内容首字节是未用位数（RSA 恒为 0），跳过。
    pos = bit.1 + 1;
    // 内层 SEQUENCE（rsaPublicKey）
    let rsa = der_item(&d, &mut pos)?;
    if rsa.0 != 0x30 {
        return None;
    }
    pos = rsa.1;
    let n = der_item(&d, &mut pos)?;
    let e = der_item(&d, &mut pos)?;
    if n.0 != 0x02 || e.0 != 0x02 {
        return None;
    }
    let hex = |b: &[u8]| b.iter().map(|x| format!("{x:02x}")).collect::<String>();
    Some((hex(&d[n.1..n.2]), hex(&d[e.1..e.2])))
}

#[cfg(test)]
#[path = "auth_crypto_tests.rs"]
mod tests;
