//! XYW1 蓝牙帧协议（v2）单点实现。
//!
//! 忠实对齐 Dart 端 `protocol.dart`（Watch 加固语义，Mobile 已回灌同款）：
//! - 帧布局：0-3 magic `58 59 57 31`、4 版本(=2)、5 type、6-7 seq(BE)、
//!   8-11 payload len(BE)、12-13 CRC16-CCITT-FALSE(BE, 多项式 0x1021，
//!   覆盖 [4, 14+len) 且 CRC 字段按 0 计算)、14+ payload（JSON 字节，≤4096）。
//! - 超过 4KB 的 payload 以 type=0x30 chunk 分片：
//!   payload JSON = {"cid","total","idx","type","data"}，data 为分片文本。
//! - 解码端：magic 重新同步、len 上限拒绝、CRC 校验、known type 过滤、
//!   chunk 边界校验（total≤8192、idx 越界拒绝）、会话数 >8 LRU 驱逐、
//!   单帧解析全程 try/catch 兜底（Rust 中以返回 None 表达）。
//!
//! wire 格式必须与 Dart 端逐字节一致；防漂移由
//! `tests/core_fixtures.rs` 生成 `tests/fixtures/link_frames.json`，
//! Mobile / Watch 端以同一份向量驱动各自 Dart 实现做字节级比对。

pub const K_LINK_PROTOCOL_VERSION: u8 = 2;

pub const FRAME_MAGIC: [u8; 4] = [0x58, 0x59, 0x57, 0x31];

pub const FRAME_HEADER_BYTES: usize = 14;

pub const K_MAX_PAYLOAD_BYTES: usize = 4 * 1024;

pub const K_MSG_CHUNK: u8 = 0x30;

/// chunk 会话数上限（超过时插入新会话前按插入序驱逐最旧会话）。
const MAX_CHUNK_SESSIONS: usize = 8;

/// chunk total 上限（0 或超限整片拒绝）。
pub const MAX_CHUNK_TOTAL: i64 = 8192;

pub const MSG_TYPE_HELLO: u8 = 0x01;
pub const MSG_TYPE_BYE: u8 = 0x02;
pub const MSG_TYPE_PING: u8 = 0x03;
pub const MSG_TYPE_PONG: u8 = 0x04;
pub const MSG_TYPE_AUTH_CHALLENGE: u8 = 0x05;
pub const MSG_TYPE_AUTH_PROOF: u8 = 0x06;
pub const MSG_TYPE_STATE: u8 = 0x10;
pub const MSG_TYPE_NOW_PLAYING: u8 = 0x11;
pub const MSG_TYPE_POSITION: u8 = 0x12;
pub const MSG_TYPE_LYRIC: u8 = 0x13;
pub const MSG_TYPE_PRECACHE: u8 = 0x14;
pub const MSG_TYPE_CMD: u8 = 0x20;
pub const MSG_TYPE_BACKUP_FILE: u8 = 0x21;
pub const MSG_TYPE_BACKUP_ACK: u8 = 0x22;
pub const MSG_TYPE_WATCH_LOG_FILE: u8 = 0x23;
pub const MSG_TYPE_EFFECTS: u8 = 0x24;
pub const MSG_TYPE_CLOUD_BIND: u8 = 0x41;

/// 与 Dart `LinkMsgType.known` 逐一对应的合法 type 集合。
pub fn is_known_type(t: u8) -> bool {
    matches!(
        t,
        MSG_TYPE_HELLO
            | MSG_TYPE_BYE
            | MSG_TYPE_PING
            | MSG_TYPE_PONG
            | MSG_TYPE_AUTH_CHALLENGE
            | MSG_TYPE_AUTH_PROOF
            | MSG_TYPE_STATE
            | MSG_TYPE_NOW_PLAYING
            | MSG_TYPE_POSITION
            | MSG_TYPE_LYRIC
            | MSG_TYPE_PRECACHE
            | MSG_TYPE_CMD
            | MSG_TYPE_BACKUP_FILE
            | MSG_TYPE_BACKUP_ACK
            | MSG_TYPE_WATCH_LOG_FILE
            | MSG_TYPE_EFFECTS
            | K_MSG_CHUNK
            | MSG_TYPE_CLOUD_BIND
    )
}

pub fn crc16_ccitt_false(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in bytes {
        crc ^= (b as u16) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ 0x1021
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn read_u16(b: &[u8], o: usize) -> u16 {
    ((b[o] as u16) << 8) | b[o + 1] as u16
}

fn read_u32(b: &[u8], o: usize) -> u32 {
    ((b[o] as u32) << 24) | ((b[o + 1] as u32) << 16) | ((b[o + 2] as u32) << 8) | b[o + 3] as u32
}

/// 编码单帧。`payload_json` 为已序列化的 payload JSON 文本
/// （字节长度 ≤ 4096，超出 panic，对应 Dart 的 ArgumentError）。
pub fn encode_frame(msg_type: u8, seq: u16, payload_json: &str) -> Vec<u8> {
    let json_bytes = payload_json.as_bytes();
    assert!(
        json_bytes.len() <= K_MAX_PAYLOAD_BYTES,
        "payload too large: {}",
        json_bytes.len()
    );
    let mut frame = vec![0u8; FRAME_HEADER_BYTES + json_bytes.len()];
    frame[0..4].copy_from_slice(&FRAME_MAGIC);
    frame[4] = K_LINK_PROTOCOL_VERSION;
    frame[5] = msg_type;
    frame[6] = (seq >> 8) as u8;
    frame[7] = (seq & 0xFF) as u8;
    let len = json_bytes.len() as u32;
    frame[8] = (len >> 24) as u8;
    frame[9] = (len >> 16) as u8;
    frame[10] = (len >> 8) as u8;
    frame[11] = (len & 0xFF) as u8;
    frame[FRAME_HEADER_BYTES..].copy_from_slice(json_bytes);
    let crc = crc16_ccitt_false(&frame[4..]);
    frame[12] = (crc >> 8) as u8;
    frame[13] = (crc & 0xFF) as u8;
    frame
}

/// chunk 分片 payload JSON。键序固定为 cid,total,idx,type,data，
/// 与 Dart 字面量 Map 的 jsonEncode 输出逐字节一致。
fn chunk_payload_json(chunk: &str, cid: u32, total: usize, idx: usize, inner_type: u8) -> String {
    let data = serde_json::to_string(chunk).expect("serialize chunk data");
    format!(
        "{{\"cid\":{cid},\"total\":{total},\"idx\":{idx},\"type\":{},\"data\":{data}}}",
        inner_type
    )
}

fn chunk_frames_overflow(chunks: &[&str]) -> bool {
    chunks
        .iter()
        .any(|c| chunk_payload_json(c, 0, chunks.len(), 0, 0).len() > K_MAX_PAYLOAD_BYTES)
}

/// 与 Dart `_splitUtf8Safe` 一致：不切断 UTF-8 多字节序列。
fn split_utf8_safe(bytes: &[u8], max_chunk: usize) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    while start < bytes.len() {
        let mut end = (start + max_chunk).min(bytes.len());
        if end < bytes.len() {
            while end > start && (bytes[end] & 0xC0) == 0x80 {
                end -= 1;
            }
        }
        // 分片边界保证落在字符边界上；防御性兜底避免 panic。
        match std::str::from_utf8(&bytes[start..end]) {
            Ok(s) => out.push(s),
            Err(_) => out.push(""),
        }
        start = end;
    }
    out
}

/// 与 Dart `encodeFrames` 等价。`cid` 由调用方给定（Dart 用时间戳，
/// 本函数暴露参数以保证 fixture 确定性）。`next_seq` 只在需要时调用一次：
/// 单帧取一次 seq；分片取一次 seqBase 后续递增。
pub fn encode_frames(
    msg_type: u8,
    payload_json: &str,
    cid: u32,
    mut next_seq: impl FnMut() -> u16,
) -> Vec<Vec<u8>> {
    let json_bytes = payload_json.as_bytes();
    if json_bytes.len() <= K_MAX_PAYLOAD_BYTES {
        return vec![encode_frame(msg_type, next_seq(), payload_json)];
    }

    let mut chunk_size = K_MAX_PAYLOAD_BYTES - 512;
    let mut chunks = split_utf8_safe(json_bytes, chunk_size);
    while chunk_frames_overflow(&chunks) {
        chunk_size /= 2;
        chunks = split_utf8_safe(json_bytes, chunk_size);
    }
    let seq_base = next_seq();
    let total = chunks.len();
    chunks
        .iter()
        .enumerate()
        .map(|(i, c)| {
            encode_frame(
                K_MSG_CHUNK,
                (seq_base.wrapping_add(i as u16)) & 0xFFFF,
                &chunk_payload_json(c, cid, total, i, msg_type),
            )
        })
        .collect()
}

/// 解码产物：`msg_type` 用 i64 承载 chunk 内层 type（与 Dart int 对齐）。
#[derive(Debug, Clone, PartialEq)]
pub struct DecodedMessage {
    pub msg_type: i64,
    pub payload: serde_json::Value,
}

struct ChunkSession {
    total: i64,
    inner_type: i64,
    parts: std::collections::BTreeMap<i64, String>,
}

/// 有状态解码器：与 Dart `FrameDecoder` 语义逐行等价。
#[derive(Default)]
pub struct FrameDecoder {
    buf: Vec<u8>,
    /// 插入序保存的 chunk 会话（模拟 Dart LinkedHashMap 的 LRU 语义）。
    chunks: Vec<(u32, ChunkSession)>,
}

impl FrameDecoder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn feed(&mut self, bytes: &[u8]) -> Vec<DecodedMessage> {
        self.buf.extend_from_slice(bytes);
        let mut out = Vec::new();
        loop {
            let data = &self.buf[..];
            let magic_idx = find_magic(data);
            match magic_idx {
                None => {
                    let keep = data.len().min(3);
                    let tail = data[data.len() - keep..].to_vec();
                    self.buf = tail;
                    break;
                }
                Some(0) => {}
                Some(idx) => {
                    self.buf = data[idx..].to_vec();
                    continue;
                }
            }
            if data.len() < FRAME_HEADER_BYTES {
                break;
            }
            let len = read_u32(data, 8) as usize;
            if len > K_MAX_PAYLOAD_BYTES {
                self.buf = data[4..].to_vec();
                continue;
            }
            if data.len() < FRAME_HEADER_BYTES + len {
                break;
            }
            let frame = data[..FRAME_HEADER_BYTES + len].to_vec();
            self.buf = data[FRAME_HEADER_BYTES + len..].to_vec();
            if let Some(msg) = self.decode_frame(&frame) {
                out.push(msg);
            }
        }
        out
    }

    /// Dart `_decodeFrame` 的 try/catch 兜底：任何失败返回 None。
    fn decode_frame(&mut self, frame: &[u8]) -> Option<DecodedMessage> {
        self.decode_frame_inner(frame)
    }

    fn decode_frame_inner(&mut self, frame: &[u8]) -> Option<DecodedMessage> {
        let msg_type = *frame.get(5)?;
        let len = read_u32(frame, 8) as usize;
        if frame.len() < FRAME_HEADER_BYTES + len {
            return None;
        }
        let expect_crc = read_u16(frame, 12);
        let mut check = frame[4..FRAME_HEADER_BYTES + len].to_vec();
        check[8] = 0;
        check[9] = 0;
        let actual_crc = crc16_ccitt_false(&check);
        if expect_crc != actual_crc {
            return None;
        }
        if !is_known_type(msg_type) {
            return None;
        }
        let payload = std::str::from_utf8(&frame[FRAME_HEADER_BYTES..FRAME_HEADER_BYTES + len])
            .ok()?
            .to_string();
        if msg_type == K_MSG_CHUNK {
            return self.reassemble_chunk(&payload);
        }
        let value: serde_json::Value = serde_json::from_str(&payload).ok()?;
        if !value.is_object() {
            return None;
        }
        Some(DecodedMessage {
            msg_type: msg_type as i64,
            payload: value,
        })
    }

    fn reassemble_chunk(&mut self, payload: &str) -> Option<DecodedMessage> {
        let map: serde_json::Value = serde_json::from_str(payload).ok()?;
        let obj = map.as_object()?;
        let cid = obj.get("cid")?.as_i64()? as u32;
        let total = obj.get("total")?.as_i64()?;
        let idx = obj.get("idx")?.as_i64()?;
        let inner_type = obj.get("type")?.as_i64()?;
        let data = obj.get("data")?.as_str()?.to_string();
        if total <= 0 || total > MAX_CHUNK_TOTAL {
            return None;
        }
        if idx < 0 || idx >= total {
            return None;
        }
        if self.chunks.len() > MAX_CHUNK_SESSIONS
            && !self.chunks.iter().any(|(c, _)| *c == cid)
        {
            self.chunks.remove(0);
        }
        let pos = self.chunks.iter().position(|(c, _)| *c == cid);
        let session = match pos {
            Some(i) => &mut self.chunks[i].1,
            None => {
                self.chunks.push((
                    cid,
                    ChunkSession {
                        total,
                        inner_type,
                        parts: std::collections::BTreeMap::new(),
                    },
                ));
                let last = self.chunks.len() - 1;
                &mut self.chunks[last].1
            }
        };
        session.parts.insert(idx, data);
        if session.parts.len() as i64 == session.total {
            let inner = session.inner_type;
            let full: String = session.parts.values().cloned().collect();
            let _ = session;
            let cid_pos = self.chunks.iter().position(|(c, _)| *c == cid);
            if let Some(i) = cid_pos {
                self.chunks.remove(i);
            }
            let value: serde_json::Value = serde_json::from_str(&full).ok()?;
            if !value.is_object() {
                return None;
            }
            return Some(DecodedMessage {
                msg_type: inner,
                payload: value,
            });
        }
        None
    }

    /// 当前未完成的 chunk 会话数（测试/诊断用）。
    pub fn pending_chunk_sessions(&self) -> usize {
        self.chunks.len()
    }
}

fn find_magic(d: &[u8]) -> Option<usize> {
    if d.len() < 4 {
        return None;
    }
    (0..=d.len() - 4).find(|&i| d[i..i + 4] == FRAME_MAGIC)
}

#[cfg(test)]
mod tests {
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
        let f = encode_frame(MSG_TYPE_STATE, 0x0102, "{}");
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
        let mut f = encode_frame(MSG_TYPE_STATE, 1, STATE_PAYLOAD);
        let n = f.len();
        f[n - 1] ^= 0xFF;
        assert!(FrameDecoder::new().feed(&f).is_empty());
    }

    #[test]
    fn unknown_type_rejected() {
        let f = encode_frame(0x77, 1, "{}");
        assert!(FrameDecoder::new().feed(&f).is_empty());
    }

    #[test]
    fn truncated_then_completed() {
        let f = encode_frame(MSG_TYPE_STATE, 5, STATE_PAYLOAD);
        let mut d = FrameDecoder::new();
        assert!(d.feed(&f[..20]).is_empty());
        let out = d.feed(&f[20..]);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].payload["playMode"], "shuffle");
    }

    #[test]
    fn garbage_prefix_resync() {
        let f = encode_frame(MSG_TYPE_STATE, 9, STATE_PAYLOAD);
        let mut noisy = vec![0x00, 0x58, 0x59, 0x57, b'g', 0x58, 0x59, 0x57];
        noisy.extend_from_slice(&f);
        let out = FrameDecoder::new().feed(&noisy);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].msg_type, MSG_TYPE_STATE as i64);
    }

    #[test]
    fn oversized_len_resyncs() {
        let f = encode_frame(MSG_TYPE_STATE, 3, STATE_PAYLOAD);
        let mut noisy = f.clone();
        noisy[8..12].copy_from_slice(&0xFFFF_FFFFu32.to_be_bytes());
        noisy.extend_from_slice(&encode_frame(MSG_TYPE_PING, 4, "{}"));
        let out = FrameDecoder::new().feed(&noisy);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].msg_type, MSG_TYPE_PING as i64);
    }

    fn chunk_frame(cid: u32, total: i64, idx: i64, data: &str, seq: u16) -> Vec<u8> {
        let payload = format!(
            r#"{{"cid":{cid},"total":{total},"idx":{idx},"type":16,"data":{}}}"#,
            serde_json::to_string(data).unwrap()
        );
        encode_frame(K_MSG_CHUNK, seq, &payload)
    }

    #[test]
    fn chunk_total_zero_rejected() {
        assert!(FrameDecoder::new().feed(&chunk_frame(1, 0, 0, "{}", 1)).is_empty());
    }

    #[test]
    fn chunk_total_over_limit_rejected() {
        assert!(
            FrameDecoder::new()
                .feed(&chunk_frame(1, MAX_CHUNK_TOTAL + 1, 0, "{}", 1))
                .is_empty()
        );
    }

    #[test]
    fn chunk_idx_out_of_range_rejected() {
        assert!(FrameDecoder::new().feed(&chunk_frame(1, 2, 2, "{}", 1)).is_empty());
        assert!(FrameDecoder::new().feed(&chunk_frame(1, 2, -1, "{}", 1)).is_empty());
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
        let big = r#"{"k":"# .to_string() + &"v".repeat(5000) + "}";
        let a = encode_frames(MSG_TYPE_CMD, &big, 42, || 1);
        let b = encode_frames(MSG_TYPE_CMD, &big, 42, || 1);
        assert_eq!(
            a.iter().map(|f| frame_hex(f)).collect::<Vec<_>>(),
            b.iter().map(|f| frame_hex(f)).collect::<Vec<_>>()
        );
    }
}
