//! Pure PCM16 helpers: WAV encoding, RMS level, speech detection and silence trimming.
//!
//! All level/threshold values are normalized amplitudes in `0.0..=1.0` where
//! `1.0` is full scale (an `i16` of ±32768).

/// Sample rate used for microphone capture and WAV encoding (16 kHz mono PCM16).
pub const SAMPLE_RATE: u32 = 16_000;

const WAV_HEADER_LEN: usize = 44;
const BYTES_PER_SAMPLE: usize = 2;
/// Largest even data-chunk size that still fits the 32-bit RIFF/data length fields.
const MAX_DATA_BYTES: usize = (u32::MAX as usize - 36) & !1;

/// Encode PCM16 samples as a canonical 44-byte-header RIFF/WAVE file (mono, 16-bit little-endian).
///
/// `sample_rate` is written to the header as-is. Excessively large inputs are truncated so
/// the 32-bit chunk sizes stay valid instead of overflowing.
pub fn encode_wav_pcm16_mono(samples: &[i16], sample_rate: u32) -> Vec<u8> {
    let data_len = samples
        .len()
        .saturating_mul(BYTES_PER_SAMPLE)
        .min(MAX_DATA_BYTES);
    let samples = &samples[..data_len / BYTES_PER_SAMPLE];

    let mut out = Vec::with_capacity(WAV_HEADER_LEN + data_len);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&((36 + data_len) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&16u32.to_le_bytes()); // fmt chunk size
    out.extend_from_slice(&1u16.to_le_bytes()); // WAVE_FORMAT_PCM
    out.extend_from_slice(&1u16.to_le_bytes()); // mono
    out.extend_from_slice(&sample_rate.to_le_bytes());
    out.extend_from_slice(
        &sample_rate
            .saturating_mul(BYTES_PER_SAMPLE as u32)
            .to_le_bytes(),
    );
    out.extend_from_slice(&(BYTES_PER_SAMPLE as u16).to_le_bytes()); // block align
    out.extend_from_slice(&16u16.to_le_bytes()); // bits per sample
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data_len as u32).to_le_bytes());
    for sample in samples {
        out.extend_from_slice(&sample.to_le_bytes());
    }
    out
}

/// RMS energy of PCM16 samples normalized to `0.0..=1.0` (full scale sine ≈ 0.707).
/// Empty input yields `0.0`.
pub fn rms_level(samples: &[i16]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_squares: f64 = samples
        .iter()
        .map(|&sample| {
            let value = f64::from(sample);
            value * value
        })
        .sum();
    let rms = (sum_squares / samples.len() as f64).sqrt() / 32768.0;
    (rms as f32).clamp(0.0, 1.0)
}

/// True if there is any speech-like energy: non-empty input whose [`rms_level`] is at least
/// `threshold` (normalized `0.0..=1.0`).
pub fn has_speech(samples: &[i16], threshold: f32) -> bool {
    !samples.is_empty() && rms_level(samples) >= threshold
}

/// Trim leading/trailing silence below `threshold` and return the voiced span plus `pad_ms`
/// of padding on both sides (clamped to the input).
///
/// `threshold` is a normalized amplitude in `0.0..=1.0` (same scale as [`rms_level`]); a sample
/// is considered voiced when `|sample| / 32768.0 > threshold`. Padding is computed at
/// [`SAMPLE_RATE`]. Returns an empty vector when no sample exceeds the threshold.
pub fn trim_silence(samples: &[i16], threshold: f32, pad_ms: u32) -> Vec<i16> {
    let is_voiced = |sample: &i16| (f32::from(*sample) / 32768.0).abs() > threshold;
    let Some(first) = samples.iter().position(is_voiced) else {
        return Vec::new();
    };
    let last = samples.iter().rposition(is_voiced).unwrap_or(first);

    let pad_samples_u64 = u64::from(pad_ms) * u64::from(SAMPLE_RATE) / 1000;
    let pad = usize::try_from(pad_samples_u64).unwrap_or(usize::MAX);
    let start = first.saturating_sub(pad);
    let end = last
        .saturating_add(1)
        .saturating_add(pad)
        .min(samples.len());
    samples[start..end].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read_u16(bytes: &[u8], offset: usize) -> u16 {
        u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
    }

    fn read_u32(bytes: &[u8], offset: usize) -> u32 {
        u32::from_le_bytes([
            bytes[offset],
            bytes[offset + 1],
            bytes[offset + 2],
            bytes[offset + 3],
        ])
    }

    /// Minimal WAV reader used to verify our own encoder output.
    fn decode_wav(bytes: &[u8]) -> (u32, u16, u16, u16, Vec<i16>) {
        assert_eq!(&bytes[0..4], b"RIFF");
        assert_eq!(read_u32(bytes, 4) as usize, bytes.len() - 8);
        assert_eq!(&bytes[8..12], b"WAVE");
        assert_eq!(&bytes[12..16], b"fmt ");
        assert_eq!(read_u32(bytes, 16), 16);
        assert_eq!(read_u16(bytes, 20), 1, "PCM format tag");
        let channels = read_u16(bytes, 22);
        let sample_rate = read_u32(bytes, 24);
        let byte_rate = read_u32(bytes, 28);
        let block_align = read_u16(bytes, 32);
        let bits = read_u16(bytes, 34);
        assert_eq!(&bytes[36..40], b"data");
        let data_len = read_u32(bytes, 40) as usize;
        assert_eq!(data_len, bytes.len() - 44);
        assert_eq!(byte_rate, sample_rate * u32::from(block_align));
        let (pairs, remainder) = bytes[44..].as_chunks::<2>();
        assert!(remainder.is_empty(), "PCM16 data must have an even length");
        let samples = pairs.iter().map(|pair| i16::from_le_bytes(*pair)).collect();
        (sample_rate, channels, bits, block_align, samples)
    }

    #[test]
    fn wav_empty_samples_is_valid_44_byte_header() {
        let wav = encode_wav_pcm16_mono(&[], 16_000);
        assert_eq!(wav.len(), 44);
        let (rate, channels, bits, block_align, samples) = decode_wav(&wav);
        assert_eq!(rate, 16_000);
        assert_eq!(channels, 1);
        assert_eq!(bits, 16);
        assert_eq!(block_align, 2);
        assert!(samples.is_empty());
    }

    #[test]
    fn wav_round_trips_samples_and_header_fields() {
        let original: Vec<i16> = vec![0, 1, -1, 1234, -1234, i16::MAX, i16::MIN, 42];
        let wav = encode_wav_pcm16_mono(&original, 16_000);
        assert_eq!(wav.len(), 44 + original.len() * 2);
        assert_eq!(read_u32(&wav, 4) as usize, 36 + original.len() * 2);
        assert_eq!(read_u32(&wav, 24), 16_000);
        assert_eq!(read_u32(&wav, 28), 32_000);
        assert_eq!(read_u32(&wav, 40) as usize, original.len() * 2);
        let (rate, channels, bits, block_align, decoded) = decode_wav(&wav);
        assert_eq!((rate, channels, bits, block_align), (16_000, 1, 16, 2));
        assert_eq!(decoded, original);
    }

    #[test]
    fn wav_respects_custom_sample_rate() {
        let wav = encode_wav_pcm16_mono(&[7, -7], 8_000);
        let (rate, channels, _, _, decoded) = decode_wav(&wav);
        assert_eq!(rate, 8_000);
        assert_eq!(channels, 1);
        assert_eq!(decoded, vec![7, -7]);
        assert_eq!(read_u32(&wav, 28), 16_000, "byte rate = rate * 2");
    }

    #[test]
    fn rms_of_empty_and_silence_is_zero() {
        assert_eq!(rms_level(&[]), 0.0);
        assert_eq!(rms_level(&[0; 320]), 0.0);
        assert!(!has_speech(&[], 0.0));
        assert!(!has_speech(&[0; 320], 0.01));
    }

    #[test]
    fn rms_full_scale_is_one() {
        let near = rms_level(&[i16::MAX; 64]);
        assert!((near - 0.999_97).abs() < 1e-4, "near = {near}");
        let min = rms_level(&[i16::MIN; 64]);
        assert_eq!(min, 1.0);
    }

    #[test]
    fn rms_matches_sine_wave_expectation() {
        let samples: Vec<i16> = (0..16_000)
            .map(|i| {
                let phase = 2.0 * std::f64::consts::PI * 440.0 * f64::from(i) / 16_000.0;
                ((phase.sin() * 0.5 * 32767.0).round()) as i16
            })
            .collect();
        let rms = rms_level(&samples);
        let expected = 0.5 / 2f32.sqrt();
        assert!(
            (rms - expected).abs() < 0.01,
            "rms = {rms}, expected ≈ {expected}"
        );
        assert!(has_speech(&samples, 0.1));
        assert!(!has_speech(&samples, 0.5));
    }

    #[test]
    fn has_speech_uses_inclusive_threshold() {
        // Constant 0.5 full-scale samples → RMS exactly 0.5.
        let half = [16_384i16; 128];
        assert!((rms_level(&half) - 0.5).abs() < 1e-6);
        assert!(has_speech(&half, 0.5));
        assert!(has_speech(&half, 0.49));
        assert!(!has_speech(&half, 0.5001));
    }

    #[test]
    fn trim_silence_returns_empty_for_silence_or_sub_threshold_noise() {
        assert!(trim_silence(&[], 0.01, 10).is_empty());
        assert!(trim_silence(&[0; 2000], 0.01, 10).is_empty());
        // 1000 / 32768 ≈ 0.0305, below 0.05.
        let quiet = [1000i16; 2000];
        assert!(trim_silence(&quiet, 0.05, 10).is_empty());
    }

    #[test]
    fn trim_silence_keeps_voiced_span_with_pad() {
        let mut samples = vec![0i16; 1000];
        let voiced: Vec<i16> = (0..400)
            .map(|i| if i % 2 == 0 { 8000 } else { -8000 })
            .collect();
        samples.extend_from_slice(&voiced);
        samples.extend_from_slice(&vec![0i16; 1000]);

        // pad_ms = 10 → 160 samples at 16 kHz.
        let trimmed = trim_silence(&samples, 0.05, 10);
        assert_eq!(trimmed.len(), 400 + 160 * 2);
        assert_eq!(trimmed, samples[1000 - 160..1400 + 160]);

        // pad_ms = 0 → exactly the voiced span.
        let exact = trim_silence(&samples, 0.05, 0);
        assert_eq!(exact, voiced);
    }

    #[test]
    fn trim_silence_clamps_pad_to_bounds() {
        let mut samples = vec![8000i16; 50];
        samples.extend_from_slice(&[0i16; 50]);
        let trimmed = trim_silence(&samples, 0.05, 1000);
        assert_eq!(trimmed, samples, "pad is clamped at the start and end");

        let mut samples = vec![8000i16; 100];
        samples.extend_from_slice(&[100i16; 100]);
        let trimmed = trim_silence(&samples, 0.05, 1000);
        assert_eq!(trimmed, samples, "pad extends to the end of the buffer");
    }

    #[test]
    fn trim_silence_handles_single_voiced_sample() {
        let mut samples = vec![0i16; 500];
        samples[250] = -2000; // |−2000| / 32768 ≈ 0.061 > 0.05
        let trimmed = trim_silence(&samples, 0.05, 0);
        assert_eq!(trimmed, vec![-2000]);
        let padded = trim_silence(&samples, 0.05, 1); // 16 samples pad
        assert_eq!(padded.len(), 1 + 16 + 16);
        assert_eq!(padded[16], -2000);
    }
}
