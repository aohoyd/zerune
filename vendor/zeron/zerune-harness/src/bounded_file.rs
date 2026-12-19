use std::io::Read;
use std::path::Path;

pub fn read(path: &Path, max: u64) -> std::io::Result<Vec<u8>> {
    let (file, len) = open(path, max)?;
    let mut bytes = Vec::with_capacity(len.min(usize::MAX as u64) as usize);
    file.take(max.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(too_large());
    }
    Ok(bytes)
}

/// Opens `path` as a regular file no larger than `max` bytes, reads up to
/// `header_len` initial bytes, and invokes `classify(&head)` to decide whether
/// the rest of the file should be read into memory.
///
/// Returns `Ok(None)` when `classify` returns `None`, without reading the rest
/// of the file. Re-checks `max` while reading so a file that grows after `open`
/// still fails with [`std::io::ErrorKind::FileTooLarge`].
pub fn read_if_header<T>(
    path: &Path,
    max: u64,
    header_len: usize,
    classify: impl FnOnce(&[u8]) -> Option<T>,
) -> std::io::Result<Option<(T, Vec<u8>)>> {
    let (mut file, len) = open(path, max)?;
    let probe_len = header_len.min(max.min(usize::MAX as u64) as usize);
    let mut head = Vec::with_capacity(probe_len.min(len.min(usize::MAX as u64) as usize));
    (&mut file).take(probe_len as u64).read_to_end(&mut head)?;
    let Some(tag) = classify(&head) else {
        return Ok(None);
    };
    let mut bytes = Vec::with_capacity((len.min(usize::MAX as u64) as usize).max(head.len()));
    bytes.extend_from_slice(&head);
    let remaining = max.saturating_sub(bytes.len() as u64);
    file.take(remaining.saturating_add(1))
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max {
        return Err(too_large());
    }
    Ok(Some((tag, bytes)))
}

pub fn read_to_string(path: &Path, max: u64) -> std::io::Result<String> {
    String::from_utf8(read(path, max)?)
        .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
}

pub fn open(path: &Path, max: u64) -> std::io::Result<(std::fs::File, u64)> {
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }
    if meta.len() > max {
        return Err(too_large());
    }
    Ok((file, meta.len()))
}

fn too_large() -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::FileTooLarge, "file too large")
}
