use super::*;

const STATE_PAYLOAD: &str = r#"{"isPlaying":true,"playMode":"shuffle","liked":false,"volume":0.5}"#;

fn frame_hex(f: &[u8]) -> String {
    f.iter().map(|b| format!("{b:02X}")).collect()
}

#[test]
fn crc16_standard_vector() {
    assert_eq!(crc16_ccitt_false(b"123456789"), 0x29B1);
}

#[test]
fn encode_frame_layout() {
    let f = encode_frame(MSG_TYPE_STATE, 0x0102, "{}").unwrap();
    assert_eq!(&f[0..4], &FRAME_MAGIC);
    assert_eq!(f[4], 2);
    assert_eq!(f[5], MSG_TYPE_STATE);
    assert_eq!(&f[6..8], &[0x01, 0x02]);
    assert_eq!(&f[8..12], &[0, 0, 0, 2]);
    assert_eq!(&f[14..], b"{}");
    // CRC 自洽：清零 CRC 字段重算应相等。
    let mut check = f[4..].to_vec();
    let expect = ((f[12] as u16) << 8) | f[13] as u16;
    check[8] = 0;
    check[9] = 0;
    assert_eq!(crc16_ccitt_false(&check), expect);
}

#[test]
fn single_roundtrip() {
    let frames = encode_frames(MSG_TYPE_STATE, STATE_PAYLOAD, 0, || 7);
    assert_eq!(frames.len(), 1);
    let mut d = FrameDecoder::new();
    let out = d.feed(&frames[0]);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].msg_type, MSG_TYPE_STATE as i64);
    assert_eq!(out[0].payload["playMode"], "shuffle");
    assert_eq!(out[0].payload["volume"], serde_json::json!(0.5));
}

#[test]
fn multi_chunk_roundtrip_byte_by_byte() {
    let big = format!(
        r#"{{"lyric":{{"id":"song-001","payload":"{}"}}}}"#,
        "abcd".repeat(3000)
    );
    let frames = encode_frames(MSG_TYPE_LYRIC, &big, 0x1234_5678, || 100);
    assert!(frames.len() > 1);
    let mut d = FrameDecoder::new();
    let mut out = Vec::new();
    for f in &frames {
        for b in f {
            out.extend(d.feed(&[*b]));
        }
    }
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].msg_type, MSG_TYPE_LYRIC as i64);
    assert_eq!(
        out[0].payload["lyric"]["payload"].as_str().unwrap().len(),
        12000
    );
    // 分片帧 payload 均不超过 4096
    for f in &frames {
        assert!(f.len() <= FRAME_HEADER_BYTES + K_MAX_PAYLOAD_BYTES);
    }
}

#[test]
fn bad_crc_rejected() {
    let mut f = encode_frame(MSG_TYPE_STATE, 1, STATE_PAYLOAD).unwrap();
    let n = f.len();
    f[n - 1] ^= 0xFF;
    assert!(FrameDecoder::new().feed(&f).is_empty());
}

#[test]
fn unknown_type_rejected() {
    let f = encode_frame(0x77, 1, "{}").unwrap();
    assert!(FrameDecoder::new().feed(&f).is_empty());
}

#[test]
fn truncated_then_completed() {
    let f = encode_frame(MSG_TYPE_STATE, 5, STATE_PAYLOAD).unwrap();
    let mut d = FrameDecoder::new();
    assert!(d.feed(&f[..20]).is_empty());
    let out = d.feed(&f[20..]);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].payload["playMode"], "shuffle");
}

#[test]
fn garbage_prefix_resync() {
    let f = encode_frame(MSG_TYPE_STATE, 9, STATE_PAYLOAD).unwrap();
    let mut noisy = vec![0x00, 0x58, 0x59, 0x57, b'g', 0x58, 0x59, 0x57];
    noisy.extend_from_slice(&f);
    let out = FrameDecoder::new().feed(&noisy);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].msg_type, MSG_TYPE_STATE as i64);
}

#[test]
fn oversized_len_resyncs() {
    let f = encode_frame(MSG_TYPE_STATE, 3, STATE_PAYLOAD).unwrap();
    let mut noisy = f.clone();
    noisy[8..12].copy_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
    noisy.extend_from_slice(&encode_frame(MSG_TYPE_PING, 4, "{}").unwrap());
    let out = FrameDecoder::new().feed(&noisy);
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].msg_type, MSG_TYPE_PING as i64);
}

fn chunk_frame(cid: u32, total: i64, idx: i64, data: &str, seq: u16) -> Vec<u8> {
    let payload = format!(
        r#"{{"cid":{cid},"total":{total},"idx":{idx},"type":16,"data":{}}}"#,
        serde_json::to_string(data).unwrap()
    );
    encode_frame(K_MSG_CHUNK, seq, &payload).unwrap()
}

#[test]
fn chunk_total_zero_rejected() {
    assert!(FrameDecoder::new()
        .feed(&chunk_frame(1, 0, 0, "{}", 1))
        .is_empty());
}

#[test]
fn chunk_total_over_limit_rejected() {
    assert!(FrameDecoder::new()
        .feed(&chunk_frame(1, MAX_CHUNK_TOTAL + 1, 0, "{}", 1))
        .is_empty());
}

#[test]
fn chunk_idx_out_of_range_rejected() {
    assert!(FrameDecoder::new()
        .feed(&chunk_frame(1, 2, 2, "{}", 1))
        .is_empty());
    assert!(FrameDecoder::new()
        .feed(&chunk_frame(1, 2, -1, "{}", 1))
        .is_empty());
}

#[test]
fn chunk_completion_two_parts() {
    let mut d = FrameDecoder::new();
    assert!(d.feed(&chunk_frame(7, 2, 0, r#"{"z":"#, 1)).is_empty());
    let out = d.feed(&chunk_frame(7, 2, 1, r#"3}"#, 2));
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].msg_type, MSG_TYPE_STATE as i64);
    assert_eq!(out[0].payload, serde_json::json!({"z": 3}));
    assert_eq!(d.pending_chunk_sessions(), 0);
}

#[test]
fn chunk_lru_eviction() {
    let mut d = FrameDecoder::new();
    // 9 个未完成会话 cid1..cid9（cid2 的两片拼成 {"x":2}）
    assert!(d.feed(&chunk_frame(1, 2, 0, r#"{"a":"#, 1)).is_empty());
    assert!(d.feed(&chunk_frame(2, 2, 0, r#"{"x":"#, 2)).is_empty());
    for cid in 3..=9u32 {
        assert!(d.feed(&chunk_frame(cid, 2, 0, "x", cid as u16)).is_empty());
    }
    assert_eq!(d.pending_chunk_sessions(), 9);
    // cid10 插入 → 驱逐 cid1
    assert!(d.feed(&chunk_frame(10, 2, 0, "x", 10)).is_empty());
    assert_eq!(d.pending_chunk_sessions(), 9);
    // cid2 仍活着且补齐 → 产出 {"x":2}
    let out = d.feed(&chunk_frame(2, 2, 1, r#"2}"#, 12));
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].payload, serde_json::json!({"x": 2}));
    // cid1 已被驱逐：idx1 落入新会话（total=2 只有 1 片）→ 不产出
    assert!(d.feed(&chunk_frame(1, 2, 1, r#"1}"#, 11)).is_empty());
}

#[test]
fn encode_frames_deterministic_with_fixed_cid() {
    let big = r#"{"k":"#.to_string() + &"v".repeat(5000) + "}";
    let a = encode_frames(MSG_TYPE_CMD, &big, 42, || 1);
    let b = encode_frames(MSG_TYPE_CMD, &big, 42, || 1);
    assert_eq!(
        a.iter().map(|f| frame_hex(f)).collect::<Vec<_>>(),
        b.iter().map(|f| frame_hex(f)).collect::<Vec<_>>()
    );
}
