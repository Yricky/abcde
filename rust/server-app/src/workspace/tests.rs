use super::*;
use std::{
    io::Write,
    time::{Duration, Instant},
};
fn fixture() -> tempfile::NamedTempFile {
    let mut bytes = vec![0u8; 68];
    bytes[..8].copy_from_slice(b"PANDA\0\0\0");
    bytes[12..16].copy_from_slice(&[13, 0, 1, 0]);
    bytes[28..32].copy_from_slice(&2u32.to_le_bytes());
    bytes[32..36].copy_from_slice(&60u32.to_le_bytes());
    for (i, name) in [b'x', b'y'].into_iter().enumerate() {
        let offset = bytes.len() as u32;
        bytes[60 + i * 4..64 + i * 4].copy_from_slice(&offset.to_le_bytes());
        bytes.extend([7, b'L', name, b';', 0]);
        bytes.extend([0; 8]);
    }
    let length = bytes.len() as u32;
    bytes[16..20].copy_from_slice(&length.to_le_bytes());
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&bytes).unwrap();
    file
}
fn wait(workspace: &Workspace, id: &str) -> Value {
    let start = Instant::now();
    loop {
        let task = workspace.task(id).unwrap();
        if ["complete", "failed", "cancelled"].contains(&task["status"].as_str().unwrap()) {
            return task;
        }
        assert!(
            start.elapsed() < Duration::from_secs(10),
            "task timeout: {task}"
        );
        std::thread::sleep(Duration::from_millis(2));
    }
}
fn run(workspace: &Workspace, request: Value) -> Value {
    let id = workspace.submit(request).unwrap();
    wait(workspace, &id)
}
fn success(workspace: &Workspace, request: Value) -> Value {
    let task = run(workspace, request);
    assert_eq!(task["status"], "complete", "{task}");
    task["result"].clone()
}

#[test]
fn async_module_source_is_returned_through_workspace() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(include_bytes!("../../tests/fixtures/no-await-async.abc"))
        .unwrap();
    let workspace = Workspace::start().unwrap();
    let opened = success(&workspace, json!({"operation":"open","path":file.path()}));
    let module = success(
        &workspace,
        json!({"operation":"module","session":opened["id"],"record":"&module&1"}),
    );
    let source = module["source"].as_str().expect("complete module source");
    assert!(source.contains("async function"), "{source}");
    assert!(source.contains("export"), "{source}");
    abcde::emit::validate(source).unwrap();
    let simplified = module["simplified_source"]
        .as_str()
        .expect("simplified module source");
    assert!(simplified.contains("async function"), "{simplified}");
    assert!(simplified.contains("export { answer };"), "{simplified}");
    assert!(source.contains("__abc_module_0 as answer"), "{source}");
    assert!(simplified.contains("export"), "{simplified}");
    abcde::emit::validate(simplified).unwrap();
    assert!(module["simplification_diagnostic"].is_null());
    assert_eq!(module["exports"]["local"][0]["export_name"], "answer");
    assert_eq!(module["method_count"], 2);
    workspace.shutdown();
}
#[test]
fn lazy_module_source_and_phase_metadata_are_returned_through_workspace() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(include_bytes!("../../tests/fixtures/lazy-import.abc"))
        .unwrap();
    let workspace = Workspace::start().unwrap();
    let opened = success(&workspace, json!({"operation":"open","path":file.path()}));
    let module = success(
        &workspace,
        json!({"operation":"module","session":opened["id"],"record":"&lazy_probe&1"}),
    );
    let source = module["source"]
        .as_str()
        .expect("complete Ark module source");
    assert!(source.contains("import lazy"), "{source}");
    let simplified = module["simplified_source"]
        .as_str()
        .expect("simplified Ark module source");
    assert!(simplified.contains("import lazy { value }"), "{simplified}");
    assert!(
        simplified.contains("export { eagerValue };"),
        "{simplified}"
    );
    // Validate the ordinary-import projection of this controlled fixture;
    // Oxc does not parse Ark's lazy import keyword.
    let projection = simplified
        .lines()
        .map(|line| match line.strip_prefix("import lazy ") {
            Some(import) => format!("import {import}"),
            None => line.to_owned(),
        })
        .collect::<Vec<_>>()
        .join("\n");
    abcde::emit::validate(&projection).unwrap();
    assert!(module["simplification_diagnostic"].is_null());
    assert_eq!(module["source_format"], "arkts");
    assert_eq!(module["source_extension"], "ts");
    assert_eq!(
        module["source_validation"],
        "oxc_projection_ark_imports_unchecked"
    );
    assert_eq!(module["request_phases"], json!(["lazy", "eager"]));
    assert_eq!(module["imports"], json!(["./dep", "./eager"]));
    assert_eq!(module["method_count"], 4);
    assert!(module["phase_table_offset"].as_u64().unwrap() > 0);
    assert_eq!(module["import_bindings"].as_array().unwrap().len(), 3);
    workspace.shutdown();
}

#[test]
fn lazy_bindings_remain_available_when_body_recovery_fails() {
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(include_bytes!(
        "../../tests/fixtures/lazy-unsupported-body.abc"
    ))
    .unwrap();
    let workspace = Workspace::start().unwrap();
    let opened = success(&workspace, json!({"operation":"open","path":file.path()}));
    let module = success(
        &workspace,
        json!({"operation":"module","session":opened["id"],"record":"&lazy_unsupported&1"}),
    );
    assert!(module["source"].is_null());
    assert_eq!(module.get("simplified_source"), Some(&Value::Null));
    assert_eq!(module.get("simplification_diagnostic"), Some(&Value::Null));
    assert!(
        module["diagnostic"]
            .as_str()
            .unwrap()
            .contains("unsupported_closure_kind")
    );
    assert_eq!(module["request_phases"], json!(["lazy"]));
    assert!(module["phase_table_offset"].as_u64().unwrap() > 0);
    assert_eq!(
        module["import_bindings"],
        json!([{
            "slot": 0, "local_name": "value", "import_name": "value",
            "module_request_index": 0, "module_request": "./dep", "namespace": false
        }])
    );
    workspace.shutdown();
}

#[test]
fn actual_magic_open_full_listing_checksum_and_close() {
    let file = fixture();
    let workspace = Workspace::start().unwrap();
    let opened = success(&workspace, json!({"operation":"open","path":file.path()}));
    assert_eq!(opened["kind"], "abc");
    let id = &opened["id"];
    assert_eq!(
        success(&workspace, json!({"operation":"open","path":file.path()}))["id"],
        *id
    );
    assert_eq!(
        success(&workspace, json!({"operation":"abc","session":id}))["class_count"],
        2
    );
    let modules = success(&workspace, json!({"operation":"modules","session":id}));
    assert_eq!(modules["total"], 2);
    assert_eq!(modules["items"].as_array().unwrap().len(), 2);
    assert_eq!(modules["items"][0]["id"], "x");
    assert_eq!(modules["items"][1]["id"], "y");
    assert!(modules.get("offset").is_none());
    assert!(modules.get("limit").is_none());
    assert_eq!(
        run(
            &workspace,
            json!({"operation":"method","session":id,"method":"0","view":"debug"})
        )["error"]["code"],
        "not_found"
    );
    let checksum = success(&workspace, json!({"operation":"checksum","session":id}));
    assert_eq!(checksum["stored"], 0);
    assert_eq!(checksum["matches"], false);
    success(&workspace, json!({"operation":"close","session":id}));
    assert_eq!(
        success(&workspace, json!({"operation":"sessions"})),
        json!([])
    );
    assert_eq!(
        run(&workspace, json!({"operation":"abc","session":id}))["error"]["code"],
        "not_found"
    );
    workspace.shutdown();
    assert!(workspace.submit(json!({"operation":"sessions"})).is_err());
}
#[test]
fn cached_task_and_cached_abc_both_reject_source_change() {
    let file = fixture();
    let workspace = Workspace::start().unwrap();
    let opened = success(&workspace, json!({"operation":"open","path":file.path()}));
    let id = workspace
        .submit(json!({"operation":"abc","session":opened["id"]}))
        .unwrap();
    assert_eq!(wait(&workspace, &id)["status"], "complete");
    file.as_file().set_len(20).unwrap();
    assert_eq!(
        workspace.task(&id).unwrap()["error"]["code"],
        "source_changed"
    );
    assert_eq!(
        run(
            &workspace,
            json!({"operation":"modules","session":opened["id"]})
        )["error"]["code"],
        "source_changed"
    );
    workspace.shutdown();
}
#[test]
fn cancellation_prevents_open_publication_and_finished_registry_is_bounded() {
    let file = fixture();
    let shared = Arc::new(Shared::default());
    let cancelled = Arc::new(AtomicBool::new(true));
    let ctx = Context {
        id: "test".into(),
        shared: shared.clone(),
        cancelled,
    };
    let mut state = operations::State::new().unwrap();
    let result = state.execute(&json!({"operation":"open","path":file.path()}), &ctx);
    assert_eq!(result.unwrap_err().code, "cancelled");
    let workspace = Workspace::start().unwrap();
    for _ in 0..FINISHED_TASKS + 8 {
        success(&workspace, json!({"operation":"sessions"}));
    }
    assert!(workspace.0.shared.registry.lock().unwrap().tasks.len() <= FINISHED_TASKS);
    assert_eq!(workspace.task("t1").unwrap_err().code, "not_found");
    workspace.shutdown();
}
#[test]
fn rejects_unknown_operation_and_unsupported_magic() {
    let workspace = Workspace::start().unwrap();
    assert_eq!(
        workspace
            .submit(json!({"operation":"made_up"}))
            .unwrap_err()
            .code,
        "invalid_request"
    );
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(b"not an ABC").unwrap();
    assert_eq!(
        run(&workspace, json!({"operation":"open","path":file.path()}))["error"]["code"],
        "unsupported"
    );
    workspace.shutdown();
}

fn resource_fixture() -> tempfile::NamedTempFile {
    fn put(bytes: &mut [u8], at: usize, n: u32) {
        bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
    }
    let mut bytes = vec![0; 200];
    bytes[..11].copy_from_slice(b"Restool 1.0");
    put(&mut bytes, 132, 2);
    bytes[136..140].copy_from_slice(b"KEYS");
    put(&mut bytes, 140, 168);
    bytes[148..152].copy_from_slice(b"KEYS");
    put(&mut bytes, 152, 184);
    put(&mut bytes, 156, 1);
    put(&mut bytes, 160, abcde::resindex::KeyParam::TYPE_LANGUAGE);
    put(&mut bytes, 164, 0x656e);
    bytes[168..172].copy_from_slice(b"IDSS");
    put(&mut bytes, 172, 1);
    put(&mut bytes, 176, 0x12345678);
    put(&mut bytes, 180, 200);
    bytes[184..188].copy_from_slice(b"IDSS");
    put(&mut bytes, 188, 1);
    put(&mut bytes, 192, 0x12345678);
    for (i, data) in [b"first".as_slice(), b"second"].into_iter().enumerate() {
        if i == 1 {
            let at = bytes.len() as u32;
            put(&mut bytes, 196, at);
        }
        bytes.extend((12 + data.len() as u32 + 1 + 6).to_le_bytes());
        bytes.extend(9u32.to_le_bytes());
        bytes.extend(0x12345678u32.to_le_bytes());
        bytes.extend((data.len() as u16 + 1).to_le_bytes());
        bytes.extend(data);
        bytes.push(0);
        bytes.extend(6u16.to_le_bytes());
        bytes.extend(b"title\0");
    }
    let size = bytes.len() as u32;
    put(&mut bytes, 128, size);
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&bytes).unwrap();
    file
}
#[test]
fn resources_filter_keeps_types_and_all_qualifiers() {
    let file = resource_fixture();
    let workspace = Workspace::start().unwrap();
    let opened = success(&workspace, json!({"operation":"open","path":file.path()}));
    let session = &opened["id"];
    let rows = success(
        &workspace,
        json!({"operation":"resources","session":session,"query":"0x12345678"}),
    );
    assert_eq!(rows["total"], 1);
    assert_eq!(rows["items"][0]["variant_count"], 2);
    assert_eq!(rows["groups"], json!(["base", "en"]));
    let filtered = success(
        &workspace,
        json!({"operation":"resources","session":session,"type":"media"}),
    );
    assert_eq!(filtered["total"], 0);
    assert_eq!(filtered["types"], json!(["string"]));
    let resource = success(
        &workspace,
        json!({"operation":"resource","session":session,"resource":0x12345678}),
    );
    assert_eq!(resource["variants"].as_array().unwrap().len(), 2);
    assert_eq!(resource["variants"][0]["value"], "first");
    assert_eq!(resource["variants"][1]["value"], "second");
    workspace.shutdown();
}
#[test]
fn resource_matrix_filters_variants_and_returns_every_row() {
    let file = resource_fixture();
    let workspace = Workspace::start().unwrap();
    let opened = success(&workspace, json!({"operation":"open","path":file.path()}));
    let session = &opened["id"];
    let matrix = |query: &str| {
        success(
            &workspace,
            json!({"operation":"resource_matrix","session":session,"query":query}),
        )
    };
    let all = matrix("");
    assert_eq!(all["total"], 1);
    assert_eq!(all["type"], "string");
    assert_eq!(all["counts"]["string"], 1);
    assert_eq!(all["groups"], json!(["base", "en"]));
    assert_eq!(all["items"][0]["variants"].as_array().unwrap().len(), 2);
    assert!(all.get("offset").is_none());
    assert!(all.get("limit").is_none());
    let filtered = matrix("second");
    assert_eq!(filtered["groups"], json!(["en"]));
    assert_eq!(filtered["items"][0]["variants"][0]["value"], "second");
    assert_eq!(matrix("title")["groups"], json!(["base", "en"]));
    assert_eq!(matrix("SECOND")["total"], 0); // Compose case-sensitive search.
    assert_eq!(matrix(""), all);
    workspace.shutdown();
}
#[test]
fn late_cancelled_open_is_discarded_and_close_releases_completed_task_guards() {
    let file = fixture();
    let shared = Arc::new(Shared::default());
    let cancelled = Arc::new(AtomicBool::new(false));
    let ctx = Context {
        id: "test".into(),
        shared,
        cancelled: cancelled.clone(),
    };
    let mut state = operations::State::new().unwrap();
    let request = json!({"operation":"open","path":file.path()});
    let outcome = state.execute(&request, &ctx);
    assert!(outcome.is_ok());
    cancelled.store(true, Ordering::Release);
    assert!(ctx.check().is_err());
    state.discard_cancelled(&request, &outcome);
    cancelled.store(false, Ordering::Release);
    assert_eq!(
        state
            .execute(&json!({"operation":"sessions"}), &ctx)
            .unwrap(),
        json!([])
    );
    let workspace = Workspace::start().unwrap();
    let task = workspace.submit(request).unwrap();
    let opened = wait(&workspace, &task)["result"].clone();
    success(
        &workspace,
        json!({"operation":"close","session":opened["id"]}),
    );
    assert!(
        workspace.0.shared.registry.lock().unwrap().tasks[&task]
            .guards
            .is_empty()
    );
    assert_eq!(workspace.task(&task).unwrap()["error"]["code"], "not_found");
    assert!(workspace.forget(&task));
    assert!(workspace.task(&task).is_err());
    workspace.shutdown();
}

fn search_fixture() -> tempfile::NamedTempFile {
    fn put(bytes: &mut [u8], at: usize, n: u32) {
        bytes[at..at + 4].copy_from_slice(&n.to_le_bytes());
    }
    fn string(bytes: &mut Vec<u8>, value: &str) -> u32 {
        let offset = bytes.len() as u32;
        bytes.push((value.len() * 2) as u8);
        bytes.extend(value.as_bytes());
        bytes.push(0);
        offset
    }
    let mut bytes = vec![0; 112];
    bytes[..8].copy_from_slice(b"PANDA\0\0\0");
    bytes[12..16].copy_from_slice(&[13, 0, 1, 0]);
    let class = string(&mut bytes, "LSearch;");
    bytes.extend([0; 4]);
    bytes.extend([0, 0, 2, 0]);
    let mut methods = Vec::new();
    for _ in 0..2 {
        let method = bytes.len();
        bytes.extend([0; 8]);
        bytes.extend([0, 1]);
        let pointer = bytes.len();
        bytes.extend([0; 4]);
        bytes.push(0);
        methods.push((method, pointer));
    }
    let mut refs = [0x3e, 0, 0].repeat(22);
    refs.extend([0x3e, 1, 0]);
    for ((_, pointer), code) in methods.iter().zip([vec![0x3e], refs]) {
        let offset = bytes.len() as u32;
        put(&mut bytes, *pointer, offset);
        bytes.extend([0, 3, code.len() as u8, 0]);
        bytes.extend(code);
    }
    for ((method, _), name) in methods.iter().zip(["bad_code", "refs"]) {
        let offset = string(&mut bytes, name);
        put(&mut bytes, method + 4, offset);
    }
    let invalid = bytes.len() as u32;
    // One MUTF-8 UTF-16 unit U+D800, intentionally unpaired.
    bytes.extend([2, 0xed, 0xa0, 0x80, 0]);
    let valid = string(&mut bytes, "needle");
    let size = bytes.len() as u32;
    for (at, value) in [
        (16, size),
        (28, 1),
        (32, 100),
        (52, 1),
        (56, 60),
        (60, class),
        (64, size),
        (76, 2),
        (80, 104),
        (100, class),
        (104, invalid),
        (108, valid),
    ] {
        put(&mut bytes, at, value);
    }
    let mut file = tempfile::NamedTempFile::new().unwrap();
    file.write_all(&bytes).unwrap();
    file
}
#[test]
fn string_search_keeps_later_hits_and_reports_bounded_partial_diagnostics() {
    let file = search_fixture();
    let workspace = Workspace::start().unwrap();
    let opened = success(&workspace, json!({"operation":"open","path":file.path()}));
    let request =
        json!({"operation":"search","session":opened["id"],"kind":"string","query":"needle"});
    let result = success(&workspace, request.clone());
    assert_eq!(result["total"], 1);
    assert_eq!(result["items"][0]["text"], "needle");
    assert_eq!(result["items"][0]["pc"], 66);
    assert_eq!(result["complete"], false);
    assert_eq!(result["skipped_methods"], 1);
    assert_eq!(result["skipped_references"], 22);
    assert_eq!(result["diagnostics"].as_array().unwrap().len(), 20);
    assert_eq!(result["diagnostics"][0]["method"]["name"], "bad_code");
    assert!(result["diagnostics"][0].get("pc").is_none());
    assert!(
        result["diagnostics"][1]["message"]
            .as_str()
            .unwrap()
            .contains("unpaired UTF-16")
    );
    let names = success(
        &workspace,
        json!({"operation":"search","session":opened["id"],"kind":"method","query":"bad"}),
    );
    assert_eq!(names["complete"], true);
    assert_eq!(names["skipped_methods"], 0);
    assert_eq!(names["skipped_references"], 0);
    assert_eq!(names["diagnostics"], json!([]));
    file.as_file().set_len(0).unwrap();
    assert_eq!(run(&workspace, request)["error"]["code"], "source_changed");
    workspace.shutdown();
}
