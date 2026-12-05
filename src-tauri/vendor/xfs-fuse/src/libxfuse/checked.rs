//! Checked big-endian metadata access and CRC32C validation.
use super::compat::EIO;

pub(crate) fn bytes(data: &[u8], offset: usize, length: usize) -> Result<&[u8], i32> {
    data.get(offset..offset.checked_add(length).ok_or(EIO)?)
        .ok_or(EIO)
}
pub(crate) fn u16be(data: &[u8], offset: usize) -> Result<u16, i32> {
    Ok(u16::from_be_bytes(
        bytes(data, offset, 2)?.try_into().map_err(|_| EIO)?,
    ))
}
pub(crate) fn u32be(data: &[u8], offset: usize) -> Result<u32, i32> {
    Ok(u32::from_be_bytes(
        bytes(data, offset, 4)?.try_into().map_err(|_| EIO)?,
    ))
}
pub(crate) fn u64be(data: &[u8], offset: usize) -> Result<u64, i32> {
    Ok(u64::from_be_bytes(
        bytes(data, offset, 8)?.try_into().map_err(|_| EIO)?,
    ))
}
/// Checks the CRC32C stored little-endian at `offset`: the checksum of the
/// whole block with that field read as zero. Every inode and metadata block
/// of a V5 volume is checked, so this uses the CPU's CRC32C instruction where
/// there is one (`crc32c` falls back to tables elsewhere).
pub(crate) fn crc(data: &[u8], offset: usize) -> Result<(), i32> {
    let expected = u32::from_le_bytes(bytes(data, offset, 4)?.try_into().map_err(|_| EIO)?);
    let head = crc32c::crc32c(bytes(data, 0, offset)?);
    let field = crc32c::crc32c_append(head, &[0; 4]);
    let whole = crc32c::crc32c_append(field, data.get(offset + 4..).ok_or(EIO)?);
    if whole != expected {
        return Err(EIO);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_matches_the_reference_castagnoli_checksum() {
        let reference = crc::Crc::<u32>::new(&crc::CRC_32_ISCSI);
        for length in [8usize, 100, 512, 4096] {
            let mut block: Vec<u8> = (0..length).map(|index| (index * 31 % 251) as u8).collect();
            for offset in [0, 4, length / 2, length - 4] {
                block[offset..offset + 4].fill(0);
                let checksum = reference.checksum(&block);
                block[offset..offset + 4].copy_from_slice(&checksum.to_le_bytes());
                assert_eq!(
                    crc(&block, offset),
                    Ok(()),
                    "{length} bytes, field at {offset}"
                );
                block[length / 3] ^= 1;
                assert_eq!(
                    crc(&block, offset),
                    Err(EIO),
                    "{length} bytes, field at {offset}"
                );
                block[length / 3] ^= 1;
            }
        }
        assert_eq!(crc(&[0; 6], 4), Err(EIO));
    }
}
