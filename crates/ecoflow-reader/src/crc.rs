//! The two checksums of the frame format. CRC-8 (polynomial 0x07, init 0, no
//! reflection) protects the 4-byte start; CRC-16/ARC (0xA001 reflected, init 0)
//! protects everything before it, sent low byte first.

pub fn crc8(data: &[u8]) -> u8 {
    let mut c: u8 = 0;
    for &b in data {
        c ^= b;
        for _ in 0..8 {
            c = if c & 0x80 != 0 {
                (c << 1) ^ 0x07
            } else {
                c << 1
            };
        }
    }
    c
}

pub fn crc16(data: &[u8]) -> u16 {
    let mut c: u16 = 0;
    for &b in data {
        c ^= u16::from(b);
        for _ in 0..8 {
            c = if c & 1 != 0 {
                (c >> 1) ^ 0xA001
            } else {
                c >> 1
            };
        }
    }
    c
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn standard_check_values() {
        assert_eq!(crc8(b"123456789"), 0xF4);
        assert_eq!(crc16(b"123456789"), 0xBB3D);
    }

    #[test]
    fn empty_is_init() {
        assert_eq!(crc8(&[]), 0);
        assert_eq!(crc16(&[]), 0);
    }

    #[test]
    fn real_header_and_trailer() {
        // Start of a captured frame: aa 02, length 0x2c, crc8 0xe7.
        assert_eq!(crc8(&[0xaa, 0x02, 0x2c, 0x00]), 0xe7);
        // dc_in_type reply: whole frame minus its trailer, trailer e5 1b.
        let body = hex("aa020100a00f83709e0101020520205200");
        assert_eq!(crc16(&body).to_le_bytes(), [0xe5, 0x1b]);
    }

    fn hex(s: &str) -> Vec<u8> {
        (0..s.len() / 2)
            .map(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap())
            .collect()
    }
}
