//! Strict, allocation-free requests shared by host tests and the serial server.
use crate::model::{MAX_INPUTS, MAX_MODEL_BYTES};

pub const MAX_LINE: usize = 5 + MAX_MODEL_BYTES * 2;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command<'a> {
    Help,
    Info,
    Model,
    Reset,
    Infer { values: [i8; MAX_INPUTS], len: usize },
    Load(&'a str),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RequestError {
    Empty,
    Unknown,
    Arguments,
    Number,
    Hex,
}

pub fn parse(line: &str) -> Result<Command<'_>, RequestError> {
    if line.len() > MAX_LINE {
        return Err(RequestError::Arguments);
    }
    let mut words = line.split_ascii_whitespace();
    let command = words.next().ok_or(RequestError::Empty)?;
    let request = match command {
        "help" => Command::Help,
        "info" => Command::Info,
        "model" => Command::Model,
        "reset" => Command::Reset,
        "load" => Command::Load(words.next().ok_or(RequestError::Arguments)?),
        "infer" => {
            let mut values = [0; MAX_INPUTS];
            let mut len = 0;
            for word in words.by_ref() {
                let slot = values.get_mut(len).ok_or(RequestError::Arguments)?;
                *slot = word.parse().map_err(|_| RequestError::Number)?;
                len += 1;
            }
            if len == 0 {
                return Err(RequestError::Arguments);
            }
            Command::Infer { values, len }
        }
        _ => return Err(RequestError::Unknown),
    };
    if words.next().is_some() {
        return Err(RequestError::Arguments);
    }
    Ok(request)
}

pub fn decode_hex(hex: &str, output: &mut [u8]) -> Result<usize, RequestError> {
    if hex.is_empty() || hex.len() % 2 != 0 || hex.len() / 2 > output.len() {
        return Err(RequestError::Hex);
    }
    for (pair, dst) in hex.as_bytes().chunks_exact(2).zip(output.iter_mut()) {
        *dst = (nibble(pair[0])? << 4) | nibble(pair[1])?;
    }
    Ok(hex.len() / 2)
}

fn nibble(byte: u8) -> Result<u8, RequestError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(RequestError::Hex),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests() {
        let Command::Infer { values, len } = parse("infer -128 127").unwrap() else { panic!() };
        assert_eq!(&values[..len], &[-128, 127]);
        assert_eq!(parse("infer 128"), Err(RequestError::Number));
        assert_eq!(parse("infer"), Err(RequestError::Arguments));
        assert_eq!(parse("help extra"), Err(RequestError::Arguments));
        assert_eq!(parse(""), Err(RequestError::Empty));
        assert_eq!(parse("load aa"), Ok(Command::Load("aa")));
    }

    #[test]
    fn hex_validation() {
        let mut data = [0; 2];
        assert_eq!(decode_hex("aB01", &mut data), Ok(2));
        assert_eq!(data, [0xab, 1]);
        for invalid in ["", "0", "a?", "abcdef"] {
            assert_eq!(decode_hex(invalid, &mut data), Err(RequestError::Hex));
        }
    }
}
