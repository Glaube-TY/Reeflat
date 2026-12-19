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
