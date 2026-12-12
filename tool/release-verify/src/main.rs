use minisign_verify::{PublicKey, Signature};
use std::{env, fs, io};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let [installer, version, public_key_path, signature_path] =
        <[String; 4]>::try_from(env::args().skip(1).collect::<Vec<_>>()).map_err(|_| {
            io::Error::other("expected installer, version, public key and signature")
        })?;
    let key = PublicKey::decode(&fs::read_to_string(public_key_path)?)?;
    let signature = Signature::decode(&fs::read_to_string(signature_path)?)?;
    key.verify(&fs::read(installer)?, &signature, false)?;
    let expected = format!("version:{version}");
    if !signature
        .trusted_comment()
        .split('\t')
        .any(|item| item == expected)
    {
        return Err(io::Error::other("NSIS signature does not bind the release version").into());
    }
    Ok(())
}
