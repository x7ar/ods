//! The program's files, compressed and appended to the installer itself:
//! `for each file: name, size, blocks` and then `MARK, where the first file begins`.
use std::fs::File;
use std::io::{BufReader, Error, Read, Result, Seek, SeekFrom, Write};
use std::path::Path;
use windows::Win32::Storage::Compression::*;

const MARK: &[u8; 8] = b"RECPACK1";
/// Blocks are compressed on their own, so progress shows and memory use stays small.
const BLOCK: usize = 32 << 20;

fn bad(text: &str) -> Error {
    Error::other(text)
}

fn compress(data: &[u8]) -> Result<Vec<u8>> {
    let mut out = vec![0; data.len() + data.len() / 8 + 4096];
    let (mut c, mut size, block) = (COMPRESSOR_HANDLE::default(), 0, BLOCK as u32);
    unsafe {
        CreateCompressor(COMPRESS_ALGORITHM_LZMS, None, &mut c)?;
        let done = SetCompressorInformation(c, COMPRESS_INFORMATION_CLASS_BLOCK_SIZE, &block as *const _ as _, 4)
            .and_then(|_| Compress(c, Some(data.as_ptr() as _), data.len(), Some(out.as_mut_ptr() as _), out.len(), &mut size));
        let _ = CloseCompressor(c);
        done?;
    }
    out.truncate(size);
    Ok(out)
}

fn decompress(data: &[u8], size: usize) -> Result<Vec<u8>> {
    let mut out = vec![0; size];
    let (mut d, mut got) = (DECOMPRESSOR_HANDLE::default(), 0);
    unsafe {
        CreateDecompressor(COMPRESS_ALGORITHM_LZMS, None, &mut d)?;
        let done = Decompress(d, Some(data.as_ptr() as _), data.len(), Some(out.as_mut_ptr() as _), size, Some(&mut got));
        let _ = CloseDecompressor(d);
        done?;
    }
    if got == size { Ok(out) } else { Err(bad("size")) }
}

/// Writes a finished installer: this program followed by the files.
pub fn build(out: &Path, stub: &[u8], files: &[&Path]) -> Result<()> {
    let mut o = File::create(out)?;
    o.write_all(stub)?;
    for path in files {
        let data = std::fs::read(path)?;
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        o.write_all(&(name.len() as u32).to_le_bytes())?;
        o.write_all(name.as_bytes())?;
        o.write_all(&(data.len() as u64).to_le_bytes())?;
        let blocks: Vec<_> = std::thread::scope(|s| {
            let work: Vec<_> = data.chunks(BLOCK).map(|b| s.spawn(move || compress(b))).collect();
            work.into_iter().map(|w| w.join().unwrap()).collect::<Result<_>>()
        })?;
        for b in blocks {
            o.write_all(&(b.len() as u32).to_le_bytes())?;
            o.write_all(&b)?;
        }
    }
    o.write_all(MARK)?;
    o.write_all(&(stub.len() as u64).to_le_bytes())
}

fn number<const N: usize>(r: &mut impl Read) -> Result<[u8; N]> {
    let mut b = [0; N];
    r.read_exact(&mut b)?;
    Ok(b)
}

/// Where the files begin in this installer, if it has any and is complete.
pub fn start(exe: &Path) -> Result<u64> {
    let mut f = File::open(exe)?;
    f.seek(SeekFrom::End(-16))?;
    if &number::<8>(&mut f)? != MARK {
        return Err(bad("incomplete"));
    }
    Ok(u64::from_le_bytes(number(&mut f)?))
}

/// Hands over every file piece by piece: its name, the piece, and how far along the whole pack is.
pub fn read(exe: &Path, mut each: impl FnMut(&str, &[u8], f32) -> Result<()>) -> Result<()> {
    let from = start(exe)?;
    let mut f = BufReader::new(File::open(exe)?);
    let end = f.seek(SeekFrom::End(-16))?;
    f.seek(SeekFrom::Start(from))?;
    while f.stream_position()? < end {
        let mut name = vec![0; u32::from_le_bytes(number(&mut f)?) as usize];
        f.read_exact(&mut name)?;
        let name = String::from_utf8(name).map_err(|_| bad("name"))?;
        let mut left = u64::from_le_bytes(number(&mut f)?) as usize;
        while left > 0 {
            let mut data = vec![0; u32::from_le_bytes(number(&mut f)?) as usize];
            f.read_exact(&mut data)?;
            let raw = decompress(&data, left.min(BLOCK))?;
            left -= raw.len();
            let done = (f.stream_position()? - from) as f32 / (end - from) as f32;
            each(&name, &raw, done)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packs_and_unpacks() {
        let dir = std::env::temp_dir().join(format!("recorder-pack-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (a, b, out) = (dir.join("a.bin"), dir.join("ب.txt"), dir.join("setup"));
        // More than one block, and nothing that repeats evenly.
        let big: Vec<u8> = (0..BLOCK as u32 + 5000).map(|i| (i.wrapping_mul(2_654_435_761) >> 27) as u8).collect();
        std::fs::write(&a, &big).unwrap();
        std::fs::write(&b, "مرحبا").unwrap();
        build(&out, b"program", &[&a, &b]).unwrap();
        assert_eq!(start(&out).unwrap(), 7);
        let mut got = std::collections::BTreeMap::<String, Vec<u8>>::new();
        read(&out, |n, d, _| {
            got.entry(n.into()).or_default().extend(d);
            Ok(())
        })
        .unwrap();
        assert!(got["a.bin"] == big && got["ب.txt"] == "مرحبا".as_bytes());
        // A download that stopped early is noticed.
        let whole = std::fs::read(&out).unwrap();
        std::fs::write(&out, &whole[..whole.len() - 100]).unwrap();
        assert!(start(&out).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
