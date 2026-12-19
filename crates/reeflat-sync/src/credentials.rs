use reeflat_contract::Fault;
use reeflat_core::workspace;
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    },
    core::PCWSTR,
};
pub struct WindowsCredentials;
impl workspace::SecretProtector for WindowsCredentials {
    fn kind(&self) -> &str {
        "windows-dpapi"
    }
    fn protect(&self, scope: &str, plain: &[u8]) -> workspace::Result<Vec<u8>> {
        windows_credentials(plain, scope.as_bytes(), true)
            .map_err(|_| workspace::Error("capability_unavailable"))
    }
    fn unprotect(&self, scope: &str, sealed: &[u8]) -> workspace::Result<Vec<u8>> {
        windows_credentials(sealed, scope.as_bytes(), false)
            .map_err(|_| workspace::Error("capability_unavailable"))
    }
}
fn windows_credentials(input: &[u8], scope: &[u8], protect: bool) -> Result<Vec<u8>, Fault> {
    fn blob(value: &[u8]) -> Result<CRYPT_INTEGER_BLOB, Fault> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: value.len().try_into().map_err(|_| Fault::Invalid)?,
            pbData: value.as_ptr().cast_mut(),
        })
    }
    let input = blob(input)?;
    let entropy = blob(scope)?;
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        if protect {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                Some(&entropy),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                None,
                Some(&entropy),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        }
        .map_err(|_| Fault::Integrity)?;
        let bytes = std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = bytes.to_vec();
        bytes.fill(0);
        let _ = LocalFree(Some(HLOCAL(output.pbData.cast())));
        Ok(result)
    }
}
