use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use reeflat_contract::{
    Fault,
    account::{Access, AccountSummary, GrantHistory, ISSUER, KeySet, Profile, SYNC_CAPABILITY},
    now_ms, ordered_id,
};
use reeflat_core::account::{Authorization, Binding, KeyHistory, timestamp};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use serde_json::json;
use std::{
    fs::{self, File},
    io::{Read, Write},
    path::PathBuf,
    time::Duration,
};
use ureq::{
    Agent,
    tls::{RootCerts, TlsConfig, TlsProvider},
};
use windows::{
    Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    },
    core::PCWSTR,
};

#[cfg(test)]
mod tests;

use reeflat_core::workspace::{
    self,
    catalog::{AccountRequest, AccountResponse, AccountTransport},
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
pub struct AccountHttp {
    agent: Agent,
    #[cfg(test)]
    loopback: Option<String>,
}
impl Default for AccountHttp {
    fn default() -> Self {
        Self {
            agent: transport(),
            #[cfg(test)]
            loopback: None,
        }
    }
}
impl AccountTransport for AccountHttp {
    fn send(&self, request: AccountRequest<'_>) -> std::io::Result<AccountResponse> {
        let origin = format!("https://{ISSUER}");
        #[cfg(test)]
        let origin = self.loopback.as_ref().unwrap_or(&origin);
        let url = format!("{origin}{}", request.path);
        let mut builder = ureq::http::Request::builder()
            .uri(url)
            .method(if request.body.is_some() {
                "POST"
            } else {
                "GET"
            })
            .header("Accept", "application/json");
        if !request.access.is_empty() {
            builder = builder.header("Authorization", format!("Bearer {}", request.access))
        }
        if let Some(header) = request.installation {
            builder = builder.header("X-Reeflat-Installation", header)
        }
        if request.body.is_some_and(|v| !v.is_empty()) {
            builder = builder.header("Content-Type", "application/json; charset=utf-8")
        }
        let outbound = builder
            .body(request.body.unwrap_or_default())
            .map_err(std::io::Error::other)?;
        let outbound = self
            .agent
            .configure_request(outbound)
            .http_status_as_error(false)
            .timeout_global(Some(request.timeout))
            .build();
        let response = self.agent.run(outbound).map_err(std::io::Error::other)?;
        let status = response.status().as_u16();
        let headers = response.headers();
        let retry_after = headers
            .get("Retry-After")
            .and_then(|v| v.to_str().ok()?.parse().ok());
        if !headers
            .get("Content-Type")
            .and_then(|v| v.to_str().ok()?.split(';').next())
            .is_some_and(|v| v.trim().eq_ignore_ascii_case("application/json"))
        {
            return Ok(AccountResponse {
                status,
                bytes: vec![],
                retry_after: None,
            });
        }
        let bytes = response
            .into_body()
            .into_with_config()
            .limit(1 << 20)
            .read_to_vec()
            .map_err(std::io::Error::other)?;
        Ok(AccountResponse {
            status,
            bytes,
            retry_after,
        })
    }
}

pub fn transport() -> Agent {
    Agent::config_builder()
        .proxy(None)
        .max_redirects(0)
        .timeout_global(Some(Duration::from_secs(30)))
        .tls_config(
            TlsConfig::builder()
                .root_certs(RootCerts::PlatformVerifier)
                .provider(TlsProvider::NativeTls)
                .build(),
        )
        .build()
        .into()
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Login {
    email: String,
    password: String,
    installation_key: Option<String>,
    device_id: String,
    data_space_id: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct LoginReply {
    account: Profile,
    entitlements: Vec<String>,
    access_token: String,
    refresh_token: String,
    access_expires_at: String,
    refresh_expires_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Proof {
    token: String,
    capability: String,
    issued_at: String,
}

#[derive(Serialize, Deserialize)]
struct Session {
    authorization: Authorization,
    access_token: String,
    refresh_token: String,
    access_expiry: i64,
    refresh_expiry: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct LocalAccount {
    session: Option<Session>,
    binding: Option<Binding>,
    keys: KeyHistory,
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

pub struct AccountStore {
    path: PathBuf,
    origin: String,
}

impl AccountStore {
    pub fn for_space(space_id: &str) -> Result<Self, Fault> {
        let folder = PathBuf::from(std::env::var_os("LOCALAPPDATA").ok_or(Fault::Storage)?)
            .join("Reeflat")
            .join("Accounts");
        let key = reeflat_contract::sha256(space_id.as_bytes())?;
        Ok(Self {
            path: folder.join(key),
            origin: format!("https://{ISSUER}/api/reeflat"),
        })
    }

    fn scope(&self) -> String {
        format!("{}:{}", self.origin, self.path.display())
    }

    fn read(&self) -> Result<LocalAccount, Fault> {
        if !self.path.try_exists().map_err(|_| Fault::Storage)? {
            return Ok(LocalAccount::default());
        }
        let mut ciphertext = Vec::new();
        File::open(&self.path)
            .and_then(|f| f.take(1024 * 1024).read_to_end(&mut ciphertext))
            .map_err(|_| Fault::Storage)?;
        let mut bytes = windows_credentials(&ciphertext, self.scope().as_bytes(), false)?;
        let result = serde_json::from_slice(&bytes).map_err(|_| Fault::Integrity);
        bytes.fill(0);
        result
    }

    fn write(&self, account: &LocalAccount) -> Result<(), Fault> {
        let mut bytes = serde_json::to_vec(account).map_err(|_| Fault::Storage)?;
        let protected = windows_credentials(&bytes, self.scope().as_bytes(), true);
        bytes.fill(0);
        let ciphertext = protected?;
        if ciphertext.len() >= 1024 * 1024 {
            return Err(Fault::Storage);
        }
        let staging = self.path.with_extension(ordered_id()?);
        fs::create_dir_all(self.path.parent().ok_or(Fault::Invalid)?)
            .map_err(|_| Fault::Storage)?;
        let mut file = File::create_new(&staging).map_err(|_| Fault::Storage)?;
        let result = file
            .write_all(&ciphertext)
            .and_then(|_| file.sync_all())
            .and_then(|_| {
                drop(file);
                fs::rename(&staging, &self.path)
            });
        if result.is_err() {
            let _ = fs::remove_file(staging);
        }
        result.map_err(|_| Fault::Storage)
    }

    pub fn summary(&self) -> AccountSummary {
        let Ok(account) = self.read() else {
            return AccountSummary {
                self_hosted_sync: Access::Rejected,
                ..Default::default()
            };
        };
        let (Some(session), Some(binding)) = (account.session, account.binding) else {
            return AccountSummary::default();
        };
        session
            .authorization
            .summary(&account.keys, &binding, now_ms() as i64 / 1000)
    }

    pub fn refresh_keys(&self) -> Result<(), Fault> {
        let mut account = self.read()?;
        let ring: KeySet = decode(
            transport()
                .get(format!("{}/entitlement-key", self.origin))
                .call(),
        )?;
        account.keys.rotate(ring)?;
        self.write(&account)
    }

    fn authenticated<T: DeserializeOwned>(
        &self,
        account: &mut LocalAccount,
        response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
    ) -> Result<T, Fault> {
        if matches!(response, Err(ureq::Error::StatusCode(401 | 403))) {
            account.session = None;
            self.write(account)?;
            return Err(Fault::Integrity);
        }
        decode(response)
    }

    pub fn login(&self, login: Login) -> Result<(), Fault> {
        if !Binding::valid_device(&login.device_id, &login.data_space_id) {
            return Err(Fault::Invalid);
        }
        let local = self.read()?;
        if local.binding.as_ref().is_some_and(|bound| {
            bound.device_id != login.device_id || bound.data_space_id != login.data_space_id
        }) {
            return Err(Fault::Conflict);
        }
        let agent = transport();
        let mut request = agent.post(format!("{}/login", self.origin));
        if let Some(key) = login.installation_key {
            if key.len() != 43
                || URL_SAFE_NO_PAD
                    .decode(&key)
                    .map_err(|_| Fault::Invalid)?
                    .len()
                    != 32
            {
                return Err(Fault::Invalid);
            }
            let installation = json!({"key":key,"displayName":"Reeflat","platform":"windows"});
            request = request.header(
                "x-reeflat-installation",
                URL_SAFE_NO_PAD.encode(installation.to_string()),
            );
        }
        let reply: LoginReply = decode(
            request.header("Content-Type", "application/json").send(
                json!({"email":login.email,"password":login.password})
                    .to_string()
                    .as_bytes(),
            ),
        )?;
        let binding = Binding {
            account_id: reply.account.account_id.clone(),
            device_id: login.device_id,
            data_space_id: login.data_space_id,
        };
        let now = now_ms() as i64 / 1000;
        let access_expiry = timestamp(&reply.access_expires_at)?;
        let refresh_expiry = timestamp(&reply.refresh_expires_at)?;
        if !binding.valid()
            || access_expiry <= now
            || refresh_expiry < access_expiry
            || reply.entitlements.len() > 128
            || [&reply.access_token, &reply.refresh_token]
                .iter()
                .any(|token| {
                    token.is_empty()
                        || token.len() > 4096
                        || !token.bytes().all(|b| b.is_ascii_graphic())
                })
        {
            return Err(Fault::Integrity);
        }
        self.refresh_keys()?;
        let mut account = self.read()?;
        let bearer = format!("Bearer {}", reply.access_token);
        let grants: GrantHistory = self.authenticated(
            &mut account,
            agent
                .get(format!("{}/account/grants", self.origin))
                .header("Authorization", &bearer)
                .call(),
        )?;
        if grants.account_id != binding.account_id {
            return Err(Fault::Integrity);
        }
        let mut authorization = Authorization {
            account: reply.account,
            entitlements: reply.entitlements,
            grants,
            binding,
            proof: None,
        };
        if authorization
            .entitlements
            .iter()
            .any(|name| name == SYNC_CAPABILITY)
        {
            let device = json!({
                "deviceId": authorization.binding.device_id,
                "dataSpaceId": authorization.binding.data_space_id
            });
            let response = agent
                .post(format!("{}/entitlements", self.origin))
                .header("Authorization", &bearer)
                .header("Content-Type", "application/json")
                .send(device.to_string().as_bytes());
            let proof: Proof = self.authenticated(&mut account, response)?;
            let claims = account
                .keys
                .verify(&proof.token, &authorization.binding, now)?;
            if claims.issued_at != timestamp(&proof.issued_at)?
                || proof.capability != claims.capability
            {
                return Err(Fault::Integrity);
            }
            authorization.proof = Some(proof.token);
        }
        account.binding = Some(authorization.binding.clone());
        account.session = Some(Session {
            authorization,
            access_token: reply.access_token,
            refresh_token: reply.refresh_token,
            access_expiry,
            refresh_expiry,
        });
        self.write(&account)
    }
}

fn decode<T: DeserializeOwned>(
    response: Result<ureq::http::Response<ureq::Body>, ureq::Error>,
) -> Result<T, Fault> {
    let mut reply = response.map_err(|_| Fault::Busy)?;
    if reply.status() != 200 {
        return Err(Fault::Invalid);
    }
    let bytes = reply
        .body_mut()
        .with_config()
        .limit(65536)
        .read_to_vec()
        .map_err(|_| Fault::Invalid)?;
    serde_json::from_slice(&bytes).map_err(|_| Fault::Invalid)
}
