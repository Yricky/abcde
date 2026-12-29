use serde_json::Value;
use std::{fs, path::Path, process::Command};

fn cli(cmd: &str) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_abcde"));
    c.arg(cmd)
        .arg(Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/commonjs/o2.abc"));
    if cmd != "scan-modules" {
        c.args(["--record", "&legacy&1"]);
    }
    c
}

fn json(path: &Path) -> Value {
    serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
}

#[test]
fn explicit_commonjs_views_and_mixed_ark_scans_keep_the_real_body_owner() {
    let tmp = tempfile::tempdir().unwrap();
    for format in ["esm", "arkts"] {
        let result = cli("module").args(["--format", format]).output().unwrap();
        assert!(!result.status.success());
        assert!(result.stdout.is_empty());
    }
    let source = tmp.path().join("output.cjs");
    let sidecar = tmp.path().join("output.json");
    let analysis = tmp.path().join("ir.json");
    assert!(
        cli("module")
            .args(["--format", "commonjs", "--view", "simplified", "--out"])
            .arg(&source)
            .arg("--ir")
            .arg(&sidecar)
            .output()
            .unwrap()
            .status
            .success()
    );
    assert!(
        fs::read_to_string(&source)
            .unwrap()
            .contains("require(\"helper\")")
    );
    let info = json(&sidecar);
    assert_eq!(info["source_extension"], "cjs");
    assert_eq!(info["output_kind"], "recovered_commonjs_module");
    assert_eq!(info["validation"], "oxc_commonjs_wrapper");
    let origin = &info["metadata"]["commonjs"];
    assert_eq!(origin["parameters"][1], "require");
    assert_ne!(origin["initializer"], origin["body_method"]);
    assert!(
        cli("module-ir")
            .arg("--out")
            .arg(&analysis)
            .output()
            .unwrap()
            .status
            .success()
    );
    let ir = json(&analysis);
    assert_eq!(ir["metadata"]["commonjs"], *origin);
    assert_eq!(ir["entry_method"], origin["initializer"]);
    assert_eq!(ir["body"], info["body"]);
    assert_eq!(ir["cfg"], info["cfg"]);
    assert!(ir["dataflow"].is_object());
    assert!(ir["imports"].as_array().unwrap().is_empty());
    for format in ["commonjs", "arkts"] {
        let out = tmp.path().join(format);
        assert!(
            cli("scan-modules")
                .args(["--format", format, "--emit-all", "--out"])
                .arg(&out)
                .output()
                .unwrap()
                .status
                .success()
        );
        let summary = json(&out.join("summary.json"));
        let counts = &summary["entries"][0]["counts"];
        assert_eq!(counts["emitted"], 1);
        assert_eq!(counts["emitted_commonjs"], 1);
        assert_eq!(counts["emitted_with_dependencies"], 0);
        let sample = &summary["entries"][0]["samples"][0];
        assert_eq!(sample["commonjs"], *origin);
        assert_eq!(sample["output_kind"], info["output_kind"]);
        let file = sample["source_file"].as_str().unwrap();
        assert!(file.ends_with(".cjs"));
        assert_ne!(
            fs::read_to_string(out.join("abc-0").join(file)).unwrap(),
            fs::read_to_string(&source).unwrap()
        );
    }
}
