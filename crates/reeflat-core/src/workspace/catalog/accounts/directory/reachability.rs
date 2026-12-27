use super::*;
use ed25519_dalek::Signer;
use std::net::Ipv4Addr;

const PEER: &str = "sync-private-route-peer";
const UNREACHABLE: Error = Error("peer_unreachable");

fn private_peer(address: &str) -> Option<Ipv4Addr> {
    match hub_origin(address).ok()?.host()? {
        url::Host::Ipv4(ip) if ip.is_private() || ip.is_link_local() => Some(ip),
        _ => None,
    }
}

fn local_cache_route(ip: Ipv4Addr, local: Ipv4Addr) -> bool {
    ip.is_private()
        && ip != local
        && ip.octets()[..3] == local.octets()[..3]
        && !matches!(ip.octets()[3], 0 | 255)
}
fn peer_address(route: &Value) -> Option<Ipv4Addr> {
    private_peer(string(route, "address")).or_else(|| private_peer(string(route, "remoteAddress")))
}

fn valid_peer(item: &Value, epoch: &str) -> Result<Value> {
    let location = &item["location"];
    require(
        installation_id(string(item, "id"))
            && location["format"] == "2"
            && location["capability"] == "hub"
            && location["epoch"] == epoch
            && location["identity"] == identity(location)?,
        CONFLICT,
    )?;
    let mut route = location.clone();
    route["deviceId"] = item["id"].clone();
    for field in ["address", "remoteAddress"] {
        let address = string(&route, field);
        if address.is_empty() && field == "remoteAddress" {
            continue;
        }
        let origin = hub_origin(address)?;
        require(
            item["platform"] != "windows" || origin.scheme() == "https",
            DENIED,
        )?;
    }
    Ok(route)
}

fn probe_scope(account: &str, route: &Value) -> Result<Vec<u8>> {
    encode(&(
        "hub-reachability",
        account,
        string(route, "deviceId"),
        identity(route)?,
    ))
}

fn verify_proof(route: &Value, challenge: &[u8], proof: &Value) -> Result<()> {
    let public = B64.decode(string(proof, "public")).map_err(|_| BAD)?;
    let signature = B64.decode(string(proof, "signature")).map_err(|_| BAD)?;
    require(
        sync::server_fingerprint(&public) == route["serverKey"],
        DENIED,
    )?;
    sync::verify_signature(&public, challenge, &signature)
}

impl Host {
    pub(super) fn cache_peer(
        &self,
        access: &SyncAccess,
        epoch: &str,
    ) -> Result<Option<sync::bucket::Peer>> {
        let installation = self.vault()?.installation.clone();
        let rows = self.hub_devices(&Context::default(), access)?;
        require(access.current(), DENIED)?;
        for platform in ["docker", "windows"] {
            for item in rows.as_array().ok_or(BAD)? {
                if item["platform"] != platform
                    || item["id"] == installation
                    || item["online"] != true
                    || !time::OffsetDateTime::parse(
                        string(item, "availableUntil"),
                        &time::format_description::well_known::Rfc3339,
                    )
                    .is_ok_and(|t| t.unix_timestamp() > now())
                {
                    continue;
                }
                let Ok(route) = valid_peer(item, epoch) else {
                    continue;
                };
                let address = string(&route, "address");
                let Some(peer) = private_peer(address).filter(|ip| ip.is_private()) else {
                    continue;
                };
                let socket = std::net::UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
                if socket.connect((peer, 9)).is_err() {
                    continue;
                }
                let std::net::IpAddr::V4(local) = socket.local_addr()?.ip() else {
                    continue;
                };
                if local_cache_route(peer, local) {
                    return Ok(Some(sync::bucket::Peer {
                        installation: string(item, "id").into(),
                        client: sync::HubClient {
                            channel: None,
                            address: address.into(),
                            server_key: string(&route, "serverKey").into(),
                            remote_address: String::new(),
                        },
                    }));
                }
            }
        }
        Ok(None)
    }
    pub fn hub_route_peer(&self) -> Option<Ipv4Addr> {
        let binding = self.setting(BINDING).ok()??;
        if binding["role"] == "client" {
            return peer_address(&binding);
        }
        let saved = self.setting(PEER).ok()??;
        if saved["accountId"] == binding["accountId"] && saved["epoch"] == binding["epoch"] {
            private_peer(string(&saved, "address"))
        } else {
            None
        }
    }

    pub(super) fn remember_hub_route(&self, binding: &Value) -> Result<()> {
        if self.options.backend != "windows" {
            return Ok(());
        }
        let Some(ip) = peer_address(binding) else {
            return Ok(());
        };
        self.record_peer(binding, binding, ip)
    }

    fn record_peer(&self, binding: &Value, route: &Value, ip: Ipv4Addr) -> Result<()> {
        let previous = self.setting(PEER)?;
        let next = json!({"accountId":binding["accountId"],"epoch":binding["epoch"],"deviceId":route["deviceId"],"serverKey":route["serverKey"],"address":format!("https://{ip}")});
        if previous.as_ref() != Some(&next) {
            self.save(PEER, previous.as_ref(), &next)?;
            self.listener_changed();
        }
        Ok(())
    }

    fn probe_route(
        &self,
        binding: &Value,
        route: &Value,
        generation: &str,
        target: &str,
    ) -> Result<()> {
        let account = string(binding, "accountId");
        let key = SyncKey::import(string(&self.local_secret(account)?, "key"))?;
        let scope = probe_scope(account, route)?;
        let mut nonce = [0u8; 32];
        getrandom::fill(&mut nonce).map_err(|_| UNAVAILABLE)?;
        let plain =
            encode(&json!({"nonce":B64.encode(nonce),"generation":generation,"target":target}))?;
        let packet = key.seal(&scope, &plain)?;
        let client = sync::HubClient {
            channel: None,
            address: string(route, "address").into(),
            remote_address: String::new(),
            server_key: string(route, "serverKey").into(),
        };
        let reply = client.reachability(&packet)?;
        let proof = argument(&key.open(
            &encode(&("hub-reachability-response", &scope, digest(&packet)))?,
            &reply,
        )?)?;
        verify_proof(
            route,
            &encode(&("hub-reachability-proof", &scope, digest(&packet), plain))?,
            &proof,
        )
    }

    fn directory_peer(
        &self,
        ctx: &Context,
        binding: &Value,
        device: &str,
        expected_identity: &str,
    ) -> Result<Value> {
        let rows = self.sync_credentials(ctx, true)?;
        let row = rows
            .as_array()
            .and_then(|rows| rows.iter().find(|row| row["id"] == device))
            .ok_or(UNREACHABLE)?;
        let route = valid_peer(row, string(binding, "epoch"))?;
        require(
            expected_identity.is_empty() || route["identity"] == expected_identity,
            CONFLICT,
        )?;
        Ok(route)
    }

    pub(super) fn learn_hub_route(&self, ctx: &Context, binding: &Value) -> Result<()> {
        if self.options.backend != "windows" {
            return Ok(());
        }
        let previous = self.setting(PEER)?.filter(|saved| {
            saved["accountId"] == binding["accountId"] && saved["epoch"] == binding["epoch"]
        });
        let rows = self.sync_credentials(ctx, true)?;
        for row in rows.as_array().ok_or(BAD)? {
            if row["id"] == self.vault()?.installation {
                continue;
            }
            let Ok(route) = valid_peer(row, string(binding, "epoch")) else {
                continue;
            };
            let Some(ip) = peer_address(&route) else {
                continue;
            };
            if let Some(saved) = &previous {
                if saved["deviceId"] != route["deviceId"]
                    || saved["serverKey"] != route["serverKey"]
                {
                    continue;
                }
                if private_peer(string(saved, "address")) == Some(ip) {
                    return Ok(());
                }
            }
            if self.probe_route(binding, &route, "", "").is_ok() {
                return self.record_peer(binding, &route, ip);
            }
        }
        Ok(())
    }

    pub(super) fn probe_selected_peer(
        &self,
        ctx: &Context,
        binding: &Value,
        selection: &Value,
    ) -> Result<()> {
        let route = self.directory_peer(
            ctx,
            binding,
            string(selection, "hubId"),
            string(selection, "hubIdentity"),
        )?;
        self.probe_route(binding, &route, "", "")
    }

    pub(super) fn probe_online_source(
        &self,
        ctx: &Context,
        binding: &Value,
        selection: &Value,
        active: &Value,
    ) -> Result<()> {
        let source = self.directory_peer(
            ctx,
            binding,
            string(active, "hubId"),
            string(active, "hubIdentity"),
        )?;
        self.probe_route(
            binding,
            &source,
            string(selection, "generation"),
            string(selection, "hubId"),
        )
    }

    pub(super) fn probe_before_selection(
        &self,
        ctx: &Context,
        active: &Value,
        target: &str,
    ) -> Result<()> {
        let binding = self.setting(BINDING)?.ok_or(CONFLICT)?;
        require(binding["epoch"] == active["epoch"], CONFLICT)?;
        if active["hubId"] == self.vault()?.installation {
            let peer = self.directory_peer(ctx, &binding, target, "")?;
            self.probe_route(&binding, &peer, "", "")
        } else {
            let source = self.directory_peer(
                ctx,
                &binding,
                string(active, "hubId"),
                string(active, "hubIdentity"),
            )?;
            self.probe_route(&binding, &source, string(active, "generation"), target)
        }
    }

    pub fn sealed_reachability(&self, packet: &[u8]) -> Result<sync::Response> {
        require(packet.len() <= 4096 && self.replication_mounted(), DENIED)?;
        let binding = self.setting(BINDING)?.ok_or(DENIED)?;
        require(
            matches!(binding["role"].as_str(), Some("client" | "hub"))
                && binding["paused"] != true
                && binding["revoked"] != true
                && matches!(self.options.backend.as_str(), "windows" | "docker"),
            DENIED,
        )?;
        let access = self.sync_access().map_err(failure)?;
        require(binding["accountId"] == access.account_id, DENIED)?;
        let route = self.candidate_route(&binding)?;
        let scope = probe_scope(&access.account_id, &route)?;
        let key = SyncKey::import(string(&self.local_secret(&access.account_id)?, "key"))?;
        let plain = key.open(&scope, packet)?;
        let request = argument(&plain)?;
        require(
            shape(&request, "nonce generation target", "")
                && B64
                    .decode(string(&request, "nonce"))
                    .is_ok_and(|nonce| nonce.len() == 32),
            DENIED,
        )?;
        let generation = string(&request, "generation");
        let target = string(&request, "target");
        if !generation.is_empty() {
            require(
                is_id(generation) && installation_id(target) && binding["role"] == "hub",
                DENIED,
            )?;
            let ctx = Context::default();
            let state = self.hub_request(&ctx, "hub/selection", None)?;
            let active = &state["active"];
            let selection = &state["selection"];
            require(
                active["hubId"] == self.vault()?.installation
                    && active["epoch"] == binding["epoch"]
                    && number(active, "leaseUntil") > timestamp_ms()
                    && target != string(active, "hubId"),
                CONFLICT,
            )?;
            let expected = if selection["phase"] == "active" && active["generation"] == generation {
                ""
            } else {
                require(
                    selection["handover"] == "online"
                        && selection["generation"] == generation
                        && selection["hubId"] == target,
                    CONFLICT,
                )?;
                string(selection, "hubIdentity")
            };
            let peer = self.directory_peer(&ctx, &binding, target, expected)?;
            self.probe_route(&binding, &peer, "", "")?;
        } else {
            require(target.is_empty(), DENIED)?;
        }
        require(access.current(), DENIED)?;
        let signing = self.root.signing_identity()?;
        let public = signing.verifying_key().to_bytes();
        require(
            sync::server_fingerprint(&public) == route["serverKey"],
            DENIED,
        )?;
        let proof = encode(
            &json!({"public":B64.encode(public),"signature":B64.encode(signing.sign(&encode(&("hub-reachability-proof", &scope, digest(packet), plain))?).to_bytes())}),
        )?;
        Ok(sync::Response {
            status: 200,
            media: "application/octet-stream",
            stream: None,
            body: key.seal(
                &encode(&("hub-reachability-response", &scope, digest(packet)))?,
                &proof,
            )?,
        })
    }
}

#[cfg(test)]
#[test]
fn cache_routes() {
    let local = Ipv4Addr::new(192, 168, 9, 3);
    for peer in [
        local,
        Ipv4Addr::LOCALHOST,
        Ipv4Addr::new(192, 168, 8, 2),
        Ipv4Addr::new(192, 168, 9, 0),
        Ipv4Addr::new(192, 168, 9, 255),
        Ipv4Addr::new(203, 0, 113, 4),
    ] {
        assert!(!local_cache_route(peer, local));
    }
    assert!(local_cache_route(Ipv4Addr::new(192, 168, 9, 2), local));
}
#[test]
fn private_peer_selection_and_reachability_pin() -> Result<()> {
    assert_eq!(
        private_peer("https://10.42.0.2:9000"),
        Some(Ipv4Addr::new(10, 42, 0, 2))
    );
    assert_eq!(private_peer("https://203.0.113.2:9000"), None);
    assert_eq!(private_peer("https://localhost:9000"), None);
    let key = ed25519_dalek::SigningKey::from_bytes(&[7u8; 32]);
    let public = key.verifying_key().to_bytes();
    let route = json!({"serverKey":sync::server_fingerprint(&public)});
    let challenge = b"fresh-reachability";
    let proof =
        json!({"public":B64.encode(public),"signature":B64.encode(key.sign(challenge).to_bytes())});
    verify_proof(&route, challenge, &proof)?;
    assert!(verify_proof(&route, b"stale-reachability", &proof).is_err());
    assert!(verify_proof(&json!({"serverKey":digest("other")}), challenge, &proof).is_err());
    Ok(())
}

#[cfg(test)]
#[test]
fn authenticated_private_route_survives_promotion_and_restart_in_its_scope() -> Result<()> {
    let (parent, secrets, root) = crate::workspace::tests::create()?;
    let path = parent.path().join("active");
    let settings = parent.path().join("installation");
    fs::create_dir(&settings)?;
    let epoch = id()?;
    let account = id()?;
    let installation = id()?;
    let g = root.generation();
    let options = || Options {
        settings: settings.clone(),
        installation: installation.clone(),
        backend: "windows".into(),
        frontend: "desktop".into(),
        capabilities: vec![],
        platform: None,
        force_safe: false,
    };
    let host = Host::new(Arc::new(root), options(), vec![])?;
    let client = json!({"accountId":account,"epoch":epoch,"role":"client","address":"https://10.42.0.7:9000","serverKey":digest("peer"),"deviceId":B64.encode([12;32])});
    host.save(BINDING, None, &client)?;
    assert_eq!(host.hub_route_peer(), Some(Ipv4Addr::new(10, 42, 0, 7)));
    host.remember_hub_route(&client)?;
    let hub = json!({"accountId":account,"epoch":epoch,"role":"hub","serverKey":digest("own")});
    host.save(BINDING, Some(&client), &hub)?;
    assert_eq!(host.hub_route_peer(), Some(Ipv4Addr::new(10, 42, 0, 7)));
    host.close();
    drop(host);
    let root = Arc::new(Root::open(
        &path,
        Intent::Resume {
            expected: &g.space_id,
        },
        secrets,
    )?);
    let host = Host::new(root, options(), vec![])?;
    assert_eq!(host.hub_route_peer(), Some(Ipv4Addr::new(10, 42, 0, 7)));
    let mut next = hub.clone();
    next["epoch"] = json!(id()?);
    host.save(BINDING, Some(&hub), &next)?;
    assert_eq!(host.hub_route_peer(), None);
    host.close();
    Ok(())
}
