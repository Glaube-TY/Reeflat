use super::*;
use reeflat_core::workspace::ApplicationSettings;
use serde_json::{Value, json};
use std::{
    mem::ManuallyDrop,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::Path,
    sync::{Mutex, mpsc::SyncSender},
    time::Duration,
};
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::DateTime,
    UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
    Win32::{
        Foundation::{CLASS_E_NOAGGREGATION, E_ACCESSDENIED, E_FAIL, ERROR_NOT_FOUND},
        Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_AppUserModel_ToastActivatorCLSID},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance,
                CoInitializeEx, CoRegisterClassObject, CoRevokeClassObject, CoTaskMemFree,
                CoUninitialize, IClassFactory, IClassFactory_Impl, IPersistFile,
                REGCLS_MULTIPLEUSE,
                StructuredStorage::{
                    InitPropVariantFromCLSID, PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0,
                    PROPVARIANT_0_0_0, PropVariantClear,
                },
            },
            DataExchange::COPYDATASTRUCT,
            Registry::{
                HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ,
                RegCloseKey, RegCreateKeyExW, RegSetValueExW,
            },
            Variant::VT_LPWSTR,
            WinRT::{RO_INIT_MULTITHREADED, RoInitialize, RoUninitialize},
        },
        UI::{
            Notifications::{
                INotificationActivationCallback, INotificationActivationCallback_Impl,
                NOTIFICATION_USER_INPUT_DATA,
            },
            Shell::{
                FOLDERID_Programs, IShellLinkW, KF_FLAG_DEFAULT, PropertiesSystem::IPropertyStore,
                SHCNE_CREATE, SHCNF_FLUSH, SHCNF_PATHW, SHChangeNotify, SHGetKnownFolderPath,
                SHStrDupW, ShellLink,
            },
        },
    },
    core::{BOOL, GUID, HSTRING, IUnknown, Interface, PCWSTR, Ref, implement},
};

pub(super) struct Identity {
    app: &'static str,
    pub(super) name: &'static str,
    class: GUID,
}
impl Identity {
    pub fn for_executable(path: &Path) -> Option<Self> {
        let name = path.file_stem()?;
        if name.eq_ignore_ascii_case("ReeflatDev") {
            Some(Self {
                app: "app.reeflat.desktop.dev",
                name: "Reeflat Dev",
                class: GUID::from_u128(0x8b563d99_6f3f_45dc_a9b3_a2f005ce8c2c),
            })
        } else if name.eq_ignore_ascii_case("Reeflat") {
            Some(Self {
                app: "app.reeflat.desktop",
                name: "Reeflat",
                class: GUID::from_u128(0x40aacfe4_6d7b_46a8_9693_77d723fc5e66),
            })
        } else {
            None
        }
    }
}

fn registry_value(key: &str, name: &str, value: &str) -> windows::core::Result<()> {
    let mut opened = HKEY::default();
    let encoded: Vec<_> = value
        .encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect();
    unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &HSTRING::from(key),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_SET_VALUE,
            None,
            &mut opened,
            None,
        )
        .ok()?;
        let result = RegSetValueExW(
            opened,
            &HSTRING::from(name),
            Some(0),
            REG_SZ,
            Some(&encoded),
        );
        let _ = RegCloseKey(opened);
        result.ok()
    }
}

pub(super) fn register(identity: &Identity, executable: &Path) -> windows::core::Result<()> {
    let class = format!("{{{:?}}}", identity.class);
    let app_key = format!(r"Software\Classes\AppUserModelId\{}", identity.app);
    let server_key = format!(r"Software\Classes\CLSID\{class}\LocalServer32");
    let command = format!("\"{}\" --notification-server", executable.display());
    let existing_activator = registry_text(HKEY_CURRENT_USER, &app_key, "CustomActivator");
    let existing_server = registry_text(HKEY_CURRENT_USER, &server_key, "");
    if existing_activator
        .as_ref()
        .is_some_and(|value| !value.eq_ignore_ascii_case(&class))
        || existing_server
            .as_ref()
            .is_some_and(|value| !value.eq_ignore_ascii_case(&command))
    {
        return Err(E_ACCESSDENIED.into());
    }
    unsafe {
        let programs = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None)?;
        let folder = PathBuf::from(std::ffi::OsString::from_wide(programs.as_wide()));
        CoTaskMemFree(Some(programs.0.cast()));
        let shortcut = folder.join(format!("{} Notifications.lnk", identity.name));
        if let Ok(existing) = shortcut.symlink_metadata() {
            if existing.is_file()
                && !existing.is_symlink()
                && existing_server.is_some()
                && existing_activator.is_some()
            {
                return Ok(());
            }
            return Err(E_ACCESSDENIED.into());
        }
        let shortcut: Vec<_> = shortcut.as_os_str().encode_wide().chain([0]).collect();
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        let executable: Vec<_> = executable.as_os_str().encode_wide().chain([0]).collect();
        link.SetPath(PCWSTR(executable.as_ptr()))?;
        let properties: IPropertyStore = link.cast()?;
        let mut app = PROPVARIANT {
            Anonymous: PROPVARIANT_0 {
                Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                    vt: VT_LPWSTR,
                    Anonymous: PROPVARIANT_0_0_0 {
                        pwszVal: SHStrDupW(&HSTRING::from(identity.app))?,
                    },
                    ..Default::default()
                }),
            },
        };
        let assigned = properties.SetValue(&PKEY_AppUserModel_ID, &app);
        let _ = PropVariantClear(&mut app);
        assigned?;
        let mut activator = InitPropVariantFromCLSID(&identity.class)?;
        let assigned = properties.SetValue(&PKEY_AppUserModel_ToastActivatorCLSID, &activator);
        let _ = PropVariantClear(&mut activator);
        assigned?;
        properties.Commit()?;
        link.cast::<IPersistFile>()?
            .Save(PCWSTR(shortcut.as_ptr()), true)?;
        SHChangeNotify(
            SHCNE_CREATE,
            SHCNF_PATHW | SHCNF_FLUSH,
            Some(shortcut.as_ptr().cast()),
            None,
        );
    }
    registry_value(&server_key, "", &command)?;
    registry_value(&app_key, "DisplayName", identity.name)?;
    registry_value(&app_key, "CustomActivator", &class)?;
    Ok(())
}

pub(super) fn valid_token(token: &str) -> bool {
    token.len() == 32
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

static APP: std::sync::OnceLock<(&'static str, PathBuf)> = std::sync::OnceLock::new();

pub(super) fn enable(identity: &Identity, executable: &Path, profile: &Path) {
    if register(identity, executable).is_ok() {
        let _ = APP.set((identity.app, profile.to_path_buf()));
    }
}

fn allows_toast_submission(
    setting: windows::core::Result<NotificationSetting>,
) -> windows::core::Result<bool> {
    match setting {
        Ok(setting) => Ok(setting == NotificationSetting::Enabled),
        Err(error) if error.code() == ERROR_NOT_FOUND.to_hresult() => Ok(true),
        Err(error) => Err(error),
    }
}

pub(crate) fn reminder(payload: &Value) -> reeflat_core::workspace::Result<String> {
    let Some((app, profile)) = APP.get() else {
        return Ok("unavailable".into());
    };
    let token = payload["token"]
        .as_str()
        .filter(|token| valid_token(token))
        .ok_or(Error("invalid_argument"))?;
    let language = ApplicationSettings::open(profile)
        .and_then(|settings| settings.language(None))
        .unwrap_or_else(|_| "system".into());
    let zh =
        language == "zh" || language == "system" && crate::supervisor::system_language() == "zh";
    let title = if payload["showPreview"] == true {
        payload["title"][if zh { "zh" } else { "en" }]
            .as_str()
            .ok_or(Error("invalid_argument"))?
    } else {
        "Reeflat"
    };
    let body = if zh {
        "有 1 条到期提醒"
    } else {
        "Due reminders: 1"
    };
    struct Runtime;
    impl Drop for Runtime {
        fn drop(&mut self) {
            unsafe { RoUninitialize() }
        }
    }
    unsafe { RoInitialize(RO_INIT_MULTITHREADED) }.map_err(|_| Error("capability_unavailable"))?;
    let _runtime = Runtime;
    let display = || -> windows::core::Result<&'static str> {
        let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(*app))?;
        if !allows_toast_submission(notifier.Setting())? {
            return Ok("permission-denied");
        }
        let document = XmlDocument::new()?;
        document.LoadXml(&HSTRING::from(format!(
            "<toast launch=\"{token}\" duration=\"long\"><visual><binding template=\"ToastGeneric\"><text>{}</text><text>{body}</text></binding></visual></toast>",
            xml(title),
        )))?;
        let toast = ToastNotification::CreateToastNotification(&document)?;
        toast.SetTag(&HSTRING::from(&token[..16]))?;
        let expires: windows::Foundation::IReference<DateTime> =
            windows::Foundation::PropertyValue::CreateDateTime(DateTime {
                UniversalTime: (reeflat_contract::now_ms() as i64 + 11_644_473_600_000 + 600_000)
                    * 10_000,
            })?
            .cast()?;
        toast.SetExpirationTime(&expires)?;
        notifier.Show(&toast)?;
        Ok("accepted")
    };
    Ok(display().unwrap_or("unavailable").into())
}

#[implement(INotificationActivationCallback)]
struct Activation {
    app: &'static str,
    clicks: SyncSender<String>,
}
#[allow(non_snake_case)]
impl INotificationActivationCallback_Impl for Activation_Impl {
    fn Activate(
        &self,
        app: &PCWSTR,
        arguments: &PCWSTR,
        _: *const NOTIFICATION_USER_INPUT_DATA,
        _: u32,
    ) -> windows::core::Result<()> {
        if app.is_null() || arguments.is_null() {
            return Err(E_ACCESSDENIED.into());
        }
        let app = unsafe { app.to_string()? };
        let token = unsafe { arguments.to_string()? };
        if app != self.app || !valid_token(&token) {
            return Err(E_ACCESSDENIED.into());
        }
        self.clicks.try_send(token).map_err(|_| E_FAIL.into())
    }
}

#[implement(IClassFactory)]
struct Factory {
    app: &'static str,
    clicks: SyncSender<String>,
}
#[allow(non_snake_case)]
impl IClassFactory_Impl for Factory_Impl {
    fn CreateInstance(
        &self,
        outer: Ref<IUnknown>,
        interface: *const GUID,
        output: *mut *mut core::ffi::c_void,
    ) -> windows::core::Result<()> {
        if outer.as_ref().is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        let callback: INotificationActivationCallback = Activation {
            app: self.app,
            clicks: self.clicks.clone(),
        }
        .into();
        unsafe { callback.query(interface, output).ok() }
    }

    fn LockServer(&self, _: BOOL) -> windows::core::Result<()> {
        Ok(())
    }
}

pub(super) fn serve(
    executable: &Path,
    profile: &Path,
    identity: &Identity,
) -> windows::core::Result<()> {
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            unsafe { CoUninitialize() }
        }
    }
    unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.ok()?;
    let _apartment = Apartment;
    let (sender, clicks) = sync_channel(12);
    let factory: IClassFactory = Factory {
        app: identity.app,
        clicks: sender,
    }
    .into();
    let registration = unsafe {
        CoRegisterClassObject(
            &identity.class,
            &factory,
            CLSCTX_LOCAL_SERVER,
            REGCLS_MULTIPLEUSE,
        )?
    };
    while let Ok(token) = clicks.recv_timeout(Duration::from_secs(6)) {
        let Some(directory) = workspace(profile, &token) else {
            continue;
        };
        let _ = std::process::Command::new(executable)
            .args(["--notification-token", &token])
            .arg("--workspace")
            .arg(directory)
            .spawn();
    }
    unsafe { CoRevokeClassObject(registration) }
}

pub(super) fn workspace(profile: &Path, token: &str) -> Option<PathBuf> {
    if !valid_token(token)
        || !profile.join("application-settings.sqlite").is_file()
        || !profile.join("workspaces.sqlite").is_file()
    {
        return None;
    }
    let space = ApplicationSettings::open(profile)
        .ok()?
        .desktop_notification_workspace(token)
        .ok()??;
    WorkspaceIndex::open(profile)
        .ok()?
        .list()
        .ok()?
        .into_iter()
        .find(|entry| entry.space_id == space && !entry.recovery)
        .map(|entry| entry.path)
}

const ACTIVATION_MESSAGE: usize = 0x52464e54;
static CLICK: Mutex<Option<String>> = Mutex::new(None);
pub(super) fn queue(message: LPARAM) -> bool {
    let Some(packet) = (unsafe { (message.0 as *const COPYDATASTRUCT).as_ref() }) else {
        return false;
    };
    if packet.dwData != ACTIVATION_MESSAGE || packet.cbData != 32 || packet.lpData.is_null() {
        return false;
    }
    let bytes = unsafe { std::slice::from_raw_parts(packet.lpData.cast::<u8>(), 32) };
    let Ok(token) = std::str::from_utf8(bytes) else {
        return false;
    };
    if !valid_token(token) {
        return false;
    }
    let mut click = CLICK.lock().unwrap();
    if click.is_some() {
        return false;
    }
    *click = Some(token.into());
    true
}

pub(super) fn forward(window: HWND, token: &str) -> bool {
    let packet = COPYDATASTRUCT {
        dwData: ACTIVATION_MESSAGE,
        cbData: token.len() as u32,
        lpData: token.as_ptr().cast_mut().cast(),
    };
    let mut delivered = 0;
    unsafe {
        SendMessageTimeoutW(
            window,
            WM_COPYDATA,
            WPARAM(0),
            LPARAM((&packet as *const COPYDATASTRUCT) as isize),
            SMTO_ABORTIFHUNG,
            1000,
            Some(&mut delivered),
        )
        .0 != 0
            && delivered == 1
    }
}

pub(super) fn matches_workspace(profile: &Path, directory: &Path) -> bool {
    let token = CLICK.lock().unwrap().clone();
    token
        .and_then(|token| workspace(profile, &token))
        .is_some_and(|target| {
            target.canonicalize().is_ok_and(|target| {
                directory
                    .canonicalize()
                    .is_ok_and(|directory| target == directory)
            })
        })
}

pub(super) fn next_click() -> Option<String> {
    CLICK.lock().unwrap().take()
}

pub(super) fn route(host: &Host, token: &str) -> Option<String> {
    let result = reeflat_sync::public::call(
        &host.api(),
        &Context::default(),
        "platform.notifications.open",
        &json!({"token":token}),
    );
    (result["ok"] == true).then(|| result["result"].to_string())
}

#[test]
fn activation_accepts_only_single_opaque_ticket() {
    assert!(valid_token("ABCD_0123456789-abcd_0123456789f"));
    for invalid in [
        "",
        "--workspace D:\\anything",
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa&",
    ] {
        assert!(!valid_token(invalid));
    }
    assert_eq!(xml("<Reeflat> & tasks"), "&lt;Reeflat&gt; &amp; tasks");
}

#[cfg(test)]
#[test]
fn unavailable_toast_setting_only_defers_missing_metadata_to_windows() {
    assert!(allows_toast_submission(Ok(NotificationSetting::Enabled)).unwrap());
    assert!(allows_toast_submission(Err(ERROR_NOT_FOUND.to_hresult().into())).unwrap());
    for denied in [
        NotificationSetting::DisabledForApplication,
        NotificationSetting::DisabledForUser,
        NotificationSetting::DisabledByGroupPolicy,
        NotificationSetting::DisabledByManifest,
    ] {
        assert!(!allows_toast_submission(Ok(denied)).unwrap());
    }
    let denied = allows_toast_submission(Err(E_ACCESSDENIED.into())).unwrap_err();
    assert_eq!(denied.code(), E_ACCESSDENIED);
}
