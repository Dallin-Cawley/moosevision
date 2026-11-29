//! Labels as XMP keywords inside a photo, the way moose-identifier's `--export` writes them:
//! a hand-built packet with the labels in `dc:subject`, embedded as a JPEG APP1 segment or a
//! PNG `iTXt` chunk. `mooseSort:sourceSize` (the original's size) marks a copy as ours.
//! Only copies are ever tagged; see `export.rs`.

use std::fmt;

pub const NS_SORT: &str = "https://moose-sort.invalid/ns/1.0/";
const JPEG_XMP_HEADER: &[u8] = b"http://ns.adobe.com/xap/1.0/\0";
const PNG_XMP_KEYWORD: &[u8] = b"XML:com.adobe.xmp";

#[derive(Debug, PartialEq)]
pub enum XmpError {
    /// Another program already put XMP in this photo; we don't merge into it.
    AlreadyTagged,
    NotAnImage,
    TooLarge,
}

impl fmt::Display for XmpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            XmpError::AlreadyTagged => "the photo already has XMP metadata",
            XmpError::NotAnImage => "not a JPEG or PNG file",
            XmpError::TooLarge => "too many keywords for one XMP segment",
        })
    }
}

impl std::error::Error for XmpError {}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;").replace('\'', "&apos;")
}

pub fn packet(keywords: &[String], source_size: u64) -> String {
    let items: String = keywords.iter().map(|k| format!("<rdf:li>{}</rdf:li>", escape(k))).collect();
    format!(
        "<?xpacket begin=\"\u{feff}\" id=\"W5M0MpCehiHzreSzNTczkc9d\"?>\
<x:xmpmeta xmlns:x=\"adobe:ns:meta/\"><rdf:RDF xmlns:rdf=\"http://www.w3.org/1999/02/22-rdf-syntax-ns#\">\
<rdf:Description rdf:about=\"\" xmlns:dc=\"http://purl.org/dc/elements/1.1/\" xmlns:mooseSort=\"{NS_SORT}\" mooseSort:sourceSize=\"{source_size}\">\
<dc:subject><rdf:Bag>{items}</rdf:Bag></dc:subject></rdf:Description></rdf:RDF></x:xmpmeta><?xpacket end=\"w\"?>"
    )
}

/// The photo's bytes with the keywords embedded. `source_size` is the original's size in bytes.
pub fn tag(bytes: &[u8], keywords: &[String], source_size: u64) -> Result<Vec<u8>, XmpError> {
    let p = packet(keywords, source_size);
    if bytes.starts_with(&[0xFF, 0xD8]) {
        tag_jpeg(bytes, p.as_bytes())
    } else if bytes.starts_with(PNG_SIGNATURE) {
        tag_png(bytes, p.as_bytes())
    } else {
        Err(XmpError::NotAnImage)
    }
}

/// Insert an APP1 XMP segment after the leading APP0/APP1 (JFIF, EXIF) segments.
fn tag_jpeg(data: &[u8], packet: &[u8]) -> Result<Vec<u8>, XmpError> {
    let mut pos = 2;
    while pos + 4 <= data.len() && data[pos] == 0xFF && matches!(data[pos + 1], 0xE0 | 0xE1) {
        let len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        let body = data.get(pos + 4..pos + 2 + len).ok_or(XmpError::NotAnImage)?;
        if data[pos + 1] == 0xE1 && body.starts_with(JPEG_XMP_HEADER) {
            return Err(XmpError::AlreadyTagged);
        }
        pos += 2 + len;
    }
    if jpeg_xmp(&data[pos..]).is_some() {
        return Err(XmpError::AlreadyTagged); // XMP further along, after other segments
    }
    let seg_len = 2 + JPEG_XMP_HEADER.len() + packet.len();
    if seg_len > u16::MAX as usize {
        return Err(XmpError::TooLarge);
    }
    let mut out = Vec::with_capacity(data.len() + seg_len + 2);
    out.extend_from_slice(&data[..pos]);
    out.extend_from_slice(&[0xFF, 0xE1]);
    out.extend_from_slice(&(seg_len as u16).to_be_bytes());
    out.extend_from_slice(JPEG_XMP_HEADER);
    out.extend_from_slice(packet);
    out.extend_from_slice(&data[pos..]);
    Ok(out)
}

/// The XMP packet of a JPEG, if it has one (segments before the image data only).
fn jpeg_xmp(data: &[u8]) -> Option<&[u8]> {
    let mut pos = if data.starts_with(&[0xFF, 0xD8]) { 2 } else { 0 };
    while pos + 4 <= data.len() && data[pos] == 0xFF {
        let marker = data[pos + 1];
        if marker == 0xDA || marker == 0xD9 {
            return None; // image data starts
        }
        let len = u16::from_be_bytes([data[pos + 2], data[pos + 3]]) as usize;
        let body = data.get(pos + 4..pos + 2 + len)?;
        if marker == 0xE1 && body.starts_with(JPEG_XMP_HEADER) {
            return Some(&body[JPEG_XMP_HEADER.len()..]);
        }
        pos += 2 + len;
    }
    None
}

const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in bytes {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// (type, data) of each chunk.
fn png_chunks(data: &[u8]) -> impl Iterator<Item = (usize, &[u8], &[u8])> {
    let mut pos = PNG_SIGNATURE.len();
    std::iter::from_fn(move || {
        let len = u32::from_be_bytes(data.get(pos..pos + 4)?.try_into().ok()?) as usize;
        let kind = data.get(pos + 4..pos + 8)?;
        let body = data.get(pos + 8..pos + 8 + len)?;
        let start = pos;
        pos += 12 + len;
        Some((start, kind, body))
    })
}

fn png_xmp(data: &[u8]) -> Option<&[u8]> {
    png_chunks(data).find_map(|(_, kind, body)| {
        let text = body.strip_prefix(PNG_XMP_KEYWORD)?.strip_prefix(b"\0")?;
        // compression flag, method, then language tag and translated keyword (both \0-terminated)
        let rest = text.get(2..)?;
        let rest = &rest[rest.iter().position(|b| *b == 0)? + 1..];
        let rest = &rest[rest.iter().position(|b| *b == 0)? + 1..];
        (kind == b"iTXt").then_some(rest)
    })
}

/// Insert an `iTXt` XMP chunk right after IHDR.
fn tag_png(data: &[u8], packet: &[u8]) -> Result<Vec<u8>, XmpError> {
    let (start, kind, body) = png_chunks(data).next().ok_or(XmpError::NotAnImage)?;
    if kind != b"IHDR" {
        return Err(XmpError::NotAnImage);
    }
    if png_xmp(data).is_some() {
        return Err(XmpError::AlreadyTagged);
    }
    let after_ihdr = start + 12 + body.len();
    let mut chunk_data = Vec::new();
    chunk_data.extend_from_slice(PNG_XMP_KEYWORD);
    chunk_data.extend_from_slice(&[0, 0, 0, 0, 0]); // \0, uncompressed, method 0, no language, no translation
    chunk_data.extend_from_slice(packet);
    let mut typed = b"iTXt".to_vec();
    typed.extend_from_slice(&chunk_data);
    let mut out = Vec::with_capacity(data.len() + typed.len() + 8);
    out.extend_from_slice(&data[..after_ihdr]);
    out.extend_from_slice(&(chunk_data.len() as u32).to_be_bytes());
    out.extend_from_slice(&typed);
    out.extend_from_slice(&crc32(&typed).to_be_bytes());
    out.extend_from_slice(&data[after_ihdr..]);
    Ok(out)
}

/// The `dc:subject` keywords of a JPEG or PNG, if it carries XMP.
pub fn read_keywords(bytes: &[u8]) -> Option<Vec<String>> {
    let xmp = if bytes.starts_with(PNG_SIGNATURE) { png_xmp(bytes) } else { jpeg_xmp(bytes) }?;
    let text = std::str::from_utf8(xmp).ok()?;
    let bag = text.split("<dc:subject>").nth(1)?.split("</dc:subject>").next()?;
    Some(
        bag.split("<rdf:li>")
            .skip(1)
            .filter_map(|s| s.split("</rdf:li>").next())
            .map(|s| s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
            .collect(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kw(k: &[&str]) -> Vec<String> {
        k.iter().map(|s| s.to_string()).collect()
    }

    fn jpeg() -> Vec<u8> {
        let mut buf = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(4, 4).write_to(&mut buf, image::ImageFormat::Jpeg).unwrap();
        buf.into_inner()
    }

    #[test]
    fn jpeg_round_trip_after_app_segments() {
        let original = jpeg();
        let tagged = tag(&original, &kw(&["moose", "deer & co"]), original.len() as u64).unwrap();
        assert_eq!(read_keywords(&tagged), Some(kw(&["moose", "deer & co"])));
        assert!(String::from_utf8_lossy(&tagged).contains(&format!("mooseSort:sourceSize=\"{}\"", original.len())));
        image::load_from_memory(&tagged).unwrap(); // still a valid photo
        // after JFIF (APP0), before the quantization tables
        let app0_len = u16::from_be_bytes([original[4], original[5]]) as usize;
        assert_eq!(&tagged[4 + app0_len..6 + app0_len], &[0xFF, 0xE1]);
        assert_eq!(tag(&tagged, &kw(&["moose"]), 1), Err(XmpError::AlreadyTagged));
        assert_eq!(read_keywords(&original), None);
    }

    #[test]
    fn png_round_trip() {
        let mut buf = std::io::Cursor::new(Vec::new());
        image::RgbImage::new(3, 3).write_to(&mut buf, image::ImageFormat::Png).unwrap();
        let png = buf.into_inner();
        let tagged = tag(&png, &kw(&["elk"]), 9).unwrap();
        assert_eq!(read_keywords(&tagged), Some(kw(&["elk"])));
        image::load_from_memory(&tagged).unwrap(); // CRC and layout are valid
        assert_eq!(tag(&tagged, &kw(&["elk"]), 9), Err(XmpError::AlreadyTagged));
        assert_eq!(tag(b"nope", &kw(&["elk"]), 9), Err(XmpError::NotAnImage));
    }

    #[test]
    fn crc_matches_reference() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }
}
