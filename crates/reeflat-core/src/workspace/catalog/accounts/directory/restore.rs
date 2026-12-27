use super::*;
use ed25519_dalek::{Signature, Signer};

pub(super) struct RestoredIdentity {
    public: String,
    members: u64,
    term: u64,
}

impl Host {
    pub(in crate::workspace::catalog::accounts) fn device_registration(
        &self,
        vault: &Vault,
    ) -> Value {
        json!({"deviceId":self.device,"dataSpaceId":self.space,"platform":vault.platform,"displayName":vault.name})
    }
    pub(in crate::workspace::catalog) fn restore_bucket_device(
        &self,
        ctx: &Context,
        binding: &Value,
    ) -> Result<bool> {
        let access = self.sync_access().map_err(failure)?;
        let account = &access.account_id;
        let vault = self.vault()?;
        let origin = self.root.generation();
        require(
            binding["role"] == "bucket"
                && binding["revoked"] == true
                && binding["paused"] == true
                && binding["fork"].is_null()
                && binding["accountId"] == *account
                && is_id(string(binding, "epoch"))
                && origin.space_id == self.space
                && origin.device_id == self.device,
            DENIED,
        )?;
        let before = self.cloud_mode(ctx)?;
        require(
            before["pending"].is_null()
                && (before["mode"] == "bucket"
                    || before["mode"] == "hub" && before["hub"]["epoch"] == binding["epoch"]),
            CONFLICT,
        )?;
        self.directory_request(
            ctx,
            "devices/restore",
            Some(self.device_registration(vault)),
            Some(account),
        )?;
        self.sync_credentials(ctx, false)?;
        let live = self.cloud_mode(ctx)?;
        require(
            live["pending"].is_null()
                && live["accountId"] == *account
                && live["mode"] == before["mode"]
                && live["term"] == before["term"]
                && live["memberGen"].as_u64() >= before["memberGen"].as_u64(),
            CONFLICT,
        )?;
        if live["mode"] == "hub" {
            require(live["hub"]["epoch"] == binding["epoch"], CONFLICT)?;
            let signer = self.enroll_hub_writer(ctx, account, &live)?;
            self.verify_restored_writer(ctx, account, sync::HubFence::from_mode(&live)?, &signer)?;
        } else {
            self.bucket_account()?
                .confirm_restored_writer(&self.root, &live)?;
        }
        ctx.check_current().map_err(failure)?;
        require(
            access.current() && self.root.generation() == origin,
            CONFLICT,
        )?;
        Ok(live["mode"] != "bucket" || live["bucket"]["generation"] != binding["incarnation"])
    }
    pub(super) fn restore_device(&self, ctx: &Context, account: &str) -> Result<RestoredIdentity> {
        let vault = self.vault()?;
        let request = |path: &str, body| self.directory_request(ctx, path, body, Some(account));
        request("devices/restore", Some(self.device_registration(vault)))?;
        let mode = request("sync/mode", None)?;
        self.enroll_hub_writer(ctx, account, &mode)
    }

    pub(super) fn enroll_hub_writer(
        &self,
        ctx: &Context,
        account: &str,
        mode: &Value,
    ) -> Result<RestoredIdentity> {
        let vault = self.vault()?;
        let request = |path: &str, body| self.directory_request(ctx, path, body, Some(account));
        let signing = self.root.signing_identity()?;
        let public = B64.encode(signing.verifying_key().as_bytes());
        require(
            matches!(mode["mode"].as_str(), Some("hub" | "none")) && mode["pending"].is_null(),
            CONFLICT,
        )?;
        let members = mode["memberGen"].as_u64().ok_or(BAD)?;
        let term = mode["term"].as_u64().ok_or(BAD)?;
        let challenge = request(
            "signing-keys/challenge",
            Some(json!({"purpose":"bind","publicKey":public})),
        );
        let identity = RestoredIdentity {
            public,
            members,
            term,
        };
        if challenge == Err(Error("key_challenge_rejected")) {
            return Ok(identity);
        }
        let challenge = challenge?;
        let message = string(&challenge, "message");
        let content = message
            .strip_prefix("Reeflat signing key v1\n")
            .ok_or(BAD)?;
        let fields = wire::decode_value(content.as_bytes()).map_err(|_| BAD)?;
        let expires = number(&fields, "expiresAt");
        require(
            shape(
                &fields,
                "accountId installationId purpose publicKey memberGen expiresAt nonce",
                "",
            ) && fields["accountId"] == account
                && fields["installationId"] == vault.installation
                && fields["publicKey"] == identity.public
                && fields["purpose"] == "bind"
                && fields["memberGen"] == members
                && fields["expiresAt"] == challenge["expiresAt"]
                && expires > timestamp_ms()
                && B64
                    .decode(string(&fields, "nonce"))
                    .is_ok_and(|value| value.len() == 32),
            DENIED,
        )?;
        let signature = B64.encode(signing.sign(message.as_bytes()).to_bytes());
        let bound = request(
            "signing-keys/bind",
            Some(json!({"signature":signature,"previousSignature":""})),
        )?;
        require(bound == json!({"bound":true}), DENIED)?;
        Ok(identity)
    }

    pub(super) fn verify_restored_writer(
        &self,
        ctx: &Context,
        account: &str,
        fence: sync::HubFence,
        identity: &RestoredIdentity,
    ) -> Result<()> {
        let vault = self.vault()?;
        let term = fence.mode_term;
        require(
            term >= identity.term
                && fence.member_gen == identity.members
                && vault.public_key()? == identity.public,
            CONFLICT,
        )?;
        let body = json!({"deviceId":self.device,"dataSpaceId":self.space,"publicKey":identity.public,
            "memberGen":identity.members.to_string(),"mode":"hub","term":term.to_string()});
        let proof = self.directory_request(ctx, "sync/writer-proof", Some(body), Some(account))?;
        let payload = string(&proof, "payload");
        let claims = wire::decode_value(&B64.decode(payload).map_err(|_| BAD)?).map_err(|_| BAD)?;
        let signature =
            Signature::from_slice(&B64.decode(string(&proof, "signature")).map_err(|_| BAD)?)
                .map_err(|_| BAD)?;
        let history: KeyHistory =
            serde_json::from_value(vault.load(KEYS, "")?.value).map_err(|_| BAD)?;
        let issuer = history.anchor(string(&claims, "keyId")).ok_or(DENIED)?;
        require(
            issuer.status == reeflat_contract::account::KeyStatus::Active,
            DENIED,
        )?;
        crate::account::public_key(issuer)
            .map_err(|_| DENIED)?
            .verify_strict(
                format!("Reeflat writer proof v1\n{payload}").as_bytes(),
                &signature,
            )
            .map_err(|_| DENIED)?;
        let issued = number(&claims, "issuedAt");
        let expires = number(&claims, "expiresAt");
        require(
            claims["iss"] == *ORIGIN
                && claims["purpose"] == "reeflat.writer.v1"
                && claims["scope"] == "self_hosted_sync"
                && claims["accountId"] == account
                && claims["installationId"] == vault.installation
                && claims["deviceId"] == self.device
                && claims["dataSpaceId"] == self.space
                && claims["mode"] == "hub"
                && claims["publicKey"] == identity.public
                && claims["memberGen"] == identity.members
                && claims["term"] == term
                && expires > timestamp_ms()
                && issued <= timestamp_ms() + 30000
                && (1..=30000).contains(&expires.saturating_sub(issued)),
            DENIED,
        )
    }
}
