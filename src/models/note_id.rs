use uuid::{Uuid, Variant, Version};

const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const WIDTH: usize = 22;

pub fn note_path_id(id: &str) -> String {
    let Some(uuid) = Uuid::try_parse(id).ok().filter(is_note_uuid) else {
        return id.to_owned();
    };
    let mut value = uuid.as_u128();
    let mut encoded = [b'0'; WIDTH];
    for digit in encoded.iter_mut().rev() {
        *digit = DIGITS[(value % 62) as usize];
        value /= 62;
    }
    String::from_utf8(encoded.to_vec()).expect("base62 digits are ASCII")
}

pub fn note_db_id(id: &str) -> String {
    if id.len() != WIDTH {
        return id.to_owned();
    }
    let value = id.bytes().try_fold(0u128, |value, byte| {
        let digit = match byte {
            b'0'..=b'9' => byte - b'0',
            b'A'..=b'Z' => byte - b'A' + 10,
            b'a'..=b'z' => byte - b'a' + 36,
            _ => return None,
        };
        value.checked_mul(62)?.checked_add(u128::from(digit))
    });
    value
        .map(Uuid::from_u128)
        .filter(is_note_uuid)
        .map_or_else(|| id.to_owned(), |uuid| uuid.to_string())
}

fn is_note_uuid(uuid: &Uuid) -> bool {
    uuid.get_version() == Some(Version::SortRand) && uuid.get_variant() == Variant::RFC4122
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn note_urls_encode_the_entire_time_ordered_uuid() {
        let first = "01955ac1-3470-7000-8000-000000000000";
        let last = "01955ac1-3470-7fff-bfff-ffffffffffff";
        let next = "01955ac1-3471-7000-8000-000000000000";
        assert_eq!(note_path_id(first), "02zFLV6xkuqRbWkmkkYkoS");
        for id in [first, last, next] {
            let path = note_path_id(id);
            assert_eq!(path.len(), WIDTH);
            assert!(path.bytes().all(|byte| byte.is_ascii_alphanumeric()));
            assert_eq!(note_db_id(&path), id);
            assert_eq!(note_db_id(id), id);
        }
        assert!(note_path_id(first) < note_path_id(last));
        assert!(note_path_id(last) < note_path_id(next));
    }

    #[test]
    fn aliases_and_invalid_encodings_remain_distinct() {
        for id in [
            "a1b2c3d4ef",
            "zzzzzzzzzzzzzzzzzzzzzz",
            "0000000000000000000000",
            "00000000000000/0000000",
        ] {
            assert_eq!(note_db_id(id), id);
        }
        assert_eq!(note_path_id("a1b2c3d4ef"), "a1b2c3d4ef");
    }
}
