use super::*;

#[test]
fn test_cek_hex() {
    let key = cek_to_key("00112233445566778899aabbccddeeff").unwrap();
    assert_eq!(key.len(), 16);
    assert_eq!(key[0], 0x00);
    assert_eq!(key[15], 0xff);
}

#[test]
fn test_cek_raw() {
    let key = cek_to_key("0123456789abcdef").unwrap();
    assert_eq!(key.len(), 16);
}

#[test]
fn test_cek_invalid() {
    assert!(cek_to_key("short").is_err());
    assert!(cek_to_key("zz").is_err());
}

#[test]
fn test_aes_ctr_roundtrip() {
    let cek = [0x2b; 16];
    let iv = [0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08];
    let original = b"hello world, this is a test of AES-128-CTR decryption!";
    let mut encrypted = original.to_vec();
    aes_ctr_decrypt(&cek, &iv, &mut encrypted);
    // 再解密一次应还原（CTR 是对称的）
    aes_ctr_decrypt(&cek, &iv, &mut encrypted);
    assert_eq!(&encrypted, original);
}

fn make_box(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + payload.len());
    v.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
    v.extend_from_slice(typ);
    v.extend_from_slice(payload);
    v
}

fn make_fullbox(typ: &[u8; 4], flags: u32, payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(12 + payload.len());
    v.extend_from_slice(&((12 + payload.len()) as u32).to_be_bytes());
    v.extend_from_slice(typ);
    v.extend_from_slice(&flags.to_be_bytes()); // version(1) + flags(3)
    v.extend_from_slice(payload);
    v
}

/// 构造一个最小 CENC M4A：ftyp + mdat(4 样本) + moov(enca 轨 + stsc/stco/stsz/senc)。
/// samples 为明文样本，返回 (文件字节, 各样本绝对偏移)。
#[allow(dead_code, reason = "跨端兼容/保留接口：供宿主薄壳或后续功能使用")]
fn build_cenc_m4a(samples: &[Vec<u8>], ivs: &[Vec<u8>]) -> Vec<u8> {
    let ftyp = make_box(b"ftyp", &[0u8; 8]);

    let mdat_payload: Vec<u8> = samples.iter().flatten().copied().collect();
    let mdat = make_box(b"mdat", &mdat_payload);

    // 样本绝对偏移 = ftyp 末尾 + mdat 盒头(8) + 前面样本累计大小
    let mdat_data_start = ftyp.len() + 8;
    let mut chunk_offsets = Vec::new();
    let mut acc = mdat_data_start;
    for s in samples {
        chunk_offsets.push(acc as u32);
        acc += s.len();
    }

    // stsd：FullBox + 1 个 enca 样本条目
    let mut enca_payload = Vec::new();
    enca_payload.extend_from_slice(&[0u8; 8]); // SampleEntry reserved + data_reference_index
    enca_payload.extend_from_slice(&[0u8; 20]); // AudioSampleEntry 固定字段
                                                // sinf > schi > tenc
    let mut tenc_payload = Vec::new();
    tenc_payload.extend_from_slice(&[0u8; 4]); // FullBox version+flags
    tenc_payload.push(0); // reserved
    tenc_payload.push(0); // pattern
    tenc_payload.push(1); // isProtected
    tenc_payload.push(ivs[0].len() as u8); // per_sample_iv_size
    tenc_payload.extend_from_slice(&[0u8; 16]); // KID
    let tenc = make_box(b"tenc", &tenc_payload);
    let schi = make_box(b"schi", &tenc);
    let sinf = make_box(b"sinf", &schi);
    enca_payload.extend_from_slice(&sinf);
    let enca = make_box(b"enca", &enca_payload);

    let mut stsd_payload = Vec::new();
    stsd_payload.extend_from_slice(&1u32.to_be_bytes()); // entry_count
    stsd_payload.extend_from_slice(&enca);
    let stsd = make_fullbox(b"stsd", 0, &stsd_payload);

    // stsc：1 条记录，每 chunk 1 个样本
    let mut stsc_payload = Vec::new();
    stsc_payload.extend_from_slice(&1u32.to_be_bytes()); // entry_count
    stsc_payload.extend_from_slice(&1u32.to_be_bytes()); // first_chunk
    stsc_payload.extend_from_slice(&1u32.to_be_bytes()); // samples_per_chunk
    stsc_payload.extend_from_slice(&1u32.to_be_bytes()); // sample_description_index
    let stsc = make_fullbox(b"stsc", 0, &stsc_payload);

    // stco
    let mut stco_payload = Vec::new();
    stco_payload.extend_from_slice(&(chunk_offsets.len() as u32).to_be_bytes());
    for o in &chunk_offsets {
        stco_payload.extend_from_slice(&o.to_be_bytes());
    }
    let stco = make_fullbox(b"stco", 0, &stco_payload);

    // stsz
    let mut stsz_payload = Vec::new();
    stsz_payload.extend_from_slice(&0u32.to_be_bytes()); // sample_size=0（每样本不同）
    stsz_payload.extend_from_slice(&(samples.len() as u32).to_be_bytes());
    for s in samples {
        stsz_payload.extend_from_slice(&(s.len() as u32).to_be_bytes());
    }
    let stsz = make_fullbox(b"stsz", 0, &stsz_payload);

    // senc：每样本 IV
    let mut senc_payload = Vec::new();
    senc_payload.extend_from_slice(&(samples.len() as u32).to_be_bytes());
    for iv in ivs {
        senc_payload.extend_from_slice(iv);
    }
    let senc = make_fullbox(b"senc", 0, &senc_payload);

    let stbl = make_box(b"stbl", &[stsd, stsc, stco, stsz, senc].concat());
    let minf = make_box(b"minf", &stbl);
    let mdia = make_box(b"mdia", &minf);
    let trak = make_box(b"trak", &mdia);
    let moov = make_box(b"moov", &trak);

    [ftyp, mdat, moov].concat()
}

/// subsample 加密流：clear 段跳过、加密段共享 sample 起点连续计数流（对齐 lyms decryptSencSample）
#[test]
fn test_decrypt_cenc_subsamples() {
    use std::io::{Cursor, Seek, SeekFrom};

    let cek = [0x2b; 16];
    let iv = vec![0x77u8; 8];

    // 样本 40B：16 clear + 20 enc + 2 clear + 2 enc
    let mut plain = vec![0xAAu8; 40];
    for (i, b) in plain[16..36].iter_mut().enumerate() {
        *b = 0x40 + i as u8;
    }
    for (i, b) in plain[38..40].iter_mut().enumerate() {
        *b = 0x80 + i as u8;
    }
    let mut encrypted = plain.clone();
    xor_keystream_from(&cek, &iv, &mut encrypted[16..36], 0);
    xor_keystream_from(&cek, &iv, &mut encrypted[38..40], 20);

    let ftyp = make_box(b"ftyp", &[0u8; 8]);
    let mdat = make_box(b"mdat", &encrypted);
    let mdat_data_start = ftyp.len() + 8;

    let mut tenc_payload = vec![0u8; 4];
    tenc_payload.extend_from_slice(&[0, 0, 1, 8]);
    tenc_payload.extend_from_slice(&[0u8; 16]);
    let tenc = make_box(b"tenc", &tenc_payload);
    let sinf = make_box(b"sinf", &make_box(b"schi", &tenc));
    let mut enca_payload = Vec::new();
    enca_payload.extend_from_slice(&[0u8; 28]);
    enca_payload.extend_from_slice(&sinf);
    let enca = make_box(b"enca", &enca_payload);
    let mut stsd_payload = Vec::new();
    stsd_payload.extend_from_slice(&1u32.to_be_bytes());
    stsd_payload.extend_from_slice(&enca);
    let stsd = make_fullbox(b"stsd", 0, &stsd_payload);

    let mut stsc_payload = Vec::new();
    stsc_payload.extend_from_slice(&1u32.to_be_bytes());
    stsc_payload.extend_from_slice(&1u32.to_be_bytes());
    stsc_payload.extend_from_slice(&1u32.to_be_bytes());
    stsc_payload.extend_from_slice(&1u32.to_be_bytes());
    let stsc = make_fullbox(b"stsc", 0, &stsc_payload);
    let mut stco_payload = Vec::new();
    stco_payload.extend_from_slice(&1u32.to_be_bytes());
    stco_payload.extend_from_slice(&(mdat_data_start as u32).to_be_bytes());
    let stco = make_fullbox(b"stco", 0, &stco_payload);
    let mut stsz_payload = Vec::new();
    stsz_payload.extend_from_slice(&0u32.to_be_bytes());
    stsz_payload.extend_from_slice(&1u32.to_be_bytes());
    stsz_payload.extend_from_slice(&40u32.to_be_bytes());
    let stsz = make_fullbox(b"stsz", 0, &stsz_payload);

    // senc flags=2（带 subsample）
    let mut senc_payload = Vec::new();
    senc_payload.extend_from_slice(&1u32.to_be_bytes());
    senc_payload.extend_from_slice(&iv);
    senc_payload.extend_from_slice(&2u16.to_be_bytes());
    senc_payload.extend_from_slice(&16u16.to_be_bytes());
    senc_payload.extend_from_slice(&20u32.to_be_bytes());
    senc_payload.extend_from_slice(&2u16.to_be_bytes());
    senc_payload.extend_from_slice(&2u32.to_be_bytes());
    let senc = make_fullbox(b"senc", 2, &senc_payload);

    let stbl = make_box(b"stbl", &[stsd, stsc, stco, stsz, senc].concat());
    let minf = make_box(b"minf", &stbl);
    let mdia = make_box(b"mdia", &minf);
    let trak = make_box(b"trak", &mdia);
    let moov = make_box(b"moov", &trak);
    let mut file = [ftyp.clone(), mdat, moov].concat();
    let key = cek_to_key("2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b").unwrap();

    // 流式读取路径：clear 段不被改动，加密段按连续计数流解出
    let meta = parse_cenc_metadata(&file, &key).unwrap().unwrap();
    assert_eq!(meta.samples.len(), 1);
    assert_eq!(
        meta.samples[0].subsamples,
        vec![(16u16, 20u32), (2u16, 2u32)]
    );
    let mut reader = CencDecryptReader::new(Cursor::new(file.clone()), key.clone(), meta);
    reader
        .seek(SeekFrom::Start(mdat_data_start as u64))
        .unwrap();
    let mut out = vec![0u8; 40];
    reader.read_exact(&mut out).unwrap();
    assert_eq!(out, plain);
    drop(reader);

    // 整文件路径
    let decrypted = decrypt_cenc_in_place(&mut file, &key).unwrap();
    assert!(decrypted);
    let ds = ftyp.len() + 8;
    assert_eq!(&file[ds..ds + 40], &plain[..]);
}

#[test]
fn test_decrypt_cenc_full_flow() {
    let cek = [0x2b; 16];
    let ivs: Vec<Vec<u8>> = (0..4).map(|i| vec![0x10 + i as u8; 8]).collect();
    let plain: Vec<Vec<u8>> = (0..4).map(|i| vec![0x40 + i as u8; 16]).collect();

    // 先用 CTR 加密样本（对称），构造加密文件
    let mut encrypted_samples: Vec<Vec<u8>> = Vec::new();
    for (i, p) in plain.iter().enumerate() {
        let mut e = p.clone();
        aes_ctr_decrypt(&cek, &ivs[i], &mut e);
        encrypted_samples.push(e);
    }
    let mut file = build_cenc_m4a(&encrypted_samples, &ivs);

    // 解密前应检测到 enca
    assert!(file.windows(4).any(|w| w == b"enca"));

    let key = cek_to_key("2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b2b").unwrap();
    let decrypted = decrypt_cenc_in_place(&mut file, &key).unwrap();
    assert!(decrypted);

    // enca 已补丁为 mp4a
    assert!(!file.windows(4).any(|w| w == b"enca"));
    assert!(file.windows(4).any(|w| w == b"mp4a"));

    // 样本已还原为明文（ftyp 16 字节 + mdat 盒头 8 字节 = 24）
    let mdat_data_start = 24;
    for (i, p) in plain.iter().enumerate() {
        let off = mdat_data_start + i * 16;
        assert_eq!(
            &file[off..off + 16],
            p.as_slice(),
            "样本 {} 解密结果不符",
            i
        );
    }
}

#[test]
fn test_decrypt_non_cenc_noop() {
    // 普通 mp4a（无 enca）应返回 Ok(false) 且不修改
    let mut file = make_box(b"ftyp", &[0u8; 8]);
    let mut mp4a_payload = vec![0u8; 28];
    mp4a_payload.extend_from_slice(&make_box(b"esds", &[0u8; 8]));
    let mut stsd_payload = Vec::new();
    stsd_payload.extend_from_slice(&1u32.to_be_bytes());
    stsd_payload.extend_from_slice(&make_box(b"mp4a", &mp4a_payload));
    let stsd = make_fullbox(b"stsd", 0, &stsd_payload);
    let stbl = make_box(b"stbl", &stsd);
    let minf = make_box(b"minf", &stbl);
    let mdia = make_box(b"mdia", &minf);
    let trak = make_box(b"trak", &mdia);
    let moov = make_box(b"moov", &trak);
    file.extend_from_slice(&moov);

    let before = file.clone();
    let key = cek_to_key("00112233445566778899aabbccddeeff").unwrap();
    let decrypted = decrypt_cenc_in_place(&mut file, &key).unwrap();
    assert!(!decrypted);
    assert_eq!(file, before);
}

#[test]
fn test_entry_patch_fourcc_from_frma() {
    let build_entry = |frma_payload: Option<&[u8]>| {
        let mut sinf_payload = Vec::new();
        if let Some(p) = frma_payload {
            sinf_payload.extend_from_slice(&make_box(b"frma", p));
        }
        let mut entry_payload = vec![0u8; 28];
        entry_payload.extend_from_slice(&make_box(b"sinf", &sinf_payload));
        make_box(b"enca", &entry_payload)
    };

    let flac_entry = build_entry(Some(b"fLaC"));
    let info = read_box_header(&flac_entry, 0).unwrap();
    assert_eq!(entry_patch_fourcc(&flac_entry, &info), *b"fLaC");

    let aac_entry = build_entry(Some(b"mp4a"));
    let info_aac = read_box_header(&aac_entry, 0).unwrap();
    assert_eq!(entry_patch_fourcc(&aac_entry, &info_aac), *b"mp4a");

    let no_frma = build_entry(None);
    let info_none = read_box_header(&no_frma, 0).unwrap();
    assert_eq!(entry_patch_fourcc(&no_frma, &info_none), *b"mp4a");

    let bad_frma = build_entry(Some(&[0x00, 0x01, 0x02, 0x03]));
    let info_bad = read_box_header(&bad_frma, 0).unwrap();
    assert_eq!(entry_patch_fourcc(&bad_frma, &info_bad), *b"mp4a");
}
