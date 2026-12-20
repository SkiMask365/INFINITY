//! Safe bytecode execution, cold tasks, scoped joins, and adaptive integer dispatch.
use infinity_ai::Provider;
use infinity_ast::{Diagnostic, Span};
use infinity_codegen::Bytecode;
use infinity_ir::Op;
use infinity_runtime::{ObjectKind, Value, binary, integer, unary};
use std::{
    collections::BTreeMap,
    fmt::{self, Write},
    sync::atomic::{AtomicUsize, Ordering::Relaxed},
    thread,
};

const MAX_OUTPUT: usize = 1024 * 1024;
const MAX_DEPTH: usize = 48;
const HOT: u8 = 8;

#[derive(Clone, Copy, Debug)]
pub struct Limits {
    pub fuel: usize,
    pub workers: usize,
    pub adaptive: bool,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            fuel: 1_000_000,
            workers: 4,
            adaptive: true,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    Trap,
    RejectedPrecondition,
}

#[derive(Debug)]
pub struct Fault {
    pub diagnostic: Diagnostic,
    pub function: String,
    pub depth: usize,
    pub kind: Failure,
}

impl fmt::Display for Fault {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(out, "{}: {}", self.function, self.diagnostic)
    }
}

impl std::error::Error for Fault {}

#[derive(Debug)]
pub struct Outcome {
    pub value: Value,
    pub stdout: String,
    pub specialized_sites: usize,
    pub specialized_steps: usize,
}

/// Execute an entry point with shared fuel and a bounded number of scoped workers.
pub fn execute(
    program: &Bytecode,
    name: &str,
    args: Vec<Value>,
    provider: &dyn Provider,
    limits: Limits,
) -> Result<Outcome, Fault> {
    let context = Context {
        program,
        provider,
        fuel: AtomicUsize::new(limits.fuel),
        workers: AtomicUsize::new(limits.workers.saturating_sub(1).min(15)),
        adaptive: limits.adaptive,
    };
    let mut vm = Vm::new(&context);
    let value = vm.call(name, args, 0, Span::default(), true)?;
    Ok(Outcome {
        value,
        stdout: vm.output,
        specialized_sites: vm.sites,
        specialized_steps: vm.steps,
    })
}

struct Context<'a> {
    program: &'a Bytecode,
    provider: &'a dyn Provider,
    fuel: AtomicUsize,
    workers: AtomicUsize,
    adaptive: bool,
}

struct Permit<'a>(&'a AtomicUsize);
impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.fetch_add(1, Relaxed);
    }
}

struct Vm<'a> {
    context: &'a Context<'a>,
    output: String,
    hot: BTreeMap<String, BTreeMap<usize, u8>>,
    sites: usize,
    steps: usize,
}

fn fault(name: &str, depth: usize, span: Span, message: impl Into<String>) -> Fault {
    Fault {
        diagnostic: Diagnostic::new(span, message),
        function: name.into(),
        depth,
        kind: Failure::Trap,
    }
}

fn append(out: &mut String, text: &str) -> fmt::Result {
    if text.len() > MAX_OUTPUT.saturating_sub(out.len()) {
        return Err(fmt::Error);
    }
    out.push_str(text);
    Ok(())
}

struct Output<'a>(&'a mut String);

impl Write for Output<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        append(self.0, text)
    }
}

impl<'a> Vm<'a> {
    fn new(context: &'a Context<'a>) -> Self {
        Self {
            context,
            output: String::new(),
            hot: BTreeMap::new(),
            sites: 0,
            steps: 0,
        }
    }

    fn call(
        &mut self,
        name: &str,
        args: Vec<Value>,
        depth: usize,
        call_span: Span,
        force: bool,
    ) -> Result<Value, Fault> {
        if depth > MAX_DEPTH {
            return Err(fault(
                name,
                depth,
                call_span,
                "call or task depth limit exceeded",
            ));
        }
        let function = self
            .context
            .program
            .functions()
            .get(name)
            .ok_or_else(|| fault(name, depth, call_span, "entry or callee is missing"))?;
        if args.len() != function.params.len() {
            return Err(fault(name, depth, call_span, "incorrect argument count"));
        }
        if function.asynchronous && !force {
            return Value::object(ObjectKind::Task {
                function: name.into(),
                args,
            })
            .map_err(|e| fault(name, depth, call_span, e));
        }
        let mut locals = vec![None; function.slots];
        for (slot, arg) in locals.iter_mut().zip(args) {
            *slot = Some(arg);
        }
        let mut stack = Vec::new();
        let mut pc = 0;
        loop {
            let ins = &function.code[pc];
            let failed = |message: String| fault(name, depth, ins.span, message);
            if self
                .context
                .fuel
                .fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1))
                .is_err()
            {
                return Err(failed("instruction budget exhausted".into()));
            }
            let local = |slot: usize| {
                locals[slot]
                    .clone()
                    .ok_or_else(|| failed("local read before initialization".into()))
            };
            match &ins.op {
                Op::Constant(value) => stack.push(Value::from(value)),
                Op::Load(slot) => stack.push(local(*slot)?),
                Op::Store(slot) => locals[*slot] = stack.pop(),
                Op::Pop => {
                    stack.pop();
                }
                Op::Unary(op) => {
                    let result = unary(*op, pop(&mut stack)).map_err(failed)?;
                    stack.push(result);
                }
                Op::Binary(op) => {
                    let right = pop(&mut stack);
                    let left = pop(&mut stack);
                    let mut specialized = None;
                    if self.context.adaptive {
                        if let (Value::Int(a), Value::Int(b)) = (&left, &right) {
                            let hits = self
                                .hot
                                .entry(name.into())
                                .or_default()
                                .entry(pc)
                                .or_default();
                            if *hits == HOT {
                                self.steps += 1;
                                specialized = Some(integer(*op, *a, *b));
                            } else {
                                *hits += 1;
                                if *hits == HOT {
                                    self.sites += 1;
                                }
                            }
                        }
                    }
                    stack.push(
                        specialized
                            .unwrap_or_else(|| binary(*op, left, right))
                            .map_err(failed)?,
                    );
                }
                Op::Jump(target) => {
                    pc = *target;
                    continue;
                }
                Op::JumpFalse(target) => match pop(&mut stack) {
                    Value::Bool(false) => {
                        pc = *target;
                        continue;
                    }
                    Value::Bool(true) => {}
                    _ => return Err(failed("branch requires Bool".into())),
                },
                Op::Switch(targets, default) => {
                    let Value::Int(index) = pop(&mut stack) else {
                        return Err(failed("switch requires Int".into()));
                    };
                    pc = usize::try_from(index)
                        .ok()
                        .and_then(|index| targets.get(index))
                        .copied()
                        .unwrap_or(*default);
                    continue;
                }
                Op::Call(callee, n) => {
                    let args = take(&mut stack, *n);
                    stack.push(self.call(callee, args, depth + 1, ins.span, false)?);
                }
                Op::Indirect(n) => {
                    let args = take(&mut stack, *n);
                    let callee = pop(&mut stack);
                    let Some(ObjectKind::Closure { function, captures }) = callee.kind() else {
                        return Err(failed("indirect call requires a closure".into()));
                    };
                    let mut inputs = captures.clone();
                    inputs.extend(args);
                    stack.push(self.call(function, inputs, depth + 1, ins.span, false)?);
                }
                Op::Native(native) => {
                    let args = take(&mut stack, native.arity());
                    let result =
                        infinity_stdlib::invoke(*native, &args, self.context.provider, |value| {
                            writeln!(Output(&mut self.output), "{value}")
                                .map_err(|_| "output limit exceeded".into())
                        })
                        .map_err(failed)?;
                    stack.push(result);
                }
                Op::Construct(tag, n) => {
                    let fields = take(&mut stack, *n);
                    stack.push(Value::record(tag, fields).map_err(failed)?);
                }
                Op::IsTag(tag) => {
                    let value = pop(&mut stack);
                    stack.push(Value::Bool(matches!(value.kind(), Some(ObjectKind::Record { tag: actual, .. }) if actual == tag)));
                }
                Op::Field(index) => {
                    let record = pop(&mut stack);
                    let Some(ObjectKind::Record { fields, .. }) = record.kind() else {
                        return Err(failed("field access requires a record".into()));
                    };
                    stack.push(
                        fields
                            .get(*index)
                            .cloned()
                            .ok_or_else(|| failed("field index is invalid".into()))?,
                    );
                }
                Op::Closure(function, slots) => {
                    let captures = slots
                        .iter()
                        .map(|slot| local(*slot))
                        .collect::<Result<_, _>>()?;
                    stack.push(
                        Value::object(ObjectKind::Closure {
                            function: function.clone(),
                            captures,
                        })
                        .map_err(failed)?,
                    );
                }
                Op::Await => {
                    let task = pop(&mut stack);
                    stack.push(self.await_task(task, name, depth + 1, ins.span)?);
                }
                Op::Fail(message) => return Err(failed(message.clone())),
                Op::RejectPrecondition => {
                    let mut error = failed("intention precondition failed".into());
                    error.kind = Failure::RejectedPrecondition;
                    return Err(error);
                }
                Op::Return => return Ok(pop(&mut stack)),
                Op::Label(_) => unreachable!("bytecode has relocated labels"),
            }
            pc += 1;
        }
    }

    fn await_task(
        &mut self,
        task: Value,
        name: &str,
        depth: usize,
        span: Span,
    ) -> Result<Value, Fault> {
        if depth > MAX_DEPTH {
            return Err(fault(
                name,
                depth,
                span,
                "call or task depth limit exceeded",
            ));
        }
        match task.kind() {
            Some(ObjectKind::Task { function, args }) => {
                self.call(function, args.clone(), depth, span, true)
            }
            Some(ObjectKind::Join([left, right])) => {
                let (left, right) = self.join(left.clone(), right.clone(), name, depth, span)?;
                Value::record("Pair", vec![left, right]).map_err(|e| fault(name, depth, span, e))
            }
            _ => Err(fault(name, depth, span, "await requires a task")),
        }
    }

    fn join(
        &mut self,
        left: Value,
        right: Value,
        name: &str,
        depth: usize,
        span: Span,
    ) -> Result<(Value, Value), Fault> {
        let context = self.context;
        if context
            .workers
            .fetch_update(Relaxed, Relaxed, |n| n.checked_sub(1))
            .is_ok()
        {
            let permit = Permit(&context.workers);
            return thread::scope(|scope| {
                let child = thread::Builder::new()
                    .spawn_scoped(scope, move || {
                        let _permit = permit;
                        let mut vm = Vm::new(context);
                        let result = vm.await_task(right, name, depth + 1, span);
                        (result, vm.output, vm.sites, vm.steps)
                    })
                    .map_err(|e| {
                        fault(name, depth, span, format!("cannot start task worker: {e}"))
                    })?;
                let a = self.await_task(left, name, depth + 1, span);
                let (b, output, sites, steps) = child
                    .join()
                    .map_err(|_| fault(name, depth, span, "task worker panicked"))?;
                let a = a?;
                let b = b?;
                append(&mut self.output, &output)
                    .map_err(|_| fault(name, depth, span, "output limit exceeded"))?;
                self.sites += sites;
                self.steps += steps;
                Ok((a, b))
            });
        }
        let a = self.await_task(left, name, depth + 1, span);
        let b = self.await_task(right, name, depth + 1, span);
        Ok((a?, b?))
    }
}

fn pop(stack: &mut Vec<Value>) -> Value {
    stack.pop().expect("verified stack height")
}

fn take(stack: &mut Vec<Value>, count: usize) -> Vec<Value> {
    stack.split_off(stack.len() - count)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn missing_entry_is_reported() {
        let program = infinity_codegen::emit(infinity_ir::Program::default()).unwrap();
        assert!(
            execute(
                &program,
                "main",
                vec![],
                &infinity_ai::Disabled,
                Limits::default()
            )
            .is_err()
        );
    }
}
