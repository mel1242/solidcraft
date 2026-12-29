//! Blender documents (`.blend`), 2.80 and later. Every file carries the layouts of its own
//! structures (SDNA), so it is read by what it says of itself; no Blender implementation is linked
//! or was consulted. Format reference:
//! <https://developer.blender.org/docs/features/core/dna/>.

pub mod dna;
mod nodes;
mod read;
mod write;

use std::io::Read;

pub use read::read;
pub use write::write;

use crate::{Error, Result};

/// Largest Blender file read, packed or not.
pub const MAX_BLEND_BYTES: usize = 1 << 30;

pub(crate) fn bad(message: impl Into<String>) -> Error {
    Error::Invalid(format!("Blender: {}", message.into()))
}

/// Whether `bytes` start as a Blender file does. A compressed one is told by reading it.
pub fn is_blend(bytes: &[u8]) -> bool {
    bytes.starts_with(b"BLENDER")
}

/// The file's bytes, expanded when they are packed (gzip, or Zstandard frames), at most `max`.
///
/// # Errors
/// The file is over `max` bytes or its packing is damaged.
pub fn expanded(bytes: &[u8], max: usize) -> Result<Vec<u8>> {
    let too_large = format!("file exceeds {} MiB", max >> 20);
    if bytes.len() > max {
        return Err(bad(too_large.as_str()));
    }
    let mut out = Vec::new();
    if bytes.starts_with(&[0x1f, 0x8b]) {
        flate2::read::MultiGzDecoder::new(bytes).take(max as u64 + 1).read_to_end(&mut out).map_err(|e| bad(e.to_string()))?;
    } else if bytes.starts_with(&[0x28, 0xb5, 0x2f, 0xfd]) {
        let mut remaining = bytes;
        let mut frames = 0;
        while !remaining.is_empty() {
            frames += 1;
            if frames > 100_000 {
                return Err(bad("too many compression frames"));
            }
            let before = remaining.len();
            if remaining.len() >= 8 {
                let magic = u32::from_le_bytes(remaining[..4].try_into().map_err(|_| bad("compression header"))?);
                if (0x184d2a50..=0x184d2a5f).contains(&magic) {
                    let len = u32::from_le_bytes(remaining[4..8].try_into().map_err(|_| bad("compression skip length"))?) as usize;
                    remaining = remaining
                        .get(8usize.checked_add(len).ok_or_else(|| bad("compression skip overflow"))?..)
                        .ok_or_else(|| bad("truncated compression skip frame"))?;
                    continue;
                }
            }
            let mut decoder = ruzstd::decoding::StreamingDecoder::new_with_max_window_size(remaining, max as u64).map_err(|e| bad(e.to_string()))?;
            let budget = max.saturating_sub(out.len()) as u64 + 1;
            decoder.by_ref().take(budget).read_to_end(&mut out).map_err(|e| bad(e.to_string()))?;
            if out.len() > max {
                return Err(bad(format!("expanded {too_large}")));
            }
            remaining = decoder.into_inner();
            if remaining.len() >= before {
                return Err(bad("compression decoder made no progress"));
            }
        }
    } else {
        return Ok(bytes.to_vec());
    }
    if out.len() > max {
        return Err(bad(format!("expanded {too_large}")));
    }
    Ok(out)
}

#[cfg(test)]
mod tests;
