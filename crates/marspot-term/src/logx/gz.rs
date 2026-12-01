//! gzip (RFC 1952) around miniz_oxide's raw deflate, for sealed logs.
//!
//! The CRC is the plain byte-at-a-time one over a 1 KiB table: the
//! deflate beside it costs far more per byte, and the slice-by-16 table
//! a CRC crate carries is 16 KiB in every binary that links logx.

use std::io::{self, Read, Write};

use miniz_oxide::deflate::core::{CompressorOxide, TDEFLFlush, TDEFLStatus, compress, create_comp_flags_from_zip_params};

const CRC_TABLE: [u32; 256] = {
    let mut t = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            k += 1;
        }
        t[i] = c;
        i += 1;
    }
    t
};

/// The CRC-32 of `data` continued from `crc` (0 to start).
pub fn crc32(crc: u32, data: &[u8]) -> u32 {
    let mut c = !crc;
    for &b in data {
        c = CRC_TABLE[((c ^ u32::from(b)) & 0xff) as usize] ^ (c >> 8);
    }
    !c
}

/// Level 6, the zlib default.
const LEVEL: i32 = 6;
/// Negative: raw deflate, no zlib wrapper.
const RAW_WINDOW_BITS: i32 = -15;

/// Writes all of `input` to `out` as one gzip member: no name, no
/// time, operating system unknown.
pub fn gzip(input: &mut impl Read, out: &mut impl Write) -> io::Result<()> {
    out.write_all(&[0x1f, 0x8b, 8, 0, 0, 0, 0, 0, 0, 255])?;
    let mut d = CompressorOxide::new(create_comp_flags_from_zip_params(LEVEL, RAW_WINDOW_BITS, 0));
    let mut inb = vec![0u8; 64 * 1024];
    let mut outb = vec![0u8; 64 * 1024];
    let (mut crc, mut len) = (0u32, 0u32);
    loop {
        let n = input.read(&mut inb)?;
        crc = crc32(crc, &inb[..n]);
        len = len.wrapping_add(n as u32);
        let flush = if n == 0 { TDEFLFlush::Finish } else { TDEFLFlush::None };
        let mut at = 0;
        loop {
            let (status, used, made) = compress(&mut d, &inb[at..n], &mut outb, flush);
            out.write_all(&outb[..made])?;
            at += used;
            match status {
                TDEFLStatus::Done => break,
                // finishing goes on until Done; otherwise the input is taken
                // once nothing is left of it and the output had room
                TDEFLStatus::Okay if n != 0 && at == n && made < outb.len() => break,
                TDEFLStatus::Okay => {}
                TDEFLStatus::BadParam | TDEFLStatus::PutBufFailed => {
                    return Err(io::Error::other("deflate failed"));
                }
            }
        }
        if n == 0 {
            break;
        }
    }
    out.write_all(&crc.to_le_bytes())?;
    out.write_all(&len.to_le_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_of_the_check_string() {
        assert_eq!(crc32(0, b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(crc32(0, b"12345"), b"6789"), 0xCBF4_3926);
    }

    /// `gzip -dc` reads back what went in, for empty, small and
    /// several-buffer inputs.
    #[test]
    fn gzip_reads_back() {
        let big: Vec<u8> = (0..300_000u32).flat_map(|i| format!("line {i} {}\n", i % 97).into_bytes()).collect();
        for input in [Vec::new(), b"hello\n".to_vec(), big] {
            let mut gz = Vec::new();
            gzip(&mut &input[..], &mut gz).unwrap();
            let mut child = std::process::Command::new("gzip")
                .arg("-dc")
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            let writer = std::thread::spawn(move || stdin.write_all(&gz));
            let got = child.wait_with_output().unwrap();
            writer.join().unwrap().unwrap();
            assert!(got.status.success());
            assert_eq!(got.stdout.len(), input.len());
            assert!(got.stdout == input);
        }
    }
}
