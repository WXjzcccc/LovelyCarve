//! The text of XFS node ids and times, written directly: a walk builds an id
//! and four time strings for every entry, and the general formatters cost
//! more than reading the inode.

use chrono::{DateTime, Datelike, Timelike, Utc};

/// The path bytes of an id's hex part, `None` for an odd length or a
/// character that is not a hex digit (as `hex::decode` decides). Every
/// listing of a walk parses its directory's id.
pub(super) fn decode_hex_path(hex_path: &str) -> Option<Vec<u8>> {
    fn nibble(digit: u8) -> Option<u8> {
        match digit {
            b'0'..=b'9' => Some(digit - b'0'),
            b'a'..=b'f' => Some(digit - b'a' + 10),
            b'A'..=b'F' => Some(digit - b'A' + 10),
            _ => None,
        }
    }
    let (pairs, odd) = hex_path.as_bytes().as_chunks::<2>();
    if !odd.is_empty() {
        return None;
    }
    let mut path = Vec::with_capacity(pairs.len());
    for &[high, low] in pairs {
        path.push(nibble(high)? << 4 | nibble(low)?);
    }
    Some(path)
}

/// Appends the lowercase hex of `bytes`, as `hex::encode` writes it.
pub(super) fn push_hex(text: &mut String, bytes: &[u8]) {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    text.reserve(2 * bytes.len());
    for &byte in bytes {
        text.push(char::from(DIGITS[usize::from(byte >> 4)]));
        text.push(char::from(DIGITS[usize::from(byte & 0x0f)]));
    }
}

/// The text `DateTime::<Utc>::to_rfc3339` gives for an XFS time, written
/// directly for years 0 to 9999. Other years and leap seconds go through
/// `chrono`.
pub(super) fn raw_time_to_rfc3339((seconds, nanoseconds): (i64, u32)) -> Option<String> {
    let time = DateTime::<Utc>::from_timestamp(seconds, nanoseconds)?;
    let Some(year) = u32::try_from(time.year()).ok().filter(|year| *year <= 9999) else {
        return Some(time.to_rfc3339());
    };
    if nanoseconds >= 1_000_000_000 {
        return Some(time.to_rfc3339());
    }
    let mut text = String::with_capacity(35);
    push_digits(&mut text, year, 4);
    for (separator, value) in [
        ('-', time.month()),
        ('-', time.day()),
        ('T', time.hour()),
        (':', time.minute()),
        (':', time.second()),
    ] {
        text.push(separator);
        push_digits(&mut text, value, 2);
    }
    // `SecondsFormat::AutoSi`: no fraction, or milli-, micro- or nanoseconds,
    // whichever shows the value exactly.
    let fraction = if nanoseconds == 0 {
        None
    } else if nanoseconds % 1_000_000 == 0 {
        Some((nanoseconds / 1_000_000, 3))
    } else if nanoseconds % 1_000 == 0 {
        Some((nanoseconds / 1_000, 6))
    } else {
        Some((nanoseconds, 9))
    };
    if let Some((value, width)) = fraction {
        text.push('.');
        push_digits(&mut text, value, width);
    }
    text.push_str("+00:00");
    Some(text)
}

/// Appends `value` as `width` zero-padded decimal digits.
fn push_digits(text: &mut String, value: u32, width: u32) {
    for place in (0..width).rev() {
        let digit = value / 10u32.pow(place) % 10;
        text.push(char::from(b'0' + digit as u8));
    }
}
