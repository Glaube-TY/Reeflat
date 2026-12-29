use super::*;

#[test]
fn configuration_pages_are_bound_and_patch_is_atomic() -> Result<()> {
    with_extensions(|host, api| {
        let script = "reeflat.registerSettings();reeflat.registerOperation('read',input=>reeflat.readConfiguration(input));";
        let mut package = manifest("paper", script, &[("read", "read")]);
        let fields = (0..19)
            .map(|index| {
                json!({
                    "key":format!("field{index}"),"kind":"text",
                    "group":if index<8 {"书写"} else {"版面"},
                    "label":{"en":format!("Label {index}"),"zh":format!("选项 {index}")},
                    "initial":format!("{index}{}","页".repeat(430))
                })
            })
            .collect::<Vec<_>>();
        package["configuration"] = Value::Array(fields);
        let mut invalid = package.clone();
        invalid["configuration"][0]["group"] = json!(" ");
        assert!(Package::inspect(&archive(&invalid, script)).is_err());
        invalid = package.clone();
        invalid["configuration"][18]["key"] = json!("field0");
        assert!(Package::inspect(&archive(&invalid, script)).is_err());
        install(host, &package, script, true);
        let binding = host.binding("paper")?;
        let target = json!({"context":host.context(),"key":"paper","installationId":binding.installation,
            "installationRevision":binding.revision});
        let invoke = |action: &str, extra: Value| -> Result<Value> {
            let mut input = target.clone();
            input
                .as_object_mut()
                .ok_or(BAD)?
                .extend(extra.as_object().ok_or(BAD)?.clone());
            host.configuration(
                &Context::default(),
                &format!("platform.plugins.configuration.{action}"),
                &input,
            )
        };
        let first = invoke("read", json!({"limit":8}))?;
        assert_eq!(first["fields"].as_array().ok_or(BAD)?.len(), 8);
        assert_eq!(first["fields"][0]["group"], "书写");
        assert_eq!(first["hasPrevious"], false);
        assert_eq!(first["hasNext"], true);
        assert_eq!(first, call(api, "paper/read", json!({"limit":8})));
        let second = invoke("read", json!({"limit":8,"revision":0,"after":"field7"}))?;
        assert_eq!(second["fields"][0]["key"], "field8");
        assert_eq!(second["fields"][0]["group"], "版面");
        assert_eq!(
            first,
            invoke("read", json!({"limit":8,"revision":0,"before":"field8"}))?
        );
        let whole = invoke("read", json!({}))?;
        assert!(encode(&whole["snapshot"])?.len() > 16384);
        let mut change = json!({"requestId":id()?,"revision":0,"patch":true,"values":first["snapshot"]["values"]});
        change["values"]["field0"] = json!(false);
        assert_eq!(invoke("write", change.clone()), Err(INVALID));
        change["values"]["field0"] = json!("新的第一页");
        let result = invoke("write", change.clone())?;
        assert_eq!(result["revision"], 1);
        assert_eq!(result["values"], change["values"]);
        assert_eq!(result, invoke("write", change.clone())?);
        change["values"]
            .as_object_mut()
            .ok_or(BAD)?
            .remove("field1");
        assert_eq!(invoke("write", change), Err(CONFLICT));
        assert_eq!(
            invoke("read", json!({"limit":8,"revision":0,"after":"field7"})),
            Err(CONFLICT)
        );
        let mut second_change = json!({"requestId":id()?,"revision":0,"patch":true,"values":second["snapshot"]["values"]});
        assert_eq!(invoke("write", second_change.clone()), Err(CONFLICT));
        second_change["revision"] = json!(1);
        second_change["values"]["field8"] = json!("第二页");
        invoke("write", second_change)?;
        let end = invoke("read", json!({"limit":8,"revision":2,"after":"field15"}))?;
        assert_eq!(end["fields"].as_array().ok_or(BAD)?.len(), 3);
        assert_eq!(end["hasNext"], false);
        let mut expected = whole["snapshot"]["values"].clone();
        expected["field0"] = json!("新的第一页");
        expected["field8"] = json!("第二页");
        let all = invoke("read", json!({}))?;
        assert_eq!(all["snapshot"]["values"], expected);
        let request = json!({"requestId":id()?,"revision":2,"values":expected});
        let snapshot = invoke("write", request.clone())?;
        assert_eq!(snapshot, invoke("write", request)?);
        assert_eq!(snapshot, invoke("read", json!({}))?["snapshot"]);
        assert_eq!(snapshot["revision"], 3);
        println!(
            "CONFIGURATION_PAGES {}",
            json!({
                "fields":19,"groups":2,"pageLengths":[8,8,3],
                "bytes":encode(&snapshot)?.len(),"revision":3,"stale":"rejected",
                "partial":"rejected","preserved":17,"runner":"paged"
            })
        );
        Ok(())
    })
}
