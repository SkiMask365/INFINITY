use std::{
    fs,
    io::Write,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::atomic::{AtomicUsize, Ordering},
};

static NEXT: AtomicUsize = AtomicUsize::new(0);

struct Fixture(PathBuf);

impl Fixture {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "infinity-tests-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        Self(path)
    }

    fn source(&self, source: &str) -> PathBuf {
        let path = self.0.join("main.inf");
        fs::write(&path, source).unwrap();
        path
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn cli() -> Command {
    Command::new(env!("CARGO_BIN_EXE_infinity"))
}

fn success(mut command: Command) -> String {
    let output = command.output().unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap().trim().to_owned()
}

fn run(subcommand: &str, path: &Path, args: &[&str]) -> Command {
    let mut command = cli();
    command.arg(subcommand).arg(path).args(args);
    command
}

fn example(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../examples")
        .join(name)
}

#[test]
fn language_features_survive_bytecode_roundtrip() {
    let fixture = Fixture::new();
    let source = example("language.inf");
    let bytecode = fixture.0.join("program.ifbc");
    assert_eq!(success(run("run", &source, &[])), "52");
    assert_eq!(
        success(run("run", &source, &["--no-opt", "--workers", "1"])),
        "52"
    );
    let mut build = run("build", &source, &[]);
    build.arg("-o").arg(&bytecode);
    success(build);
    assert_eq!(success(run("run", &bytecode, &[])), "52");
}

#[test]
fn closures_in_separate_functions_keep_distinct_code_and_captures() {
    let fixture = Fixture::new();
    let source = fixture.source(
        r#"
        fn first(x: Int) -> Int {
            let a = || { x + 1 };
            let b = || { x + 2 };
            let c = || { x + 3 };
            a() + b() + c()
        }
        fn second(x: Int) -> Int {
            let nested = || {
                let inner = || { x * 2 };
                inner()
            };
            nested()
        }
        fn main() -> Int { first(1) + second(10) }
    "#,
    );
    assert_eq!(success(run("run", &source, &[])), "29");
}

#[test]
fn reports_type_errors_and_effectful_intentions() {
    let fixture = Fixture::new();
    for (source, diagnostic) in [
        ("fn main() { let x = 1; x = 2; }", "immutable"),
        ("fn f<T>(x: T) -> T { true }", "expected T, found Bool"),
        (
            "fn main() -> Int { match Some(1) { Some(n) => n } }",
            "non-exhaustive",
        ),
        ("fn main() { let x = None(); }", "cannot infer"),
        (
            "fn main() { let x = if true { 1 } else { false }; }",
            "expected Int, found Bool",
        ),
        (
            "fn side() -> Int { print(1); 1 } intent f() -> Int { candidate side(); ensures true; }",
            "effect-free",
        ),
        (
            "fn main() { let x = |n: Int| -> Bool { n }; }",
            "expected Bool",
        ),
        (
            "async fn f() -> Int { 4 } fn g() -> Int { await f() }",
            "await is available",
        ),
    ] {
        let path = fixture.source(source);
        let output = run("check", &path, &[]).output().unwrap();
        assert!(!output.status.success(), "{source}");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains(diagnostic),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
}

#[test]
fn proves_bounded_intentions_and_finds_counterexamples() {
    let source = example("intentions.inf");
    assert_eq!(success(run("run", &source, &[])), "42");
    let proof = success(run(
        "verify",
        &source,
        &["even_at_least", "--int", "-2", "40"],
    ));
    assert!(proof.contains("41 admissible, 2 excluded"));

    let fixture = Fixture::new();
    let source = fixture.source("intent f(x: Bool) -> Bool { candidate x; ensures result; }");
    let output = run("verify", &source, &["f"]).output().unwrap();
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("f(false)"));
}

#[test]
fn folding_preserves_runtime_traps_and_short_circuiting() {
    let fixture = Fixture::new();
    let source = fixture.source("fn main() -> Bool { false && (1 / 0 == 0) }");
    assert_eq!(success(run("run", &source, &[])), "false");
    let source = fixture.source("fn main() -> Int { 9223372036854775807 + 1 }");
    for args in [&[][..], &["--no-opt"][..]] {
        let output = run("run", &source, args).output().unwrap();
        assert!(!output.status.success());
        assert!(String::from_utf8_lossy(&output.stderr).contains("Int overflow"));
    }
}

#[test]
fn scoped_join_runs_cold_tasks_and_orders_buffered_output() {
    let fixture = Fixture::new();
    let source = fixture.source(
        r#"
        async fn task(x: Int) -> Int { print(x); x }
        fn main() -> Int {
            let unused = task(999);
            let pair = await join(task(1), task(2));
            pair.first + pair.second
        }
    "#,
    );
    for workers in ["1", "4"] {
        assert_eq!(
            success(run("run", &source, &["--workers", workers])).replace('\r', ""),
            "1\n2\n3"
        );
    }
}

#[test]
fn joined_tasks_can_make_progress_at_the_same_time() {
    use std::{
        sync::{Condvar, Mutex},
        time::Duration,
    };

    #[derive(Default)]
    struct Rendezvous(Mutex<usize>, Condvar);

    impl infinity_ai::Provider for Rendezvous {
        fn infer(&self, prompt: &str) -> Result<String, String> {
            let mut arrived = self.0.lock().unwrap();
            *arrived += 1;
            self.1.notify_all();
            let (arrived, _) = self
                .1
                .wait_timeout_while(arrived, Duration::from_secs(3), |count| *count < 2)
                .unwrap();
            if *arrived == 2 {
                Ok(prompt.into())
            } else {
                Err("task could not make progress concurrently".into())
            }
        }
    }

    let source = r#"
        async fn task(x: String) -> Result<String, String> { infer(x) }
        fn main() {
            let pair = await join(task("left"), task("right"));
            print(pair.first);
            print(pair.second);
        }
    "#;
    let ast = infinity_parser::parse(source).unwrap();
    let hir = infinity_semantics::analyze(&ast).unwrap();
    let program = infinity_codegen::emit(infinity_ir::lower(&hir)).unwrap();
    let result = infinity_vm::execute(
        &program,
        "main",
        vec![],
        &Rendezvous::default(),
        infinity_vm::Limits::default(),
    )
    .unwrap();
    assert_eq!(result.stdout, "Result::Ok(left)\nResult::Ok(right)\n");
}

#[test]
fn adaptive_execution_collects_hot_sites() {
    let fixture = Fixture::new();
    let source =
        fixture.source("fn main() -> Int { let mut n = 0; while n < 100 { n = n + 1; } n }");
    let output = run("run", &source, &["--profile"]).output().unwrap();
    assert!(output.status.success());
    assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "100");
    assert!(
        String::from_utf8_lossy(&output.stderr)
            .contains("2 specialized integer sites, 185 specialized steps")
    );
}

#[test]
fn disabled_ai_is_a_matchable_result() {
    assert_eq!(
        success(run("run", &example("ai.inf"), &[])),
        "AI provider is disabled"
    );
}

#[test]
fn packages_are_created_and_resolved() {
    let fixture = Fixture::new();
    let project = fixture.0.join("demo");
    success(run("new", &project, &[]));
    assert_eq!(success(run("run", &project, &[])), "Hello, INFINITY!");
    assert!(!run("new", &project, &[]).output().unwrap().status.success());
}

#[test]
fn lsp_publishes_and_clears_diagnostics() {
    let mut child = cli()
        .arg("lsp")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut input = child.stdin.take().unwrap();
    for frame in [
        r#"{"jsonrpc":"2.0","id":1,"method":"initialize","params":{}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/didOpen","params":{"textDocument":{"uri":"file:///test.inf","version":1,"text":"fn main() -> Int { false }"}}}"#,
        r#"{"jsonrpc":"2.0","method":"textDocument/didChange","params":{"textDocument":{"uri":"file:///test.inf","version":2},"contentChanges":[{"text":"fn main() -> Int { 1 }"}]}}"#,
        r#"{"jsonrpc":"2.0","id":2,"method":"shutdown"}"#,
        r#"{"jsonrpc":"2.0","method":"exit"}"#,
    ] {
        write!(input, "Content-Length: {}\r\n\r\n{frame}", frame.len()).unwrap();
    }
    drop(input);
    let output = child.wait_with_output().unwrap();
    assert!(output.status.success());
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(stdout.contains("expected Int, found Bool"));
    assert!(stdout.contains(r#""diagnostics":[],"uri":"file:///test.inf","version":2"#));
}

#[test]
fn recursive_execution_obeys_budget_and_call_limits() {
    let fixture = Fixture::new();
    let source = fixture.source("fn endless() -> Int { endless() } fn main() -> Int { endless() }");
    let full = run("run", &source, &[]).output().unwrap();
    assert!(String::from_utf8_lossy(&full.stderr).contains("depth limit"));
    let limited = run("run", &source, &["--fuel", "8"]).output().unwrap();
    assert!(String::from_utf8_lossy(&limited.stderr).contains("budget exhausted"));
}
