use super::*;
use reeflat_core::workspace::ApplicationSettings;
use serde_json::{Value, json};
use std::{
    collections::VecDeque,
    mem::ManuallyDrop,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::Path,
    sync::atomic::AtomicBool,
    sync::{Mutex, mpsc::SyncSender},
    time::{Duration, Instant},
};
use windows::{
    Data::Xml::Dom::XmlDocument,
    Foundation::DateTime,
    UI::Notifications::{NotificationSetting, ToastNotification, ToastNotificationManager},
    Win32::{
        Foundation::{CLASS_E_NOAGGREGATION, E_ACCESSDENIED, E_FAIL, ERROR_BUSY, ERROR_NOT_FOUND},
        Storage::EnhancedStorage::{PKEY_AppUserModel_ID, PKEY_AppUserModel_ToastActivatorCLSID},
        System::{
            Com::{
                CLSCTX_INPROC_SERVER, CLSCTX_LOCAL_SERVER, COINIT_MULTITHREADED, CoCreateInstance,
                CoInitializeEx, CoRegisterClassObject, CoRevokeClassObject, CoTaskMemFree,
                CoUninitialize, IClassFactory, IClassFactory_Impl, IPersistFile,
                REGCLS_MULTIPLEUSE, STGM_READ,
                StructuredStorage::{
                    InitPropVariantFromCLSID, PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0,
                    PROPVARIANT_0_0_0, PropVariantClear, PropVariantToGUID, PropVariantToString,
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
                SHCNE_CREATE, SHCNE_DELETE, SHCNF_FLUSH, SHCNF_PATHW, SHChangeNotify,
                SHGetKnownFolderPath, SHStrDupW, ShellLink, UrlCreateFromPathW,
            },
        },
    },
    core::{BOOL, GUID, HSTRING, IUnknown, Interface, PCWSTR, PWSTR, Ref, implement},
};

pub(super) struct Identity {
    app: &'static str,
    pub(super) name: &'static str,
    class: GUID,
}
impl Identity {
    pub fn for_edition(edition: &str) -> Option<Self> {
        if edition == "development" {
            Some(Self {
                app: "app.reeflat.desktop.dev",
                name: "Reeflat Dev",
                class: GUID::from_u128(0x8b563d99_6f3f_45dc_a9b3_a2f005ce8c2c),
            })
        } else if edition == "installed" {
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

fn matches_shortcut(
    path: &Path,
    identity: &Identity,
    executable: &Path,
) -> windows::core::Result<bool> {
    if !path
        .symlink_metadata()
        .is_ok_and(|entry| entry.is_file() && !entry.is_symlink())
    {
        return Ok(false);
    }
    unsafe {
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER)?;
        link.cast::<IPersistFile>()?
            .Load(&HSTRING::from(path.as_os_str()), STGM_READ)?;
        let mut target = [0; 1024];
        let mut arguments = [0; 1024];
        link.GetPath(&mut target, std::ptr::null_mut(), 0)?;
        link.GetArguments(&mut arguments)?;
        let length = target.iter().position(|c| *c == 0).unwrap_or(target.len());
        if arguments[0] != 0
            || !std::ffi::OsString::from_wide(&target[..length])
                .eq_ignore_ascii_case(executable.as_os_str())
        {
            return Ok(false);
        }
        let properties: IPropertyStore = link.cast()?;
        let mut app = properties.GetValue(&PKEY_AppUserModel_ID)?;
        let mut name = [0; 128];
        let decoded = PropVariantToString(&app, &mut name);
        PropVariantClear(&mut app)?;
        decoded?;
        let mut activator = properties.GetValue(&PKEY_AppUserModel_ToastActivatorCLSID)?;
        let class = PropVariantToGUID(&activator);
        PropVariantClear(&mut activator)?;
        Ok(class? == identity.class
            && name
                .into_iter()
                .take_while(|c| *c != 0)
                .eq(identity.app.encode_utf16()))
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
    let register_server = || {
        registry_value(&server_key, "", &command)?;
        registry_value(&app_key, "DisplayName", identity.name)?;
        registry_value(&app_key, "CustomActivator", &class)
    };
    unsafe {
        let programs = SHGetKnownFolderPath(&FOLDERID_Programs, KF_FLAG_DEFAULT, None)?;
        let folder = PathBuf::from(std::ffi::OsString::from_wide(programs.as_wide()));
        CoTaskMemFree(Some(programs.0.cast()));
        let shortcut = folder.join(format!("{} Notifications.lnk", identity.name));
        if identity.name == "Reeflat"
            && matches_shortcut(&folder.join("Reeflat.lnk"), identity, executable).unwrap_or(false)
        {
            if existing_server.is_none() || existing_activator.is_none() {
                register_server()?;
            }
            if matches_shortcut(&shortcut, identity, executable).unwrap_or(false)
                && std::fs::remove_file(&shortcut).is_ok()
            {
                let removed = HSTRING::from(shortcut.as_os_str());
                SHChangeNotify(
                    SHCNE_DELETE,
                    SHCNF_PATHW | SHCNF_FLUSH,
                    Some(removed.as_ptr().cast()),
                    None,
                );
            }
            return Ok(());
        }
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
        save_notification_link(identity, executable, PCWSTR(shortcut.as_ptr()))?;
        SHChangeNotify(
            SHCNE_CREATE,
            SHCNF_PATHW | SHCNF_FLUSH,
            Some(shortcut.as_ptr().cast()),
            None,
        );
    }
    register_server()
}

fn save_notification_link(
    identity: &Identity,
    executable: &Path,
    shortcut: PCWSTR,
) -> windows::core::Result<()> {
    unsafe {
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
        link.cast::<IPersistFile>()?.Save(shortcut, true)
    }
}

pub(super) fn valid_token(token: &str) -> bool {
    token.len() == 32
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Open,
    Center,
}

fn press(arguments: &str) -> Option<(Action, &str)> {
    let (action, token) = arguments.split_once(':')?;
    let action = match action {
        "open" => Action::Open,
        "center" => Action::Center,
        _ => return None,
    };
    valid_token(token).then_some((action, token))
}

fn xml(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

fn icon_url(profile: &Path) -> Option<String> {
    use std::io::{Read, Write};
    let icon = include_bytes!("../../reeflat.ico");
    let count = u16::from_le_bytes([icon[4], icon[5]]);
    let entry = icon[6..]
        .chunks_exact(16)
        .take(usize::from(count))
        .find(|entry| entry[0] == 0 && entry[1] == 0)?;
    let size = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
    let start = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
    let logo = icon.get(start..start.checked_add(size)?)?;
    if !logo.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }
    let path = profile.join("notification-logo.png");
    match std::fs::File::create_new(&path) {
        Ok(mut file) => file.write_all(logo).ok()?,
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            let mut existing = Vec::new();
            std::fs::File::open(&path)
                .ok()?
                .take(size as u64 + 1)
                .read_to_end(&mut existing)
                .ok()?;
            if existing != logo {
                return None;
            }
        }
        Err(_) => return None,
    }
    let mut url = [0; 2084];
    let mut size = url.len() as u32;
    unsafe {
        UrlCreateFromPathW(
            &HSTRING::from(path.as_os_str()),
            PWSTR(url.as_mut_ptr()),
            &mut size,
            0,
        )
        .ok()?;
    }
    String::from_utf16(&url[..size as usize]).ok()
}

fn toast_xml(token: &str, title: &str, body: &str, zh: bool, logo: Option<&str>) -> String {
    let image = logo
        .map(|url| format!(r#"<image placement="appLogoOverride" src="{}"/>"#, xml(url)))
        .unwrap_or_default();
    let label = if zh {
        "通知中心"
    } else {
        "Notification Center"
    };
    format!(
        r#"<toast launch="open:{token}" duration="long"><visual><binding template="ToastGeneric"><text>{}</text><text>{}</text>{image}</binding></visual><actions><action content="{label}" arguments="center:{token}"/></actions></toast>"#,
        xml(title),
        xml(body)
    )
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
    let count = payload["count"].as_u64().unwrap_or(1);
    let body = if zh {
        format!("有 {count} 条到期提醒")
    } else {
        format!("Due reminders: {count}")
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
        let logo = icon_url(profile);
        document.LoadXml(&HSTRING::from(toast_xml(
            token,
            title,
            &body,
            zh,
            logo.as_deref(),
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
        let arguments = unsafe { arguments.to_string()? };
        if app != self.app || press(&arguments).is_none() {
            return Err(E_ACCESSDENIED.into());
        }
        self.clicks
            .try_send(arguments)
            .map_err(|error| match error {
                std::sync::mpsc::TrySendError::Full(_) => ERROR_BUSY.to_hresult().into(),
                std::sync::mpsc::TrySendError::Disconnected(_) => E_FAIL.into(),
            })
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
    let (sender, clicks) = sync_channel(CAPACITY);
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
    let launch = |arguments: String| {
        let Some(directory) = workspace(profile, &arguments) else {
            eprintln!("notification unavailable");
            return;
        };
        if std::process::Command::new(executable)
            .args(["--notification-token", &arguments])
            .arg("--workspace")
            .arg(directory)
            .spawn()
            .is_err()
        {
            eprintln!("notification launch failed");
        }
    };
    while let Ok(arguments) = clicks.recv_timeout(Duration::from_secs(6)) {
        launch(arguments);
    }
    unsafe { CoRevokeClassObject(registration)? };
    clicks.try_iter().for_each(launch);
    Ok(())
}

pub(super) fn workspace(profile: &Path, arguments: &str) -> Option<PathBuf> {
    let (_, token) = press(arguments)?;
    if !profile.join("application-settings.sqlite").is_file()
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
        .filter(|path| path.join("reeflat.json").is_file())
}

const ACTIVATION_MESSAGE: usize = 0x52464e54;
const CAPACITY: usize = 12;
const DEADLINE: Duration = Duration::from_secs(15);
static INBOX: Mutex<Inbox> = Mutex::new(Inbox {
    sequence: 0,
    pending: VecDeque::new(),
});

enum Phase {
    Queued,
    Checking,
    Authorized(Value),
    Delivered,
}
struct Ticket {
    id: u64,
    token: String,
    action: Action,
    deadline: Instant,
    phase: Phase,
}
struct Inbox {
    sequence: u64,
    pending: VecDeque<Ticket>,
}
impl Inbox {
    fn accept(&mut self, arguments: &str, now: Instant) -> bool {
        let Some((action, token)) = press(arguments) else {
            return false;
        };
        if self.pending.iter().any(|ticket| ticket.token == token) {
            return false;
        }
        if self.pending.len() == CAPACITY {
            eprintln!("notification queue full");
            return false;
        }
        self.sequence += 1;
        self.pending.push_back(Ticket {
            id: self.sequence,
            token: token.into(),
            action,
            deadline: now + DEADLINE,
            phase: Phase::Queued,
        });
        true
    }

    fn complete(&mut self, id: u64, outcome: &'static str) -> bool {
        if self.pending.front().is_none_or(|ticket| ticket.id != id) {
            return false;
        }
        self.pending.pop_front();
        eprintln!("notification {outcome}");
        if !self.pending.is_empty() {
            notify(OPEN_REMINDER);
        }
        true
    }
    fn acknowledge(&mut self, reply: &Value, now: Instant) -> bool {
        let Some(ticket) = self.pending.front() else {
            return false;
        };
        if !matches!(ticket.phase, Phase::Delivered)
            || ticket.deadline <= now
            || reply["deliveryId"]
                .as_str()
                .and_then(|id| id.parse::<u64>().ok())
                != Some(ticket.id)
        {
            return false;
        }
        let outcome = match reply["status"].as_str() {
            Some("opened") => "opened",
            Some("rejected") => "rejected",
            _ => return false,
        };
        self.complete(ticket.id, outcome)
    }
}
pub(super) fn accept(arguments: &str) -> bool {
    INBOX.lock().unwrap().accept(arguments, Instant::now())
}

pub(super) fn queue(message: LPARAM) -> bool {
    let Some(packet) = (unsafe { (message.0 as *const COPYDATASTRUCT).as_ref() }) else {
        return false;
    };
    if packet.dwData != ACTIVATION_MESSAGE
        || !matches!(packet.cbData, 37 | 39)
        || packet.lpData.is_null()
    {
        return false;
    }
    let bytes =
        unsafe { std::slice::from_raw_parts(packet.lpData.cast::<u8>(), packet.cbData as usize) };
    std::str::from_utf8(bytes).is_ok_and(accept)
}
pub(super) fn forward(window: HWND, arguments: &str) -> bool {
    let packet = COPYDATASTRUCT {
        dwData: ACTIVATION_MESSAGE,
        cbData: arguments.len() as u32,
        lpData: arguments.as_ptr().cast_mut().cast(),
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

pub(super) fn resolve(host: &Host, id: u64, token: String) {
    let result = reeflat_sync::public::call(
        &host.api(),
        &Context::default(),
        "platform.notifications.open",
        &json!({"token":token}),
    );
    let mut inbox = INBOX.lock().unwrap();
    let Some(ticket) = inbox
        .pending
        .front_mut()
        .filter(|ticket| ticket.id == id && matches!(ticket.phase, Phase::Checking))
    else {
        return;
    };
    if result["ok"] != true {
        inbox.complete(id, "invalid");
    } else {
        let route = &result["result"];
        ticket.phase = Phase::Authorized(match (ticket.action, route["jobId"].as_str()) {
            (Action::Center, Some(key)) => json!({"center":true,"jobId":key}),
            _ => route.clone(),
        });
        notify(OPEN_REMINDER);
    }
}

pub(super) fn register_activation(
    channel: &nsh_engine::HostChannel,
    ready: Arc<AtomicBool>,
    requests: SyncSender<Work>,
) {
    channel.handle("notification.ready", move |call| {
        if call.data() != true {
            call.reject("invalid_argument");
            return;
        }
        ready.store(true, Ordering::Release);
        call.resolve(true.into());
        notify(OPEN_REMINDER);
    });
    channel.handle("notification.ack", move |call| {
        let acknowledged = call
            .data()
            .as_str()
            .filter(|raw| raw.len() < 128)
            .and_then(|raw| serde_json::from_str(raw).ok())
            .is_some_and(|reply| INBOX.lock().unwrap().acknowledge(&reply, Instant::now()));
        call.resolve(acknowledged.into());
    });
    channel.handle("claimToast", move |call| enqueue(&requests, call));
}

impl Window {
    pub(super) fn deliver_reminder(&mut self) -> Result<(), Box<dyn std::error::Error>> {
        let mut inbox = INBOX.lock().unwrap();
        let Some(ticket) = inbox.pending.front_mut() else {
            return Ok(());
        };
        let now = Instant::now();
        let id = ticket.id;
        if now >= ticket.deadline {
            let outcome = if matches!(ticket.phase, Phase::Delivered) {
                "unknown"
            } else {
                "expired"
            };
            inbox.complete(id, outcome);
            return Ok(());
        }
        match &ticket.phase {
            Phase::Queued => {
                if self
                    .requests
                    .try_send(Work::Open(id, ticket.token.clone()))
                    .is_ok()
                {
                    ticket.phase = Phase::Checking;
                }
                return Ok(());
            }
            Phase::Checking | Phase::Delivered => return Ok(()),
            Phase::Authorized(_) => {}
        }
        let gate = self.retirement.lock().unwrap();
        let hiding = gate.hiding();
        if !hiding && gate.busy() {
            inbox.complete(id, "busy");
            return Ok(());
        }
        drop(gate);
        if self.view.is_none() || hiding {
            drop(inbox);
            if hiding {
                self.complete_retirement(true);
                notify(OPEN_REMINDER);
            } else {
                self.restore("restore")?;
            }
            return Ok(());
        }
        if !self.reminders_ready.load(Ordering::Acquire) {
            return Ok(());
        }
        let Phase::Authorized(route) = std::mem::replace(&mut ticket.phase, Phase::Delivered)
        else {
            unreachable!()
        };
        ticket.deadline = now + DEADLINE;
        drop(inbox);
        self.restore("restore")?;
        let frame = json!({"deliveryId":id.to_string(),"route":route,"expiresAt":reeflat_contract::now_ms()+DEADLINE.as_millis() as u64});
        if self
            .view
            .as_ref()
            .unwrap()
            .0
            .host()
            .send("notification.activate", frame.to_string().into())
            .is_err()
        {
            INBOX.lock().unwrap().complete(id, "unknown");
        }
        Ok(())
    }
}

#[test]
fn shortcut_ownership_checks_target_arguments_and_toast_identity() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("entry.lnk");
    let filename = HSTRING::from(path.as_os_str());
    let exe = std::env::current_exe().unwrap();
    let installed = Identity::for_edition("installed").unwrap();
    let dev = Identity::for_edition("development").unwrap();
    unsafe {
        CoInitializeEx(None, COINIT_MULTITHREADED).ok().unwrap();
        save_notification_link(&installed, &exe, PCWSTR(filename.as_ptr())).unwrap();
        assert!(matches_shortcut(&path, &installed, &exe).unwrap());
        assert!(!matches_shortcut(&path, &dev, &exe).unwrap());
        assert!(!matches_shortcut(&path, &installed, &directory.path().join("other.exe")).unwrap());
        let link: IShellLinkW = CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER).unwrap();
        let file: IPersistFile = link.cast().unwrap();
        file.Load(&filename, STGM_READ).unwrap();
        link.SetArguments(&HSTRING::from("--other")).unwrap();
        file.Save(&filename, true).unwrap();
        drop(file);
        drop(link);
        assert!(!matches_shortcut(&path, &installed, &exe).unwrap());
        CoUninitialize();
    }
}

#[test]
fn activation_queue_is_bounded_and_acks_the_current_delivery_once() {
    let now = Instant::now();
    let mut inbox = Inbox {
        sequence: 0,
        pending: VecDeque::new(),
    };
    assert!(!inbox.accept("invalid", now));
    for key in 0..CAPACITY {
        assert!(inbox.accept(&format!("open:{key:032}"), now));
    }
    assert!(!inbox.accept(&format!("center:{:032}", 0), now));
    assert!(!inbox.accept(&format!("open:{:032}", CAPACITY), now));
    let reply = json!({"deliveryId":"1","status":"opened"});
    assert!(!inbox.acknowledge(&reply, now));
    inbox.pending.front_mut().unwrap().phase = Phase::Delivered;
    assert!(!inbox.acknowledge(&reply, now + DEADLINE));
    assert!(!inbox.acknowledge(&json!({"deliveryId":1,"status":"opened"}), now));
    assert!(!inbox.acknowledge(&json!({"deliveryId":"2","status":"opened"}), now));
    assert!(inbox.acknowledge(&reply, now));
    assert!(!inbox.acknowledge(&reply, now));
    assert_eq!(inbox.pending.front().unwrap().id, 2);
    assert_eq!(inbox.pending.len(), CAPACITY - 1);
    for key in CAPACITY..CAPACITY * 4 {
        assert!(inbox.accept(&format!("center:{key:032}"), now));
        assert_eq!(inbox.pending.back().unwrap().action, Action::Center);
        let ticket = inbox.pending.front_mut().unwrap();
        ticket.phase = Phase::Delivered;
        let reply = json!({"deliveryId":ticket.id.to_string(),"status":"opened"});
        assert!(inbox.acknowledge(&reply, now));
        assert!(!inbox.acknowledge(&reply, now));
    }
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
    let token = "ABCD_0123456789-abcd_0123456789f";
    assert_eq!(press(&format!("open:{token}")), Some((Action::Open, token)));
    assert_eq!(
        press(&format!("center:{token}")),
        Some((Action::Center, token))
    );
    for invalid in [
        token.into(),
        format!("write:{token}"),
        format!("open:{token}:center"),
        "center:".into(),
    ] {
        assert_eq!(press(&invalid), None);
    }
    assert_eq!(xml("<Reeflat> & tasks"), "&lt;Reeflat&gt; &amp; tasks");
}

#[test]
fn toast_buttons_and_logo_are_local_and_carry_only_the_ticket() {
    let profile = tempfile::tempdir().unwrap();
    let logo = icon_url(profile.path()).unwrap();
    assert!(logo.starts_with("file:///"));
    assert_eq!(icon_url(profile.path()).unwrap(), logo);
    let token = "a".repeat(32);
    let layout = toast_xml(&token, "<任务>", "A & B", true, Some(&logo));
    assert!(layout.contains(&format!(r#"launch="open:{token}""#)));
    assert!(layout.contains(&format!(r#"content="通知中心" arguments="center:{token}""#)));
    assert!(layout.contains(r#"placement="appLogoOverride""#));
    assert!(layout.contains("&lt;任务&gt;"));
    assert!(layout.contains("A &amp; B"));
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
