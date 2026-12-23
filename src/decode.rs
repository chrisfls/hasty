//! Audio files to 16 kHz mono PCM, for `hasty transcribe` and the history:
//! WAV, MP3, FLAC, OGG Vorbis, M4A/AAC/ALAC, AIFF, WebM (symphonia) and Opus
//! (opus-pure), the formats Handy's file transcription takes.

use std::fs::File;
use std::io::{BufReader, Read};
use std::path::Path;

use crate::audio::resample;
use crate::engine::SAMPLE_RATE;

pub const EXTENSIONS: &[&str] = &["wav", "mp3", "flac", "ogg", "oga", "opus", "m4a", "mp4", "m4v", "mov", "aac", "alac", "aif", "aiff", "caf", "webm"];

/// Decodes `path` to 16 kHz mono f32.
pub fn read(path: &Path) -> Result<Vec<f32>, String> {
    let (pcm, rate, ch) = if is_opus(path) { opus(path)? } else { symphonia(path)? };
    let mono: Vec<f32> = if ch <= 1 {
        pcm
    } else {
        pcm.chunks(ch).map(|f| f.iter().sum::<f32>() / ch as f32).collect()
    };
    Ok(if rate as usize == SAMPLE_RATE { mono } else { resample(&mono, rate as usize, SAMPLE_RATE) })
}

fn is_opus(path: &Path) -> bool {
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    if ext == "opus" {
        return true;
    }
    let mut head = [0u8; 64];
    let n = File::open(path).and_then(|mut f| f.read(&mut head)).unwrap_or(0);
    head[..n].starts_with(b"OggS") && head[..n].windows(8).any(|w| w == b"OpusHead")
}

fn opus(path: &Path) -> Result<(Vec<f32>, u32, usize), String> {
    use opus_pure::{OggOpusReader, Trim, MAX_PACKET_SAMPLES};
    let f = File::open(path).map_err(|e| e.to_string())?;
    let mut reader = OggOpusReader::new(BufReader::new(f)).map_err(|e| e.to_string())?;
    let head = reader.head().clone();
    let ch = head.channel_count as usize;
    let rate = SAMPLE_RATE as i32;
    let mut dec = head.decoder(rate).map_err(|e| e.to_string())?;
    let mut trim = Trim::new(&head, rate, ch).map_err(|e| e.to_string())?;
    let mut block = vec![0.0f32; MAX_PACKET_SAMPLES * ch];
    let mut out = Vec::new();
    for p in reader.packets() {
        let p = p.map_err(|e| e.to_string())?;
        let n = dec.decode(&p.data, MAX_PACKET_SAMPLES, &mut block).map_err(|e| e.to_string())?;
        out.extend_from_slice(trim.keep(&p, &block[..n * ch]));
    }
    Ok((out, rate as u32, ch))
}

fn symphonia(path: &Path) -> Result<(Vec<f32>, u32, usize), String> {
    use symphonia::core::audio::SampleBuffer;
    use symphonia::core::codecs::{DecoderOptions, CODEC_TYPE_NULL, CODEC_TYPE_OPUS};
    use symphonia::core::errors::Error;
    use symphonia::core::formats::FormatOptions;
    use symphonia::core::io::MediaSourceStream;
    use symphonia::core::meta::MetadataOptions;
    use symphonia::core::probe::Hint;

    let f = File::open(path).map_err(|e| e.to_string())?;
    let mss = MediaSourceStream::new(Box::new(f), Default::default());
    let mut hint = Hint::new();
    if let Some(e) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(e);
    }
    let probed = symphonia::default::get_probe()
        .format(&hint, mss, &FormatOptions::default(), &MetadataOptions::default())
        .map_err(|e| format!("unsupported audio file: {e}"))?;
    let mut format = probed.format;
    let track = format
        .tracks()
        .iter()
        .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .ok_or("no audio track")?;
    let id = track.id;
    let mut rate = track.codec_params.sample_rate.unwrap_or(SAMPLE_RATE as u32);
    let mut ch = track.codec_params.channels.map(|c| c.count()).unwrap_or(1);
    let mut out = Vec::new();
    // Opus in WebM or MP4, as browsers record it.
    if track.codec_params.codec == CODEC_TYPE_OPUS {
        let ch = ch.clamp(1, 2);
        let mut dec = opus_pure::OpusHead::new(ch as u8, 48_000).and_then(|h| h.decoder(SAMPLE_RATE as i32)).map_err(|e| e.to_string())?;
        let mut block = vec![0.0f32; opus_pure::MAX_PACKET_SAMPLES * ch];
        while let Ok(p) = format.next_packet() {
            if p.track_id() == id {
                if let Ok(n) = dec.decode(&p.data, opus_pure::MAX_PACKET_SAMPLES, &mut block) {
                    out.extend_from_slice(&block[..n * ch]);
                }
            }
        }
        return Ok((out, SAMPLE_RATE as u32, ch));
    }
    let mut dec = symphonia::default::get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| format!("unsupported codec: {e}"))?;
    loop {
        let packet = match format.next_packet() {
            Ok(p) => p,
            Err(Error::IoError(e)) if e.kind() == std::io::ErrorKind::UnexpectedEof => break,
            Err(Error::ResetRequired) => break,
            Err(e) => return Err(e.to_string()),
        };
        if packet.track_id() != id {
            continue;
        }
        match dec.decode(&packet) {
            Ok(buf) => {
                let spec = *buf.spec();
                rate = spec.rate;
                ch = spec.channels.count();
                let mut sb = SampleBuffer::<f32>::new(buf.capacity() as u64, spec);
                sb.copy_interleaved_ref(buf);
                out.extend_from_slice(sb.samples());
            }
            Err(Error::DecodeError(_)) => continue,
            Err(e) => return Err(e.to_string()),
        }
    }
    Ok((out, rate, ch))
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_a_wav() {
        let dir = std::env::temp_dir().join("hasty-decode-test");
        let _ = std::fs::create_dir_all(&dir);
        let p = dir.join("t.wav");
        let spec = hound::WavSpec { channels: 2, sample_rate: 48_000, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(&p, spec).unwrap();
        for i in 0..48_000 {
            let s = ((i as f32 / 48.0).sin() * 8000.0) as i16;
            w.write_sample(s).unwrap();
            w.write_sample(s).unwrap();
        }
        w.finalize().unwrap();
        let pcm = super::read(&p).unwrap();
        assert!((pcm.len() as i64 - 16_000).abs() < 50, "{}", pcm.len());
    }
}
