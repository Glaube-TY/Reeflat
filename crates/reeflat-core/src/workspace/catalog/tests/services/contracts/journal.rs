use super::*;

#[test]
fn journal_entries_and_device_draft() -> Result<()> {
    with_services(|host, _, _, _| {
        let send = |op: &str, input| invoke(host, "journal", op, input);
        let entry = id()?;
        let draft = json!({"entryId":entry,"revision":0,"versionId":null,"day":20260228,"minutes":640,"mood":"good","body":"## 今日\n🌊","attempt":null,"conflict":false});
        send("protect-draft", draft.clone())?;
        let path = host
            .root
            .inner
            .lock()
            .unwrap()
            .path
            .join("files/journal/.local/draft.json");
        assert!(path.is_file());
        assert!(!domains(&host.root)?.iter().any(|key| key == "journal"));
        let revision = host.content_revision("journal");
        assert_eq!(send("draft", json!({}))?, draft);
        assert_eq!(host.content_revision("journal"), revision);
        assert_eq!(send("recover-draft", json!({}))?, draft);
        send("clear-draft", json!({"entryId":entry}))?;
        assert!(host.content_revision("journal") > revision);
        assert!(send("draft", json!({}))?.is_null());
        assert!(!path.exists());
        let transfer = id()?;
        let frame = |offset, text: &str| {
            send(
                "input-frame",
                json!({"transferId":transfer,"offset":offset,"text":text}),
            )
        };
        let chunk = "a".repeat(2498) + "🌊";
        for i in 0..4 {
            assert_eq!(frame(i * 2500, &chunk)?, (i + 1) * 2500);
        }
        assert_eq!(frame(9999, "x"), Err(CONFLICT));
        let request = id()?;
        let first = send(
            "save-entry",
            json!({"entryId":entry,"revision":0,"requestId":request,"versionId":null,"day":20260228,"minutes":640,"mood":"good","body":"","transferId":transfer}),
        )?;
        assert_eq!(
            send(
                "entry-outcome",
                json!({"requestId":request,"entryId":entry,"revision":0,"resume":true})
            )?["outcome"],
            "confirmed"
        );
        let page = send("entry", json!({"entryId":entry}))?;
        assert_eq!(page["mood"], "good");
        let tail = send(
            "entry",
            json!({"entryId":entry,"revision":1,"offset":page["nextOffset"]}),
        )?;
        assert_eq!(
            string(&page, "body").to_owned() + string(&tail, "text"),
            chunk.repeat(4)
        );
        assert_eq!(send("open-source-entry", json!({"id":entry}))?["id"], entry);
        assert_eq!(send("open-source-entry", json!({"id":"bad"})), Err(MISSING));
        let save = |body: &str| {
            send(
                "save-entry",
                json!({"entryId":entry,"revision":1,"requestId":id()?,"versionId":first["versionId"],"day":20260228,"minutes":640,"mood":"calm","body":body}),
            )
        };
        assert_eq!(save("\0"), Err(INVALID));
        let second = save("## 今日\nSeashore 🌊")?;
        assert_eq!(save("later"), Err(CONFLICT));
        send("index", json!({}))?;
        assert_eq!(
            send("find", json!({"query":"Seashore"}))?["items"][0]["entryId"],
            entry
        );
        for day in 1..=6 {
            send(
                "save-entry",
                json!({"entryId":id()?,"requestId":id()?,"revision":0,"versionId":null,"day":20260200+day,"minutes":0,"mood":"neutral","body":""}),
            )?;
        }
        let days = send("month-days", json!({"from":20260201,"until":20260301}))?;
        assert_eq!(array(&days, "days").len(), 7);
        let mut range = json!({"from":20260201,"through":20260228});
        let page = send("entries", range.clone())?;
        assert_eq!(array(&page, "items").len(), 6);
        range["cursor"] = page["nextCursor"].clone();
        assert_eq!(array(&send("entries", range)?, "items").len(), 1);
        send(
            "remove-entry",
            json!({"entryId":entry,"requestId":id()?,"versionId":second["versionId"],"revision":2,"day":20260228,"minutes":640}),
        )?;
        let removed = send("entry", json!({"entryId":entry,"deleted":true}))?;
        assert_eq!(
            send(
                "restore-entry",
                json!({"entryId":entry,"requestId":id()?,"versionId":removed["versionId"],"revision":3})
            )?["revision"],
            4
        );
        let asset = asset_round_trip(host, "journal")?;
        assert_eq!(
            send("attachment", json!({"assetId":asset}))?["assetId"],
            asset
        );
        Ok(())
    })
}
