//! Authenticated, Python v1 compatible envelopes. Only ciphertext goes to Git.
use crate::i18n::tr;
use anyhow::{Context, Result, anyhow, bail, ensure};
use ring::{
    aead, hmac,
    rand::{SecureRandom, SystemRandom},
};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
};
use zeroize::Zeroizing;

const HEADER: &[u8] = b"CHAT\x01";
pub const MAX: usize = 128 << 20;
pub const MARKER: &[u8] = br#"{"format":"ai-chat-sync/1"}"#;

pub fn random<const N: usize>() -> Result<[u8; N]> {
    let mut bytes = [0; N];
    SystemRandom::new().fill(&mut bytes).map_err(|_| {
        anyhow!(tr(
            "系统随机数不可用",
            "The system random number generator is unavailable."
        ))
    })?;
    Ok(bytes)
}

// On Unix the master key is a private file. Do not continue if a restore,
// permissive mount or manual edit has made it accessible to other accounts.
#[cfg(unix)]
pub(crate) fn private_root(root: &Path) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    let info = fs::symlink_metadata(root).context(tr(
        "需要先执行 init",
        "Run init first to create the local archive.",
    ))?;
    ensure!(
        info.is_dir() && info.mode() & 0o077 == 0,
        tr(
            "资料目录必须是仅当前用户可访问的目录，请检查目录并设置权限为 700",
            "Only the current user may access the archive directory. Check the directory and set permissions to 700."
        )
    );
    Ok(())
}

#[cfg(unix)]
fn private_file(info: &fs::Metadata) -> Result<()> {
    use std::os::unix::fs::MetadataExt;
    ensure!(
        info.is_file() && info.nlink() == 1 && info.mode() & 0o077 == 0,
        tr(
            "请使用支持私有文件权限的目录，密钥必须为无链接的普通文件，权限应为 600",
            "Use storage that supports private file permissions. The key must be a regular file with no links and permissions set to 600."
        )
    );
    Ok(())
}

pub(crate) fn read_raw_key(path: &Path) -> Result<Zeroizing<Vec<u8>>> {
    use std::io::Read;
    let info = fs::symlink_metadata(path)?;
    ensure!(
        info.is_file() && info.len() == 32,
        tr("无效的恢复密钥", "Invalid recovery key.")
    );
    let mut file = fs::File::open(path)?;
    let mut key = Zeroizing::new(vec![0; 32]);
    file.read_exact(&mut key)?;
    ensure!(
        file.read(&mut [0_u8])? == 0,
        tr("无效的恢复密钥", "Invalid recovery key.")
    );
    Ok(key)
}
pub fn create(path: &Path, data: &[u8]) -> Result<()> {
    let mut opts = OpenOptions::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.create_new(true).write(true).open(path).context(tr(
        "无法新建文件，请检查目录及同名文件",
        "Cannot create the file. Check the directory and whether the file already exists.",
    ))?;
    #[cfg(unix)]
    private_file(&f.metadata()?)?;
    f.write_all(data)?;
    f.sync_all()?;
    Ok(())
}

#[cfg(windows)]
pub fn protect(input: &[u8], decrypt: bool) -> Result<Zeroizing<Vec<u8>>> {
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{Foundation::LocalFree, Security::Cryptography::*};
    let src = CRYPT_INTEGER_BLOB {
        cbData: input.len().try_into()?,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut out = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: null_mut(),
    };
    // SAFETY: buffers outlive each synchronous call. DPAPI allocates the result with LocalAlloc.
    unsafe {
        let ok = if decrypt {
            CryptUnprotectData(
                &src,
                null_mut(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        } else {
            CryptProtectData(
                &src,
                null(),
                null(),
                null(),
                null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        ensure!(
            ok != 0 && !out.pbData.is_null(),
            tr(
                "Windows DPAPI 无法访问密钥，请用创建密钥的账户运行",
                "Windows DPAPI cannot access the key. Sign in with the Windows account that created it."
            )
        );
        let buf = std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize);
        let bytes = Zeroizing::new(buf.to_vec());
        zeroize::Zeroize::zeroize(buf);
        LocalFree(out.pbData.cast());
        Ok(bytes)
    }
}
#[cfg(not(windows))]
pub fn protect(input: &[u8], _: bool) -> Result<Zeroizing<Vec<u8>>> {
    Ok(Zeroizing::new(input.to_vec()))
}

pub struct Vault {
    aes: aead::LessSafeKey,
    index: hmac::Key,
}
impl Vault {
    pub fn from_key(key: &[u8]) -> Result<Self> {
        ensure!(
            key.len() == 32,
            tr("需要 32 字节恢复密钥", "The recovery key must be 32 bytes.")
        );
        let aes = aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, key)
                .map_err(|_| anyhow!(tr("密钥不可用", "The key is unavailable.")))?,
        );
        let derived = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, key), b"aichat/index/v1");
        Ok(Self {
            aes,
            index: hmac::Key::new(hmac::HMAC_SHA256, derived.as_ref()),
        })
    }
    pub fn load(root: &Path) -> Result<Self> {
        Self::from_key(&Self::key(root)?)
    }
    pub fn key(root: &Path) -> Result<Zeroizing<Vec<u8>>> {
        let path = root.join("vault.key");
        #[cfg(unix)]
        {
            private_root(root)?;
            private_file(&fs::symlink_metadata(&path).context(tr(
                "请先执行 init",
                "Run init first to create the local archive.",
            ))?)?;
            read_raw_key(&path)
        }
        #[cfg(not(unix))]
        protect(
            &fs::read(path).context(tr(
                "请先执行 init",
                "Run init first to create the local archive.",
            ))?,
            true,
        )
    }
    pub fn digest(&self, bytes: &[u8]) -> String {
        hex::encode(hmac::sign(&self.index, bytes).as_ref())
    }
    fn aad(path: &str) -> Vec<u8> {
        [HEADER, path.as_bytes()].concat()
    }
    pub fn wrap(&self, path: &str, mut buf: Vec<u8>) -> Result<Vec<u8>> {
        let nonce = random::<12>()?;
        self.aes
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(Self::aad(path)),
                &mut buf,
            )
            .map_err(|_| anyhow!(tr("加密失败", "Encryption failed.")))?;
        let n = buf.len();
        buf.resize(n + 17, 0);
        buf.copy_within(..n, 17);
        buf[..5].copy_from_slice(HEADER);
        buf[5..17].copy_from_slice(&nonce);
        Ok(buf)
    }
    pub fn unwrap<'a>(&self, path: &str, buf: &'a mut [u8]) -> Result<&'a [u8]> {
        if buf.len() < 33 || !buf.starts_with(HEADER) {
            bail!(tr("归档信封格式错误", "Invalid encrypted archive format."))
        }
        let nonce = aead::Nonce::try_assume_unique_for_key(&buf[5..17])
            .map_err(|_| anyhow!(tr("无效归档", "Invalid archive.")))?;
        Ok(self
            .aes
            .open_in_place(nonce, aead::Aad::from(Self::aad(path)), &mut buf[17..])
            .map_err(|_| {
                anyhow!(tr(
                    "密钥不符或归档损坏，已停止处理",
                    "The key does not match or the archive is damaged. Processing has stopped."
                ))
            })?)
    }
    pub fn seal(&self, path: &str, data: &[u8]) -> Result<Vec<u8>> {
        ensure!(
            data.len() <= MAX,
            tr("会话超出 128 MiB", "The conversation exceeds 128 MiB.")
        );
        self.wrap(path, zstd::bulk::compress(data, 1)?)
    }
    pub fn open(&self, path: &str, mut data: Vec<u8>) -> Result<Vec<u8>> {
        let frame = self.unwrap(path, &mut data)?;
        let len = zstd::zstd_safe::get_frame_content_size(frame)
            .ok()
            .flatten()
            .context(tr(
                "缺少压缩长度",
                "The compressed data has no size information.",
            ))?;
        ensure!(
            len <= MAX as u64,
            tr("解压超限", "Decompressed data exceeds the size limit.")
        );
        Ok(zstd::bulk::decompress(frame, len as usize)?)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn envelope_roundtrip() -> Result<()> {
        let v = Vault::from_key(&random::<32>()?)?;
        let x = v.seal("x", MARKER)?;
        assert_ne!(x, v.seal("x", MARKER)?);
        assert!(v.open("y", x.clone()).is_err());
        assert_eq!(v.open("x", x)?, MARKER);
        let key = random::<32>()?;
        assert_eq!(&**protect(&protect(&key, false)?, true)?, &key);
        Ok(())
    }
}
