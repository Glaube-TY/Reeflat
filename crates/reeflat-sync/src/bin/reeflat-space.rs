use reeflat_contract::{broker::Context, wire};
use reeflat_core::workspace::{Error, Intent, Result, Root, SecretProtector};
use serde_json::json;
use std::{
    env,
    io::{self, Read},
    path::Path,
    sync::Arc,
};
const INVALID: Error = Error("invalid_argument");
fn run(args: &[String]) -> Result<()> {
    let [action, folder] = args else {
        return Err(INVALID);
    };
    if !matches!(
        action.as_str(),
        "create" | "open" | "command" | "export" | "diagnostics"
    ) {
        return Err(INVALID);
    }
    let path = Path::new(folder);
    if !path.is_absolute() {
        return Err(INVALID);
    }
    let key: Arc<dyn SecretProtector> = if let Some(file) = env::var_os("REEFLAT_SECRET_FILE") {
        let secret = Path::new(&file);
        if secret
            .canonicalize()?
            .starts_with(path.canonicalize().unwrap_or(path.into()))
        {
            return Err(INVALID);
        }
        Arc::new(reeflat_sync::VolumeKey::read(secret)?)
    } else {
        #[cfg(windows)]
        {
            Arc::new(reeflat_sync::WindowsCredentials)
        }
        #[cfg(not(windows))]
        {
            return Err(INVALID);
        }
    };
    let root = Arc::new(Root::open(
        path,
        if action == "create" {
            Intent::Create
        } else {
            Intent::Resume { expected: "" }
        },
        key,
    )?);
    let g = root.generation();
    let reply = match action.as_str() {
        "export" => return root.export_sparse(io::stdout().lock(), None),
        "diagnostics" => {
            json!({"version":reeflat_contract::APP_VERSION,"format":g.format,"formatVersion":g.format_version,"offline":root.offline()})
        }
        "command" => {
            let mut packet = vec![];
            io::stdin().take(1048577).read_to_end(&mut packet)?;
            if packet.len() > 1048576 {
                return Err(INVALID);
            }
            let request = wire::decode_value(&packet).map_err(|_| INVALID)?;
            let op = request["operationId"].as_str().ok_or(INVALID)?;
            if op.starts_with("platform.") || request.get("transport").is_some() {
                return Err(Error("forbidden"));
            }
            let settings = env::var_os("REEFLAT_SETTINGS").ok_or(INVALID)?;
            let settings = Path::new(&settings);
            if !settings.is_absolute() || settings.starts_with(path) {
                return Err(INVALID);
            }
            let host = reeflat_sync::open_host(root, settings, std::env::consts::OS, "service")?;
            let receipt = host.api().handle_frame(&Context::default(), &packet);
            host.close();
            json!(receipt)
        }
        _ => json!({"spaceId":g.space_id,"deviceId":g.device_id}),
    };
    println!("{reply}");
    Ok(())
}
fn main() {
    if let Err(reason) = run(&env::args().skip(1).collect::<Vec<_>>()) {
        eprintln!("{}", reason.0);
        std::process::exit(1)
    }
}
