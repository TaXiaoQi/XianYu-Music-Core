//! QRC 歌词解密与 hex/base64 工具。
//!
//! QRC 密文采用三段 DES 组合 `D(KEY1) -> E(KEY2) -> D(KEY3)` 加压缩流。
//! 本模块为独立实现：使用 FIPS 46-3 标准 DES 表与 64 位位置换核心，
//! 并按其历史兼容位序/子密钥选择规则还原 QQ QRC 密文格式。
use super::*;
use crate::error::CoreError;

pub fn hex_to_bytes(hex: &str) -> Vec<u8> {
    let hex = hex.trim();
    (0..hex.len())
        .step_by(2)
        .filter_map(|i| u8::from_str_radix(&hex[i..i + 2], 16).ok())
        .collect()
}

pub fn is_valid_base64(s: &str) -> bool {
    if s.len() < 4 {
        return false;
    }
    s.bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'+' || b == b'/' || b == b'=')
        && s.len().is_multiple_of(4)
}

pub fn pad_base64(input: &str) -> String {
    let mut s = input.to_string();
    while !s.len().is_multiple_of(4) {
        s.push('=');
    }
    s
}

// ==================== QRC DES compatibility core ====================

const IP: [u8; 64] = [
    58, 50, 42, 34, 26, 18, 10, 2, 60, 52, 44, 36, 28, 20, 12, 4, 62, 54, 46, 38, 30, 22, 14, 6,
    64, 56, 48, 40, 32, 24, 16, 8, 57, 49, 41, 33, 25, 17, 9, 1, 59, 51, 43, 35, 27, 19, 11, 3, 61,
    53, 45, 37, 29, 21, 13, 5, 63, 55, 47, 39, 31, 23, 15, 7,
];

const FP: [u8; 64] = [
    40, 8, 48, 16, 56, 24, 64, 32, 39, 7, 47, 15, 55, 23, 63, 31, 38, 6, 46, 14, 54, 22, 62, 30,
    37, 5, 45, 13, 53, 21, 61, 29, 36, 4, 44, 12, 52, 20, 60, 28, 35, 3, 43, 11, 51, 19, 59, 27,
    34, 2, 42, 10, 50, 18, 58, 26, 33, 1, 41, 9, 49, 17, 57, 25,
];

const EXPAND: [u8; 48] = [
    32, 1, 2, 3, 4, 5, 4, 5, 6, 7, 8, 9, 8, 9, 10, 11, 12, 13, 12, 13, 14, 15, 16, 17, 16, 17, 18,
    19, 20, 21, 20, 21, 22, 23, 24, 25, 24, 25, 26, 27, 28, 29, 28, 29, 30, 31, 32, 1,
];

const ROUND_PERM: [u8; 32] = [
    16, 7, 20, 21, 29, 12, 28, 17, 1, 15, 23, 26, 5, 18, 31, 10, 2, 8, 24, 14, 32, 27, 3, 9, 19,
    13, 30, 6, 22, 11, 4, 25,
];

const PC1: [u8; 56] = [
    57, 49, 41, 33, 25, 17, 9, 1, 58, 50, 42, 34, 26, 18, 10, 2, 59, 51, 43, 35, 27, 19, 11, 3, 60,
    52, 44, 36, 63, 55, 47, 39, 31, 23, 15, 7, 62, 54, 46, 38, 30, 22, 14, 6, 61, 53, 45, 37, 29,
    21, 13, 5, 28, 20, 12, 4,
];

const PC2: [u8; 48] = [
    14, 17, 11, 24, 1, 5, 3, 28, 15, 6, 21, 10, 23, 19, 12, 4, 26, 8, 16, 7, 27, 20, 13, 2, 41, 52,
    31, 37, 47, 55, 30, 40, 51, 45, 33, 48, 44, 49, 39, 56, 34, 53, 46, 42, 50, 36, 29, 32,
];

const KEY_SHIFTS: [u32; 16] = [1, 1, 2, 2, 2, 2, 2, 2, 1, 2, 2, 2, 2, 2, 2, 1];

// QRC 协议兼容：历史 QRC 密文使用的 DES 变体在位序、D 子密钥偏移与
// 两处 S-box 表项上不同于 FIPS 标准表，以下常量按协议样本校准。
const SBOX: [[u8; 64]; 8] = [
    [
        14, 4, 13, 1, 2, 15, 11, 8, 3, 10, 6, 12, 5, 9, 0, 7, 0, 15, 7, 4, 14, 2, 13, 1, 10, 6, 12,
        11, 9, 5, 3, 8, 4, 1, 14, 8, 13, 6, 2, 11, 15, 12, 9, 7, 3, 10, 5, 0, 15, 12, 8, 2, 4, 9,
        1, 7, 5, 11, 3, 14, 10, 0, 6, 13,
    ],
    [
        15, 1, 8, 14, 6, 11, 3, 4, 9, 7, 2, 13, 12, 0, 5, 10, 3, 13, 4, 7, 15, 2, 8, 15, 12, 0, 1,
        10, 6, 9, 11, 5, 0, 14, 7, 11, 10, 4, 13, 1, 5, 8, 12, 6, 9, 3, 2, 15, 13, 8, 10, 1, 3, 15,
        4, 2, 11, 6, 7, 12, 0, 5, 14, 9,
    ],
    [
        10, 0, 9, 14, 6, 3, 15, 5, 1, 13, 12, 7, 11, 4, 2, 8, 13, 7, 0, 9, 3, 4, 6, 10, 2, 8, 5,
        14, 12, 11, 15, 1, 13, 6, 4, 9, 8, 15, 3, 0, 11, 1, 2, 12, 5, 10, 14, 7, 1, 10, 13, 0, 6,
        9, 8, 7, 4, 15, 14, 3, 11, 5, 2, 12,
    ],
    [
        7, 13, 14, 3, 0, 6, 9, 10, 1, 2, 8, 5, 11, 12, 4, 15, 13, 8, 11, 5, 6, 15, 0, 3, 4, 7, 2,
        12, 1, 10, 14, 9, 10, 6, 9, 0, 12, 11, 7, 13, 15, 1, 3, 14, 5, 2, 8, 4, 3, 15, 0, 6, 10,
        10, 13, 8, 9, 4, 5, 11, 12, 7, 2, 14,
    ],
    [
        2, 12, 4, 1, 7, 10, 11, 6, 8, 5, 3, 15, 13, 0, 14, 9, 14, 11, 2, 12, 4, 7, 13, 1, 5, 0, 15,
        10, 3, 9, 8, 6, 4, 2, 1, 11, 10, 13, 7, 8, 15, 9, 12, 5, 6, 3, 0, 14, 11, 8, 12, 7, 1, 14,
        2, 13, 6, 15, 0, 9, 10, 4, 5, 3,
    ],
    [
        12, 1, 10, 15, 9, 2, 6, 8, 0, 13, 3, 4, 14, 7, 5, 11, 10, 15, 4, 2, 7, 12, 9, 5, 6, 1, 13,
        14, 0, 11, 3, 8, 9, 14, 15, 5, 2, 8, 12, 3, 7, 0, 4, 10, 1, 13, 11, 6, 4, 3, 2, 12, 9, 5,
        15, 10, 11, 14, 1, 7, 6, 0, 8, 13,
    ],
    [
        4, 11, 2, 14, 15, 0, 8, 13, 3, 12, 9, 7, 5, 10, 6, 1, 13, 0, 11, 7, 4, 9, 1, 10, 14, 3, 5,
        12, 2, 15, 8, 6, 1, 4, 11, 13, 12, 3, 7, 14, 10, 15, 6, 8, 0, 5, 9, 2, 6, 11, 13, 8, 1, 4,
        10, 7, 9, 5, 0, 15, 14, 2, 3, 12,
    ],
    [
        13, 2, 8, 4, 6, 15, 11, 1, 10, 9, 3, 14, 5, 0, 12, 7, 1, 15, 13, 8, 10, 3, 7, 4, 12, 5, 6,
        11, 0, 14, 9, 2, 7, 11, 4, 1, 9, 12, 14, 2, 0, 6, 10, 13, 15, 3, 5, 8, 2, 1, 14, 7, 4, 10,
        8, 13, 15, 12, 9, 0, 3, 5, 6, 11,
    ],
];

/// QRC 密文/密钥按 32 位字内字节逆序解释（协议历史位序）。
fn legacy_byte_order(bytes: [u8; 8]) -> [u8; 8] {
    [
        bytes[3], bytes[2], bytes[1], bytes[0], bytes[7], bytes[6], bytes[5], bytes[4],
    ]
}

/// 按 FIPS 表位置换：`table` 为 1-based MSB 位置编号。
fn permute_bits(input: u64, input_bits: u32, table: &[u8]) -> u64 {
    let mut out = 0u64;
    for &pos in table {
        let shift = input_bits - u32::from(pos);
        out = (out << 1) | ((input >> shift) & 1);
    }
    out
}

fn rotate28_left(value: u32, shift: u32) -> u32 {
    ((value << shift) | (value >> (28 - shift))) & 0x0fff_ffff
}

/// 生成 QRC 兼容 DES 子密钥。
///
/// 该格式对 D 半区保留历史偏移（D 位置 +1，越界取 0），其余遵循标准 DES。
fn qrc_subkeys(raw_key: &[u8; 8], decrypt: bool) -> [u64; 16] {
    let key = u64::from_be_bytes(legacy_byte_order(*raw_key));
    let selected = permute_bits(key, 64, &PC1);
    let mut c = ((selected >> 28) & 0x0fff_ffff) as u32;
    let mut d = (selected & 0x0fff_ffff) as u32;
    let mut subkeys = [0u64; 16];
    for (round, &shift) in KEY_SHIFTS.iter().enumerate() {
        c = rotate28_left(c, shift);
        d = rotate28_left(d, shift);
        let mut subkey = 0u64;
        for &pos in &PC2 {
            let bit = if pos <= 28 {
                (c >> (28 - u32::from(pos))) & 1
            } else {
                let d_pos = u32::from(pos) - 28 + 1;
                if d_pos <= 28 {
                    (d >> (28 - d_pos)) & 1
                } else {
                    0
                }
            };
            subkey = (subkey << 1) | u64::from(bit);
        }
        subkeys[round] = subkey;
    }
    if decrypt {
        subkeys.reverse();
    }
    subkeys
}

fn substitute_sboxes(value: u64) -> u64 {
    let mut out = 0u64;
    for (box_index, sbox) in SBOX.iter().enumerate() {
        let shift = 42 - 6 * box_index;
        let group = ((value >> shift) & 0x3f) as usize;
        let row = ((group >> 5) << 1) | (group & 1);
        let col = (group >> 1) & 0x0f;
        out = (out << 4) | u64::from(sbox[row * 16 + col]);
    }
    out
}

/// 单个 DES 块运算（输入已按标准 FIPS 位序布局）。
fn des_permuted_block(block: u64, subkeys: &[u64; 16]) -> u64 {
    let ip = permute_bits(block, 64, &IP);
    let mut left = (ip >> 32) as u32;
    let mut right = ip as u32;
    for &subkey in subkeys {
        let expanded = permute_bits(u64::from(right), 32, &EXPAND);
        let sbox_in = substitute_sboxes(expanded ^ subkey);
        let round_out = permute_bits(sbox_in, 32, &ROUND_PERM) as u32;
        let next_right = left ^ round_out;
        left = right;
        right = next_right;
    }
    let preoutput = (u64::from(right) << 32) | u64::from(left);
    permute_bits(preoutput, 64, &FP)
}

fn qrc_des_step(block: [u8; 8], subkeys: &[u64; 16]) -> [u8; 8] {
    let ordered = u64::from_be_bytes(legacy_byte_order(block));
    let result = des_permuted_block(ordered, subkeys);
    legacy_byte_order(result.to_be_bytes())
}

const QRC_KEY1: [u8; 8] = *b"!@#)(NHL";
const QRC_KEY2: [u8; 8] = *b"123ZXC!@";
const QRC_KEY3: [u8; 8] = *b"!@#)(*$%";

pub fn qrc_decrypt(encrypted_hex: &str) -> Result<String, CoreError> {
    let encrypted_hex = encrypted_hex.trim();
    if encrypted_hex.is_empty() || !encrypted_hex.len().is_multiple_of(2) {
        return Err(CoreError::from("Invalid hex data".to_string()));
    }
    let mut encrypted_bytes = hex_to_bytes(encrypted_hex);
    if encrypted_bytes.is_empty() {
        return Err(CoreError::from("No data to decrypt".to_string()));
    }

    let subkeys1 = qrc_subkeys(&QRC_KEY1, true);
    let subkeys2 = qrc_subkeys(&QRC_KEY2, false);
    let subkeys3 = qrc_subkeys(&QRC_KEY3, true);
    for chunk in encrypted_bytes.chunks_exact_mut(8) {
        let mut block = [0u8; 8];
        block.copy_from_slice(chunk);
        block = qrc_des_step(block, &subkeys1);
        block = qrc_des_step(block, &subkeys2);
        block = qrc_des_step(block, &subkeys3);
        chunk.copy_from_slice(&block);
    }

    for bytes in [
        decompress_zlib_to_bytes(&encrypted_bytes),
        decompress_zlib_sync_flush(&encrypted_bytes),
        decompress_deflate_to_bytes(&encrypted_bytes),
        decompress_zlib_to_bytes_skip_header(&encrypted_bytes),
        decompress_gzip_to_bytes(&encrypted_bytes),
    ]
    .into_iter()
    .flatten()
    {
        if !bytes.is_empty() {
            return String::from_utf8(bytes)
                .map_err(|e| e.to_string())
                .map_err(CoreError::from);
        }
    }
    Err(CoreError::from("decompression failed".to_string()))
}
