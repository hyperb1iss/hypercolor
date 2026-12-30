use super::{
    Arc, EffectAuthor, LIVECODE_HTML, Value, execute_tool_response_as, execute_tool_with_state, fs,
    isolated_state_with_tempdir, json, live_zone, scene_named, seed_zone_rig,
};

#[tokio::test]
async fn live_branch_stages_a_new_base_with_scoped_layers_and_hands_back_the_original() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let rig = seed_zone_rig(&state).await;
    let call = |tool: &'static str, args: Value| {
        let state = Arc::clone(&state);
        async move {
            execute_tool_with_state(tool, &args, &state)
                .await
                .expect("MCP call")
        }
    };
    call("set_brightness", json!({"zone":"Custom","brightness":84})).await;
    let blank = call("create_scene", json!({"name":"Empty","zones":["Custom"]})).await;
    assert_eq!(scene_named(&state, "Empty").await.zones[0].brightness, 0.84);
    call("cleanup", json!({"cleanup_token":blank["cleanup_token"]})).await;
    for index in 0..7 {
        call("add_layer", json!({"zone":"Custom","effect":"Current","outputs":["custom-zone"],
            "name":format!("Overlay {index}"), "controls":{"speed":24}, "adjust":{"brightness":1.05}})).await;
    }
    let original = live_zone(&state, &rig.custom_id).await;
    let other = live_zone(&state, &rig.primary_id).await;
    let effect = call("install_effect", json!({"html":LIVECODE_HTML})).await;
    let mut recipe = json!({"name":"Draft","mutation_mode":"live",
        "zones":[{"zone":rig.custom_id, "effect":effect["id"]}]});
    let preview = call("compose_scene", recipe.clone()).await;
    assert!(preview.get("cleanup_token").is_none());
    assert_eq!(preview["zones"][0]["brightness"], 84);
    recipe["preview"] = json!(false);
    recipe["revision"] = preview["revision"].clone();
    recipe["run_epoch"] = preview["run_epoch"].clone();
    let saved = call("compose_scene", recipe).await;
    assert_eq!(
        live_zone(&state, &rig.custom_id).await.layers,
        original.layers
    );
    let remove_effect = json!({"cleanup_token":effect["cleanup_token"]});
    let remove_scene = json!({"cleanup_token":saved["cleanup_token"]});
    assert!(
        execute_tool_with_state("cleanup", &remove_effect, &state)
            .await
            .is_err()
    );
    call(
        "activate_scene",
        json!({"name":saved["scene_id"],"transition_ms":0,
        "revision":saved["revision"],"run_epoch":saved["run_epoch"]}),
    )
    .await;
    assert!(
        execute_tool_with_state("cleanup", &remove_scene, &state)
            .await
            .is_err()
    );
    let active = live_zone(&state, &rig.custom_id).await;
    assert_eq!(active.brightness, original.brightness);
    assert_eq!(&active.layers[1..], original.layers.as_slice());
    call(
        "adjust_controls",
        json!({"zone":rig.custom_id,"layer":active.layers[0].id,
        "values":{"speed":{"kind":"float","value":1.7}}}),
    )
    .await;
    assert_eq!(
        live_zone(&state, &rig.primary_id).await.layers,
        other.layers
    );
    call("deactivate_scene", json!({"name":saved["scene_id"]})).await;
    assert_eq!(
        live_zone(&state, &rig.custom_id).await.layers,
        original.layers
    );
    call("cleanup", remove_scene).await;
    call("cleanup", remove_effect).await;
    assert!(!std::path::Path::new(effect["path"].as_str().expect("path")).exists());
}

#[tokio::test]
async fn edits_and_removal_require_the_latest_private_receipt_and_unchanged_source() {
    let (state, _tmp) = isolated_state_with_tempdir();
    let install = json!({"html":LIVECODE_HTML,"file_name":"probe.html"});
    let first = execute_tool_with_state("install_effect", &install, &state)
        .await
        .expect("install");
    let file = first["path"].as_str().expect("path");
    let token = json!({"cleanup_token":first["cleanup_token"]});
    assert!(
        execute_tool_response_as(EffectAuthor::Guest, "cleanup", &token, &state)
            .await
            .is_err()
    );
    for edits in [
        json!([{"old":"frame","new":"first"},{"old":"absent","new":"second"}]),
        json!([{"old":"<","new":"ambiguous"}]),
        json!([{"old":"<title>Livecode Probe</title>","new":""}]),
    ] {
        let mut args = token.clone();
        args["edits"] = edits;
        assert!(
            execute_tool_with_state("install_effect", &args, &state)
                .await
                .is_err()
        );
        assert_eq!(
            fs::read_to_string(file).expect("original page"),
            LIVECODE_HTML
        );
    }
    let mut edit = token.clone();
    edit["edits"] = json!([{"old":"frame","new":"first"},{"old":"first","new":"second"}]);
    let patched = execute_tool_with_state("install_effect", &edit, &state)
        .await
        .expect("patch");
    assert_eq!(first["id"], patched["id"]);
    assert_eq!(
        fs::read_to_string(file).expect("edited page"),
        LIVECODE_HTML.replace("frame", "second")
    );
    assert!(
        execute_tool_with_state("cleanup", &token, &state)
            .await
            .is_err()
    );
    let replaced = execute_tool_with_state("install_effect", &install, &state)
        .await
        .expect("reinstall");
    assert!(replaced.get("cleanup_token").is_none());
    let stale = json!({"cleanup_token":patched["cleanup_token"]});
    assert!(
        execute_tool_with_state("cleanup", &stale, &state)
            .await
            .is_err()
    );
    assert_eq!(fs::read_to_string(file).expect("user page"), LIVECODE_HTML);
}

#[tokio::test]
async fn an_install_cannot_claim_a_builtin_identity() {
    let (state, _dir) = isolated_state_with_tempdir();
    let html = LIVECODE_HTML.replace("</head>", r#"<meta builtin-id="web_viewport"></head>"#);
    let refusal = execute_tool_with_state("install_effect", &json!({"html":html}), &state)
        .await
        .expect_err("reserved effect");
    assert!(refusal.to_string().contains("builtin-id"), "{refusal}");
}

#[tokio::test]
async fn identical_upload_revokes_the_previous_creators_rights() {
    let (state, _dir) = isolated_state_with_tempdir();
    let upload = json!({"html":LIVECODE_HTML});
    let first = execute_tool_with_state("install_effect", &upload, &state)
        .await
        .expect("create");
    let second = execute_tool_with_state("install_effect", &upload, &state)
        .await
        .expect("replace");
    assert!(second.get("cleanup_token").is_none());
    let token = json!({"cleanup_token":first["cleanup_token"]});
    assert!(
        execute_tool_with_state("cleanup", &token, &state)
            .await
            .is_err()
    );
    let mut rewrite = token;
    rewrite["html"] = json!(LIVECODE_HTML.replace("frame", "different"));
    assert!(
        execute_tool_with_state("install_effect", &rewrite, &state)
            .await
            .is_err()
    );
    assert_eq!(
        fs::read_to_string(first["path"].as_str().expect("path")).expect("file"),
        LIVECODE_HTML
    );
}

#[tokio::test]
async fn external_replacement_with_identical_content_invalidates_cleanup() {
    let (state, _dir) = isolated_state_with_tempdir();
    let page = execute_tool_with_state("install_effect", &json!({"html":LIVECODE_HTML}), &state)
        .await
        .expect("create");
    let path = page["path"].as_str().expect("path");
    fs::write(path, LIVECODE_HTML).expect("external rewrite");
    fs::File::options()
        .write(true)
        .open(path)
        .expect("file")
        .set_modified(std::time::UNIX_EPOCH)
        .expect("distinguish writes even on a coarse filesystem clock");
    execute_tool_with_state(
        "cleanup",
        &json!({"cleanup_token":page["cleanup_token"]}),
        &state,
    )
    .await
    .expect_err("a new file version belongs to its writer");
    assert_eq!(fs::read_to_string(path).expect("page"), LIVECODE_HTML);
}

#[tokio::test]
async fn page_receipt_survives_parent_normalization_and_respects_favorites() {
    let dir = tempfile::tempdir().expect("isolated");
    let parent = dir.path().join("sub");
    fs::create_dir(&parent).expect("subdirectory");
    let state = super::AppStateBuilder::new(parent.join("..").join("data")).build();
    let first = execute_tool_with_state("install_effect", &json!({"html":LIVECODE_HTML}), &state)
        .await
        .expect("create");
    let patched = execute_tool_with_state(
        "install_effect",
        &json!({"cleanup_token": first["cleanup_token"],
        "edits":[{"old":"frame","new":"edited"}]}),
        &state,
    )
    .await
    .expect("edit");
    let id = super::EffectId::new(first["id"].as_str().expect("ID").parse().expect("UUID"));
    state
        .library_store()
        .upsert_favorite(id, 1)
        .await
        .expect("favorite");
    let token = json!({"cleanup_token": patched["cleanup_token"]});
    assert!(
        execute_tool_with_state("cleanup", &token, &state)
            .await
            .is_err()
    );
    state
        .library_store()
        .remove_favorite(id)
        .await
        .expect("unfavorite");
    execute_tool_with_state("cleanup", &token, &state)
        .await
        .expect("remove");
    assert!(state.domains.effects.metadata(id).await.is_none());
}

#[tokio::test]
async fn cleanup_refuses_a_default_display_face() {
    let (state, _dir) = isolated_state_with_tempdir();
    let state = Arc::new(state);
    let device = super::insert_test_display_device(&state, "LCD").await;
    let html = LIVECODE_HTML
        .replace("</head>", r#"<meta category="display"></head>"#)
        .replace(
            r#"<canvas id="exCanvas"></canvas>"#,
            r#"<div id="faceContainer"></div>"#,
        );
    let face = execute_tool_with_state("install_effect", &json!({"html":html}), &state)
        .await
        .expect("face");
    execute_tool_with_state(
        "set_display_face",
        &json!({"device":device.to_string(),"effect_id":face["id"]}),
        &state,
    )
    .await
    .expect("default face");
    let refusal = execute_tool_with_state(
        "cleanup",
        &json!({"cleanup_token":face["cleanup_token"]}),
        &state,
    )
    .await
    .expect_err("face remains installed");
    assert!(refusal.to_string().contains("display"), "{refusal}");
}
