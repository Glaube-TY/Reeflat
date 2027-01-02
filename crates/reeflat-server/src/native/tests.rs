use super::*;

pub(super) fn fixture(root: &Path) -> Native {
    let (origins, hub_address) =
        Native::addresses(48479, vec!["192.168.1.8".parse().unwrap()]).unwrap();
    Native {
        store: root.join("store"),
        config: root.join("config"),
        home: root.join("home"),
        web: root.join("web"),
        bind: "0.0.0.0:48479".parse().unwrap(),
        origins,
        hub_address,
    }
}
#[test]
fn fresh_only_on_install_and_never_after_partial_pairing() -> Result<()> {
    let root = tempfile::tempdir()?;
    let paths = fixture(root.path());
    assert!(paths.claimed().is_err());
    paths.prepare()?;
    assert!(!paths.claimed()?);
    save(&paths.config.join("volume"), &random::<32>()?)?;
    assert!(paths.prepare().is_err());
    fs::remove_file(paths.config.join("volume"))?;
    replace(&paths.home.join("state"), b"initializing")?;
    assert!(paths.prepare().is_err());
    Ok(())
}
#[test]
fn missing_pair_members_cannot_be_claimed_again() -> Result<()> {
    let root = tempfile::tempdir()?;
    let paths = fixture(root.path());
    paths.prepare()?;
    paths.initialize(&nonce::<20>()?, "123456789ABC")?;
    assert!(paths.claimed()?);
    let paired = [
        paths.home.join("state"),
        paths.config.join("volume"),
        paths.config.join("password"),
        paths.config.join("installation/volume.receipt"),
    ];
    let snapshot = || paired.each_ref().map(|path| fs::read(path).unwrap());
    let before = snapshot();
    for item in [
        paths.store.join("root/.reeflat-volume"),
        paths.config.join("installation/volume.receipt"),
        paths.home.join("accepted"),
        paths.config.join("volume"),
        paths.config.join("password"),
        paths.store.clone(),
        paths.home.clone(),
        paths.config.clone(),
    ] {
        let spare = root.path().join("spare");
        fs::rename(&item, &spare)?;
        assert!(paths.prepare().is_err());
        fs::rename(&spare, &item)?;
        assert_eq!(snapshot(), before);
    }
    let key = &paired[1];
    fs::write(key, random::<32>()?)?;
    let wrong = snapshot();
    assert!(paths.prepare().is_err());
    assert_eq!(snapshot(), wrong);
    fs::write(key, &before[1])?;
    assert!(paths.claimed()?);
    Ok(())
}
#[test]
fn private_ipv4_only() {
    assert!(Native::addresses(48479, vec![Ipv4Addr::LOCALHOST, Ipv4Addr::BROADCAST]).is_err());
    assert!(Native::addresses(80, vec![Ipv4Addr::new(10, 1, 2, 3)]).is_err());
}
