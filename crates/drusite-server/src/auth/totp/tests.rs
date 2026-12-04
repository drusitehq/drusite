use super::*;

/// RFC 6238 appendix B, SHA-1, truncated to six digits.
#[test]
fn rfc6238_vectors() {
    let secret = b"12345678901234567890";
    for (time, expected) in [
        (59, 287_082),
        (1_111_111_109, 81_804),
        (1_111_111_111, 50_471),
        (1_234_567_890, 5_924),
        (2_000_000_000, 279_037),
        (20_000_000_000, 353_130),
    ] {
        assert_eq!(code(secret, time / STEP), expected, "{time}");
    }
}

#[test]
fn codes_are_accepted_once_and_near_now() {
    let secret = b"12345678901234567890";
    assert_eq!(verify(secret, "287082", 59, 0), Some(1));
    assert_eq!(verify(secret, "287 082", 59 + 30, 0), Some(1));
    assert_eq!(verify(secret, "287082", 59 + 90, 0), None);
    // Used already.
    assert_eq!(verify(secret, "287082", 59, 1), None);
    assert_eq!(verify(secret, "28708", 59, 0), None);
    assert_eq!(verify(secret, "abcdef", 59, 0), None);
}

#[test]
fn base32_rfc4648() {
    assert_eq!(base32(b""), "");
    assert_eq!(base32(b"f"), "MY");
    assert_eq!(base32(b"foobar"), "MZXW6YTBOI");
}
