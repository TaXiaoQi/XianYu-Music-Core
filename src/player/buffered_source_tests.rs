use super::*;

/// 生成 N 个样本的简单正弦波生产者（固定采样率/声道）。
struct SineProducer {
    samples: Vec<f32>,
    idx: usize,
}

impl SineProducer {
    fn new(rate: u32, ch: u16, secs: f32) -> Self {
        let n = (secs * rate as f32 * ch as f32).round() as usize;
        let samples: Vec<f32> = (0..n)
            .map(|i| {
                let t = i as f32 / (rate * ch as u32) as f32;
                (t * 440.0 * std::f32::consts::TAU).sin() * 0.5
            })
            .collect();
        Self { samples, idx: 0 }
    }
}

impl BlockProducer for SineProducer {
    fn produce(&mut self, max_samples: usize) -> Option<Vec<f32>> {
        if self.idx >= self.samples.len() {
            return None;
        }
        let end = (self.idx + max_samples).min(self.samples.len());
        let out = self.samples[self.idx..end].to_vec();
        self.idx = end;
        Some(out)
    }
    fn try_seek(&mut self, pos: Duration) -> Result<(), CoreError> {
        self.idx = (pos.as_secs_f64() * 44100.0 * 2.0).round() as usize;
        self.idx = self.idx.min(self.samples.len());
        Ok(())
    }
}

#[test]
fn passthrough_preserves_samples() {
    // 1 秒立体声正弦波，验证 BufferedSource 无损透传所有样本
    let inner = SineProducer::new(44100, 2, 1.0);
    let expected: Vec<f32> = (0..44100 * 2)
        .map(|i| {
            let t = i as f32 / (44100 * 2) as f32;
            (t * 440.0 * std::f32::consts::TAU).sin() * 0.5
        })
        .collect();

    let mut buf = BufferedSource::new(inner, 44100, 2, Some(Duration::from_secs(1)));
    let mut out = Vec::with_capacity(expected.len());
    while let Some(block) = buf.next_block() {
        out.extend_from_slice(&block);
        if out.len() >= expected.len() {
            break;
        }
    }

    assert_eq!(out.len(), expected.len(), "样本数应一致");
    for (i, (a, b)) in out.iter().zip(expected.iter()).enumerate() {
        assert!((a - b).abs() < 1e-6, "样本 {} 不匹配: {} vs {}", i, a, b);
    }
}

#[test]
fn reports_metadata() {
    let inner = SineProducer::new(48000, 2, 2.0);
    let buf = BufferedSource::new(inner, 48000, 2, Some(Duration::from_secs(2)));
    assert_eq!(buf.sample_rate, 48000);
    assert_eq!(buf.channels, 2);
    assert_eq!(buf.total_duration, Some(Duration::from_secs(2)));
}

#[test]
fn eof_returns_none() {
    // 0.05 秒短源，验证耗尽后 next_block() 返回 None 而非无限静音
    let inner = SineProducer::new(44100, 1, 0.05);
    let expected_samples = 2205; // 0.05 * 44100
    let mut buf = BufferedSource::new(inner, 44100, 1, Some(Duration::from_millis(50)));
    let mut non_zero = 0;
    let mut total = 0;
    while let Some(block) = buf.next_block() {
        non_zero += block.iter().filter(|&&s| s.abs() > 1e-6).count();
        total += block.len();
        if total > expected_samples + 5000 {
            panic!("EOF 未正确检测，产生过多样本");
        }
    }
    assert!(non_zero > 0, "应产生非零样本");
}

#[test]
fn seek_resets_position() {
    let inner = SineProducer::new(44100, 2, 2.0);
    let mut buf = BufferedSource::new(inner, 44100, 2, Some(Duration::from_secs(2)));

    // 跳过 0.5 秒
    buf.try_seek(Duration::from_millis(500)).unwrap();
    // 排空一些样本
    let mut got = Vec::new();
    for _ in 0..1000 {
        if let Some(block) = buf.next_block() {
            got.extend_from_slice(&block);
        }
    }
    // seek 后应能继续产出样本（非全静音）
    let non_zero = got.iter().filter(|&&s| s.abs() > 1e-6).count();
    assert!(non_zero > 0, "seek 后应有有效音频样本");
}

#[test]
fn handles_empty_source() {
    // 空源：立即 EOF
    struct Empty;
    impl BlockProducer for Empty {
        fn produce(&mut self, _max_samples: usize) -> Option<Vec<f32>> {
            None
        }
        fn try_seek(&mut self, _pos: Duration) -> Result<(), CoreError> {
            Ok(())
        }
    }

    let mut buf = BufferedSource::new(Empty, 44100, 2, Some(Duration::ZERO));
    // 预填充检测到空源（Disconnected）→ exhausted=true
    let mut none_count = 0;
    for _ in 0..2000 {
        match buf.next_block() {
            Some(b) if b.iter().all(|&s| s == 0.0) => { /* 罕见：预填充超时兜底静音，可接受 */
            }
            Some(_) => panic!("空源不应产生非零样本"),
            None => {
                none_count += 1;
                break;
            }
        }
    }
    assert!(none_count > 0, "空源最终应返回 None");
}
