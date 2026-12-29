//! Compile recovered ArkTS and CommonJS with a local es2abc and compare serialized facts.
//! No produced code is executed. Keep each job in a private temporary directory.
//! Output contains hashes and summary counts, never source or compiler output.
use abcde::{
    abc::Abc,
    isa::Isa,
    metadata::ModuleRecord,
    module::recover_module,
    sendable::{self, SendableClass},
};
use abcde_cli::input;
use anyhow::{Context, Result, ensure};
use serde::Serialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::Path,
    process::{Command, Stdio},
    sync::{Arc, Mutex, mpsc},
};

const RECORD: &str = "&roundtrip&1";

#[derive(PartialOrd, Ord, PartialEq, Eq)]
enum Base {
    Local(Vec<String>),
    Import(u16, String),
}

#[derive(PartialOrd, Ord, PartialEq, Eq)]
struct Shared {
    base: Option<Base>,
    super_calls: Vec<(String, i64)>,
    name: String,
    fields: Vec<(String, u32, bool, Option<String>)>,
    members: Vec<(String, bool, u32, u8, u32, bool)>,
    class_reads: BTreeSet<(usize, i64)>,
    imports: BTreeMap<(usize, bool, String, String), usize>,
}

impl Shared {
    fn read(abc: &Abc, isa: &Isa, metadata: &ModuleRecord, c: &SendableClass) -> Result<Self> {
        let mut imports = BTreeMap::new();
        let mut members = Vec::new();
        let mut class_reads = BTreeSet::new();
        let mut super_calls = vec![];
        let ctor = (c.constructor, "<constructor>", false, c.length);
        let functions = c
            .members
            .iter()
            .map(|m| (m.method, m.key.as_str(), m.is_static, m.length));
        for (n, (offset, key, is_static, length)) in
            std::iter::once(ctor).chain(functions).enumerate()
        {
            let method = abc.method(offset).context("missing class member")?;
            let code = method.code.as_ref().context("missing member code")?;
            let instructions = code.decode(isa)?;
            let rest = instructions
                .iter()
                .any(|op| matches!(op.name.as_str(), "copyrestargs" | "wide.copyrestargs"));
            members.push((
                key.to_owned(),
                is_static,
                length,
                method.function_kind(),
                code.num_args,
                rest,
            ));
            for op in instructions {
                if n == 0 {
                    let name = op.name.strip_prefix("wide.").unwrap_or(&op.name);
                    match name {
                        "supercallthisrange" => super_calls.push((
                            name.into(),
                            op.operand(usize::from(!op.name.starts_with("wide.")))?,
                        )),
                        "supercallspread" | "callruntime.supercallforwardallargs" => {
                            super_calls.push((name.into(), 0))
                        }
                        _ => {}
                    }
                }
                if op.name == "callruntime.ldsendableclass" {
                    class_reads.insert((n, op.operand(0)?));
                }
                if op.name.contains("sendableexternalmodulevar")
                    || op.name.contains("lazysendablemodulevar")
                {
                    let slot = usize::try_from(op.operand(0)?)?;
                    let import = metadata
                        .imports
                        .get(slot)
                        .context("invalid shared import")?;
                    *imports
                        .entry((
                            n,
                            op.name.contains("lazy"),
                            import.module_request.to_string(),
                            import.import_name.clone(),
                        ))
                        .or_default() += 1;
                }
            }
        }
        let base = if let Some(offset) = c.base_read_offset {
            let ops = abc
                .method(c.owner_method)
                .and_then(|m| m.code.as_ref())
                .context("missing shared owner")?
                .decode(isa)?;
            let load = ops
                .iter()
                .find(|op| op.offset == offset)
                .context("missing base read")?;
            let slot = u32::try_from(load.operand(0)?)?;
            Some(if load.name.ends_with("ldlocalmodulevar") {
                let mut exports = metadata
                    .local_exports
                    .iter()
                    .filter(|e| e.slot == slot)
                    .map(|e| e.export_name.clone())
                    .collect::<Vec<_>>();
                ensure!(!exports.is_empty(), "missing local shared base");
                exports.sort();
                Base::Local(exports)
            } else {
                let i = metadata
                    .imports
                    .get(slot as usize)
                    .context("invalid imported base")?;
                Base::Import(i.module_request_index, i.import_name.clone())
            })
        } else {
            None
        };
        Ok(Self {
            base,
            super_calls,
            name: c.name.clone(),
            fields: c
                .fields
                .iter()
                .map(|f| {
                    let value = f
                        .initial_value
                        .as_ref()
                        .map(serde_json::to_string)
                        .transpose()?;
                    ensure!(value.is_some() == f.is_static, "missing static field value");
                    Ok((f.name.clone(), f.type_mask, f.is_static, value))
                })
                .collect::<Result<_>>()?,
            members,
            class_reads,
            imports,
        })
    }
}

// Names and offsets are regenerated. Compare a multiset of function
// kinds and their per-function module request sets. Duplicate references
// collapse in the runtime annotation, duplicate functions must not.
#[derive(PartialOrd, Ord, PartialEq, Eq)]
struct Concurrent {
    asynchronous: bool,
    requests: BTreeSet<u32>,
}

#[derive(PartialEq, Eq)]
struct Surface {
    commonjs: bool,
    shared_module: bool,
    requests: Vec<(String, bool)>,
    imports: Vec<(u16, String, bool)>,
    local: Vec<Vec<String>>,
    indirect: Vec<(u16, String, String)>,
    stars: Vec<u16>,
    shared: Vec<Shared>,
    concurrent: Vec<Concurrent>,
}

impl Surface {
    fn new(
        m: &ModuleRecord,
        mut shared: Vec<Shared>,
        mut concurrent: Vec<Concurrent>,
    ) -> Result<Self> {
        let mut imports = m
            .imports
            .iter()
            .filter(|entry| !entry.namespace)
            .map(|i| (i.module_request_index, i.import_name.clone(), i.namespace))
            .collect::<Vec<_>>();
        // Multiple namespace aliases may be synthesized for the same request.
        imports.extend(
            m.imports
                .iter()
                .filter(|i| i.namespace)
                .map(|i| (i.module_request_index, String::new(), true)),
        );
        imports.sort();
        imports.dedup();
        // Preserve alias groups even if the compiler renumbers module slots.
        let mut aliases = BTreeMap::<u32, Vec<String>>::new();
        for entry in &m.local_exports {
            aliases
                .entry(entry.slot)
                .or_default()
                .push(entry.export_name.clone());
        }
        let mut local = aliases.into_values().collect::<Vec<_>>();
        for group in &mut local {
            group.sort();
        }
        local.sort();
        let mut indirect = m
            .indirect_exports
            .iter()
            .map(|e| {
                (
                    e.module_request_index,
                    e.import_name.clone(),
                    e.export_name.clone(),
                )
            })
            .collect::<Vec<_>>();
        indirect.sort();
        shared.sort();
        concurrent.sort();
        Ok(Self {
            commonjs: m.commonjs.is_some(),
            shared_module: m.shared,
            requests: m
                .module_requests
                .iter()
                .enumerate()
                .map(|(n, s)| {
                    Ok((
                        s.to_string(),
                        m.request_phase(n as u32)? == abcde::metadata::RequestPhase::Lazy,
                    ))
                })
                .collect::<Result<_>>()?,
            imports,
            local,
            indirect,
            stars: m
                .star_exports
                .iter()
                .map(|e| e.module_request_index)
                .collect(),
            shared,
            concurrent,
        })
    }
    fn decoded(bytes: Vec<u8>, isa: &Isa) -> Result<Self> {
        let abc = Abc::parse(bytes)?;
        let m = if abc.is_commonjs(RECORD)? {
            ModuleRecord::commonjs(abcde::commonjs::verify(&abc, RECORD, isa)?)
        } else {
            abc.module_record(RECORD)?
                .context("missing module record")?
        };
        let mut shared = vec![];
        let mut checked_classes = None;
        let mut concurrent = vec![];
        for method in &abc.methods {
            let Some(code) = &method.code else { continue };
            let instructions = code.decode(isa)?;
            if method.function_kind() == 7 {
                let returns = instructions
                    .iter()
                    .filter(|i| matches!(i.name.as_str(), "return" | "returnundefined"))
                    .count();
                let notifications = instructions
                    .iter()
                    .filter(|i| i.name == "callruntime.notifyconcurrentresult")
                    .count();
                ensure!(notifications == returns, "unpaired concurrent results");
                concurrent.push(Concurrent {
                    asynchronous: instructions.iter().any(|i| i.name == "asyncfunctionenter"),
                    requests: abc
                        .concurrent_requests(method)?
                        .context("concurrent request set missing")?,
                });
            }
            for i in instructions.iter().filter(|op| op.name == sendable::DEFINE) {
                let mut class = sendable::decode(&abc, method, i)?;
                let had_super = abc
                    .method(class.constructor)
                    .and_then(|m| m.code.as_ref())
                    .context("missing constructor")?
                    .decode(isa)?
                    .iter()
                    .any(|op| op.name.contains("supercall"));
                if class.fields.iter().any(|f| f.is_static) || had_super {
                    // Recheck static writes and guarded base reads in the
                    // newly compiled owner before comparing their targets.
                    let classes = match &mut checked_classes {
                        Some(classes) => classes,
                        cache => cache.insert(
                            recover_module(&abc, RECORD, isa)?
                                .lowered
                                .classes
                                .into_iter()
                                .filter_map(|origin| origin.sendable)
                                .map(|c| ((c.owner_method, c.instruction_offset), c))
                                .collect::<BTreeMap<_, _>>(),
                        ),
                    };
                    class = classes
                        .remove(&(method.offset, i.offset))
                        .context("missing checked shared definition")?;
                }
                shared.push(Shared::read(&abc, isa, &m, &class)?);
            }
        }
        Self::new(&m, shared, concurrent)
    }
}

struct Job {
    hash: String,
    original: Surface,
    full: String,
    simplified: String,
}

#[derive(Debug, Default, Serialize)]
struct Summary {
    attempted: usize,
    compiled: usize,
    reparsed: usize,
    changed_requests: usize,
    changed_imports: usize,
    changed_exports: usize,
    concurrent_functions: usize,
    changed_concurrent_structure: usize,
    commonjs_modules: usize,
    shared_classes: usize,
    shared_modules: usize,
    changed_module_kind: usize,
    changed_shared_structure: usize,
    changed_shared_read_counts_only: usize,
}

impl Summary {
    fn check(
        &mut self,
        compiler: &Path,
        isa: &Isa,
        job: &Job,
        mode: &str,
        source: &str,
    ) -> Result<()> {
        self.attempted += 1;
        self.shared_classes += job.original.shared.len();
        self.shared_modules += usize::from(job.original.shared_module);
        self.concurrent_functions += job.original.concurrent.len();
        let dir = tempfile::tempdir()?;
        let (flag, filename) = if job.original.commonjs {
            self.commonjs_modules += 1;
            ("--commonjs", "input.js")
        } else {
            ("--module", "input.ts")
        };
        let src = dir.path().join(filename);
        let bin = dir.path().join("output.abc");
        fs::write(&src, source)?;
        let status = Command::new(compiler)
            .current_dir(dir.path())
            .args([
                flag,
                "--merge-abc",
                "--target-api-version",
                "18",
                "--opt-level",
                "2",
                "--record-name",
                RECORD,
                "--output",
                "output.abc",
                filename,
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()?;
        let note = |reason: &str| println!("{} {mode} {reason}", job.hash);
        if !status.success() || !bin.is_file() {
            note("compile_error");
            return Ok(());
        }
        self.compiled += 1;
        let Ok(after) = Surface::decoded(fs::read(bin)?, isa) else {
            note("decode_error");
            return Ok(());
        };
        self.reparsed += 1;
        let before = &job.original;
        if before.shared_module != after.shared_module || before.commonjs != after.commonjs {
            self.changed_module_kind += 1;
            note("module_kind");
        }
        if before.requests != after.requests {
            self.changed_requests += 1;
            note("requests");
        }
        if before.imports != after.imports {
            self.changed_imports += 1;
            note("imports");
        }
        if before.local != after.local
            || before.indirect != after.indirect
            || before.stars != after.stars
        {
            self.changed_exports += 1;
            note("exports");
        }
        if before.concurrent != after.concurrent {
            self.changed_concurrent_structure += 1;
            note("concurrent_structure");
        }
        if before.shared != after.shared {
            // Compare the same class/method/mask and per-method import sets
            // independently of the number of static load sites.
            fn same_structure(a: &[Shared], b: &[Shared]) -> bool {
                fn keys(shared: &[Shared]) -> Vec<impl Ord + '_> {
                    let mut result = shared
                        .iter()
                        .map(|v| {
                            (
                                &v.name,
                                &v.fields,
                                &v.members,
                                &v.class_reads,
                                &v.base,
                                &v.super_calls,
                                v.imports.keys().collect::<Vec<_>>(),
                            )
                        })
                        .collect::<Vec<_>>();
                    result.sort();
                    result
                }
                keys(a) == keys(b)
            }
            if same_structure(&before.shared, &after.shared) {
                self.changed_shared_read_counts_only += 1;
            } else {
                self.changed_shared_structure += 1;
                note("shared_structure");
            }
        }
        Ok(())
    }
    fn valid(&self) -> bool {
        self.attempted == self.reparsed
            && self.changed_module_kind == 0
            && self.changed_requests == 0
            && self.changed_imports == 0
            && self.changed_exports == 0
            && self.changed_concurrent_structure == 0
            && self.changed_shared_structure == 0
    }

    fn merge(&mut self, other: Self) {
        self.attempted += other.attempted;
        self.compiled += other.compiled;
        self.reparsed += other.reparsed;
        self.changed_requests += other.changed_requests;
        self.changed_imports += other.changed_imports;
        self.changed_exports += other.changed_exports;
        self.concurrent_functions += other.concurrent_functions;
        self.changed_concurrent_structure += other.changed_concurrent_structure;
        self.commonjs_modules += other.commonjs_modules;
        self.shared_modules += other.shared_modules;
        self.changed_module_kind += other.changed_module_kind;
        self.shared_classes += other.shared_classes;
        self.changed_shared_structure += other.changed_shared_structure;
        self.changed_shared_read_counts_only += other.changed_shared_read_counts_only;
    }
}

fn main() -> Result<()> {
    let mut args = env::args_os().skip(1);
    let path = args.next().context("expected ABC or HAP file")?;
    let path = Path::new(&path);
    let compiler = fs::canonicalize(args.next().context("expected path to local es2abc")?)?;
    let workers = args
        .next()
        .map_or(Ok(2), |v| v.to_string_lossy().parse::<usize>())?;
    ensure!(
        (1..=8).contains(&workers) && args.next().is_none(),
        "expected 1 to 8 workers"
    );
    let isa = Isa::load()?;
    let mut valid = true;
    for entry in input::entries(path)? {
        let bytes = input::read(path, &entry)?;
        let sha = input::digest(&bytes);
        let abc = Abc::parse(bytes)?;
        let (send, receive) = mpsc::sync_channel::<Job>(workers);
        let jobs = Arc::new(Mutex::new(receive));
        let (full, simplified) = std::thread::scope(|scope| -> Result<_> {
            let mut handles = Vec::new();
            for _ in 0..workers {
                let jobs = Arc::clone(&jobs);
                let compiler = &compiler;
                let isa = &isa;
                handles.push(scope.spawn(move || -> Result<_> {
                    let mut full = Summary::default();
                    let mut simplified = Summary::default();
                    loop {
                        let Ok(job) = jobs.lock().unwrap().recv() else {
                            break;
                        };
                        full.check(compiler, isa, &job, "full", &job.full)?;
                        simplified.check(compiler, isa, &job, "simplified", &job.simplified)?;
                    }
                    Ok((full, simplified))
                }));
            }
            // A failed worker must close its receiver. Drop the parent copy
            // so send cannot wait forever if all compiler invocations fail.
            drop(jobs);
            let mut disconnected = false;
            for (n, class) in abc.classes.iter().enumerate() {
                if n % 1000 == 0 {
                    eprintln!("{n}/{} records", abc.classes.len());
                }
                let Ok(m) = recover_module(&abc, &class.name, &isa) else {
                    continue;
                };
                let shared = m
                    .lowered
                    .classes
                    .iter()
                    .filter_map(|c| c.sendable.as_ref())
                    .map(|c| Shared::read(&abc, &isa, &m.metadata, c))
                    .collect::<Result<_>>()?;
                let concurrent = m
                    .lowered
                    .concurrent_origins
                    .iter()
                    .map(|o| Concurrent {
                        asynchronous: o.asynchronous,
                        requests: o.module_requests.clone(),
                    })
                    .collect();
                let job = Job {
                    hash: input::digest(class.name.as_bytes()),
                    original: Surface::new(&m.metadata, shared, concurrent)?,
                    full: m.emit(m.archive_format())?,
                    simplified: m.simplified_source(m.archive_format())?,
                };
                if send.send(job).is_err() {
                    disconnected = true;
                    break;
                }
            }
            drop(send);
            let mut full = Summary::default();
            let mut simplified = Summary::default();
            for handle in handles {
                let (a, b) = handle
                    .join()
                    .map_err(|_| anyhow::anyhow!("worker panicked"))??;
                full.merge(a);
                simplified.merge(b);
            }
            ensure!(!disconnected, "compiler workers disconnected");
            Ok((full, simplified))
        })?;
        valid &= full.valid() && simplified.valid();
        eprintln!(
            "{}",
            serde_json::json!({"abc_sha256":sha,"records":abc.classes.len(),"full":full,"simplified":simplified})
        );
    }
    ensure!(valid, "one or more round-trip checks failed");
    Ok(())
}
