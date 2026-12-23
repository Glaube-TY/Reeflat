pub const CONFIG_ASSET: &str = "nsh-updater.json";

pub struct Extensions {
    pub api: nsh_package::ApiVersion,
    pub roots: Vec<String>,
}

pub struct Config {
    pub id: String,
    pub build: Option<u64>,
    pub extensions: Option<Extensions>,
}

impl Config {
    pub fn parse(_: &[u8]) -> Result<Self, &'static str> {
        Err("Embedded updates disabled")
    }

    pub fn package_roots(&self) -> &[String] {
        &[]
    }
}

#[test]
fn embedded_updates_reject_configuration_and_trust_no_packages() {
    for input in [
        b"".as_slice(),
        br#"{}"#,
        br#"{"id":"app.reeflat.workbench","build":1,"extensions":{"roots":["key"]}}"#,
    ] {
        assert!(matches!(
            Config::parse(input),
            Err("Embedded updates disabled")
        ));
    }
    let config = Config {
        id: "app.reeflat.workbench".into(),
        build: Some(1),
        extensions: Some(Extensions {
            api: nsh_package::ApiVersion::new(1, 0),
            roots: vec!["key".into()],
        }),
    };
    assert!(config.package_roots().is_empty());
}
