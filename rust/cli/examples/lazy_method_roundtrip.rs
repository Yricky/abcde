//! Compile both views of each recovered method with a lazy import. Compare
//! requests and bindings after reparse. No generated code is executed or
//! printed. es2abc reads bounded groups of files from a private directory.
use abcde::{MethodFormat, abc::Abc, analysis::Index, isa::Isa, metadata::RequestPhase};
use abcde_cli::input;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    collections::BTreeMap,
    env, fs,
    path::Path,
    process::{Command, Stdio},
};

#[derive(PartialEq, Eq)]
struct Signature {
    requests: Vec<(String, bool)>,
    bindings: Vec<(String, bool, Option<String>)>,
}

impl Signature {
    fn expected(lowered: &abcde::lower::Lowered) -> Self {
        let mut requests = BTreeMap::new();
        let mut bindings = Vec::new();
        for i in &lowered.imports {
            let lazy = i.phase == RequestPhase::Lazy;
            requests.insert(i.module_request_index, (i.source.clone(), lazy));
            bindings.push((i.source.clone(), lazy, i.imported.clone()));
        }
        bindings.sort();
        Self {
            requests: requests.into_values().collect(),
            bindings,
        }
    }

    fn decoded(abc: &Abc, name: &str) -> Result<Self> {
        let m = abc.module_record(name)?.context("missing fragment")?;
        let mut requests = Vec::new();
        let mut bindings = Vec::new();
        for (i, request) in m.module_requests.iter().enumerate() {
            requests.push((
                request.to_string(),
                m.request_phase(i as u32)? == RequestPhase::Lazy,
            ));
        }
        for i in &m.imports {
            let (request, lazy) = requests
                .get(i.module_request_index as usize)
                .context("bad request")?;
            bindings.push((
                request.clone(),
                *lazy,
                (!i.namespace).then(|| i.import_name.clone()),
            ));
        }
        bindings.sort();
        Ok(Self { requests, bindings })
    }
}

struct Fragment {
    digest: String,
    signature: Signature,
    reads: BTreeMap<(String, String), usize>,
    views: [String; 2],
}

#[derive(Default, Serialize)]
struct View {
    reparsed: usize,
    changed_bindings: usize,
    changed_read_set: usize,
    changed_read_counts_only: usize,
}

#[derive(Default, Serialize)]
struct Summary {
    methods: usize,
    recovered: usize,
    lazy: usize,
    dataflow: usize,
    full: View,
    simplified: View,
}

fn check(compiler: &Path, isa: &Isa, jobs: &[Fragment], summary: &mut Summary) -> Result<()> {
    if jobs.is_empty() {
        return Ok(());
    }
    let dir = tempfile::tempdir()?;
    let mut list = String::new();
    for (n, job) in jobs.iter().enumerate() {
        for (mode, text) in job.views.iter().enumerate() {
            let id = format!("f{n}_{mode}");
            let file = format!("{id}.ts");
            fs::write(dir.path().join(&file), text)?;
            list.push_str(&format!("{file};&{id}&1;esm;{file};entry;false;ts\n"));
        }
    }
    fs::write(dir.path().join("files.txt"), list)?;
    let status = Command::new(compiler)
        .current_dir(dir.path())
        .args([
            "--module",
            "--merge-abc",
            "--target-api-version",
            "18",
            "--opt-level",
            "2",
            "--file-threads",
            "4",
            "--output",
            "out.abc",
            "@files.txt",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()?;
    if !status.success() {
        if jobs.len() > 1 {
            let (a, b) = jobs.split_at(jobs.len() / 2);
            check(compiler, isa, a, summary)?;
            return check(compiler, isa, b, summary);
        }
        println!("{} compile_error", jobs[0].digest);
        return Ok(());
    }
    let abc = Abc::parse(fs::read(dir.path().join("out.abc"))?)?;
    let mut reads = BTreeMap::<&str, BTreeMap<u32, usize>>::new();
    for m in &abc.methods {
        let Some(code) = &m.code else { continue };
        for op in code.decode(isa)? {
            if matches!(
                op.name.as_str(),
                "callruntime.ldlazymodulevar" | "callruntime.wideldlazymodulevar"
            ) {
                let slot = u32::try_from(op.operand(0)?)?;
                *reads
                    .entry(&m.class_name)
                    .or_default()
                    .entry(slot)
                    .or_default() += 1;
            }
        }
    }
    for (n, job) in jobs.iter().enumerate() {
        for (mode, view) in [&mut summary.full, &mut summary.simplified]
            .into_iter()
            .enumerate()
        {
            let name = format!("&f{n}_{mode}&1");
            let result = Signature::decoded(&abc, &name)?;
            view.reparsed += 1;
            if result != job.signature {
                view.changed_bindings += 1;
                println!("{} {mode} bindings", job.digest);
            }
            let metadata = abc.module_record(&name)?.context("missing record")?;
            let mut actual = BTreeMap::new();
            for (slot, count) in reads.remove(name.as_str()).unwrap_or_default() {
                let i = metadata
                    .imports
                    .get(slot as usize)
                    .context("invalid lazy slot")?;
                ensure!(
                    metadata.request_phase(i.module_request_index.into())? == RequestPhase::Lazy,
                    "unexpected eager read"
                );
                *actual
                    .entry((i.module_request.to_string(), i.import_name.clone()))
                    .or_default() += count;
            }
            if !job.reads.keys().eq(actual.keys()) {
                view.changed_read_set += 1;
                println!("{} {mode} reads", job.digest);
            } else if job.reads != actual {
                view.changed_read_counts_only += 1;
            }
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let path = args.next().context("ABC or HAP path")?;
    let path = Path::new(&path);
    let compiler = fs::canonicalize(args.next().context("local es2abc path")?)?;
    ensure!(args.next().is_none(), "unexpected argument");
    let isa = Isa::load()?;
    let mut valid = true;
    for entry in input::entries(path)? {
        let bytes = input::read(path, &entry)?;
        let sha = input::digest(&bytes);
        let abc = Abc::parse(bytes)?;
        let mut jobs = Vec::new();
        let mut summary = Summary {
            methods: abc.methods.len(),
            ..Default::default()
        };
        let mut size = 0;
        for method in &abc.methods {
            let Ok(lowered) = abcde::recover_method(&abc, method, &isa) else {
                continue;
            };
            summary.recovered += 1;
            if lowered.method_format() != MethodFormat::ArkTs {
                continue;
            }
            summary.lazy += 1;
            let digest = input::digest(format!("{sha}:{}", method.offset).as_bytes());
            if Index::method(&lowered)
                .and_then(|index| index.dataflow())
                .is_ok()
            {
                summary.dataflow += 1;
            } else {
                println!("{digest} dataflow");
            }
            let signature = Signature::expected(&lowered);
            let mut reads = BTreeMap::new();
            for origin in &lowered.import_origins {
                if origin.import.phase == RequestPhase::Lazy {
                    *reads
                        .entry((
                            origin.import.source.clone(),
                            origin.import.imported.clone().context("lazy namespace")?,
                        ))
                        .or_default() += 1;
                }
            }
            let method = lowered.into_method(MethodFormat::ArkTs)?;
            let simple = method.simplified_source()?;
            size += simple.len() + method.source.len();
            jobs.push(Fragment {
                digest,
                signature,
                reads,
                views: [method.source, simple],
            });
            if jobs.len() >= 96 || size >= 2 * 1024 * 1024 {
                check(&compiler, &isa, &jobs, &mut summary)?;
                jobs.clear();
                size = 0;
                if summary.lazy % 2000 < 96 {
                    eprintln!("{} lazy methods", summary.lazy);
                }
            }
        }
        check(&compiler, &isa, &jobs, &mut summary)?;
        eprintln!(
            "{}",
            serde_json::json!({"abc_sha256":sha,"summary":summary})
        );
        valid &= summary.dataflow == summary.lazy
            && [&summary.full, &summary.simplified].iter().all(|v| {
                v.reparsed == summary.lazy && v.changed_bindings == 0 && v.changed_read_set == 0
            });
    }
    ensure!(valid, "one or more lazy method checks failed");
    Ok(())
}
