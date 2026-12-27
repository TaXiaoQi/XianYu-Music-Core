//! CENC (Common Encryption) decryption for MP4/M4A files.
//!
//! 汽水音乐等音源返回 CENC 加密的 M4A：音频样本用 AES-128-CTR 加密，
//! 密钥(CEK)由插件从 PlayAuth 解密得到。文件内 moov/stbl 携带加密元数据：
//! - stsd 中的 enca 样本条目（含 sinf → tenc：per_sample_iv_size、KID）
//! - stbl 中的 senc 盒（每个样本的 IV）
//! - stsc/stco/stsz 用于计算样本在 mdat 中的绝对偏移
//!
//! 移植自桌面端 `player/cenc.rs`，纯逻辑无 Tauri 依赖。
//!
//! 解密策略（后处理，文件已完整下载到本地缓存）：
//! 1. 解析盒结构，定位 enca/senc/stsc/stco/stsz
//! 2. 计算每个样本在 mdat 中的绝对偏移
//! 3. 用 CEK + 每样本 IV 做 AES-128-CTR 解密（就地修改 mdat，长度不变）
//! 4. 将 enca 补丁为 mp4a：symphonia 按 mp4a 解析音频样本条目，
//!    对 sinf/senc 等未知盒直接跳过，无需重写文件结构。

use crate::error::CoreError;
use aes::cipher::generic_array::GenericArray;
use aes::cipher::{BlockEncrypt, KeyInit};
use aes::Aes128;

/// 从插件返回的 cek 字符串构造 AES-128 密钥。
/// 兼容 hex(32 字符) / base64(24 字符) / 原始 16 字节三种编码。
pub fn cek_to_key(cek: &str) -> Result<Vec<u8>, CoreError> {
    let trimmed = cek.trim();
    // 原始 16 字节
    if trimmed.len() == 16 {
        return Ok(trimmed.as_bytes().to_vec());
    }
    // hex
    if trimmed.len() == 32 && trimmed.chars().all(|c| c.is_ascii_hexdigit()) {
        let mut key = Vec::with_capacity(16);
        for i in (0..32).step_by(2) {
            key.push(
                u8::from_str_radix(&trimmed[i..i + 2], 16)
                    .map_err(|e| format!("CEK hex 解析失败: {}", e))?,
            );
        }
        return Ok(key);
    }
    // base64
    if trimmed.len() == 24 {
        use base64::Engine;
        if let Ok(key) = base64::engine::general_purpose::STANDARD.decode(trimmed) {
            if key.len() == 16 {
                return Ok(key);
            }
        }
    }
    Err(CoreError::from(format!(
        "CEK 长度必须为 16 字节 (hex/base64/raw)，实际: {}",
        trimmed.len()
    )))
}

/// 单个 MP4 盒的信息（偏移基于整个文件缓冲区）。
struct BoxInfo {
    start: usize,
    data_start: usize,
    data_end: usize,
    typ: [u8; 4],
}

impl BoxInfo {
    fn is(&self, typ: &[u8; 4]) -> bool {
        &self.typ == typ
    }
}

fn read_u16(data: &[u8], off: usize) -> u16 {
    ((data[off] as u16) << 8) | (data[off + 1] as u16)
}

fn read_u32(data: &[u8], off: usize) -> u32 {
    ((data[off] as u32) << 24)
        | ((data[off + 1] as u32) << 16)
        | ((data[off + 2] as u32) << 8)
        | (data[off + 3] as u32)
}

fn read_u64(data: &[u8], off: usize) -> u64 {
    ((data[off] as u64) << 56)
        | ((data[off + 1] as u64) << 48)
        | ((data[off + 2] as u64) << 40)
        | ((data[off + 3] as u64) << 32)
        | ((data[off + 4] as u64) << 24)
        | ((data[off + 5] as u64) << 16)
        | ((data[off + 6] as u64) << 8)
        | (data[off + 7] as u64)
}

/// 样本表条目硬上限：畸形/恶意 MP4 的 stsz/stsc/stco/senc count 可为 32 位极大值，
/// 直接 `vec!`/`with_capacity` 会触发 OOM abort。超出上限的截断处理，随后由
/// 样本数量一致性校验返回 Err。
const MAX_SAMPLE_TABLE_ENTRIES: usize = 2_000_000;
/// senc 每样本还携带 IV 与 subsample 列表，条目更大，单独收紧上限。
const MAX_SENC_SAMPLES: usize = 1_000_000;

/// 读取 off 处的盒头。返回 None 表示越界或非法。
fn read_box_header(data: &[u8], off: usize) -> Option<BoxInfo> {
    if off + 8 > data.len() {
        return None;
    }
    let mut size = read_u32(data, off) as usize;
    let mut header_len = 8usize;
    let typ = [data[off + 4], data[off + 5], data[off + 6], data[off + 7]];
    if size == 1 {
        // largesize: 64 位大小
        if off + 16 > data.len() {
            return None;
        }
        // 32 位目标（armeabi-v7a）usize 为 32 位，直接 usize << 32 触发
        // arithmetic_overflow 拒编：先在 u64 域完成移位再收窄。
        size =
            (((read_u32(data, off + 8) as u64) << 32) | read_u32(data, off + 12) as u64) as usize;
        header_len = 16;
    } else if size == 0 {
        // 延伸到文件末尾
        size = data.len() - off;
    }
    if size < header_len || off + size > data.len() {
        return None;
    }
    Some(BoxInfo {
        start: off,
        data_start: off + header_len,
        data_end: off + size,
        typ,
    })
}

/// 在 parent 盒内查找第一个指定类型的子盒。
fn find_child_box(data: &[u8], parent: &BoxInfo, typ: &[u8; 4]) -> Option<BoxInfo> {
    let mut off = parent.data_start;
    while off + 8 <= parent.data_end {
        let child = read_box_header(data, off)?;
        if child.is(typ) {
            return Some(child);
        }
        off = child.data_end;
    }
    None
}

/// 在 parent 盒内查找所有指定类型的子盒。
fn find_child_boxes(data: &[u8], parent: &BoxInfo, typ: &[u8; 4]) -> Vec<BoxInfo> {
    let mut out = Vec::new();
    let mut off = parent.data_start;
    while off + 8 <= parent.data_end {
        if let Some(child) = read_box_header(data, off) {
            let data_end = child.data_end;
            if child.is(typ) {
                out.push(child);
            }
            off = data_end;
        } else {
            break;
        }
    }
    out
}

/// 解析 stsc（sample-to-chunk）：(first_chunk, samples_per_chunk, sample_desc)
fn parse_stsc(data: &[u8]) -> Vec<(u32, u32, u32)> {
    if data.len() < 8 {
        return Vec::new();
    }
    let count = (read_u32(data, 4) as usize).min(MAX_SAMPLE_TABLE_ENTRIES);
    let avail = data.len().saturating_sub(8) / 12;
    let mut out = Vec::with_capacity(count.min(avail));
    let mut off = 8;
    for _ in 0..count {
        if off + 12 > data.len() {
            break;
        }
        out.push((
            read_u32(data, off),
            read_u32(data, off + 4),
            read_u32(data, off + 8),
        ));
        off += 12;
    }
    out
}

/// 解析 stco（chunk offsets，32 位）
fn parse_stco(data: &[u8]) -> Vec<u64> {
    if data.len() < 8 {
        return Vec::new();
    }
    let count = (read_u32(data, 4) as usize).min(MAX_SAMPLE_TABLE_ENTRIES);
    let avail = data.len().saturating_sub(8) / 4;
    let mut out = Vec::with_capacity(count.min(avail));
    let mut off = 8;
    for _ in 0..count {
        if off + 4 > data.len() {
            break;
        }
        out.push(read_u32(data, off) as u64);
        off += 4;
    }
    out
}

/// 解析 co64（chunk offsets，64 位）
fn parse_co64(data: &[u8]) -> Vec<u64> {
    if data.len() < 8 {
        return Vec::new();
    }
    let count = (read_u32(data, 4) as usize).min(MAX_SAMPLE_TABLE_ENTRIES);
    let avail = data.len().saturating_sub(8) / 8;
    let mut out = Vec::with_capacity(count.min(avail));
    let mut off = 8;
    for _ in 0..count {
        if off + 8 > data.len() {
            break;
        }
        out.push(read_u64(data, off));
        off += 8;
    }
    out
}

/// 解析 stsz（sample sizes）
fn parse_stsz(data: &[u8]) -> Vec<u32> {
    if data.len() < 12 {
        return Vec::new();
    }
    let sample_size = read_u32(data, 4);
    let count = (read_u32(data, 8) as usize).min(MAX_SAMPLE_TABLE_ENTRIES);
    if sample_size != 0 {
        return vec![sample_size; count];
    }
    let avail = data.len().saturating_sub(12) / 4;
    let mut out = Vec::with_capacity(count.min(avail));
    let mut off = 12;
    for _ in 0..count {
        if off + 4 > data.len() {
            break;
        }
        out.push(read_u32(data, off));
        off += 4;
    }
    out
}

/// senc 单样本：IV + subsample 列表（(clear, encrypted) 字节数；空 = 全样本加密）
#[derive(Clone, Debug)]
pub struct SencSample {
    pub iv: Vec<u8>,
    pub subsamples: Vec<(u16, u32)>,
}

/// 解析 senc（sample encryption）得到每个样本的 IV + subsample 列表。
fn parse_senc_ivs(data: &[u8], iv_size: usize) -> Result<Vec<SencSample>, CoreError> {
    if data.len() < 8 {
        return Err(CoreError::from("senc 盒过小".to_string()));
    }
    let flags = ((data[1] as u32) << 16) | ((data[2] as u32) << 8) | (data[3] as u32);
    let sample_count = read_u32(data, 4) as usize;
    let has_subsamples = flags & 0x2 != 0;
    let body = &data[8..];

    if iv_size == 0 {
        return Err(CoreError::from("senc 无 IV 且未使用常量 IV".to_string()));
    }
    if sample_count > MAX_SENC_SAMPLES {
        return Err(CoreError::from(format!("senc 样本数异常: {sample_count}")));
    }

    let min_entry = iv_size + if has_subsamples { 2 } else { 0 };
    let mut out = Vec::with_capacity(sample_count.min(body.len() / min_entry.max(1)));
    let mut off = 0usize;
    for _ in 0..sample_count {
        if off + iv_size > body.len() {
            return Err(CoreError::from("senc 标准布局数据不完整".to_string()));
        }
        let iv = body[off..off + iv_size].to_vec();
        off += iv_size;
        let mut subsamples = Vec::new();
        if has_subsamples {
            if off + 2 > body.len() {
                return Err(CoreError::from("senc subsample 计数不完整".to_string()));
            }
            let num_sub = read_u16(body, off) as usize;
            off += 2;
            if off + num_sub * 6 > body.len() {
                return Err(CoreError::from("senc 子样本数据越界".to_string()));
            }
            for j in 0..num_sub {
                let clear = read_u16(body, off + j * 6);
                let encrypted = read_u32(body, off + j * 6 + 2);
                subsamples.push((clear, encrypted));
            }
            off += num_sub * 6;
        }
        out.push(SencSample { iv, subsamples });
    }
    Ok(out)
}

/// tenc 解析结果：每样本 IV 大小 + 可选常量 IV（per_sample_iv_size==0 时使用）。
struct TencInfo {
    iv_size: usize,
    constant_iv: Option<Vec<u8>>,
}

/// 从 enca 样本条目中解析 tenc，返回加密参数。
///
/// 样本条目结构：盒头(8) + SampleEntry 固定字段(8) + AudioSampleEntry 固定字段(20)，
/// 之后才是子盒（sinf/esds 等）。因此不能直接用 find_child_box 从 data_start 扫描，
/// 否则固定字段会被误读为盒头（reserved=0 → size=0 → 吞掉整个文件）。
/// tenc 的常规位置是 sinf > schi > tenc。
fn parse_tenc(data: &[u8], entry: &BoxInfo) -> Option<TencInfo> {
    let child_start = entry.data_start + 28;
    if child_start >= entry.data_end {
        return None;
    }
    let mut off = child_start;
    while off + 8 <= entry.data_end {
        let child = read_box_header(data, off)?;
        if child.is(b"sinf") {
            return read_tenc_from_sinf(data, &child);
        }
        off = child.data_end;
    }
    None
}

/// 读取 enca 样本条目的原始格式 fourcc（sinf > frma），缺失或非法时回退 mp4a。
///
/// CENC 加密的音轨不一定是 AAC：例如 FLAC 无损轨被封装为 enca 且 frma 为 fLaC。
/// 解密后必须把样本条目类型还原为 frma 声明的原格式，否则解码器会把 FLAC 帧当作 AAC 解码。
fn entry_patch_fourcc(data: &[u8], entry: &BoxInfo) -> [u8; 4] {
    let mut off = entry.data_start + 28;
    while off + 8 <= entry.data_end {
        let child = match read_box_header(data, off) {
            Some(c) => c,
            None => break,
        };
        if child.is(b"sinf") {
            if let Some(frma) = find_child_box(data, &child, b"frma") {
                if frma.data_end.saturating_sub(frma.data_start) >= 4 {
                    let tag = [
                        data[frma.data_start],
                        data[frma.data_start + 1],
                        data[frma.data_start + 2],
                        data[frma.data_start + 3],
                    ];
                    if tag.iter().all(|b| (0x20..=0x7e).contains(b)) {
                        return tag;
                    }
                }
            }
        }
        off = child.data_end;
    }
    *b"mp4a"
}

fn read_tenc_from_sinf(data: &[u8], sinf: &BoxInfo) -> Option<TencInfo> {
    // tenc 通常在 schi 内：sinf > schi > tenc
    if let Some(schi) = find_child_box(data, sinf, b"schi") {
        if let Some(tenc) = find_child_box(data, &schi, b"tenc") {
            return read_tenc(data, &tenc);
        }
    }
    // 兼容 tenc 直接位于 sinf 下
    if let Some(tenc) = find_child_box(data, sinf, b"tenc") {
        return read_tenc(data, &tenc);
    }
    None
}

fn read_tenc(data: &[u8], tenc: &BoxInfo) -> Option<TencInfo> {
    // tenc: FullBox(4) + reserved(1) + pattern(1) + isProtected(1) + per_sample_iv_size(1) + KID(16)
    if tenc.data_end - tenc.data_start < 24 {
        return None;
    }
    let is_protected = data[tenc.data_start + 6];
    let iv_size = data[tenc.data_start + 7] as usize;
    let mut constant_iv = None;
    if is_protected == 1 && iv_size == 0 {
        // 常量 IV：isProtected==1 && per_sample_iv_size==0 时，KID 后跟 constant_iv_size + constant_iv
        let base = tenc.data_start + 24;
        if base < tenc.data_end {
            let c_iv_size = data[base] as usize;
            if base + 1 + c_iv_size <= tenc.data_end {
                constant_iv = Some(data[base + 1..base + 1 + c_iv_size].to_vec());
            }
        }
    }
    Some(TencInfo {
        iv_size,
        constant_iv,
    })
}

/// 计算每个样本在文件中的绝对偏移。
fn compute_sample_offsets(stsc: &[(u32, u32, u32)], stco: &[u64], stsz: &[u32]) -> Vec<u64> {
    let mut offsets = Vec::with_capacity(stsz.len());
    let mut sample_idx = 0usize;
    for (i, &(first_chunk, samples_per_chunk, _desc)) in stsc.iter().enumerate() {
        if first_chunk == 0 {
            continue;
        }
        let last_chunk = if i + 1 < stsc.len() {
            stsc[i + 1].0.saturating_sub(1)
        } else {
            stco.len() as u32
        };
        for chunk in first_chunk..=last_chunk {
            let chunk_offset = match stco.get((chunk - 1) as usize) {
                Some(&o) => o,
                None => break,
            };
            let mut offset_in_chunk = 0u64;
            for _ in 0..samples_per_chunk {
                if sample_idx >= stsz.len() {
                    break;
                }
                let size = stsz[sample_idx] as u64;
                offsets.push(chunk_offset + offset_in_chunk);
                offset_in_chunk += size;
                sample_idx += 1;
            }
        }
    }
    offsets
}

/// AES-128-CTR 解密一段数据。
/// 计数器块 = IV(前 iv_len 字节，不足补零) + 块计数器(大端，从 0 递增)。
/// 仅测试夹具使用（测试用它加密样本、运行时走 decrypt_cenc_in_place）。
#[cfg(test)]
fn aes_ctr_decrypt(cek: &[u8], iv: &[u8], data: &mut [u8]) {
    let cipher = match Aes128::new_from_slice(cek) {
        Ok(c) => c,
        Err(_) => return,
    };
    let mut counter = [0u8; 16];
    let iv_len = iv.len().min(16);
    counter[..iv_len].copy_from_slice(&iv[..iv_len]);

    let mut pos = 0usize;
    while pos < data.len() {
        let mut keystream = GenericArray::clone_from_slice(&counter);
        cipher.encrypt_block(&mut keystream);
        let n = (data.len() - pos).min(16);
        for i in 0..n {
            data[pos + i] ^= keystream[i];
        }
        // 大端递增计数器
        for i in (0..16).rev() {
            counter[i] = counter[i].wrapping_add(1);
            if counter[i] != 0 {
                break;
            }
        }
        pos += n;
    }
}

/// 对 CENC 加密的 M4A 文件做就地解密：
/// - 解密 mdat 中所有样本（AES-128-CTR）
/// - 将 enca 样本条目类型补丁为 mp4a
///
/// 返回 true 表示检测到 CENC 并完成解密；false 表示文件不是 CENC 加密。
pub fn decrypt_cenc_in_place(data: &mut [u8], cek: &[u8]) -> Result<bool, CoreError> {
    // 快速预检：文件头必须是 ftyp
    if data.len() < 12 || &data[4..8] != b"ftyp" {
        return Ok(false);
    }

    // 定位 moov
    let mut moov: Option<BoxInfo> = None;
    let mut off = 0usize;
    while off + 8 <= data.len() {
        if let Some(box_info) = read_box_header(data, off) {
            if box_info.is(b"moov") {
                moov = Some(box_info);
                break;
            }
            off = box_info.data_end;
        } else {
            break;
        }
    }
    let moov = match moov {
        Some(m) => m,
        None => return Ok(false),
    };

    // 遍历所有 trak，处理含 enca 样本条目的音频轨
    let mut decrypted_any = false;
    for trak in find_child_boxes(data, &moov, b"trak") {
        let mdia = match find_child_box(data, &trak, b"mdia") {
            Some(m) => m,
            None => continue,
        };
        let minf = match find_child_box(data, &mdia, b"minf") {
            Some(m) => m,
            None => continue,
        };
        let stbl = match find_child_box(data, &minf, b"stbl") {
            Some(m) => m,
            None => continue,
        };

        // stsd 中的样本条目必须是 enca
        let stsd = match find_child_box(data, &stbl, b"stsd") {
            Some(s) => s,
            None => continue,
        };
        let entry = match read_box_header(data, stsd.data_start + 8) {
            Some(e) => e,
            None => continue,
        };
        if !entry.is(b"enca") {
            continue;
        }

        // 解析加密参数
        let tenc = match parse_tenc(data, &entry) {
            Some(t) => t,
            None => return Err(CoreError::from("CENC 加密但未找到 tenc 盒".to_string())),
        };
        if tenc.iv_size == 0 && tenc.constant_iv.is_none() {
            return Err(CoreError::from(
                "CENC 加密但 tenc 中 per_sample_iv_size 为 0 且无常量 IV".to_string(),
            ));
        }

        // 解析样本表
        let stsc = match find_child_box(data, &stbl, b"stsc") {
            Some(b) => parse_stsc(&data[b.data_start..b.data_end]),
            None => return Err(CoreError::from("CENC 文件缺少 stsc".to_string())),
        };
        let stco = match find_child_box(data, &stbl, b"stco") {
            Some(b) => parse_stco(&data[b.data_start..b.data_end]),
            None => match find_child_box(data, &stbl, b"co64") {
                Some(b) => parse_co64(&data[b.data_start..b.data_end]),
                None => return Err(CoreError::from("CENC 文件缺少 stco/co64".to_string())),
            },
        };
        let stsz = match find_child_box(data, &stbl, b"stsz") {
            Some(b) => parse_stsz(&data[b.data_start..b.data_end]),
            None => return Err(CoreError::from("CENC 文件缺少 stsz".to_string())),
        };

        // 确定每个样本的 IV：常量 IV 复用同一值，否则从 senc 读取
        let sencs: Vec<SencSample> = if let Some(ref c_iv) = tenc.constant_iv {
            vec![
                SencSample {
                    iv: c_iv.clone(),
                    subsamples: Vec::new(),
                };
                stsz.len()
            ]
        } else {
            let senc = match find_child_box(data, &stbl, b"senc") {
                Some(b) => b,
                None => return Err(CoreError::from("CENC 文件缺少 senc".to_string())),
            };
            let sencs = parse_senc_ivs(&data[senc.data_start..senc.data_end], tenc.iv_size)?;
            if sencs.len() != stsz.len() {
                return Err(CoreError::from(format!(
                    "senc IV 数量({})与样本数量({})不一致",
                    sencs.len(),
                    stsz.len()
                )));
            }
            sencs
        };

        // 计算样本偏移并解密
        let offsets = compute_sample_offsets(&stsc, &stco, &stsz);
        if offsets.len() != stsz.len() {
            return Err(CoreError::from(format!(
                "样本偏移计算数量({})与样本数量({})不一致",
                offsets.len(),
                stsz.len()
            )));
        }

        for (i, &offset) in offsets.iter().enumerate() {
            let size = stsz[i] as usize;
            let offset_usize = usize::try_from(offset)
                .map_err(|_| format!("样本 {} 偏移溢出 (offset={})", i, offset))?;
            let end = offset_usize.checked_add(size);
            if end.is_none_or(|end| end > data.len()) {
                return Err(CoreError::from(format!(
                    "样本 {} 越界 (offset={}, size={})",
                    i, offset, size
                )));
            }
            let end = end.expect("checked above");
            decrypt_range_in_sample(
                cek,
                &sencs[i].iv,
                &mut data[offset_usize..end],
                0,
                &sencs[i].subsamples,
            );
        }

        // 将 enca 补丁为原格式（sinf/frma，默认 mp4a）
        let patch_fourcc = entry_patch_fourcc(data, &entry);
        data[entry.start + 4..entry.start + 8].copy_from_slice(&patch_fourcc);
        decrypted_any = true;
    }

    Ok(decrypted_any)
}

// ---------------------------------------------------------------------------
// 流式 CENC 解密：当 moov 盒位于文件头部时，可在下载部分字节后即开始播放
// ---------------------------------------------------------------------------

use std::io::{Read, Seek, SeekFrom};

#[path = "cenc_streaming.rs"]
mod streaming;
use streaming::*;
pub use streaming::*;
