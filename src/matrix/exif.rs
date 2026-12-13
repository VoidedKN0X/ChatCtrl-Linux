// SPDX-License-Identifier: GPL-3.0-only
//! Photo location stays private (ExifStrip.kt): before a JPEG, PNG or WebP picture is sent, its
//! metadata (GPS position, capture time, camera serial number, owner name) is removed from
//! ChatCtrl's own copy. A JPEG keeps only its orientation, so it still shows the right way up.

/// Returns the cleaned picture, or None when the type isn't one we clean (it's sent as it is).
pub fn strip(data: &[u8]) -> Option<Vec<u8>> {
    if data.starts_with(&[0xFF, 0xD8]) {
        strip_jpeg(data)
    } else if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        strip_png(data)
    } else if data.len() > 12 && &data[0..4] == b"RIFF" && &data[8..12] == b"WEBP" {
        strip_webp(data)
    } else {
        None
    }
}

fn read_u16(b: &[u8], le: bool) -> u16 {
    if le { u16::from_le_bytes([b[0], b[1]]) } else { u16::from_be_bytes([b[0], b[1]]) }
}

fn read_u32(b: &[u8], le: bool) -> u32 {
    if le { u32::from_le_bytes([b[0], b[1], b[2], b[3]]) } else { u32::from_be_bytes([b[0], b[1], b[2], b[3]]) }
}

/// The Orientation tag (1–8) of an Exif APP1 payload ("Exif\0\0" + TIFF).
fn orientation(app1: &[u8]) -> Option<u16> {
    let tiff = app1.strip_prefix(b"Exif\0\0")?;
    if tiff.len() < 8 {
        return None;
    }
    let le = &tiff[0..2] == b"II";
    let ifd = read_u32(&tiff[4..8], le) as usize;
    let count = read_u16(tiff.get(ifd..ifd + 2)?, le) as usize;
    for i in 0..count {
        let e = ifd + 2 + i * 12;
        let entry = tiff.get(e..e + 12)?;
        if read_u16(&entry[0..2], le) == 0x0112 {
            return Some(read_u16(&entry[8..10], le));
        }
    }
    None
}

/// A minimal Exif APP1 segment holding only the orientation.
fn orientation_app1(o: u16) -> Vec<u8> {
    let mut tiff = Vec::new();
    tiff.extend_from_slice(b"MM\0\x2a\0\0\0\x08"); // big-endian, IFD at 8
    tiff.extend_from_slice(&1u16.to_be_bytes()); // one entry
    tiff.extend_from_slice(&0x0112u16.to_be_bytes());
    tiff.extend_from_slice(&3u16.to_be_bytes()); // SHORT
    tiff.extend_from_slice(&1u32.to_be_bytes());
    tiff.extend_from_slice(&o.to_be_bytes());
    tiff.extend_from_slice(&[0, 0]);
    tiff.extend_from_slice(&0u32.to_be_bytes()); // no next IFD
    let mut payload = b"Exif\0\0".to_vec();
    payload.extend(tiff);
    let mut seg = vec![0xFF, 0xE1];
    seg.extend_from_slice(&((payload.len() + 2) as u16).to_be_bytes());
    seg.extend(payload);
    seg
}

fn strip_jpeg(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = vec![0xFF, 0xD8];
    let mut i = 2;
    let mut orient: Option<u16> = None;
    let mut wrote_orient = false;
    while i + 4 <= data.len() {
        if data[i] != 0xFF {
            return None;
        }
        let marker = data[i + 1];
        if marker == 0xD9 || marker == 0xDA {
            // Start of scan: the rest is image data.
            if let (Some(o), false) = (orient, wrote_orient) {
                if o != 1 {
                    out.extend(orientation_app1(o));
                }
            }
            out.extend_from_slice(&data[i..]);
            return Some(out);
        }
        if (0xD0..=0xD7).contains(&marker) || marker == 0x01 {
            out.extend_from_slice(&data[i..i + 2]);
            i += 2;
            continue;
        }
        let len = u16::from_be_bytes([data[i + 2], data[i + 3]]) as usize;
        let end = i + 2 + len;
        if end > data.len() {
            return None;
        }
        let payload = &data[i + 4..end];
        let drop = match marker {
            0xE1 => {
                if payload.starts_with(b"Exif\0\0") {
                    orient = orientation(payload).or(orient);
                }
                true // Exif and XMP
            }
            0xED => true, // IPTC (Photoshop)
            0xFE => true, // comments
            _ => false,
        };
        if !drop {
            // Put the orientation back right after JFIF/APP0.
            if marker != 0xE0 && !wrote_orient {
                if let Some(o) = orient.filter(|o| *o != 1) {
                    out.extend(orientation_app1(o));
                    wrote_orient = true;
                }
            }
            out.extend_from_slice(&data[i..end]);
        }
        i = end;
    }
    None
}

fn strip_png(data: &[u8]) -> Option<Vec<u8>> {
    let mut out = data[..8].to_vec();
    let mut i = 8;
    while i + 12 <= data.len() {
        let len = u32::from_be_bytes([data[i], data[i + 1], data[i + 2], data[i + 3]]) as usize;
        let end = i + 12 + len;
        if end > data.len() {
            return None;
        }
        let kind = &data[i + 4..i + 8];
        if !matches!(kind, b"eXIf" | b"tEXt" | b"iTXt" | b"zTXt" | b"tIME") {
            out.extend_from_slice(&data[i..end]);
        }
        i = end;
    }
    Some(out)
}

fn strip_webp(data: &[u8]) -> Option<Vec<u8>> {
    let mut chunks = Vec::new();
    let mut i = 12;
    while i + 8 <= data.len() {
        let kind = &data[i..i + 4];
        let len = u32::from_le_bytes([data[i + 4], data[i + 5], data[i + 6], data[i + 7]]) as usize;
        let end = (i + 8 + len + (len & 1)).min(data.len());
        if !matches!(kind, b"EXIF" | b"XMP ") {
            let mut c = data[i..end].to_vec();
            if kind == b"VP8X" && c.len() > 8 {
                c[8] &= !0x0C; // no Exif or XMP flags
            }
            chunks.push(c);
        }
        i = end;
    }
    let body: Vec<u8> = chunks.concat();
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&((body.len() + 4) as u32).to_le_bytes());
    out.extend_from_slice(b"WEBP");
    out.extend(body);
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn jpeg_keeps_orientation_only() {
        // SOI, APP1 Exif with orientation 6 and a GPS-ish payload, SOS + data, EOI.
        let mut exif = b"Exif\0\0MM\0\x2a\0\0\0\x08\0\x02".to_vec();
        exif.extend_from_slice(&[0x01, 0x12, 0, 3, 0, 0, 0, 1, 0, 6, 0, 0]);
        exif.extend_from_slice(&[0x88, 0x25, 0, 4, 0, 0, 0, 1, 0, 0, 0, 99]);
        exif.extend_from_slice(&[0, 0, 0, 0]);
        let mut jpg = vec![0xFF, 0xD8, 0xFF, 0xE1];
        jpg.extend_from_slice(&((exif.len() + 2) as u16).to_be_bytes());
        jpg.extend(&exif);
        jpg.extend_from_slice(&[0xFF, 0xDA, 0, 2, 1, 2, 3, 0xFF, 0xD9]);
        let out = strip(&jpg).unwrap();
        assert!(!out.windows(2).any(|w| w == [0x88, 0x25]));
        let app1 = &out[4 + 2..];
        assert_eq!(orientation(&app1[..]), Some(6));
        assert!(out.ends_with(&[0xFF, 0xDA, 0, 2, 1, 2, 3, 0xFF, 0xD9]));
    }
}
