use regis_core::{RegError, RegResult};
fn invalid() -> RegError {
    RegError::Unsupported("invalid self-relative security descriptor".into())
}
fn part(data: &[u8], offset: usize, length: usize) -> RegResult<&[u8]> {
    offset
        .checked_add(length)
        .and_then(|end| data.get(offset..end))
        .ok_or_else(invalid)
}
fn word(data: &[u8], offset: usize) -> RegResult<u16> {
    Ok(u16::from_le_bytes(
        part(data, offset, 2)?.try_into().expect("two bytes"),
    ))
}
fn dword(data: &[u8], offset: usize) -> RegResult<u32> {
    Ok(u32::from_le_bytes(
        part(data, offset, 4)?.try_into().expect("four bytes"),
    ))
}
fn sid(data: &[u8], offset: usize) -> RegResult<()> {
    let header = part(data, offset, 8)?;
    if header[0] != 1 || header[1] > 15 {
        return Err(invalid());
    }
    part(data, offset, 8 + usize::from(header[1]) * 4)?;
    Ok(())
}
pub(crate) fn validate_descriptor(data: &[u8]) -> RegResult<()> {
    if part(data, 0, 20)?[0] != 1 || word(data, 2)? & 0x8000 == 0 {
        return Err(invalid());
    }
    for field in [4, 8] {
        let offset = dword(data, field)? as usize;
        if offset != 0 {
            if offset < 20 {
                return Err(invalid());
            }
            sid(data, offset)?;
        }
    }
    for field in [12, 16] {
        let offset = dword(data, field)? as usize;
        if offset == 0 {
            continue;
        }
        if offset < 20 {
            return Err(invalid());
        }
        let size = word(data, offset + 2)? as usize;
        if size < 8 {
            return Err(invalid());
        }
        let acl = part(data, offset, size)?;
        if !matches!(acl[0], 2 | 4) {
            return Err(invalid());
        }
        let count = word(acl, 4)?;
        let mut cursor = 8;
        for _ in 0..count {
            let header = part(acl, cursor, 4)?;
            let size = word(header, 2)? as usize;
            if size < 8 {
                return Err(invalid());
            }
            let ace = part(acl, cursor, size)?;
            let sid_offset = match header[0] {
                0..=3 | 9 | 10 | 13 | 14 | 17..=21 => 8,
                4 => 12,
                5..=8 | 11 | 12 | 15 | 16 => {
                    let flags = dword(ace, 8)?;
                    if flags & !3 != 0 {
                        return Err(invalid());
                    }
                    12 + if flags & 1 != 0 { 16 } else { 0 } + if flags & 2 != 0 { 16 } else { 0 }
                }
                _ => {
                    return Err(RegError::Unsupported(format!(
                        "unsupported ACE type {}",
                        header[0]
                    )));
                }
            };
            sid(ace, sid_offset)?;
            cursor += size;
        }
    }
    Ok(())
}
