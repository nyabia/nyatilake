use std::borrow::Cow;
use uuid::{Uuid, Variant, Version};

const DIGITS: &[u8; 62] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz";
const WIDTH: usize = 22;

pub fn note_path_id(id: &str) -> String {
    Uuid::try_parse(id)
        .ok()
        .filter(is_note_uuid)
        .map_or_else(|| id.to_owned(), encode)
}

#[cfg(any(test, feature = "server"))]
pub fn note_db_id(id: &str) -> String {
    decode(id)
        .filter(is_note_uuid)
        .map_or_else(|| id.to_owned(), |uuid| uuid.to_string())
}

pub(crate) fn app_path_id(id: &str) -> Cow<'_, str> {
    // App IDs are stored as text. Keep alternate UUID spellings literal.
    let uuid = Uuid::try_parse(id)
        .ok()
        .filter(is_app_uuid)
        .filter(|uuid| uuid.hyphenated().encode_lower(&mut Uuid::encode_buffer()) == id);
    uuid.map_or(Cow::Borrowed(id), |uuid| Cow::Owned(encode(uuid)))
}

pub(crate) fn app_db_id(id: Cow<'_, str>) -> Cow<'_, str> {
    match decode(&id).filter(is_app_uuid) {
        Some(uuid) => Cow::Owned(uuid.to_string()),
        None => id,
    }
}

fn encode(uuid: Uuid) -> String {
    let mut value = uuid.as_u128();
    let mut encoded = [b'0'; WIDTH];
    for digit in encoded.iter_mut().rev() {
        *digit = DIGITS[(value % 62) as usize];
        value /= 62;
    }
    std::str::from_utf8(&encoded)
        .expect("base62 digits are ASCII")
        .to_owned()
}

fn decode(id: &str) -> Option<Uuid> {
    if id.len() != WIDTH {
        return None;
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
    value.map(Uuid::from_u128)
}

fn is_app_uuid(uuid: &Uuid) -> bool {
    uuid.get_variant() == Variant::RFC4122 && uuid.get_version().is_some()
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
    fn app_uuid_codec_does_not_broaden_public_note_aliases() {
        let v4 = "550e8400-e29b-41d4-a716-446655440000";
        let short = app_path_id(v4);
        assert_eq!(short.len(), WIDTH);
        assert_eq!(app_db_id(short.clone()), v4);
        assert_eq!(app_db_id(v4.into()), v4);
        assert_eq!(note_path_id(v4), v4);
        assert_eq!(note_db_id(&short), short.as_ref());
    }

    #[test]
    fn aliases_and_invalid_encodings_remain_distinct() {
        for id in [
            "a1b2c3d4ef",
            "a1b2c3d4efgh5678",
            "550E8400-E29B-41D4-A716-446655440000",
            "zzzzzzzzzzzzzzzzzzzzzz",
            "0000000000000000000000",
            "00000000000000/0000000",
        ] {
            assert_eq!(note_db_id(id), id);
            assert_eq!(app_path_id(id), id);
            assert_eq!(app_db_id(id.into()), id);
        }
        assert_eq!(note_path_id("a1b2c3d4ef"), "a1b2c3d4ef");
    }
}
