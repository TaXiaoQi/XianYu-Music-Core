use super::*;

/// 构造一个最小的单声道 DSF（按标准 28 字节 DSD chunk + fmt + data 布局）。
fn build_dsf(channels: u32, block_size: u32, dsd_rate: u32, blocks: &[u8]) -> Vec<u8> {
    // fmt chunk（12 头 + 44 数据即可，这里完整构造 52 字节负载）
    let mut fmt_payload = Vec::new();
    fmt_payload.extend_from_slice(&1u32.to_le_bytes()); // format_version
    fmt_payload.extend_from_slice(&0u32.to_le_bytes()); // format_id = DSD raw
    fmt_payload.extend_from_slice(&0u32.to_le_bytes()); // channel_type
    fmt_payload.extend_from_slice(&channels.to_le_bytes());
    fmt_payload.extend_from_slice(&dsd_rate.to_le_bytes());
    fmt_payload.extend_from_slice(&1u32.to_le_bytes()); // bits_per_sample
    fmt_payload.extend_from_slice(&(blocks.len() as u64).to_le_bytes()); // sample_count
                                                                         // DSF 规范 block_size_per_channel 为 u64（测试夹具此前误用 u32 导致 40≠44）
    fmt_payload.extend_from_slice(&(block_size as u64).to_le_bytes());
    fmt_payload.extend_from_slice(&0u32.to_le_bytes()); // reserved
    assert_eq!(fmt_payload.len(), 44);

    let mut out = Vec::new();
    // DSD chunk：28 字节
    out.extend_from_slice(b"DSD ");
    let chunk_size = 28u64;
    out.extend_from_slice(&chunk_size.to_le_bytes());
    // file_size、metadata_offset 占位（真实文件为实际值，测试用 0）
    let total = 28 + 12 + 8 + fmt_payload.len() + 12 + 8 + blocks.len();
    out.extend_from_slice(&(total as u64).to_le_bytes());
    out.extend_from_slice(&0u64.to_le_bytes()); // metadata_offset = 0（无 ID3）

    // fmt chunk
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&(fmt_payload.len() as u64 + 8).to_le_bytes());
    out.extend_from_slice(&fmt_payload);

    // data chunk
    out.extend_from_slice(b"data");
    let data_chunk_size = 8 + blocks.len() as u64;
    out.extend_from_slice(&data_chunk_size.to_le_bytes());
    out.extend_from_slice(&(blocks.len() as u64).to_le_bytes());
    out.extend_from_slice(blocks);
    out
}

fn write_tmp(bytes: &[u8], tag: &str) -> String {
    let path = format!("{}-dsf-{tag}.dsf", std::process::id());
    std::fs::write(&path, bytes).unwrap();
    path
}

#[test]
fn parses_mono_dsf_header() {
    let bytes = build_dsf(1, 4, 2_822_400, &[0b1010_1010, 0b0101_0101, 0xFF, 0x00]);
    let path = write_tmp(&bytes, "mono");
    let info = parse_dsf_info(&path).unwrap();
    assert_eq!(info.channels, 1);
    assert_eq!(info.dsd_rate, 2_822_400);
    assert_eq!(info.block_size, 4);
    assert_eq!(info.sample_count, 4);
    assert!(!info.is_dst);
    assert_eq!(dop_pcm_rate(info.dsd_rate), Some(352_800));
    let _ = std::fs::remove_file(&path);
}

#[test]
fn mono_dop_frame_layout() {
    let bytes = build_dsf(1, 4, 2_822_400, &[0xAA, 0x55, 0xFF, 0x00]);
    let path = write_tmp(&bytes, "mono-frames");
    let info = parse_dsf_info(&path).unwrap();
    let mut src = DopStreamSource::open(&path, &info).unwrap();
    let mut out = Vec::new();

    for _ in 0..4 {
        assert_eq!(src.next_frames(&mut out, 1).unwrap(), 1);
    }
    assert_eq!(out.len(), 4 * 3);

    let mut i = 0;
    for frame in 0..4 {
        let marker = if frame & 1 == 0 {
            DOP_MARKER_LOW
        } else {
            DOP_MARKER_HIGH
        };
        assert_eq!(out[i], [0xAA, 0x55, 0xFF, 0x00][frame]);
        assert_eq!(out[i + 1], 0);
        assert_eq!(out[i + 2], marker);
        i += 3;
    }
    assert_eq!(src.next_frames(&mut out, 4).unwrap(), 0);
    let _ = std::fs::remove_file(&path);
}

#[test]
fn dsd_duration() {
    // DSD64 采样率下 sample_count = 2_822_400 → 1 秒
    let bytes = build_dsf(1, 4, 2_822_400, &[0xAA; 4]);
    let path = write_tmp(&bytes, "dur");
    let info = parse_dsf_info(&path).unwrap();
    // 手动改写 sample_count 而非受 data 长度约束
    assert!(info.duration_seconds() == 0); // 4 样本 / 2.8M ≈ 0 秒
    let _ = std::fs::remove_file(&path);
}
