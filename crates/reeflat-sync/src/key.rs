use super::*;
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
pub struct VolumeKey(LessSafeKey);
const INVALID: Error = Error("capability_unavailable");
impl VolumeKey {
    pub fn read(path: &Path) -> Result<Self> {
        if !path.is_absolute()
            || !path.symlink_metadata()?.is_file()
            || path.metadata()?.len() != 32
        {
            return Err(INVALID);
        }
        let mut bytes = std::fs::read(path)?;
        let key = UnboundKey::new(&AES_256_GCM, &bytes);
        bytes.fill(0);
        Ok(Self(LessSafeKey::new(key.map_err(|_| INVALID)?)))
    }
}
impl SecretProtector for VolumeKey {
    fn kind(&self) -> &str {
        "aes256-gcm"
    }
    fn protect(&self, scope: &str, plain: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0u8; 12];
        getrandom::fill(&mut nonce).map_err(|_| INVALID)?;
        let mut sealed = plain.to_vec();
        self.0
            .seal_in_place_append_tag(
                Nonce::assume_unique_for_key(nonce),
                Aad::from(scope.as_bytes()),
                &mut sealed,
            )
            .map_err(|_| INVALID)?;
        Ok([nonce.as_slice(), &sealed].concat())
    }
    fn unprotect(&self, scope: &str, sealed: &[u8]) -> Result<Vec<u8>> {
        let (nonce, cipher) = sealed.split_at_checked(12).ok_or(INVALID)?;
        let mut buffer = cipher.to_vec();
        Ok(self
            .0
            .open_in_place(
                Nonce::try_assume_unique_for_key(nonce).map_err(|_| INVALID)?,
                Aad::from(scope.as_bytes()),
                &mut buffer,
            )
            .map_err(|_| INVALID)?
            .to_vec())
    }
}
