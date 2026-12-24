use std::io::{self, Write};

pub(crate) fn write_utf16(
    bytes: impl IntoIterator<Item = u8>,
    big_endian: bool,
    output: &mut impl Write,
) -> io::Result<()> {
    let mut code = 0u32;
    let mut remaining = 0u8;
    let mut min_code = 0u32;
    let invalid = || io::Error::new(io::ErrorKind::InvalidData, "invalid UTF-8 sequence for UTF-16 encoding");
    let mut emit = |unit: u16| {
        output.write_all(&if big_endian {
            unit.to_be_bytes()
        } else {
            unit.to_le_bytes()
        })
    };
    for byte in bytes {
        if remaining == 0 {
            if byte < 0x80 {
                emit(u16::from(byte))?;
                continue;
            }
            (code, remaining, min_code) = match byte {
                0xc2..=0xdf => (u32::from(byte & 0x1f), 1, 0x80),
                0xe0..=0xef => (u32::from(byte & 0x0f), 2, 0x800),
                0xf0..=0xf4 => (u32::from(byte & 7), 3, 0x10000),
                _ => return Err(invalid()),
            };
        } else {
            if (byte & 0xc0) != 0x80 {
                return Err(invalid());
            }
            code = (code << 6) | u32::from(byte & 0x3f);
            remaining -= 1;
            if remaining == 0 {
                if code < min_code || code > 0x10ffff || (0xd800..=0xdfff).contains(&code) {
                    return Err(invalid());
                }
                if code < 0x10000 {
                    emit(code as u16)?;
                } else {
                    code -= 0x10000;
                    emit((0xd800 | (code >> 10)) as u16)?;
                    emit((0xdc00 | (code & 0x3ff)) as u16)?;
                }
            }
        }
    }
    if remaining != 0 {
        return Err(invalid());
    }
    Ok(())
}

