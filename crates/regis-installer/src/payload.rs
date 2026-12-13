use flate2::read::ZlibDecoder;
use std::io::Read;

const PAYLOAD_MAGIC: &[u8; 8] = b"RGISPK01";
const EMBEDDED_PAYLOAD: &[u8] = include_bytes!(concat!(env!("OUT_DIR"), "/payload.bin"));

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PayloadEntry {
    pub name: String,
    pub data: Vec<u8>,
}

pub fn unpack_embedded() -> Result<Vec<PayloadEntry>, String> {
    unpack_bytes(EMBEDDED_PAYLOAD)
}

pub fn unpack_bytes(compressed: &[u8]) -> Result<Vec<PayloadEntry>, String> {
    let mut decoder = ZlibDecoder::new(compressed);
    let mut magic = [0u8; 8];
    decoder
        .read_exact(&mut magic)
        .map_err(|e| format!("读取安装包载荷头失败: {e}"))?;
    if &magic != PAYLOAD_MAGIC {
        return Err("安装包载荷格式无效".to_string());
    }

    let mut count_buf = [0u8; 4];
    decoder
        .read_exact(&mut count_buf)
        .map_err(|e| format!("读取安装包文件数量失败: {e}"))?;
    let count = u32::from_le_bytes(count_buf) as usize;
    let mut entries = Vec::with_capacity(count);

    for _ in 0..count {
        let mut name_len_buf = [0u8; 2];
        decoder
            .read_exact(&mut name_len_buf)
            .map_err(|e| format!("读取载荷文件名长度失败: {e}"))?;
        let name_len = u16::from_le_bytes(name_len_buf) as usize;
        let mut name_bytes = vec![0u8; name_len];
        decoder
            .read_exact(&mut name_bytes)
            .map_err(|e| format!("读取载荷文件名失败: {e}"))?;
        let name = String::from_utf8(name_bytes).map_err(|e| format!("载荷文件名编码无效: {e}"))?;
        if name.is_empty() || name.contains('/') || name.contains('\\') || name.contains("..") {
            return Err(format!("载荷文件名不安全: {name}"));
        }

        let mut data_len_buf = [0u8; 8];
        decoder
            .read_exact(&mut data_len_buf)
            .map_err(|e| format!("读取载荷数据长度失败: {e}"))?;
        let data_len = usize::try_from(u64::from_le_bytes(data_len_buf))
            .map_err(|_| format!("载荷文件过大: {name}"))?;
        let mut data = vec![0u8; data_len];
        decoder
            .read_exact(&mut data)
            .map_err(|e| format!("解压载荷文件 {name} 失败: {e}"))?;

        entries.push(PayloadEntry { name, data });
    }

    Ok(entries)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn embedded_payload_unpacks_expected_files() {
        let entries = unpack_embedded().expect("unpack embedded payload");
        let names: Vec<&str> = entries.iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            vec!["regis.exe", "regis.com", "LICENSE", "README.md"]
        );
        assert!(entries.iter().all(|e| !e.data.is_empty()));
    }
}
