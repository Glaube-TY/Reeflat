use super::*;
use unicode_segmentation::UnicodeSegmentation;

pub(super) fn clean(input: &str) -> Option<String> {
    let filtered: String = input.chars().filter(|c| !c.is_control() && !matches!(c,
        '\u{061c}' | '\u{200b}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}' | '\u{feff}'
    )).collect();
    let name = icu_normalizer::ComposingNormalizer::new_nfc().normalize(filtered.trim());
    (name.len() <= 128
        && name.graphemes(true).count() <= 32
        && name
            .chars()
            .any(|c| !c.is_whitespace() && !matches!(c, '\u{200c}' | '\u{200d}' | '\u{fe0f}')))
    .then(|| name.into_owned())
}

fn host_label(value: &str) -> Option<String> {
    clean(value).filter(|label| {
        !label.contains(['.', ':', '/', '\\'])
            && !(label.len() >= 12 && label.bytes().all(|b| b.is_ascii_hexdigit()))
    })
}

#[cfg(windows)]
fn computer() -> Option<String> {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetComputerNameExW(format: i32, buffer: *mut u16, length: *mut u32) -> i32;
        fn GetComputerNameW(buffer: *mut u16, length: *mut u32) -> i32;
    }
    const PHYSICAL_DNS_HOSTNAME: i32 = 5;
    let mut buffer = [0u16; 256];
    let mut length = 0;
    unsafe { GetComputerNameExW(PHYSICAL_DNS_HOSTNAME, std::ptr::null_mut(), &mut length) };
    if (1..=buffer.len() as u32).contains(&length)
        && unsafe { GetComputerNameExW(PHYSICAL_DNS_HOSTNAME, buffer.as_mut_ptr(), &mut length) }
            != 0
        && let Some(name) = String::from_utf16(&buffer[..length as usize])
            .ok()
            .and_then(|value| host_label(&value))
    {
        return Some(name);
    }
    length = buffer.len() as u32;
    if unsafe { GetComputerNameW(buffer.as_mut_ptr(), &mut length) } != 0 {
        return String::from_utf16(&buffer[..length as usize])
            .ok()
            .and_then(|value| host_label(&value));
    }
    None
}

pub(super) fn suggestion(options: &Options) -> String {
    match options.backend.as_str() {
        "docker" => std::env::var("REEFLAT_DEVICE_NAME")
            .ok()
            .as_deref()
            .and_then(host_label)
            .unwrap_or_else(|| "NAS 服务器".into()),
        "android" => options
            .platform
            .as_ref()
            .and_then(|host| host.device_name())
            .and_then(clean)
            .unwrap_or_else(|| "Android 手机".into()),
        "windows" => {
            #[cfg(windows)]
            if let Some(name) = computer() {
                return name;
            }
            std::env::var("COMPUTERNAME")
                .ok()
                .as_deref()
                .and_then(host_label)
                .unwrap_or_else(|| "Windows 电脑".into())
        }
        _ => "设备".into(),
    }
}

#[test]
fn private_host_suggestions_and_visible_names() {
    assert_eq!(clean(" e\u{301}\n\u{202e} ").as_deref(), Some("é"));
    assert!(clean("\u{200b}\u{200d}").is_none());
    assert!(clean(&"电".repeat(33)).is_none());
    assert!(clean(&"📕".repeat(32)).is_some());
    for address in [
        "127.0.0.1",
        "fe80::1",
        "/run/path",
        "012345abcdef",
        "host.invalid",
    ] {
        assert!(host_label(address).is_none())
    }
    #[cfg(windows)]
    assert!(computer().is_some());
}
