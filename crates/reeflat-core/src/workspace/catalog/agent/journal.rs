use super::*;
use tools::{Output, Target, date, day};

pub(super) fn range(t: &Target, h: &Arc<Host>, ctx: &Context, args: &Value) -> Result<Value> {
    let mut from = date(string(args, "from"))?;
    let through = date(string(args, "through"))?;
    let page = number(args, "page");
    require(
        from.year() > 0
            && through >= from
            && (through - from).whole_days() <= 92
            && (0..=128).contains(&page),
        INVALID,
    )?;
    let mut cursor = String::new();
    for n in 1..=page.max(1) {
        let mut items = vec![];
        for _ in 0..4 {
            let mut last = from;
            while last < through && last.next_day().is_some_and(|v| v.month() == last.month()) {
                last = last.next_day().ok_or(INVALID)?
            }
            let mut query =
                json!({"from":day(&from.to_string())?,"through":day(&last.to_string())?});
            if !cursor.is_empty() {
                query["cursor"] = json!(cursor)
            }
            let result = t.invoke(h, ctx, "entries", &query, "")?;
            items.extend_from_slice(array(&result, "items"));
            cursor = string(&result, "nextCursor").into();
            if cursor.is_empty() {
                if last == through {
                    require(n == page.max(1), INVALID)?;
                    return Ok(json!({"items":items,"nextPage":null}));
                }
                from = last.next_day().ok_or(INVALID)?;
            }
            if !items.is_empty() {
                break;
            }
        }
        if n == page.max(1) {
            return Ok(json!({"items":items,"nextPage":n+1}));
        }
    }
    Err(INVALID)
}
pub(super) fn propose(
    h: &Arc<Host>,
    ctx: &Context,
    t: &Target,
    args: &Value,
    request: &Value,
    today: time::Date,
) -> Result<Output> {
    let name = string(args, "attachmentName");
    let files = array(request, "attachments");
    let selected = files
        .iter()
        .filter(|f| name.is_empty() || f["name"] == name)
        .collect::<Vec<_>>();
    let [file] = selected.as_slice() else {
        return Ok(Output::Reply(
            json!({"status":"selection_required","field":"attachmentName","choices":files.iter().map(|f|&f["name"]).collect::<Vec<_>>()}),
        ));
    };
    let mut key = string(args, "entryId").to_owned();
    if key.is_empty() && string(args, "day").is_empty() {
        let refs = array(request, "context")
            .iter()
            .filter(|r| r["pluginKey"] == "journal")
            .collect::<Vec<_>>();
        if let [r] = refs.as_slice() {
            key = string(r, "entityId").into()
        }
    }
    if key.is_empty() {
        let when = day(&args
            .get("day")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .unwrap_or_else(|| today.to_string()))?;
        let page = t.invoke(h, ctx, "entries", &json!({"from":when,"through":when}), "")?;
        let rows = array(&page, "items");
        if rows.len() != 1 || !page["nextCursor"].is_null() {
            return Ok(Output::Reply(
                json!({"status":"selection_required","field":"entryId","choices":rows,"more":!page["nextCursor"].is_null()}),
            ));
        }
        key = string(&rows[0], "entryId").into()
    }
    require(is_id(&key), INVALID)?;
    let entry = t.invoke(h, ctx, "entry", &json!({"entryId":key}), "")?;
    require(
        entry["entryId"] == key
            && number(&entry, "revision") > 0
            && is_id(string(&entry, "versionId")),
        MISSING,
    )?;
    let input = json!({"entryId":key,"revision":entry["revision"],"versionId":entry["versionId"],"attachmentId":file["id"],"messagePosition":request["userPosition"]});
    let mut a = t.action(
        h,
        "save-entry",
        "journal-attachment",
        input,
        &references::title(string(&entry, "body"), 100),
    )?;
    let entry_day = number(&entry, "day");
    if (10101..=99991231).contains(&entry_day) {
        a["planDay"] = json!(format!(
            "{:04}-{:02}-{:02}",
            entry_day / 10000,
            entry_day / 100 % 100,
            entry_day % 100
        ));
    }
    a["preview"] = file["name"].clone();
    a["allocate"] = json!([
        "assetId",
        "metadataId",
        "uploadRequestId",
        "metadataRequestId"
    ]);
    Ok(Output::Propose(vec![a]))
}
pub(super) fn attach(
    h: &Arc<Host>,
    ctx: &Context,
    t: &Target,
    sid: &str,
    action: &Value,
) -> Result<Value> {
    let target = &action["arguments"];
    let ids = &action["allocated"];
    let request = string(action, "requestId");
    let pos = target["messagePosition"].as_u64().ok_or(BAD)?;
    let message: Message = h.providers.access(h, ctx, |s| {
        s.read(&format!("message:{sid}:{pos:016}"))?.ok_or(MISSING)
    })?;
    let index = message
        .attachments
        .iter()
        .position(|a| target["attachmentId"] == a.id)
        .ok_or(BAD)?;
    let file = &message.attachments[index];
    let bytes = B64
        .decode(message.attachment_contents.get(index).ok_or(BAD)?)
        .map_err(|_| BAD)?;
    require(
        message.role == "user" && bytes.len() == file.size && drafts::valid(&message.attachments),
        BAD,
    )?;
    let entry = t.invoke(h, ctx, "entry", &json!({"entryId":target["entryId"]}), "")?;
    require(
        entry["entryId"] == target["entryId"]
            && entry["versionId"] == target["versionId"]
            && entry["revision"] == target["revision"],
        CONFLICT,
    )?;
    let upload = string(ids, "uploadRequestId");
    let call = |op: &str, args: &Value| t.invoke(h, ctx, op, args, upload);
    let ext = match file.mime.as_str() {
        "image/jpeg" => "jpg",
        "image/gif" => "gif",
        "image/png" => "png",
        "text/plain" => "txt",
        "text/markdown" => "md",
        _ => return Err(BAD),
    };
    let hash = digest(&bytes);
    let mut args = json!({"requestId":upload,"assetId":ids["assetId"],"hash":hash});
    let first = call(
        "asset-begin",
        &json!({"assetId":ids["assetId"],"metadataId":ids["metadataId"],"requestId":upload,"metadataRequestId":ids["metadataRequestId"],"hash":hash,"name":file.name,"extension":ext,"totalBytes":bytes.len()}),
    )?;
    let verify = |a: &Value| {
        is_id(string(a, "assetId"))
            && a["size"] == bytes.len()
            && a["hash"] == hash
            && matches!(string(a, "extension"), "png" | "gif" | "jpg" | "txt" | "md")
    };
    require(verify(&first["asset"]), UNKNOWN)?;
    let asset = if first["status"] == "reused" {
        first["asset"].clone()
    } else {
        require(
            first["status"] == "uploading" && first["asset"]["assetId"] == ids["assetId"],
            CONFLICT,
        )?;
        let mut progress = call("asset-state", &args)?;
        loop {
            let offset = number(&progress, "receivedBytes") as usize;
            let revision = number(&progress, "revision");
            require(
                progress["fileId"] == ids["assetId"]
                    && progress["requestId"] == upload
                    && progress["status"] == "uploading"
                    && revision >= 0
                    && progress["totalBytes"] == bytes.len()
                    && offset <= bytes.len()
                    && progress["ready"] == (offset == bytes.len()),
                UNKNOWN,
            )?;
            args["revision"] = json!(revision);
            if offset == bytes.len() {
                break;
            }
            let end = (offset + 8192).min(bytes.len());
            let mut frame = args.clone();
            frame["offset"] = json!(offset);
            frame["contentBase64"] = json!(B64.encode(&bytes[offset..end]));
            progress = call("asset-append", &frame)?;
            require(
                progress["revision"] == revision + 1 && progress["receivedBytes"] == end,
                UNKNOWN,
            )?;
        }
        let result = call("asset-commit", &args)?;
        require(
            result["status"] == "ready" && result["asset"]["assetId"] == ids["assetId"],
            UNKNOWN,
        )?;
        result["asset"].clone()
    };
    require(verify(&asset) && number(&asset, "revision") > 0, UNKNOWN)?;
    let caption = file
        .name
        .replace('\\', "\\\\")
        .replace('[', "\\[")
        .replace(']', "\\]");
    let image = if string(&asset, "mime").starts_with("image/") {
        "!"
    } else {
        ""
    };
    let key = string(&asset, "assetId");
    let suffix = format!(
        "\n\n{image}[{caption}](attachments/{key}.{} \"rf-asset:{key}\")\n",
        string(&asset, "extension")
    );
    let body_size = if entry["nextOffset"].is_null() {
        string(&entry, "body").len() as u64
    } else {
        string(&entry, "bodyBytes")
            .parse::<u64>()
            .map_err(|_| BAD)?
    };
    let total = body_size.checked_add(suffix.len() as u64).ok_or(BAD)?;
    let mut input = json!({"entryId":target["entryId"],"requestId":request,"revision":target["revision"],"versionId":target["versionId"],"day":entry["day"],"minutes":entry["minutes"],"mood":entry["mood"],"body":""});
    let mut begin = input.clone();
    begin["totalBytes"] = json!(total.to_string());
    let mut progress = t.invoke(
        h,
        ctx,
        "input-frame",
        &json!({"transferId":request,"offset":0,"text":"","start":begin}),
        request,
    )?;
    let mut part = entry;
    let mut used = 0_u64;
    loop {
        let text = part["body"]
            .as_str()
            .or_else(|| part["text"].as_str())
            .ok_or(BAD)?;
        if !text.is_empty() {
            progress = t.invoke(
                h, ctx, "input-frame",
                &json!({"transferId":request,"revision":progress["revision"],"offset":progress["receivedBytes"],"text":text}), request,
            )?;
            used = used.checked_add(text.len() as u64).ok_or(BAD)?;
        }
        if part["nextOffset"].is_null() {
            break;
        }
        require(!text.is_empty() && used < body_size, BAD)?;
        part = t.invoke(
            h, ctx, "entry",
            &json!({"entryId":target["entryId"],"revision":target["revision"],"offset":part["nextOffset"]}), "",
        )?;
        require(part["versionId"] == target["versionId"], CONFLICT)?;
    }
    require(used == body_size, BAD)?;
    let final_frame = t.invoke(
        h, ctx, "input-frame",
        &json!({"transferId":request,"revision":progress["revision"],"offset":progress["receivedBytes"],"text":suffix}), request,
    )?;
    require(final_frame["ready"] == true, UNKNOWN)?;
    input["transferId"] = json!(request);
    t.invoke(h, ctx, "save-entry", &input, request)
}
