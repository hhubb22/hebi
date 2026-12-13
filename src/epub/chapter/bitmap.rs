//! Header bounds only. A successful host decode is still required for display.

use super::*;

pub(super) fn jpeg(mut bytes: &[u8]) -> Option<(u32, u32)> {
    bytes = bytes.strip_prefix(b"\xff\xd8")?;
    for _ in 0..1024 {
        bytes = bytes.strip_prefix(&[0xff])?;
        while bytes.first() == Some(&0xff) {
            bytes = &bytes[1..];
        }
        let (&marker, rest) = bytes.split_first()?;
        if matches!(marker, 0xd9 | 0xda) {
            return None;
        }
        let size = u16::from_be_bytes(rest.get(..2)?.try_into().ok()?) as usize;
        if size < 2 {
            return None;
        }
        let (segment, tail) = rest.split_at_checked(size)?;
        if matches!(marker, 0xc0..=0xc3 | 0xc5..=0xc7 | 0xc9..=0xcb | 0xcd..=0xcf) {
            let h = u16::from_be_bytes(segment.get(3..5)?.try_into().ok()?);
            let w = u16::from_be_bytes(segment.get(5..7)?.try_into().ok()?);
            return Some((w.into(), h.into()));
        }
        bytes = tail;
    }
    None
}

fn dimensions(asset: &Asset) -> Option<(u32, u32)> {
    let b = &asset.bytes;
    let word = |at| Some(u16::from_le_bytes(b.get(at..at + 2)?.try_into().ok()?) as u32);
    match asset.media_type.as_str() {
        "image/png" if b.get(8..16)? == b"\0\0\0\rIHDR" => Some((
            u32::from_be_bytes(b.get(16..20)?.try_into().ok()?),
            u32::from_be_bytes(b.get(20..24)?.try_into().ok()?),
        )),
        "image/jpeg" => jpeg(b),
        "image/gif" => Some((word(6)?, word(8)?)),
        "image/webp" => match b.get(12..16)? {
            b"VP8 " if b.get(23..26)? == b"\x9d\x01\x2a" => {
                Some((word(26)? & 0x3fff, word(28)? & 0x3fff))
            }
            b"VP8L" if b.get(20) == Some(&0x2f) => {
                let bits = u32::from_le_bytes(b.get(21..25)?.try_into().ok()?);
                Some((1 + (bits & 0x3fff), 1 + ((bits >> 14) & 0x3fff)))
            }
            b"VP8X" => Some((
                1 + word(24)? + ((*b.get(26)? as u32) << 16),
                1 + word(27)? + ((*b.get(29)? as u32) << 16),
            )),
            _ => None,
        },
        _ => None,
    }
}

pub(super) fn check(assets: &BTreeMap<String, Asset>, required: bool) -> Result<()> {
    let mut pixels = 0;
    for asset in assets
        .values()
        .filter(|a| a.media_type.starts_with("image/"))
    {
        match dimensions(asset) {
            Some((w, h)) if w > 0 && h > 0 => {
                if w > 16384 || h > 16384 || w * h > (16 << 20) - pixels {
                    return Err(EpubError::LimitExceeded.into());
                }
                pixels += w * h;
            }
            _ if required => return Err(Error::Unavailable(Missing::Encoding)),
            _ => (),
        }
    }
    Ok(())
}
