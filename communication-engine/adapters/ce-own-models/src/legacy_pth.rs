//! Reader for PyTorch's **legacy** (pre-1.6, non-zip) checkpoint format,
//! in which most OPUS-MT `pytorch_model.bin` files are published.
//!
//! The file is five pickles in a row — magic number (checked byte for byte), protocol version,
//! system info, the state dict (storages referenced by persistent ids),
//! the list of storage keys — followed by each storage's raw data in that
//! order: its element count (little-endian `i64`), then its bytes. The
//! pickles are read with candle's restricted unpickler, which builds plain
//! data and never runs code from the file.
//!
//! Only contiguous little-endian tensors are accepted; anything else is
//! refused rather than guessed.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Read};
use std::path::Path;

use candle_core::pickle::{Object, Stack};
use candle_core::{DType, Device, Tensor};

/// The first pickle of a legacy file: protocol 2, the 10-byte magic number
/// `0x1950a86a20f9469cfc6c` as a long, stop. Compared byte for byte (the
/// number does not fit the unpickler's 64-bit integers).
const MAGIC_PICKLE: [u8; 15] = [
    0x80, 0x02, 0x8a, 0x0a, 0x6c, 0xfc, 0x9c, 0x46, 0xf9, 0x20, 0x6a, 0xa8, 0x50, 0x19, b'.',
];
/// Largest storage accepted, bytes (a bound, not a model limit).
const MAX_STORAGE_BYTES: u64 = 4 << 30;

/// Whether `path` starts like a zip archive (the current format).
pub fn is_zip(path: &Path) -> std::io::Result<bool> {
    let mut head = [0u8; 4];
    let n = std::fs::File::open(path)?.read(&mut head)?;
    Ok(n == 4 && head == *b"PK\x03\x04")
}

fn bad(message: &str) -> candle_core::Error {
    candle_core::Error::Msg(format!("legacy checkpoint: {message}"))
}

fn pickle<R: BufRead>(r: &mut R) -> candle_core::Result<Object> {
    let mut stack = Stack::empty();
    stack.read_loop(r)?;
    stack.finalize()
}

/// Every tensor of a legacy checkpoint, by name.
pub fn read(path: &Path, device: &Device) -> candle_core::Result<HashMap<String, Tensor>> {
    let mut r = BufReader::new(std::fs::File::open(path)?);
    let mut head = [0u8; MAGIC_PICKLE.len()];
    r.read_exact(&mut head)?;
    if head != MAGIC_PICKLE {
        return Err(bad("not a legacy checkpoint (magic number)"));
    }
    let _protocol = pickle(&mut r)?;
    let _sys_info = pickle(&mut r)?;
    let state = pickle(&mut r)?;
    let keys = match pickle(&mut r)? {
        Object::List(v) => v
            .into_iter()
            .map(|k| k.unicode().map_err(|_| bad("storage key is not text")))
            .collect::<candle_core::Result<Vec<String>>>()?,
        _ => return Err(bad("no storage key list")),
    };
    let Object::Dict(entries) = state else {
        return Err(bad("the checkpoint is not a state dict"));
    };
    // Tensor layouts first: they say each storage's element type.
    let mut infos = Vec::with_capacity(entries.len());
    for (name, value) in entries {
        let Some(info) = value.into_tensor_info(name, Path::new(""))? else {
            continue;
        };
        infos.push(info);
    }
    let mut elem: HashMap<String, DType> = HashMap::new();
    for i in &infos {
        let key = i.path.trim_start_matches('/').to_owned();
        elem.insert(key, i.dtype);
    }
    let mut storages: HashMap<String, (DType, Vec<u8>)> = HashMap::new();
    for key in keys {
        let mut n = [0u8; 8];
        r.read_exact(&mut n)?;
        let count = u64::try_from(i64::from_le_bytes(n)).map_err(|_| bad("negative size"))?;
        let dtype = *elem
            .get(&key)
            .ok_or_else(|| bad("a storage no tensor refers to"))?;
        let bytes = count
            .checked_mul(dtype.size_in_bytes() as u64)
            .filter(|&b| b <= MAX_STORAGE_BYTES)
            .ok_or_else(|| bad("storage too large"))?;
        let mut data = vec![0u8; usize::try_from(bytes).map_err(|_| bad("storage too large"))?];
        r.read_exact(&mut data)?;
        storages.insert(key, (dtype, data));
    }
    let mut out = HashMap::with_capacity(infos.len());
    for i in infos {
        let key = i.path.trim_start_matches('/');
        let (dtype, data) = storages
            .get(key)
            .ok_or_else(|| bad("a tensor's storage is missing"))?;
        if !i.layout.is_contiguous() {
            return Err(bad("non-contiguous tensor"));
        }
        let size = i.layout.shape().elem_count() * dtype.size_in_bytes();
        let start = i.layout.start_offset();
        let slice = data
            .get(start..start + size)
            .ok_or_else(|| bad("a tensor runs past its storage"))?;
        let t = Tensor::from_raw_buffer(slice, *dtype, i.layout.dims(), device)?;
        out.insert(i.name, t);
    }
    Ok(out)
}
