//! A host key's fingerprint the way `ssh-keygen -l` prints it: `SHA256:` and
//! the unpadded base64 of the SHA-256 of the key's bytes. The raw key is never
//! shown; this short text is what Flynn compares (FT-747).

const STD: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn val(c: u8) -> Option<u32> {
    STD.iter().position(|a| *a == c).map(|p| p as u32)
}

/// Standard base64 (padding allowed at the end), `None` for anything else.
fn decode(s: &str) -> Option<Vec<u8>> {
    let s = s.trim_end_matches('=').as_bytes();
    if s.len() % 4 == 1 {
        return None;
    }
    let mut out = Vec::with_capacity(s.len() / 4 * 3 + 2);
    for chunk in s.chunks(4) {
        let mut n: u32 = 0;
        for (i, c) in chunk.iter().enumerate() {
            n |= val(*c)? << (18 - 6 * i);
        }
        let b = n.to_be_bytes();
        out.extend_from_slice(&b[1..chunk.len()]);
    }
    Some(out)
}

fn encode(data: &[u8]) -> String {
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..chunk.len() + 1 {
            out.push(STD[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

/// `SHA256:...` for a public key line (`ssh-ed25519 AAAA...`), or `None` when
/// it is not one.
pub fn of(key: &str) -> Option<String> {
    let blob = decode(key.split_whitespace().nth(1)?)?;
    (!blob.is_empty()).then(|| format!("SHA256:{}", encode(&disc_sha256::sha256(&blob))))
}

#[cfg(test)]
mod tests {
    use super::of;

    #[test]
    fn it_prints_what_ssh_keygen_prints() {
        // a throwaway key made for this test, and its `ssh-keygen -lf` line
        let key =
            "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIHh4FdYLnFU9rehFPAs+6lyM05rHyHdUaINUECcoPHJi";
        assert_eq!(
            of(key).as_deref(),
            Some("SHA256:y+bzC/T50YDWlkjIUhWqk9sk+VbWseqKv+gCvZkz+hs")
        );
        assert_eq!(of("ssh-ed25519"), None);
        assert_eq!(of("ssh-ed25519 not*base64"), None);
    }
}
