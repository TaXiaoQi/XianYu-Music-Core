use super::*;

#[test]
fn test_simple_make_key() {
    let result = simple_make_key(106, 8);
    assert_eq!(result, vec![0x69, 0x56, 0x46, 0x38, 0x2b, 0x20, 0x15, 0x0b]);
}

#[test]
fn test_derive_tea_key() {
    let ekey_header = [0xf1, 0xf2, 0xf3, 0xf4, 0xf5, 0xf6, 0xf7, 0xf8];
    let tea_key = derive_tea_key(&ekey_header);
    assert_eq!(
        tea_key,
        [
            0x69, 0xf1, 0x56, 0xf2, 0x46, 0xf3, 0x38, 0xf4, 0x2b, 0xf5, 0x20, 0xf6, 0x15, 0xf7,
            0x0b, 0xf8
        ]
    );
}

#[test]
fn test_qmc1_decrypt_reversible() {
    let original = b"Hello, World! This is a test of QMC1 decryption.";
    let mut data = original.to_vec();
    qmc1_decrypt(&mut data);
    assert_ne!(&data[..], &original[..]);
    qmc1_decrypt(&mut data);
    assert_eq!(&data[..], &original[..]);
}

#[test]
fn test_qmc1_first_mask() {
    assert_eq!(qmc1_get_mask(0), 0xC3);
    assert_eq!(qmc1_get_mask(1), 0x4A);
}

#[test]
fn test_qmc2_map_scramble() {
    let key = [
        0x41u8, 0x42, 0x43, 0x44, 0x45, 0x46, 0x47, 0x48, 0x49, 0x4A, 0x4B, 0x4C, 0x4D, 0x4E, 0x4F,
        0x50,
    ];
    let crypto = Qmc2MapCrypto::new(&key);
    let mut data = [0u8; 16];
    crypto.decrypt(0, &mut data);
    assert_eq!(
        data,
        [
            0x3F, 0x8A, 0xC1, 0x49, 0x3F, 0x49, 0xC1, 0x8A, 0x3F, 0x8A, 0xC1, 0x49, 0x3F, 0x49,
            0xC1, 0x8A
        ]
    );
}

#[test]
fn test_rc4_hash_base() {
    let hash = Qmc2Rc4Crypto::calc_hash_base(&[1u8, 99]);
    assert_eq!(hash, 1);
}
