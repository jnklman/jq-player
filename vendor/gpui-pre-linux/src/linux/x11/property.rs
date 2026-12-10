//! jq-player patch: reading a window property of any length.

/// What one `GetProperty` request answers.
pub(crate) struct PropertyPart {
    pub(crate) type_: u32,
    pub(crate) value: Vec<u8>,
    /// How many bytes are left after this part.
    pub(crate) bytes_after: u32,
}

/// Reads a whole property, its type and its bytes, in as many parts as it takes. `get` asks for the part that begins at
/// an offset, which counts units of four bytes as the protocol does.
pub(crate) fn read_whole(
    mut get: impl FnMut(u32) -> Option<PropertyPart>,
) -> Option<(u32, Vec<u8>)> {
    let mut bytes = Vec::new();
    loop {
        let part = get((bytes.len() / 4) as u32)?;
        let last = part.bytes_after == 0 || part.value.is_empty();
        bytes.extend(part.value);
        if last {
            return Some((part.type_, bytes));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Answers as the X server does, with parts of at most `length` units.
    fn part(property: &[u8], offset: u32, length: usize) -> PropertyPart {
        let rest = &property[offset as usize * 4..];
        let value = &rest[..rest.len().min(length * 4)];
        PropertyPart {
            type_: 7,
            value: value.to_vec(),
            bytes_after: (rest.len() - value.len()) as u32,
        }
    }

    #[test]
    fn a_long_property_is_read_to_its_end() {
        for length in [0, 1, 15, 16, 17, 32, 101] {
            let property: Vec<u8> = (0..length).collect();
            let mut requests = 0;
            let read = read_whole(|offset| {
                requests += 1;
                Some(part(&property, offset, 4))
            });
            assert_eq!(read, Some((7, property)));
            assert_eq!(requests, (length as usize).div_ceil(16).max(1));
        }
    }

    #[test]
    fn a_failed_request_gives_nothing() {
        let property = [0; 40];
        let read = read_whole(|offset| (offset == 0).then(|| part(&property, offset, 4)));
        assert_eq!(read, None);
    }
}
