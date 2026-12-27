/// Compute MD5 hash of a file (streaming, low memory usage).
pub(super) fn compute_file_md5(path: &std::path::Path) -> Result<String, String> {
    use std::io::Read;

    let file = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mut reader = std::io::BufReader::with_capacity(64 * 1024, file);
    let mut hasher = md5::Context::new();
    let mut buffer = [0u8; 64 * 1024];

    loop {
        let count = reader.read(&mut buffer).map_err(|e| e.to_string())?;
        if count == 0 {
            break;
        }
        hasher.consume(&buffer[..count]);
    }

    Ok(format!("{:x}", hasher.finalize()))
}
