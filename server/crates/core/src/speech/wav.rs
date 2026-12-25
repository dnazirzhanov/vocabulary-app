//! 16 kHz mono 16-bit sound, the one kind Azure takes and the pauses are found in.

pub const RATE: usize = 16_000;
const BYTES_PER_MS: usize = RATE * 2 / 1000;
const HEADER: usize = 44;

/// The samples of one recording, as bytes (little-endian), without a header.
#[derive(Clone)]
pub struct Sound(Vec<u8>);

impl Sound {
    /// From what ffmpeg writes to a pipe: it can't go back to fill in the header's sizes, so they
    /// are not read.
    pub fn read(mut wav: Vec<u8>) -> Option<Self> {
        let data = wav.windows(4).take(4096).position(|part| part == b"data")? + 8;
        if !wav.starts_with(b"RIFF") || data > wav.len() {
            return None;
        }
        wav.drain(..data);
        wav.truncate(wav.len() / 2 * 2);
        Some(Self(wav))
    }

    pub fn duration_ms(&self) -> i64 {
        (self.0.len() / BYTES_PER_MS) as i64
    }

    /// The part between two times, as a WAV file.
    pub fn wav(&self, start_ms: i64, end_ms: i64) -> Vec<u8> {
        let at = |ms: i64| (ms.max(0) as usize * BYTES_PER_MS).min(self.0.len());
        let part = &self.0[at(start_ms)..at(end_ms).max(at(start_ms))];
        let mut wav = Vec::with_capacity(HEADER + part.len());
        wav.extend_from_slice(b"RIFF");
        wav.extend_from_slice(&(36 + part.len() as u32).to_le_bytes());
        wav.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        wav.extend_from_slice(&(RATE as u32).to_le_bytes());
        wav.extend_from_slice(&(RATE as u32 * 2).to_le_bytes());
        wav.extend_from_slice(&[2, 0, 16, 0]);
        wav.extend_from_slice(b"data");
        wav.extend_from_slice(&(part.len() as u32).to_le_bytes());
        wav.extend_from_slice(part);
        wav
    }

    pub fn whole(&self) -> Vec<u8> {
        self.wav(0, i64::MAX / 64)
    }

    pub(super) fn samples(&self) -> impl Iterator<Item = f64> + '_ {
        self.0.as_chunks::<2>().0.iter().map(|two| f64::from(i16::from_le_bytes(*two)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_part_is_a_wav_of_the_length_asked_for() {
        let made = Sound(vec![7; 10_000 * BYTES_PER_MS]);
        let part = Sound::read(made.wav(1_000, 3_500)).unwrap();
        assert_eq!((made.duration_ms(), part.duration_ms()), (10_000, 2_500));
        // Past the end: what there is.
        assert_eq!(Sound::read(made.wav(9_000, 20_000)).unwrap().duration_ms(), 1_000);
        assert_eq!(Sound::read(made.whole()).unwrap().duration_ms(), 10_000);
        assert!(Sound::read(b"not a sound".to_vec()).is_none());
    }
}
