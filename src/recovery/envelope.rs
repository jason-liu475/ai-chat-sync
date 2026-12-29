//! The wire version fixes all KDF costs. No untrusted file can select them.
use crate::vault::{MARKER, Vault, random};
use anyhow::{Result, anyhow, ensure};
use argon2::{Algorithm, Argon2, Params, Version};
use ring::aead::{self, Aad, LessSafeKey, Nonce, UnboundKey};
use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

const MAGIC: &[u8; 8] = b"ACS-KEY\x01";
const PREFIX: usize = 8 + 16 + 12;
const LENGTH: usize = PREFIX + 32 + 16;
const INVALID: &str = "恢复密码不正确，或备份与该仓库不匹配。本机资料未更改。";

pub(super) fn validate(password: &str) -> Result<()> {
    ensure!(
        password.chars().count() >= 15
            && password.len() <= 256
            && password.trim() == password
            && !password.chars().any(char::is_control)
            && password.chars().any(|c| !password.starts_with(c)),
        "请使用至少 15 个字符、最多 256 字节的独立恢复密码，不能只用同一字符或带首尾空格。"
    );
    Ok(())
}

fn wrapping_key(password: &str, salt: &[u8]) -> Result<LessSafeKey> {
    // RFC 9106 §7.4, second profile. Only setting and restoring require this work.
    let params = Params::new(65536, 3, 4, Some(32)).map_err(|_| anyhow!("密码参数无效"))?;
    let mut material = Zeroizing::new([0u8; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(password.as_bytes(), salt, &mut *material)
        .map_err(|_| anyhow!("无法生成恢复密钥，请检查本机可用内存。"))?;
    Ok(LessSafeKey::new(
        UnboundKey::new(&aead::AES_256_GCM, &*material)
            .map_err(|_| anyhow!("无法初始化密钥加密"))?,
    ))
}

fn binding(prefix: &[u8], marker: &[u8]) -> Aad<Vec<u8>> {
    // The immutable ciphertext of vault.bin identifies the archive independently
    // of whether the client is using an SSH or an HTTPS clone URL.
    Aad::from([prefix, &Sha256::digest(marker)].concat())
}

pub(super) fn check_marker(key: &[u8], marker: &[u8]) -> Result<()> {
    ensure!(
        marker.len() <= 1024
            && Vault::from_key(key)?
                .open("vault.bin", marker.to_vec())
                .is_ok_and(|m| m == MARKER),
        "恢复密钥与会话仓库不匹配，操作已停止。"
    );
    Ok(())
}

pub(super) fn check_format(bytes: &[u8]) -> Result<()> {
    ensure!(
        bytes.len() == LENGTH && bytes.starts_with(MAGIC),
        "此仓库的恢复文件格式无效或需要更新版本的软件。"
    );
    Ok(())
}

pub(super) fn seal(password: &str, key: &[u8], marker: &[u8]) -> Result<Vec<u8>> {
    validate(password)?;
    check_marker(key, marker)?;
    let salt = random::<16>()?;
    let nonce = random::<12>()?;
    let mut file = [MAGIC.as_slice(), &salt, &nonce].concat();
    let mut buf = Zeroizing::new(Vec::with_capacity(48));
    buf.extend_from_slice(key);
    wrapping_key(password, &salt)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            binding(&file, marker),
            &mut *buf,
        )
        .map_err(|_| anyhow!("无法加密恢复密钥。"))?;
    file.extend_from_slice(&buf);
    Ok(file)
}

pub(super) fn open(password: &str, file: &[u8], marker: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    check_format(file)?;
    let key = wrapping_key(password, &file[8..24])?;
    let nonce =
        Nonce::try_assume_unique_for_key(&file[24..PREFIX]).map_err(|_| anyhow!(INVALID))?;
    let mut buf = Zeroizing::new(file[PREFIX..].to_vec());
    key.open_in_place(nonce, binding(&file[..PREFIX], marker), &mut buf)
        .map_err(|_| anyhow!(INVALID))?;
    buf.truncate(32);
    check_marker(&buf, marker)?;
    Ok(buf)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn passwords_and_input_limits() {
        for invalid in [
            "",
            "123",
            "aaaaaaaaaaaaaaa",
            " leading-space-passphrase",
            &"长".repeat(90),
        ] {
            assert!(validate(invalid).is_err());
        }
        for size in [0, PREFIX, LENGTH - 1, LENGTH + 1, 1024] {
            assert!(open("ignored", &vec![0; size], b"").is_err());
        }
    }

    #[test]
    fn roundtrip_requires_password_and_matching_archive() -> Result<()> {
        let pw = "合成的恢复测试短语-测试用-015";
        let raw = random::<32>()?;
        let vault = Vault::from_key(&raw)?;
        let marker = vault.seal("vault.bin", MARKER)?;
        let mut bytes = seal(pw, &raw, &marker)?;
        assert_eq!(bytes.len(), LENGTH);
        assert!(!bytes.windows(32).any(|s| s == raw));
        assert_eq!(open(pw, &bytes, &marker)?.as_slice(), raw);
        assert!(open("incorrect-password-only", &bytes, &marker).is_err());
        assert!(open(pw, &bytes, &vault.seal("vault.bin", MARKER)?).is_err());
        bytes[LENGTH - 1] ^= 1;
        assert!(open(pw, &bytes, &marker).is_err());
        Ok(())
    }
}
