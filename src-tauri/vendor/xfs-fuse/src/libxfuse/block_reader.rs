/*
 * BSD 2-Clause License
 *
 * Copyright (c) 2024, Benjamin Stürz
 * All rights reserved.
 *
 * Redistribution and use in source and binary forms, with or without
 * modification, are permitted provided that the following conditions are met:
 *
 * 1. Redistributions of source code must retain the above copyright notice, this
 *    list of conditions and the following disclaimer.
 *
 * 2. Redistributions in binary form must reproduce the above copyright notice,
 *    this list of conditions and the following disclaimer in the documentation
 *    and/or other materials provided with the distribution.
 *
 * THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS "AS IS"
 * AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
 * IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE ARE
 * DISCLAIMED. IN NO EVENT SHALL THE COPYRIGHT HOLDER OR CONTRIBUTORS BE LIABLE
 * FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
 * DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS OR
 * SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION) HOWEVER
 * CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY,
 * OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE
 * OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
 */

//! Block-aligned buffered reader generic over any `Read + Seek` source.
//!
//! Upstream this struct wrapped `std::fs::File` directly and pulled the device
//! sector size from `MetadataExt::blksize()` (Unix) / a FreeBSD `DIOCGSECTORSIZE`
//! ioctl. Both paths are gone — the lovelycarve XFS adapter feeds in a partition
//! cursor backed by `DiskImage` (raw mmap, EWF, VMDK), so the host-IO source is
//! plain `Read + Seek` and the sector size comes from the caller. That source
//! needs no alignment: `read_exact_at` passes a read of at least the buffer
//! size to it as it is, at any offset.

use std::io::{self, BufRead, Read, Result as IoResult, Seek, SeekFrom};

use bincode_next::{de::read::Reader, error::DecodeError};

use super::compat::EINVAL;

/// Default sector size handed to a freshly-opened `BlockReader`. 512 bytes
/// matches the XFS minimum and historical disk geometry; callers reset it to
/// the filesystem block size via `set_bufsize` once the superblock is parsed.
pub const DEFAULT_SECTOR_SIZE: usize = 512;

#[derive(Debug)]
pub struct BlockReader<R: Read + Seek> {
    inner: R,
    block: Vec<u8>,
    idx: usize,
    /// Absolute floor on read granularity. Each refill of the internal buffer
    /// reads `block.len()` bytes — which must always be a multiple of this.
    sectorsize: usize,
}

impl<R: Read + Seek> BlockReader<R> {
    /// Wrap an arbitrary `Read + Seek` source. The buffer starts empty (idx ==
    /// block.len()) so the first read triggers a refill. Sector size defaults
    /// to 512 bytes; bump it via `set_bufsize` after parsing the superblock.
    pub fn new(inner: R) -> Self {
        Self::with_sector_size(inner, DEFAULT_SECTOR_SIZE)
    }

    pub fn with_sector_size(inner: R, sectorsize: usize) -> Self {
        let sectorsize = sectorsize.max(1);
        let block = vec![0u8; sectorsize];
        Self {
            inner,
            block,
            idx: sectorsize,
            sectorsize,
        }
    }

    fn refill(&mut self) -> IoResult<()> {
        self.inner.read_exact(&mut self.block)?;
        self.idx = 0;
        Ok(())
    }

    fn buffered(&self) -> usize {
        self.block.len() - self.idx
    }

    fn refill_if_empty(&mut self) -> IoResult<()> {
        if self.buffered() == 0 {
            self.refill()?;
        }
        Ok(())
    }

    /// The current size of the buffer
    pub fn bufsize(&self) -> usize {
        self.block.len()
    }

    /// Change the reader's bufsize.  It will be rounded up to a multiple of
    /// the sectorsize. After this operation, the buffer should be considered
    /// undefined until the next absolute Seek operation.
    pub fn set_bufsize(&mut self, bufsize: usize) {
        let bufsize = bufsize.max(self.sectorsize);
        let remainder = bufsize % self.sectorsize;
        let bufsize = if remainder > 0 {
            bufsize + self.sectorsize - remainder
        } else {
            bufsize
        };
        self.block.resize(bufsize, 0u8);
        self.idx = bufsize;
    }

    /// Fills `buf` with the bytes at absolute `offset`. A read of at least the
    /// buffer size goes to the source as one read: file content, which the
    /// buffer would otherwise split into one source read per block. A shorter
    /// read seeks and reads through the buffer.
    pub fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> IoResult<()> {
        let bufsize = self.block.len();
        let Some(tail) = buf.len().checked_sub(bufsize) else {
            self.seek(SeekFrom::Start(offset))?;
            return self.read_exact(buf);
        };
        self.inner.seek(SeekFrom::Start(offset))?;
        self.inner.read_exact(buf)?;
        // Hold the bytes just before the source position, as a refill
        // leaves them, so that relative seeks and refills stay correct.
        self.block.copy_from_slice(&buf[tail..]);
        self.idx = bufsize;
        Ok(())
    }
}

impl<R: Read + Seek> Read for BlockReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        self.refill_if_empty()?;
        let num = buf.len().min(self.buffered());
        let buf = &mut buf[0..num];
        buf.copy_from_slice(&self.block[self.idx..(self.idx + num)]);
        self.idx += num;
        Ok(num)
    }
}

impl<R: Read + Seek> BufRead for BlockReader<R> {
    fn fill_buf(&mut self) -> IoResult<&[u8]> {
        self.refill_if_empty()?;
        Ok(&self.block[self.idx..])
    }

    fn consume(&mut self, amt: usize) {
        assert!(amt <= self.buffered());
        self.idx += amt;
    }
}

impl<R: Read + Seek> Seek for BlockReader<R> {
    fn seek(&mut self, pos: SeekFrom) -> IoResult<u64> {
        let bs = self.bufsize() as u64;
        match pos {
            SeekFrom::Start(pos) => {
                let real = self.inner.seek(SeekFrom::Start(pos / bs * bs))?;
                let rem = pos - real;
                assert!(rem < bs);

                self.refill()?;
                self.idx = rem as usize;

                Ok(real + rem)
            }
            SeekFrom::Current(offset) => {
                let real = self.inner.stream_position()?;
                let cur = real - self.block.len() as u64 + self.idx as u64;
                let newidx = offset + self.idx as i64;
                if newidx >= 0 && newidx < self.bufsize() as i64 {
                    // The data is already buffered; just adjust the pointer
                    self.idx = newidx as usize;
                    Ok(real - self.block.len() as u64 + newidx as u64)
                } else if cur as i64 + offset < 0 {
                    Err(io::Error::from_raw_os_error(EINVAL))
                } else {
                    self.seek(SeekFrom::Start((cur as i64 + offset) as u64))
                }
            }
            SeekFrom::End(_) => todo!("SeekFrom::End()"),
        }
    }
}

impl<R: Read + Seek> Reader for BlockReader<R> {
    fn read(&mut self, bytes: &mut [u8]) -> Result<(), DecodeError> {
        self.read_exact(bytes).map_err(|inner| DecodeError::Io {
            inner,
            additional: bytes.len(),
        })
    }

    fn peek_read(&mut self, n: usize) -> Option<&[u8]> {
        self.block[self.idx..].get(..n)
    }

    fn consume(&mut self, n: usize) {
        <Self as std::io::BufRead>::consume(self, n);
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read, Seek, SeekFrom};

    use super::BlockReader;

    /// A source that counts the reads reaching it.
    struct Counted {
        bytes: Cursor<Vec<u8>>,
        reads: usize,
    }

    impl Read for Counted {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            self.reads += 1;
            self.bytes.read(buf)
        }
    }

    impl Seek for Counted {
        fn seek(&mut self, position: SeekFrom) -> std::io::Result<u64> {
            self.bytes.seek(position)
        }
    }

    fn source() -> Vec<u8> {
        (0..64 * 1024u32)
            .map(|index| (index.wrapping_mul(2_654_435_761) >> 24) as u8)
            .collect()
    }

    fn block_reader(bytes: &[u8]) -> BlockReader<Counted> {
        let mut reader = BlockReader::new(Counted {
            bytes: Cursor::new(bytes.to_vec()),
            reads: 0,
        });
        reader.set_bufsize(4096);
        reader
    }

    #[test]
    fn positioned_reads_return_the_bytes_a_seek_and_read_returns() {
        let bytes = source();
        for (offset, length) in [
            (0u64, 1usize),
            (0, 4095),
            (0, 4096),
            (0, 4097),
            (1, 4096),
            (4095, 4097),
            (8192, 40960),
            (12345, 9876),
            (61440, 4096),
            (100, 65000),
        ] {
            let mut positioned = vec![0; length];
            block_reader(&bytes)
                .read_exact_at(offset, &mut positioned)
                .unwrap();
            let mut buffered = vec![0; length];
            let mut through_buffer = block_reader(&bytes);
            through_buffer.seek(SeekFrom::Start(offset)).unwrap();
            through_buffer.read_exact(&mut buffered).unwrap();
            let start = offset as usize;
            assert_eq!(
                (&positioned[..], &buffered[..]),
                (&bytes[start..start + length], &bytes[start..start + length]),
                "{offset}+{length}"
            );
        }
    }

    #[test]
    fn a_read_of_a_buffer_or_more_reaches_the_source_once() {
        let bytes = source();
        let reads: Vec<usize> = [
            (0u64, 4096usize),
            (4096, 40960),
            (12345, 9876),
            (3, 4095),
            (8192, 100),
        ]
        .into_iter()
        .map(|(offset, length)| {
            let mut reader = block_reader(&bytes);
            reader.read_exact_at(offset, &mut vec![0; length]).unwrap();
            reader.inner.reads
        })
        .collect();
        // Shorter reads go through the buffer: a block per refill.
        assert_eq!(reads, [1, 1, 1, 2, 1]);
    }

    #[test]
    fn reads_and_relative_seeks_continue_after_a_positioned_read() {
        let bytes = source();
        let mut reader = block_reader(&bytes);
        reader.read_exact_at(5000, &mut vec![0; 10000]).unwrap();
        assert_eq!(reader.stream_position().unwrap(), 15000);
        // Back into the bytes the buffer holds, then on past its end.
        assert_eq!(reader.seek(SeekFrom::Current(-1000)).unwrap(), 14000);
        let mut next = vec![0; 1300];
        reader.read_exact(&mut next).unwrap();
        assert_eq!(next, bytes[14000..15300]);

        let mut reader = block_reader(&bytes);
        reader.read_exact_at(5000, &mut vec![0; 10000]).unwrap();
        let mut next = vec![0; 300];
        reader.read_exact(&mut next).unwrap();
        assert_eq!(next, bytes[15000..15300]);
    }

    #[test]
    fn a_positioned_read_past_the_end_fails() {
        let bytes = source();
        for (offset, length) in [(60000u64, 8192usize), (65000, 1000), (65536, 4096)] {
            let error = block_reader(&bytes)
                .read_exact_at(offset, &mut vec![0; length])
                .unwrap_err();
            assert_eq!(
                error.kind(),
                std::io::ErrorKind::UnexpectedEof,
                "{offset}+{length}"
            );
        }
    }
}
