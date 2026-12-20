use super::*;

pub(super) fn encode_wav_f32(out: &Path, sr: u32, ch: u16, f32: &[f32]) -> Result<(), CoreError> {
    fs::create_dir_all(out.parent().ok_or("out_dir missing")?).map_err(|e| e.to_string())?;
    let mut file = fs::File::create(out).map_err(|e| e.to_string())?;
    let bits = 16u16;
    let block_align = ch as u32 * (bits as u32 / 8);
    let byte_rate = sr * block_align;
    let n_frames = (f32.len() as u64 / ch as u64).min(u32::MAX as u64);
    let data_len = n_frames
        .saturating_mul(block_align as u64)
        .min(u32::MAX as u64 - 64) as u32;
    file.write_all(b"RIFF").map_err(|e| e.to_string())?;
    file.write_all(&data_len.saturating_add(36).to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(b"WAVE").map_err(|e| e.to_string())?;
    file.write_all(b"fmt ").map_err(|e| e.to_string())?;
    file.write_all(&16u32.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&1u16.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&ch.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&sr.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&byte_rate.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&block_align.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(&bits.to_le_bytes())
        .map_err(|e| e.to_string())?;
    file.write_all(b"data").map_err(|e| e.to_string())?;
    file.write_all(&data_len.to_le_bytes())
        .map_err(|e| e.to_string())?;
    let clamped: Vec<i16> = f32
        .iter()
        .map(|&s| (s * 32767.0).clamp(-32768.0, 32767.0).round() as i16)
        .collect();
    let bytes: Vec<u8> = clamped.iter().flat_map(|v| v.to_le_bytes()).collect();
    file.write_all(&bytes).map_err(|e| e.to_string())?;
    file.flush().map_err(|e| e.to_string())?;
    Ok(())
}

pub(super) fn encode_flac_f32(out: &Path, sr: u32, ch: u16, f32: &[f32]) -> Result<(), CoreError> {
    fs::create_dir_all(out.parent().ok_or("out_dir missing")?).map_err(|e| e.to_string())?;
    // f32 -> i16
    let pcm: Vec<i32> = f32
        .iter()
        .map(|&s| (s * 32767.0).clamp(-32768.0, 32767.0).round() as i32)
        .collect();
    use flacenc::component::BitRepr;
    use flacenc::error::Verify;
    let source = flacenc::source::MemSource::from_samples(&pcm, ch as usize, 16, sr as usize);
    let config = flacenc::config::Encoder::default();
    let verified = config
        .into_verified()
        .map_err(|(_, e)| format!("config verify: {e:?}"))?;
    let stream = flacenc::encode_with_fixed_block_size(&verified, source, 4096)
        .map_err(|e| format!("FLAC encode: {e}"))?;
    let mut file = fs::File::create(out).map_err(|e| e.to_string())?;
    let mut sink = flacenc::bitsink::MemSink::<u8>::with_capacity(8192);
    stream
        .write(&mut sink)
        .map_err(|e| format!("FLAC encode: {e}"))?;
    file.write_all(sink.as_slice())
        .map_err(|e| format!("FLAC write: {e}"))?;
    Ok(())
}

pub(super) fn encode_mp3_f32(out: &Path, sr: u32, ch: u16, f32: &[f32]) -> Result<(), CoreError> {
    fs::create_dir_all(out.parent().ok_or("out_dir missing")?).map_err(|e| e.to_string())?;
    use rusty_mp3::{Error, Mp3Encoder, Mp3EncoderConfig};

    let mut enc = Mp3Encoder::new(Mp3EncoderConfig {
        bitrate_kbps: 192,
        vbr_quality: None,
    });
    enc.push_pcm_f32(f32, ch, sr)
        .map_err(|e| format!("MP3 push PCM: {e:?}"))?;
    enc.finish();

    let mut all_bytes: Vec<u8> = Vec::new();
    loop {
        match enc.next_packet() {
            Ok(pkt) => all_bytes.extend_from_slice(&pkt),
            Err(Error::Eof) => break,
            Err(Error::Again) => break,
            Err(e) => return Err(CoreError::from(format!("MP3 encode: {e:?}"))),
        }
    }

    fs::write(out, &all_bytes).map_err(|e| e.to_string())?;
    Ok(())
}
