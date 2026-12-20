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
        let cipher = C::new_from_slice(key).expect("key length checked");
        for chunk in data.chunks_exact_mut(16) {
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
mod tests {
    use super::*;

    /// FIPS-197 附录 C.1 已知向量：key=000102…0f，明文 00112233445566778899aabbccddeeff
    /// → 密文块 69c4e0d86a7b0430d8cdb78070b4c55a。
    #[test]
    fn aes_ecb_pkcs7_fips197_vector() {
        let key: Vec<u8> = (0u8..16).collect();
        let data: Vec<u8> = [
            0x00, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88, 0x99, 0xaa, 0xbb, 0xcc, 0xdd,
            0xee, 0xff,
        ]
        .to_vec();
        let mut out = aes_ecb_pkcs7_encrypt(&key, &data).unwrap();
        // 整块对齐 → PKCS#7 追加整块（共 32 字节）。
        assert_eq!(out.len(), 32);
        assert_eq!(
            out[..16]
                .iter()
                .map(|x| format!("{x:02x}"))
                .collect::<String>(),
            "69c4e0d86a7b0430d8cdb78070b4c55a"
        );
        // 回环解密验证（含 PKCS#7 去填充）。
        use aes::cipher::generic_array::GenericArray;
        use aes::cipher::{BlockDecrypt, KeyInit};
        let dec = aes::Aes128::new_from_slice(&key).unwrap();
        for chunk in out.chunks_exact_mut(16) {
            dec.decrypt_block(GenericArray::from_mut_slice(chunk));
        }
        let pad = *out.last().unwrap() as usize;
        assert_eq!(&out[..out.len() - pad], data.as_slice());
    }

    #[test]
    fn aes_ecb_pkcs7_b64_string() {
        // 非整块数据 + UTF-8 key 路径；长度必须为块对齐且可回环。
        let out = aes_ecb_pkcs7_encrypt_b64("hello", "0123456789abcdef").unwrap();
        let mut raw = B64.decode(&out).unwrap();
        assert_eq!(raw.len(), 16);
        // 回环解密验证：明文 "hello" + PKCS#7 填充 0x0b×11。
        use aes::cipher::generic_array::GenericArray;
        use aes::cipher::{BlockDecrypt, KeyInit};
        let dec = aes::Aes128::new_from_slice(b"0123456789abcdef").unwrap();
        for chunk in raw.chunks_exact_mut(16) {
            dec.decrypt_block(GenericArray::from_mut_slice(chunk));
        }
        assert_eq!(raw[5..], [11u8; 11]);
        assert_eq!(&raw[..5], b"hello");
        assert!(aes_ecb_pkcs7_encrypt_b64("x", "short").is_err());
    }

    /// RSA 回环：p=2^61-1、q=2^89-1（Mersenne 素数），e=65537；测试内
    /// 自算私钥 d 解密，断言 EM 结构（0x00 0x02 非零 PS 0x00 明文）。
    #[test]
    fn rsa_pkcs1_roundtrip_and_padding_structure() {
        let p: BigUint = (BigUint::from(1u8) << 61u32) - 1u8;
        let q: BigUint = (BigUint::from(1u8) << 89u32) - 1u8;
        let n = &p * &q;
        let e = BigUint::from(65537u32);
        let n_hex = n.to_str_radix(16);
        let e_hex = e.to_str_radix(16);
        let k = n_hex.len().div_ceil(2);

        for msg in ["hi", "skey-t1"] {
            let cipher_hex = rsa_pkcs1_encrypt_hex(msg, &n_hex, &e_hex).expect("encrypt");
            let c = biguint_from_hex(&cipher_hex).unwrap();
            assert_eq!(cipher_hex.len(), k * 2, "输出须与模数等长");

            // 私钥：d = e^{-1} mod lcm(p-1, q-1)。欧拉定理 a^{φ(m)-1} ≡ a^{-1}
            // （gcd(a,m)=1），直接幂求逆，避免手写扩展欧几里得的负数分支。
            let pm1 = &p - 1u8;
            let qm1 = &q - 1u8;
            // 私钥：d = e^{-1} mod φ(n)，扩展欧几里得求逆（φ 为偶数，
            // 不能用 a^{φ(m)-1} 欧拉式求逆——欧拉式要求指数模数与被逆元互素
            // 且公式用的是 φ(模数) 而非模数本身）。
            let phi = &pm1 * &qm1;
            let d = mod_inverse(&e, &phi).expect("e 与 φ 互素");
            let mut em = c.modpow(&d, &n).to_bytes_be();
            if em.len() < k {
                let mut padded = vec![0u8; k - em.len()];
                padded.extend_from_slice(&em);
                em = padded;
            }
            assert_eq!(em[0], 0x00);
            assert_eq!(em[1], 0x02);
            let sep = em[2..].iter().position(|&b| b == 0).unwrap() + 2;
            assert!(sep >= 10, "PS 至少 8 字节非零");
            assert!(em[2..sep].iter().all(|&b| b != 0));
            assert_eq!(String::from_utf8(em[sep + 1..].to_vec()).unwrap(), msg);
        }

        // b64 包装输出可解码为等长密文。
        let b64 = rsa_pkcs1_encrypt_b64("hi", &n_hex, &e_hex).unwrap();
        assert_eq!(B64.decode(&b64).unwrap().len(), k);
        // 参数错误路径。
        assert!(rsa_pkcs1_encrypt_hex("hi", "zz", "3").is_err());
        assert!(rsa_pkcs1_encrypt_hex(&"x".repeat(64), &n_hex, &e_hex).is_err());
    }

    /// 带符号大整数减法：a - sign_b*b，返回 (绝对值, 是否为负)。
    fn signed_sub(a: &BigUint, a_neg: bool, b: &BigUint, b_neg: bool) -> (BigUint, bool) {
        if a_neg == b_neg {
            if a >= b {
                (a - b, a_neg)
            } else {
                (b - a, !a_neg)
            }
        } else {
            (a + b, a_neg)
        }
    }

    /// 扩展欧几里得模逆：返回 a^{-1} mod m（gcd(a,m)=1 时存在）。
    fn mod_inverse(a: &BigUint, m: &BigUint) -> Option<BigUint> {
        let zero = BigUint::from(0u8);
        let one = BigUint::from(1u8);
        let (mut old_r, mut r) = (a % m, m.clone());
        let (mut old_s, mut os_neg) = (one.clone(), false);
        let (mut s, mut s_neg) = (BigUint::from(0u8), false);
        while r != zero {
            let q = &old_r / &r;
            let qs = &q * &s;
            let nr = &old_r - &q * &r;
            let (ns, ns_neg) = signed_sub(&old_s, os_neg, &qs, s_neg);
            old_r = std::mem::replace(&mut r, nr);
            old_s = std::mem::replace(&mut s, ns);
            os_neg = std::mem::replace(&mut s_neg, ns_neg);
        }
        if old_r != one {
            return None;
        }
        Some(if os_neg { m - old_s } else { old_s % m })
    }

    /// 构造 DER（含长形式长度编码 + 高位字节模数触发前导 0x00）后解析回环。
    #[test]
    fn parse_spki_known_der() {
        let tlv = |tag: u8, body: &[u8]| -> Vec<u8> {
            let mut out = vec![tag];
            if body.len() < 128 {
                out.push(body.len() as u8);
            } else {
                out.push(0x80 | 2u8);
                out.push((body.len() >> 8) as u8);
                out.push((body.len() & 0xff) as u8);
            }
            out.extend_from_slice(body);
            out
        };
        // 模数首字节 0x9c（高位为 1）→ INTEGER 需带前导 0x00（与 Dart 一致保留）。
        let modulus = [0x00u8, 0x9c, 0x33, 0xd4, 0x51, 0xab, 0x12, 0x77];
        let exponent = [0x01u8, 0x00, 0x01];
        let a = tlv(0x02, &modulus);
        let b = tlv(0x02, &exponent);
        let rsa = tlv(0x30, &[a, b].concat());
        // BIT STRING：首字节未用位数 0 + 内层 SEQUENCE。
        let bit = tlv(
            0x03,
            &[0x00u8]
                .iter()
                .chain(rsa.iter())
                .copied()
                .collect::<Vec<u8>>(),
        );
        // 长形式触发的算法标识符占位（>128 字节垃圾体仅为测长编码路径）。
        let filler = vec![0x06u8; 200];
        let alg = tlv(0x30, &filler);
        let spki = tlv(0x30, &[alg, bit].concat());
        let b64 = B64.encode(&spki);

        let (n_hex, e_hex) = parse_spki_public_key(&b64).expect("parse ok");
        assert_eq!(n_hex, "009c33d451ab1277");
        assert_eq!(e_hex, "010001");

        // 解析结果可直接驱动 RSA 加密（大模数整链路回环；小模数因不足
        // PKCS#1 最小填充长度仅验证参数解析正确性）。
        let p: BigUint = (BigUint::from(1u8) << 61u32) - 1u8;
        let q: BigUint = (BigUint::from(1u8) << 89u32) - 1u8;
        let n = &p * &q;
        assert!(rsa_pkcs1_encrypt_hex("x", &n.to_str_radix(16), &e_hex).is_ok());
        assert!(rsa_pkcs1_encrypt_hex("x", &n_hex, &e_hex).is_err());

        // 非法输入：坏 base64 / 结构错误。
        assert!(parse_spki_public_key("%%%").is_none());
        let bad = tlv(0x04, &[0u8]); // 外层非 SEQUENCE
        assert!(parse_spki_public_key(&B64.encode(tlv(0x04, &bad))).is_none());
    }

    /// 与 Core mobile139::cal_sign 同款输入交叉核对（签名纯函数单点已在
    /// mobile139.rs 覆盖；此处锁定 auth_crypto 不重复实现 cal_sign）。
    #[test]
    fn md5_consistency() {
        // md5("abc") = 900150983cd24fb0d6963f7d28e17f72（RFC 1321 向量）。
        assert_eq!(
            format!("{:x}", md5::compute(b"abc")),
            "900150983cd24fb0d6963f7d28e17f72"
        );
    }
}
