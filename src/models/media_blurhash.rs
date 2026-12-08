const BASE83: &[u8; 83] =
    b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz#$%*+,-.:;=?@[]^_{|}~";

fn digits(bytes: &[u8]) -> Option<u32> {
    bytes.iter().try_fold(0, |n, b| {
        BASE83
            .iter()
            .position(|digit| digit == b)
            .map(|d| n * 83 + d as u32)
    })
}

pub(crate) fn valid_media_blurhash(hash: &str) -> bool {
    let bytes = hash.as_bytes();
    if !(6..=166).contains(&bytes.len()) {
        return false;
    }
    let Some(size @ 0..=80) = digits(&bytes[..1]) else {
        return false;
    };
    let components = (size % 9 + 1) * (size / 9 + 1);
    let (ac_coefficients, _) = bytes[6..].as_chunks::<2>();

    bytes.len() == 4 + 2 * components as usize
        && digits(&bytes[1..2]).is_some()
        && digits(&bytes[2..6]).is_some_and(|rgb| rgb <= 0xff_ffff)
        && ac_coefficients
            .iter()
            .all(|pair| digits(pair).is_some_and(|ac| ac < 19u32.pow(3)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_mastodon_sample_and_rejects_malformed_coefficients() {
        assert!(valid_media_blurhash("UBL_:rOpGG-oBUNG,qRj2so|=eE1w^n4S5NH"));
        assert!(valid_media_blurhash("000000"));
        for invalid in ["~00000", "00~~~~", "100000~~", "100000", "0000é", "00000/"] {
            assert!(!valid_media_blurhash(invalid), "{invalid}");
        }
    }
}
