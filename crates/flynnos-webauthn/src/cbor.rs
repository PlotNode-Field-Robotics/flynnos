//! A small CBOR (RFC 8949) decoder: only what WebAuthn sends.
//!
//! Accepted: unsigned and negative integers that fit `i64`, byte strings,
//! text strings, arrays, maps, `true`, `false`, `null`; definite lengths only.
//! Refused: tags, floats, other simple values, indefinite lengths, duplicate
//! map keys, nesting past [`MAX_DEPTH`], more than [`MAX_ITEMS`] items in one
//! document. A declared length larger than the bytes left is refused before
//! anything is allocated. Non-minimal integer encodings are accepted (we only
//! read; nothing is re-encoded or hashed from the decoded form).
//!
//! Invariant: `decode_prefix` never panics and never allocates more than a
//! small multiple of its input length, whatever the input.

pub const MAX_DEPTH: usize = 8;
pub const MAX_ITEMS: usize = 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Value {
    Int(i64),
    Bytes(Vec<u8>),
    Text(String),
    Array(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Bool(bool),
    Null,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CborError {
    Truncated,
    Trailing,
    Indefinite,
    Unsupported,
    TooDeep,
    TooBig,
    BadUtf8,
    DuplicateKey,
    IntRange,
}

impl Value {
    /// Value for an integer key of a map.
    pub fn get_int(&self, key: i64) -> Option<&Value> {
        match self {
            Value::Map(m) => m
                .iter()
                .find(|(k, _)| *k == Value::Int(key))
                .map(|(_, v)| v),
            _ => None,
        }
    }

    /// Value for a text key of a map.
    pub fn get_text(&self, key: &str) -> Option<&Value> {
        match self {
            Value::Map(m) => m
                .iter()
                .find(|(k, _)| matches!(k, Value::Text(t) if t == key))
                .map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Value::Int(i) => Some(*i),
            _ => None,
        }
    }

    pub fn as_bytes(&self) -> Option<&[u8]> {
        match self {
            Value::Bytes(b) => Some(b),
            _ => None,
        }
    }

    pub fn as_text(&self) -> Option<&str> {
        match self {
            Value::Text(t) => Some(t),
            _ => None,
        }
    }
}

struct Reader<'a> {
    data: &'a [u8],
    pos: usize,
    items: usize,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], CborError> {
        let end = self.pos.checked_add(n).ok_or(CborError::Truncated)?;
        let s = self.data.get(self.pos..end).ok_or(CborError::Truncated)?;
        self.pos = end;
        Ok(s)
    }

    fn left(&self) -> usize {
        self.data.len() - self.pos
    }

    /// The argument of the initial byte, `None` for an indefinite length.
    fn arg(&mut self, info: u8) -> Result<Option<u64>, CborError> {
        Ok(Some(match info {
            0..=23 => u64::from(info),
            24 => u64::from(self.take(1)?[0]),
            25 => u64::from(u16::from_be_bytes(self.take(2)?.try_into().unwrap())),
            26 => u64::from(u32::from_be_bytes(self.take(4)?.try_into().unwrap())),
            27 => u64::from_be_bytes(self.take(8)?.try_into().unwrap()),
            31 => return Ok(None),
            _ => return Err(CborError::Unsupported),
        }))
    }

    /// A length that must fit in the bytes still unread, at least
    /// `per_item` bytes per element.
    fn len(&mut self, info: u8, per_item: usize) -> Result<usize, CborError> {
        let n = self.arg(info)?.ok_or(CborError::Indefinite)?;
        let n = usize::try_from(n).map_err(|_| CborError::TooBig)?;
        if n.checked_mul(per_item).is_none_or(|b| b > self.left()) {
            return Err(CborError::Truncated);
        }
        Ok(n)
    }

    fn value(&mut self, depth: usize) -> Result<Value, CborError> {
        if depth > MAX_DEPTH {
            return Err(CborError::TooDeep);
        }
        self.items += 1;
        if self.items > MAX_ITEMS {
            return Err(CborError::TooBig);
        }
        let initial = self.take(1)?[0];
        let (major, info) = (initial >> 5, initial & 31);
        match major {
            0 => {
                let n = self.arg(info)?.ok_or(CborError::Indefinite)?;
                i64::try_from(n)
                    .map(Value::Int)
                    .map_err(|_| CborError::IntRange)
            }
            1 => {
                let n = self.arg(info)?.ok_or(CborError::Indefinite)?;
                let n = i64::try_from(n).map_err(|_| CborError::IntRange)?;
                Ok(Value::Int(-1 - n))
            }
            2 => {
                let n = self.len(info, 1)?;
                Ok(Value::Bytes(self.take(n)?.to_vec()))
            }
            3 => {
                let n = self.len(info, 1)?;
                let s = std::str::from_utf8(self.take(n)?).map_err(|_| CborError::BadUtf8)?;
                Ok(Value::Text(s.to_string()))
            }
            4 => {
                let n = self.len(info, 1)?;
                let mut v = Vec::with_capacity(n);
                for _ in 0..n {
                    v.push(self.value(depth + 1)?);
                }
                Ok(Value::Array(v))
            }
            5 => {
                let n = self.len(info, 2)?;
                let mut v: Vec<(Value, Value)> = Vec::with_capacity(n);
                for _ in 0..n {
                    let k = self.value(depth + 1)?;
                    if v.iter().any(|(old, _)| *old == k) {
                        return Err(CborError::DuplicateKey);
                    }
                    let x = self.value(depth + 1)?;
                    v.push((k, x));
                }
                Ok(Value::Map(v))
            }
            7 => match info {
                20 => Ok(Value::Bool(false)),
                21 => Ok(Value::Bool(true)),
                22 => Ok(Value::Null),
                _ => Err(CborError::Unsupported),
            },
            _ => Err(CborError::Unsupported),
        }
    }
}

/// Decode one value from the start of `data`; returns it and the bytes used.
pub fn decode_prefix(data: &[u8]) -> Result<(Value, usize), CborError> {
    let mut r = Reader {
        data,
        pos: 0,
        items: 0,
    };
    let v = r.value(0)?;
    Ok((v, r.pos))
}

/// Decode `data` as exactly one value.
pub fn decode(data: &[u8]) -> Result<Value, CborError> {
    let (v, used) = decode_prefix(data)?;
    if used != data.len() {
        return Err(CborError::Trailing);
    }
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc8949_appendix_a_samples() {
        assert_eq!(decode(&[0x00]).unwrap(), Value::Int(0));
        assert_eq!(decode(&[0x18, 0x64]).unwrap(), Value::Int(100));
        assert_eq!(decode(&[0x20]).unwrap(), Value::Int(-1));
        assert_eq!(decode(&[0x38, 0x63]).unwrap(), Value::Int(-100));
        assert_eq!(decode(&[0x40]).unwrap(), Value::Bytes(vec![]));
        assert_eq!(
            decode(&[0x44, 1, 2, 3, 4]).unwrap(),
            Value::Bytes(vec![1, 2, 3, 4])
        );
        assert_eq!(decode(&[0x61, 0x61]).unwrap(), Value::Text("a".into()));
        assert_eq!(
            decode(&[0x83, 1, 2, 3]).unwrap(),
            Value::Array(vec![Value::Int(1), Value::Int(2), Value::Int(3)])
        );
        let m = decode(&[0xa2, 0x01, 0x02, 0x61, 0x62, 0xf5]).unwrap();
        assert_eq!(m.get_int(1), Some(&Value::Int(2)));
        assert_eq!(m.get_text("b"), Some(&Value::Bool(true)));
        assert_eq!(decode(&[0xf6]).unwrap(), Value::Null);
    }

    #[test]
    fn prefix_reports_bytes_used() {
        let (v, used) = decode_prefix(&[0x01, 0xff, 0xff]).unwrap();
        assert_eq!((v, used), (Value::Int(1), 1));
        assert_eq!(decode(&[0x01, 0x02]), Err(CborError::Trailing));
    }

    #[test]
    fn refusals() {
        assert_eq!(decode(&[]), Err(CborError::Truncated));
        assert_eq!(decode(&[0x5f, 0xff]), Err(CborError::Indefinite));
        assert_eq!(decode(&[0x9f, 0xff]), Err(CborError::Indefinite));
        assert_eq!(decode(&[0xc1, 0x00]), Err(CborError::Unsupported), "tag");
        assert_eq!(
            decode(&[0xf9, 0x3c, 0x00]),
            Err(CborError::Unsupported),
            "float"
        );
        assert_eq!(decode(&[0xf7]), Err(CborError::Unsupported), "undefined");
        assert_eq!(decode(&[0x1c]), Err(CborError::Unsupported), "reserved");
        assert_eq!(
            decode(&[0x1b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]),
            Err(CborError::IntRange)
        );
        assert_eq!(decode(&[0x62, 0xff, 0xfe]), Err(CborError::BadUtf8));
        assert_eq!(
            decode(&[0xa2, 0x01, 0x00, 0x01, 0x00]),
            Err(CborError::DuplicateKey)
        );
    }

    #[test]
    fn huge_declared_lengths_do_not_allocate() {
        // byte string claiming 2^64-1 bytes, array claiming 2^32 items
        assert!(decode(&[0x5b, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]).is_err());
        assert!(decode(&[0x9a, 0xff, 0xff, 0xff, 0xff]).is_err());
        assert!(decode(&[0xbb, 0x7f, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff]).is_err());
    }

    #[test]
    fn depth_is_bounded() {
        let mut deep = vec![0x81; MAX_DEPTH + 2];
        deep.push(0x00);
        assert_eq!(decode(&deep), Err(CborError::TooDeep));
        let mut ok = vec![0x81; MAX_DEPTH];
        ok.push(0x00);
        assert!(decode(&ok).is_ok());
    }

    #[test]
    fn item_count_is_bounded() {
        let mut v = vec![0x99, 0x04, 0x00]; // array of 1024 items
        v.extend(std::iter::repeat_n(0x00, 1024));
        assert_eq!(decode(&v), Err(CborError::TooBig), "1025 items in all");
    }
}
