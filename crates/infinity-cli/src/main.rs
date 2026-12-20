//! The INFINITY compiler driver, VM runner, and editor entry point.
use infinity_ai::{CommandProvider, Disabled, Provider};
use infinity_ast::{Diagnostic, Span};
use infinity_codegen::Bytecode;
use infinity_runtime::Value;
use infinity_vm::Limits;
use std::{
    env, fs,
    io::{self, Read},
    path::{Path, PathBuf},
    process::ExitCode,
    time::Duration,
};

const HELP: &str = "INFINITY 0.1.0\nDon't program instructions. Program intentions.\n\n\
    infinity check <file.inf|package>\n\
    infinity run <file.inf|file.ifbc|package> [--no-opt] [--profile] [--fuel N] [--workers N]\n\
      [--ai-command EXECUTABLE] [--ai-arg ARG]...\n\
    infinity build <file.inf|package> [-o file.ifbc] [--no-opt]\n\
    infinity emit-ir <file.inf|package>\n\
    infinity verify <file.inf|package> <intention> [--int MIN MAX]\n\
    infinity new <directory>\n\
    infinity lsp\n";

fn main() -> ExitCode {
    match drive(
        env::args_os()
            .skip(1)
            .map(|arg| {
                arg.into_string()
                    .map_err(|_| "command-line arguments must be UTF-8".to_owned())
            })
            .collect(),
    ) {
        Ok(()) => ExitCode::SUCCESS,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

fn drive(args: Result<Vec<String>, String>) -> Result<(), String> {
    let args = args?;
    let Some((command, parameters)) = args.split_first() else {
        print!("{HELP}");
        return Ok(());
    };
    match command.as_str() {
        "--help" | "-h" | "help" => print!("{HELP}"),
        "--version" | "-V" => println!("infinity {}", env!("CARGO_PKG_VERSION")),
        "lsp" if parameters.is_empty() => {
            infinity_lsp::serve(io::stdin().lock(), io::stdout().lock(), |source| {
                compile(source, true).map(|_| ())
            })
            .map_err(|e| e.to_string())?;
        }
        "new" if parameters.len() == 1 => {
            let path = Path::new(&parameters[0]);
            let project = infinity_package::create(path)?;
            println!("Created {} at {}", project.name, path.display());
        }
        "check" | "run" | "build" | "emit-ir" | "verify" => process(command, parameters)?,
        _ => return Err(format!("invalid command {command:?}. See infinity --help")),
    }
    Ok(())
}

fn front_end(source: &str) -> Result<infinity_ir::Program, Diagnostic> {
    let ast = infinity_parser::parse(source)?;
    let hir = infinity_semantics::analyze(&ast)?;
    Ok(infinity_ir::lower(&hir))
}

fn compile(source: &str, optimize: bool) -> Result<Bytecode, Diagnostic> {
    let mut ir = front_end(source)?;
    if optimize {
        infinity_optimizer::optimize(&mut ir);
    }
    infinity_codegen::emit(ir)
}

fn read(path: &Path, max: usize) -> Result<Vec<u8>, String> {
    let mut bytes = vec![];
    fs::File::open(path)
        .and_then(|file| file.take((max + 1) as u64).read_to_end(&mut bytes))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    if bytes.len() > max {
        return Err(format!("{} exceeds {max} bytes", path.display()));
    }
    Ok(bytes)
}

fn report(path: &Path, source: Option<&str>, error: &Diagnostic) -> String {
    if let Some(source) = source {
        let offset = error.span.start.min(source.len());
        let next = source.as_bytes()[..offset]
            .iter()
            .rposition(|b| *b == b'\n')
            .map_or(0, |n| n + 1);
        let line = source.as_bytes()[..next]
            .iter()
            .filter(|&&b| b == b'\n')
            .count()
            + 1;
        let column = source
            .get(next..offset)
            .map_or(1, |s| s.chars().count() + 1);
        format!("{}:{line}:{column}: {}", path.display(), error.message)
    } else {
        format!("{}: {error}", path.display())
    }
}

fn process(command: &str, args: &[String]) -> Result<(), String> {
    let (path, args) = args.split_first().ok_or("missing source or package path")?;
    let path = PathBuf::from(path);
    let path = if path.is_dir() {
        infinity_package::Package::load(&path)?.entry
    } else {
        path
    };
    let is_bytecode = path.extension().is_some_and(|s| s == "ifbc");
    if is_bytecode && command != "run" {
        return Err("this command needs .inf source".into());
    }
    if !is_bytecode && path.extension().is_none_or(|s| s != "inf") {
        return Err("expected an .inf source, .ifbc bytecode, or local package directory".into());
    }
    let mut options = args.iter();
    let mut limits = Limits::default();
    let mut optimize = true;
    let mut profile = false;
    let mut output = None;
    let mut provider = None;
    let mut provider_args = vec![];
    let mut integers = None;
    let target = if command == "verify" {
        Some(options.next().ok_or("missing intention name")?)
    } else {
        None
    };
    while let Some(flag) = options.next() {
        let arg = |options: &mut std::slice::Iter<'_, String>| {
            options
                .next()
                .cloned()
                .ok_or_else(|| format!("{flag} needs a value"))
        };
        match flag.as_str() {
            "--no-opt" if matches!(command, "run" | "build") && !is_bytecode => {
                optimize = false;
                limits.adaptive = false;
            }
            "--profile" if command == "run" => profile = true,
            "--fuel" if command == "run" => {
                limits.fuel = arg(&mut options)?
                    .parse()
                    .map_err(|_| "invalid instruction budget")?
            }
            "--workers" if command == "run" => {
                limits.workers = arg(&mut options)?
                    .parse()
                    .map_err(|_| "invalid worker count")?;
                if !(1..=16).contains(&limits.workers) {
                    return Err("worker count must be between 1 and 16".into());
                }
            }
            "--ai-command" if command == "run" => {
                let executable = PathBuf::from(arg(&mut options)?)
                    .canonicalize()
                    .map_err(|e| e.to_string())?;
                if !executable.is_file()
                    || cfg!(windows)
                        && !executable
                            .extension()
                            .and_then(|ext| ext.to_str())
                            .is_some_and(|ext| ext.eq_ignore_ascii_case("exe"))
                {
                    return Err("AI provider must be an executable file (.exe on Windows)".into());
                }
                provider = Some(executable);
            }
            "--ai-arg" if command == "run" => provider_args.push(arg(&mut options)?),
            "-o" if command == "build" => output = Some(PathBuf::from(arg(&mut options)?)),
            "--int" if command == "verify" => {
                let low = arg(&mut options)?
                    .parse()
                    .map_err(|_| "invalid Int minimum")?;
                let high = arg(&mut options)?
                    .parse()
                    .map_err(|_| "invalid Int maximum")?;
                integers = Some((low, high));
            }
            _ => return Err(format!("unexpected argument {flag:?} for {command}")),
        }
    }
    let source = if is_bytecode {
        None
    } else {
        Some(
            String::from_utf8(read(&path, 1024 * 1024)?)
                .map_err(|e| format!("invalid UTF-8 source: {e}"))?,
        )
    };
    let diagnostic = |error: Diagnostic| report(&path, source.as_deref(), &error);
    if command == "emit-ir" {
        let ir = front_end(source.as_deref().unwrap()).map_err(diagnostic)?;
        println!("{ir:#?}");
        return Ok(());
    }
    let bytecode = if let Some(source) = &source {
        compile(source, optimize).map_err(diagnostic)?
    } else {
        Bytecode::from_bytes(&read(&path, 8 * 1024 * 1024)?).map_err(diagnostic)?
    };
    match command {
        "check" => println!("Checked {}", path.display()),
        "build" => {
            let output = output.unwrap_or_else(|| path.with_extension("ifbc"));
            if output.extension().is_none_or(|ext| ext != "ifbc") {
                return Err("bytecode output must end in .ifbc".into());
            }
            if output.exists() && fs::canonicalize(&output).ok() == fs::canonicalize(&path).ok() {
                return Err("bytecode output resolves to the source file".into());
            }
            let bytes = bytecode.to_bytes().map_err(diagnostic)?;
            fs::write(&output, bytes).map_err(|e| format!("{}: {e}", output.display()))?;
            println!("Built {}", output.display());
        }
        "run" => {
            if provider.is_none() && !provider_args.is_empty() {
                return Err("--ai-arg requires --ai-command".into());
            }
            let provider: Box<dyn Provider> = match provider {
                Some(executable) => Box::new(CommandProvider {
                    executable,
                    arguments: provider_args,
                    timeout: Duration::from_secs(30),
                }),
                None => Box::new(Disabled),
            };
            let result = infinity_vm::execute(&bytecode, "main", vec![], provider.as_ref(), limits)
                .map_err(|failure| diagnostic(failure.diagnostic))?;
            let value = if matches!(result.value, Value::Unit) {
                None
            } else {
                Some(
                    result
                        .value
                        .render((1024 * 1024usize).saturating_sub(result.stdout.len()))
                        .map_err(|_| "result exceeds output limit")?,
                )
            };
            print!("{}", result.stdout);
            if let Some(value) = value {
                println!("{value}");
            }
            if profile {
                eprintln!(
                    "{} specialized integer sites, {} specialized steps",
                    result.specialized_sites, result.specialized_steps
                );
            }
        }
        "verify" => {
            let name = target.unwrap();
            let proof = infinity_verify::verify(&bytecode, name, integers).map_err(diagnostic)?;
            println!(
                "Verified {name}: {} admissible, {} excluded",
                proof.admissible, proof.excluded
            );
        }
        _ => {
            return Err(diagnostic(Diagnostic::new(
                Span::default(),
                "invalid driver command",
            )));
        }
    }
    Ok(())
}
