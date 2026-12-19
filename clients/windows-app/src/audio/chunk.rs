//! Fixed-size PCM chunks for the brain: 40 ms = 960 samples = 1920 bytes of
//! little-endian PCM16 (protocol `x-media` kind 2). Same rule as macOS
//! `PCMChunker`: full chunks while capturing, one short tail on stop, never
//! zero padding (padding would add silence the speech model hears as a pause).

use crate::contracts::CHUNK_BYTES;

pub struct Chunker {
    chunk_bytes: usize,
    pending: Vec<u8>,
}

impl Default for Chunker {
    fn default() -> Self {
        Self::new()
    }
}

impl Chunker {
    pub fn new() -> Self {
        Self::with_chunk_bytes(CHUNK_BYTES)
    }

    /// `chunk_bytes` must be even (whole samples) and non-zero.
    pub fn with_chunk_bytes(chunk_bytes: usize) -> Self {
        let chunk_bytes = chunk_bytes.max(2) & !1;
        Self {
            chunk_bytes,
            pending: Vec::with_capacity(chunk_bytes * 2),
        }
    }

    /// Appends samples and calls `emit` once per complete chunk.
    pub fn push(&mut self, samples: &[i16], mut emit: impl FnMut(Vec<u8>)) {
        for s in samples {
            self.pending.extend_from_slice(&s.to_le_bytes());
            if self.pending.len() == self.chunk_bytes {
                let full = std::mem::replace(&mut self.pending, Vec::with_capacity(self.chunk_bytes));
                emit(full);
            }
        }
    }

    /// The short last chunk, if any samples are left (stop).
    pub fn flush(&mut self) -> Option<Vec<u8>> {
        if self.pending.is_empty() {
            None
        } else {
            Some(std::mem::take(&mut self.pending))
        }
    }

    /// Bytes waiting for the next chunk.
    pub fn pending_bytes(&self) -> usize {
        self.pending.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::contracts::CHUNK_SAMPLES;

    #[test]
    fn emits_exact_1920_byte_chunks() {
        let mut c = Chunker::new();
        let mut out = Vec::new();
        // 2.5 chunks fed in odd pieces.
        let samples: Vec<i16> = (0..(CHUNK_SAMPLES * 5 / 2) as i32).map(|i| i as i16).collect();
        for piece in samples.chunks(333) {
            c.push(piece, |b| out.push(b));
        }
        assert_eq!(out.len(), 2);
        assert!(out.iter().all(|b| b.len() == CHUNK_BYTES));
        let tail = c.flush().expect("tail");
        assert_eq!(tail.len(), CHUNK_BYTES / 2);
        assert!(c.flush().is_none());
        // Little-endian and in order across chunk boundaries.
        let all: Vec<u8> = out.into_iter().flatten().chain(tail).collect();
        let back: Vec<i16> = all.chunks(2).map(|p| i16::from_le_bytes([p[0], p[1]])).collect();
        assert_eq!(back, samples);
    }

    #[test]
    fn little_endian_bytes() {
        let mut c = Chunker::with_chunk_bytes(4);
        let mut out = Vec::new();
        c.push(&[0x0102, -2], |b| out.push(b));
        assert_eq!(out, vec![vec![0x02, 0x01, 0xFE, 0xFF]]);
    }

    #[test]
    fn exact_multiple_leaves_no_tail() {
        let mut c = Chunker::new();
        let mut n = 0;
        c.push(&vec![0i16; CHUNK_SAMPLES * 3], |_| n += 1);
        assert_eq!(n, 3);
        assert!(c.flush().is_none());
    }
}
