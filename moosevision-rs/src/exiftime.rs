//! Capture time from EXIF: DateTimeOriginal, else DateTime (file dates are never used).

use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Seek};
use std::path::Path;

use chrono::NaiveDateTime;
use exif::{In, Tag, Value};

pub fn capture_time(path: &Path) -> Option<NaiveDateTime> {
    capture_time_from(&mut BufReader::new(File::open(path).ok()?))
}

/// The same, from a photo already read into memory.
pub fn capture_time_bytes(bytes: &[u8]) -> Option<NaiveDateTime> {
    capture_time_from(&mut Cursor::new(bytes))
}

fn capture_time_from<R: BufRead + Seek>(reader: &mut R) -> Option<NaiveDateTime> {
    // Tolerant, like Pillow: some cameras write a slightly malformed IFD chain
    // ("Unexpected next IFD"); keep the fields that did parse.
    let exif = match exif::Reader::new().continue_on_error(true).read_from_container(reader) {
        Ok(e) => e,
        Err(e) => e.distill_partial_result(|_| {}).ok()?,
    };
    for tag in [Tag::DateTimeOriginal, Tag::DateTime] {
        if let Some(field) = exif.get_field(tag, In::PRIMARY) {
            if let Value::Ascii(ref parts) = field.value {
                if let Some(raw) = parts.first() {
                    let s = String::from_utf8_lossy(raw);
                    if let Ok(t) = NaiveDateTime::parse_from_str(s.trim_matches(['\0', ' ']), "%Y:%m:%d %H:%M:%S") {
                        return Some(t);
                    }
                }
            }
        }
    }
    None
}

