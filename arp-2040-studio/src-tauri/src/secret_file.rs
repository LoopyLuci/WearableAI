//! Secrets at rest. On Windows the bytes are sealed with DPAPI (`CryptProtectData`), so only the same Windows
//! user on the same machine can read them. Other platforms have no OS keystore dependency in this build, so they
//! fall back to an owner-only (0600) file; the blob's first byte records which one wrote it.

use std::path::Path;

const TAG_PLAIN: u8 = 0;
const TAG_DPAPI: u8 = 1;

#[cfg(windows)]
fn dpapi(input: &[u8], protect: bool) -> Result<Vec<u8>, String> {
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Cryptography::{
        CryptProtectData, CryptUnprotectData, CRYPTPROTECT_UI_FORBIDDEN, CRYPT_INTEGER_BLOB,
    };
    const ENTROPY: &[u8] = b"arp2040-studio-secret-v1";
    let source = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr() as *mut u8,
    };
    let entropy = CRYPT_INTEGER_BLOB {
        cbData: ENTROPY.len() as u32,
        pbData: ENTROPY.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: std::ptr::null_mut(),
    };
    // SAFETY: the blobs point at live slices for the whole call; the output buffer is copied and freed with LocalFree.
    let ok = unsafe {
        if protect {
            CryptProtectData(
                &source,
                std::ptr::null(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptUnprotectData(
                &source,
                std::ptr::null_mut(),
                &entropy,
                std::ptr::null(),
                std::ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        }
    };
    if ok == 0 || out.pbData.is_null() {
        return Err("Windows could not seal or unseal the stored secret for this user.".to_owned());
    }
    let bytes = unsafe { std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec() };
    unsafe { LocalFree(out.pbData as _) };
    Ok(bytes)
}

pub fn seal(plain: &[u8]) -> Result<Vec<u8>, String> {
    #[cfg(windows)]
    {
        let mut blob = vec![TAG_DPAPI];
        blob.extend(dpapi(plain, true)?);
        Ok(blob)
    }
    #[cfg(not(windows))]
    {
        let mut blob = vec![TAG_PLAIN];
        blob.extend_from_slice(plain);
        Ok(blob)
    }
}

pub fn open(blob: &[u8]) -> Result<Vec<u8>, String> {
    match blob.split_first() {
        #[cfg(windows)]
        Some((&TAG_DPAPI, rest)) => dpapi(rest, false),
        #[cfg(not(windows))]
        Some((&TAG_DPAPI, _)) => {
            Err("This secret was sealed by Windows and cannot be opened here.".to_owned())
        }
        Some((&TAG_PLAIN, rest)) => Ok(rest.to_vec()),
        _ => Err("The stored secret is damaged.".to_owned()),
    }
}

fn write_private(path: &Path, bytes: &[u8]) -> Result<(), String> {
    let temp = path.with_extension("tmp");
    std::fs::write(&temp, bytes).map_err(|e| format!("Could not save {}: {e}", path.display()))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600));
    }
    std::fs::rename(&temp, path).map_err(|e| format!("Could not save {}: {e}", path.display()))
}

pub fn write_secret(path: &Path, plain: &[u8]) -> Result<(), String> {
    write_private(path, &seal(plain)?)
}

/// Read a sealed secret. If only the old plaintext file exists, seal it into `path` and delete the plaintext.
pub fn read_secret(path: &Path, legacy_plain: &Path) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(path) {
        Ok(blob) => return open(&blob).map(Some),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(format!("Could not read {}: {e}", path.display())),
    }
    match std::fs::read(legacy_plain) {
        Ok(plain) => {
            write_secret(path, &plain)?;
            std::fs::remove_file(legacy_plain)
                .map_err(|e| format!("Could not remove the old plaintext file: {e}"))?;
            Ok(Some(plain))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("Could not read {}: {e}", legacy_plain.display())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seal_round_trips_and_hides_the_plaintext_on_windows() {
        let secret = b"0123456789abcdef-secret-key-material".to_vec();
        let blob = seal(&secret).unwrap();
        assert_eq!(open(&blob).unwrap(), secret);
        #[cfg(windows)]
        assert!(!blob.windows(secret.len()).any(|w| w == secret.as_slice()));
        assert!(open(&[]).is_err());
        assert!(open(&[9, 1, 2]).is_err());
    }

    #[test]
    fn migrates_and_deletes_the_plaintext_file() {
        let dir = std::env::temp_dir().join(format!("arp2040-secret-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (new, old) = (dir.join("a.sealed"), dir.join("a.json"));
        assert_eq!(read_secret(&new, &old).unwrap(), None);
        std::fs::write(&old, b"{\"private_key\":\"aa\"}").unwrap();
        assert_eq!(
            read_secret(&new, &old).unwrap().unwrap(),
            b"{\"private_key\":\"aa\"}"
        );
        assert!(!old.exists() && new.exists());
        assert!(!std::fs::read(&new)
            .unwrap()
            .windows(11)
            .any(|w| w == b"private_key"));
        assert_eq!(
            read_secret(&new, &old).unwrap().unwrap(),
            b"{\"private_key\":\"aa\"}"
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
