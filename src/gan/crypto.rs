use aes::Aes128;
use aes::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};

const KEY: [u8; 16] = [
    0x01, 0x02, 0x42, 0x28, 0x31, 0x91, 0x16, 0x07, 0x20, 0x05, 0x18, 0x54, 0x42, 0x11, 0x12, 0x53,
];
const IV: [u8; 16] = [
    0x11, 0x03, 0x32, 0x28, 0x21, 0x01, 0x76, 0x27, 0x20, 0x95, 0x78, 0x14, 0x32, 0x12, 0x02, 0x43,
];

/// GAN's packet encryption: AES-128 with a fixed key and IV, both salted with
/// the cube's MAC address.
///
/// Only two 16-byte blocks are encrypted, each as a lone CBC block: the first
/// 16 bytes of the packet and the last 16, which overlap in a 20-byte packet.
pub struct Crypter {
    cipher: Aes128,
    iv: [u8; 16],
}

impl Crypter {
    /// `mac` is the cube's address as it is written, e.g. `[0x54, 0x6C, ..]`
    /// for `54:6C:..`.
    pub fn new(mac: [u8; 6]) -> Self {
        let (mut key, mut iv) = (KEY, IV);
        for i in 0..6 {
            let salt = mac[5 - i] as u16;
            key[i] = ((KEY[i] as u16 + salt) % 255) as u8;
            iv[i] = ((IV[i] as u16 + salt) % 255) as u8;
        }
        Self {
            cipher: Aes128::new(&key.into()),
            iv,
        }
    }

    /// Decrypts a packet in place. Packets shorter than one block are left alone.
    pub fn decrypt(&self, data: &mut [u8]) {
        let len = data.len();
        if len < 16 {
            return;
        }
        if len > 16 {
            self.decrypt_block(&mut data[len - 16..]);
        }
        self.decrypt_block(&mut data[..16]);
    }

    /// Encrypts a packet in place. Packets shorter than one block are left alone.
    pub fn encrypt(&self, data: &mut [u8]) {
        let len = data.len();
        if len < 16 {
            return;
        }
        self.encrypt_block(&mut data[..16]);
        if len > 16 {
            self.encrypt_block(&mut data[len - 16..]);
        }
    }

    fn decrypt_block(&self, chunk: &mut [u8]) {
        let mut block: [u8; 16] = chunk.try_into().unwrap();
        self.cipher.decrypt_block((&mut block).into());
        for i in 0..16 {
            chunk[i] = block[i] ^ self.iv[i];
        }
    }

    fn encrypt_block(&self, chunk: &mut [u8]) {
        let mut block = [0u8; 16];
        for i in 0..16 {
            block[i] = chunk[i] ^ self.iv[i];
        }
        self.cipher.encrypt_block((&mut block).into());
        chunk.copy_from_slice(&block);
    }
}

/// Parses `AA:BB:CC:DD:EE:FF` (or with dashes, or bare hex).
pub fn parse_mac(text: &str) -> Option<[u8; 6]> {
    let hex: String = text.chars().filter(|c| !matches!(c, ':' | '-')).collect();
    if hex.len() != 12 || !hex.is_ascii() {
        return None;
    }
    let mut mac = [0u8; 6];
    for (i, byte) in mac.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(mac)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_then_decrypt_round_trips() {
        let crypter = Crypter::new(parse_mac("54:6C:50:89:FF:89").unwrap());
        let plain: [u8; 20] = std::array::from_fn(|i| i as u8 * 7);
        let mut data = plain;
        crypter.encrypt(&mut data);
        assert_ne!(data, plain);
        crypter.decrypt(&mut data);
        assert_eq!(data, plain);
    }

    #[test]
    fn parses_mac_addresses() {
        assert_eq!(parse_mac("54:6c:50:89:ff:89"), Some([0x54, 0x6C, 0x50, 0x89, 0xFF, 0x89]));
        assert_eq!(parse_mac("54-6C-50-89-FF-89"), parse_mac("546C5089FF89"));
        assert_eq!(parse_mac("54:6C:50"), None);
        assert_eq!(parse_mac("zz:6C:50:89:FF:89"), None);
    }
}
