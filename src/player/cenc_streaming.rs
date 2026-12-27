use super::*;

/// 单个加密样本的元信息（绝对文件偏移、大小、IV、subsample 区间）
#[derive(Clone)]
pub struct CencSampleInfo {
    pub offset: u64,
    pub size: u32,
    pub iv: Vec<u8>,
    pub subsamples: Vec<(u16, u32)>,
}

/// 从已下载的字节片段中解析 CENC 元数据。
///
/// 若 moov 盒完整存在于 `data` 中，返回样本表 + enca 补丁偏移；
/// 若 moov 不在 `data` 范围内（位于文件尾部），返回 `Ok(None)`。
pub fn parse_cenc_metadata(data: &[u8], cek: &[u8]) -> Result<Option<CencMetadata>, CoreError> {
    if data.len() < 12 || &data[4..8] != b"ftyp" {
        return Ok(None);
    }

    // 定位 moov（只在 data 范围内查找）
    let mut moov_box: Option<BoxInfo> = None;
    let mut off = 0usize;
    while off + 8 <= data.len() {
        if let Some(box_info) = read_box_header(data, off) {
            if box_info.is(b"moov") {
                moov_box = Some(box_info);
                break;
            }
            off = box_info.data_end;
        } else {
            break;
        }
    }
    let moov = match moov_box {
        Some(m) => m,
        None => return Ok(None), // moov 不在已下载范围内
    };

    let mut samples = Vec::new();
    let mut enca_patch_offset: Option<u64> = None;
    let mut enca_patch_bytes = *b"mp4a";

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

        let tenc = match parse_tenc(data, &entry) {
            Some(t) => t,
            None => return Err(CoreError::from("CENC 加密但未找到 tenc 盒".to_string())),
        };
        if tenc.iv_size == 0 && tenc.constant_iv.is_none() {
            return Err(CoreError::from(
                "CENC tenc 中 per_sample_iv_size=0 且无常量 IV".to_string(),
            ));
        }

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

        let offsets = compute_sample_offsets(&stsc, &stco, &stsz);
        if offsets.len() != stsz.len() {
            return Err(CoreError::from(format!(
                "样本偏移计算数量({})与样本数量({})不一致",
                offsets.len(),
                stsz.len()
            )));
        }
        for (i, &offset) in offsets.iter().enumerate() {
            samples.push(CencSampleInfo {
                offset,
                size: stsz[i],
                iv: sencs[i].iv.clone(),
                subsamples: sencs[i].subsamples.clone(),
            });
        }

        // 记录 enca 类型字段的文件偏移与还原目标 fourcc（frma 原格式，默认 mp4a）
        enca_patch_offset = Some(entry.start as u64 + 4);
        enca_patch_bytes = entry_patch_fourcc(data, &entry);
    }

    if samples.is_empty() {
        return Ok(None);
    }

    let _ = cek; // CEK 在 reader 中使用，此处仅验证可解析
    Ok(Some(CencMetadata {
        samples,
        enca_patch_offset: enca_patch_offset.unwrap_or(0),
        enca_patch_bytes,
    }))
}

/// CENC 流式解密所需的元数据
#[derive(Clone)]
pub struct CencMetadata {
    /// 所有加密样本的偏移/大小/IV，按文件偏移排序
    pub samples: Vec<CencSampleInfo>,
    /// enca 类型字段在文件中的绝对偏移（reader 读取时虚拟替换为 enca_patch_bytes）
    pub enca_patch_offset: u64,
    /// 解密后样本条目应还原的原格式 fourcc（来自 sinf/frma，默认 mp4a）
    pub enca_patch_bytes: [u8; 4],
}

/// 以 keystream 偏移 ks_offset（自 sample 起点计的加密字节序号）对 data 做 AES-CTR 异或
pub(super) fn xor_keystream_from(cek: &[u8], iv: &[u8], data: &mut [u8], ks_offset: usize) {
    let cipher = match Aes128::new_from_slice(cek) {
        Ok(c) => c,
        Err(_) => return,
    };
    let mut counter = [0u8; 16];
    let iv_len = iv.len().min(16);
    counter[..iv_len].copy_from_slice(&iv[..iv_len]);

    // 将计数器推进到起始块
    let start_block = ks_offset / 16;
    for _ in 0..start_block {
        for i in (0..16).rev() {
            counter[i] = counter[i].wrapping_add(1);
            if counter[i] != 0 {
                break;
            }
        }
    }

    let skip = ks_offset % 16;
    let mut pos = 0usize;

    // 处理首个不完整块
    if skip > 0 && pos < data.len() {
        let mut keystream = GenericArray::clone_from_slice(&counter);
        cipher.encrypt_block(&mut keystream);
        let n = (16 - skip).min(data.len());
        for i in 0..n {
            data[pos + i] ^= keystream[skip + i];
        }
        pos += n;
        for i in (0..16).rev() {
            counter[i] = counter[i].wrapping_add(1);
            if counter[i] != 0 {
                break;
            }
        }
    }

    // 解密剩余完整块
    while pos < data.len() {
        let mut keystream = GenericArray::clone_from_slice(&counter);
        cipher.encrypt_block(&mut keystream);
        let n = (data.len() - pos).min(16);
        for i in 0..n {
            data[pos + i] ^= keystream[i];
        }
        pos += n;
        for i in (0..16).rev() {
            counter[i] = counter[i].wrapping_add(1);
            if counter[i] != 0 {
                break;
            }
        }
    }
}

/// 对样本内 [byte_offset_in_sample, +data.len()) 区间做解密。
/// subsamples 为空 = 全样本加密（keystream 偏移即字节偏移）；
/// 否则按 (clear, encrypted) 区间跳过 clear 字节，加密段共享自 sample 起点的连续计数流。
pub(super) fn decrypt_range_in_sample(
    cek: &[u8],
    iv: &[u8],
    data: &mut [u8],
    byte_offset_in_sample: usize,
    subsamples: &[(u16, u32)],
) {
    if subsamples.is_empty() {
        xor_keystream_from(cek, iv, data, byte_offset_in_sample);
        return;
    }
    let w_start = byte_offset_in_sample;
    let w_end = byte_offset_in_sample + data.len();
    let mut seg_start = 0usize;
    let mut ks_prefix = 0usize;
    for &(clear, enc) in subsamples {
        let enc_start = seg_start + clear as usize;
        let enc_end = enc_start.saturating_add(enc as usize);
        let ov_start = enc_start.max(w_start);
        let ov_end = enc_end.min(w_end);
        if ov_end > ov_start {
            let ks_off = ks_prefix + (ov_start - enc_start);
            let buf_start = ov_start - w_start;
            let buf_len = ov_end - ov_start;
            xor_keystream_from(cek, iv, &mut data[buf_start..buf_start + buf_len], ks_off);
        }
        ks_prefix += enc as usize;
        seg_start = enc_end;
    }
}

/// 流式 CENC 解密 Reader：包装 StreamingTempFileReader，在读取时按样本解密 + 虚拟 enca→原格式补丁。
///
/// 仅当 moov 盒位于文件头部（parse_cenc_metadata 成功）时可用。
/// 若 moov 在文件尾部，必须回退到整文件就地解密。
pub struct CencDecryptReader<R: Read + Seek> {
    inner: R,
    cek: Vec<u8>,
    samples: Vec<CencSampleInfo>,
    enca_patch_offset: u64,
    enca_patch_bytes: [u8; 4],
    pos: u64,
}

impl<R: Read + Seek> CencDecryptReader<R> {
    pub fn new(inner: R, cek: Vec<u8>, metadata: CencMetadata) -> Self {
        Self {
            inner,
            cek,
            samples: metadata.samples,
            enca_patch_offset: metadata.enca_patch_offset,
            enca_patch_bytes: metadata.enca_patch_bytes,
            pos: 0,
        }
    }
}

impl<R: Read + Seek> Read for CencDecryptReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n == 0 {
            return Ok(0);
        }

        let read_start = self.pos;
        let read_end = self.pos + n as u64;

        // 虚拟 enca → 原格式（frma）补丁：在读取到 stsd 中 enca 类型字段时替换字节
        let patch_start = self.enca_patch_offset;
        let patch_end = patch_start + 4;
        if patch_start < read_end && patch_end > read_start {
            let buf_off = patch_start.saturating_sub(read_start) as usize;
            let patch_len = (4_usize).min(n.saturating_sub(buf_off));
            let patch = &self.enca_patch_bytes;
            for i in 0..patch_len {
                buf[buf_off + i] = patch[i];
            }
        }

        // 解密与读取范围重叠的样本
        for sample in &self.samples {
            let sample_start = sample.offset;
            let sample_end = sample.offset + sample.size as u64;
            if sample_end <= read_start || sample_start >= read_end {
                continue;
            }
            let overlap_start = sample_start.max(read_start);
            let overlap_end = sample_end.min(read_end);
            let buf_start = (overlap_start - read_start) as usize;
            let buf_len = (overlap_end - overlap_start) as usize;
            let byte_offset_in_sample = (overlap_start - sample_start) as usize;
            decrypt_range_in_sample(
                &self.cek,
                &sample.iv,
                &mut buf[buf_start..buf_start + buf_len],
                byte_offset_in_sample,
                &sample.subsamples,
            );
        }

        self.pos += n as u64;
        Ok(n)
    }
}

impl<R: Read + Seek> Seek for CencDecryptReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let new_pos = self.inner.seek(pos)?;
        self.pos = new_pos;
        Ok(new_pos)
    }
}

#[cfg(test)]
#[path = "cenc_tests.rs"]
pub(super) mod tests;
