use super::*;
use crate::workspace::catalog::tests::services::with_services;
fn request(h: &Host, token: &str, transport: &str, call: Value, approval: Value) -> Result<Value> {
    let mut ctx = Context::default();
    ctx.transport = transport.into();
    ctx.external_agent = true;
    unpack(h.api().invoke(
        &ctx,
        "platform.agent.external.call",
        Some(&raw(
            &json!({"token":token,"call":call,"approval":approval}),
        )?),
    ))
}
#[test]
fn external_permissions_replay_and_expiration() -> Result<()> {
    with_services(|h, _, _, _| {
        let owner = Context::default();
        let issue = |mode: &str| call(h, "external.issue", json!({"title":"Sea","mode":mode}));
        for title in ["", " Sea", "Sea\r", "a\nb", "a\0b", &"海".repeat(41)] {
            assert_eq!(
                call(h, "external.issue", json!({"title":title,"mode":"request"})),
                Err(INVALID)
            )
        }
        let read = "platform.workspaces.read";
        let write = "platform.workspaces.change";
        let grants = json!({"enabled":true,"platformOperations":[read,write]});
        h.save("plugin-api-access", None, &grants)?;
        let mut outcomes = BTreeMap::new();
        let issued = issue("request")?;
        let token = string(&issued, "token");
        let sid = string(&issued["session"], "id");
        let session = json!({"action":"session"});
        let external = |req: Value| request(h, token, "http", req, Value::Null);
        let state = external(session.clone())?;
        assert_eq!(state, issued["session"]);
        assert_eq!(token.len(), 110);
        assert!(token.starts_with(&format!("rf_agent_{sid}.")));
        assert!(state.get("credentialDigest").is_none());
        assert!((86395..=86400).contains(&(number(&state, "expiresAt") - now())));
        outcomes.insert(
            "issued",
            json!([state["external"], state["approvalMode"], token.len()]),
        );
        let ordinary = call(h, "sessions.create", json!({}))?;
        assert_eq!(
            call(h, "external.revoke", json!({"id":ordinary["id"]})),
            Err(DENIED)
        );
        let current = external(
            json!({"action":"invoke","pluginKey":tools::PLATFORM,"operation":read,"input":{}}),
        )
        .expect("external workspace read");
        outcomes.insert("read", json!(current.is_object()));
        let stage = json!({"action":"invoke","pluginKey":"journal","operation":"input-frame","input":{"transferId":id()?,"offset":0,"text":"Tide"}});
        outcomes.insert("stage", external(stage.clone()).expect("external stage"));
        let key = id()?;
        let mut change = json!({"action":"invoke","pluginKey":tools::PLATFORM,"operation":write,"input":{"context":h.context,"state":current["state"],"action":"create","name":"Sea"},"requestId":key});
        let mut invalid = change.clone();
        invalid["input"]["extra"] = Value::Null;
        assert_eq!(external(invalid), Err(INVALID));
        assert_eq!(
            request(h, token, "http", change.clone(), json!({})),
            Err(INVALID)
        );
        assert_eq!(
            request(h, token, "mcp", session.clone(), json!({})),
            Err(INVALID)
        );
        assert_eq!(
            external(json!({"action":"catalog","offset":10000})),
            Err(INVALID)
        );
        let unavailable = external(change.clone()).unwrap_err();
        assert_eq!(unavailable, Error("agent_approval_unavailable"));
        outcomes.insert("manual", json!(unavailable.0));
        assert_eq!(
            external(json!({"action":"status","requestId":key})),
            Err(DENIED)
        );
        let full = issue("full-access")?;
        let auto = |req: Value| request(h, string(&full, "token"), "http", req, Value::Null);
        let plan = auto(change.clone())?;
        assert_eq!(plan["status"], "completed", "{plan}");
        outcomes.insert("automatic", json!([plan["automatic"], plan["status"]]));
        outcomes.insert("repeat", json!(auto(change.clone())? == plan));
        for action in ["status", "check"] {
            let req = json!({"action":action,"requestId":key});
            assert_eq!(auto(req.clone())?, plan);
            assert_eq!(external(req), Err(DENIED));
        }
        change["input"]["name"] = json!("Island");
        outcomes.insert("conflict", json!(auto(change.clone()).unwrap_err().0));
        assert_eq!(external(change.clone()), Err(DENIED));
        change["requestId"] = json!(id()?);
        let mcp = |v: Value| request(h, token, "mcp", change.clone(), v);
        let pending = mcp(json!({}))?;
        assert_eq!(pending["status"], "pending");
        assert_eq!(
            mcp(
                json!({"decision":"approve","requestState":super::super::external::signed_state(h,&pending,now()-1)})
            ),
            Err(DENIED)
        );
        let denied = json!({"enabled":false});
        h.save("plugin-api-access", Some(&grants), &denied)?;
        assert_eq!(external(stage), Err(DENIED));
        assert_eq!(
            mcp(
                json!({"decision":"approve","requestState":pending["approvalPrompt"]["requestState"]})
            ),
            Err(DENIED)
        );
        h.save("plugin-api-access", Some(&denied), &grants)?;
        let mut row = h.providers.access(h, &owner, |s| s.session(sid))?;
        let store = |r: &Conversation| {
            h.providers
                .access(h, &owner, |s| s.save(&format!("session:{sid}"), r))
        };
        assert_eq!(row.credential_digest.len(), 129);
        let original = row.credential_digest.clone();
        h.providers.access(h, &owner, |s| {
            let other = Store {
                scope: s.scope.clone(),
                db: s.db,
                secrets: s.secrets,
                path: Path::new("separate"),
            };
            assert!(other.current_external(sid).is_err());
            Ok(())
        })?;
        row.credential_digest
            .replace_range(..64, &digest("another space"));
        store(&row)?;
        outcomes.insert("scope", json!(external(session.clone()).unwrap_err().0));
        row.credential_digest = original;
        row.expires_at = Some(now());
        store(&row)?;
        outcomes.insert("expired", json!(external(session.clone()).unwrap_err().0));
        let guard =
            super::super::external::external_context(h, &owner, string(&full["session"], "id"));
        assert!(guard.check_current().is_ok());
        outcomes.insert(
            "revoked",
            call(h, "external.revoke", json!({"id":full["session"]["id"]}))?,
        );
        assert!(guard.check_current().is_err());
        outcomes.insert("afterRevoke", json!(auto(session).unwrap_err().0));
        let saved = h
            .providers
            .access(h, &owner, |s| s.session(string(&full["session"], "id")))?;
        assert!(saved.credential_digest.is_empty() && saved.expires_at.is_none());
        assert_eq!(outcomes["stage"], 4);
        assert_eq!(outcomes["repeat"], true);
        assert_eq!(outcomes["conflict"], "conflict");
        for field in ["scope", "expired", "afterRevoke"] {
            assert_eq!(outcomes[field], "forbidden")
        }
        println!("External results {}", json!(outcomes));
        Ok(())
    })
}
