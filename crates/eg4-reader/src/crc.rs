//! Modbus CRC-16 (polynomial 0xA001 reflected, init 0xFFFF), sent low byte first.

/// CRC-16/MODBUS of `data`.
pub fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0xFFFF;
    for &b in data {
        crc ^= u16::from(b);
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xA001;
            } else {
                crc >>= 1;
            }
        }
    }
    crc
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn real_request_frame() {
        // Slave 1, function 03, start 200 (0x00c8), 50 registers (0x0032).
        let body = [0x01, 0x03, 0x00, 0xc8, 0x00, 0x32];
        let crc = crc16(&body);
        assert_eq!(crc.to_le_bytes(), [0x45, 0xe1]);
    }

    #[test]
    fn standard_check_value() {
        assert_eq!(crc16(b"123456789"), 0x4B37);
    }

    #[test]
    fn empty_is_init() {
        assert_eq!(crc16(&[]), 0xFFFF);
    }
}
