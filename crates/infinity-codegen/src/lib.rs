//! Label resolution, versioned bytecode encoding, and control-flow validation.
use infinity_ast::{Diagnostic, Span};
use infinity_ir::{Function, Op, Program};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

const MAGIC: &[u8] = b"INFINITY-BC/1\n";
const MAX_BYTES: usize = 8 * 1024 * 1024;
const MAX_INSTRUCTIONS: usize = 100_000;

/// The VM accepts only programs that have passed bytecode validation.
#[derive(Clone, Debug, Serialize)]
#[serde(transparent)]
pub struct Bytecode(BTreeMap<String, Function>);

impl Bytecode {
    pub fn functions(&self) -> &BTreeMap<String, Function> {
        &self.0
    }

    /// Encode checked bytecode with a version header and a bounded JSON payload.
    pub fn to_bytes(&self) -> Result<Vec<u8>, Diagnostic> {
        let mut bytes = MAGIC.to_vec();
        serde_json::to_writer(&mut bytes, self).map_err(|e| invalid(e.to_string()))?;
        if bytes.len() > MAX_BYTES {
            return Err(invalid("bytecode exceeds 8 MiB"));
        }
        Ok(bytes)
    }

    /// Decode versioned bytecode and validate targets, stack effects and purity.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, Diagnostic> {
        if bytes.len() > MAX_BYTES {
            return Err(invalid("bytecode exceeds 8 MiB"));
        }
        let payload = bytes
            .strip_prefix(MAGIC)
            .ok_or_else(|| invalid("invalid bytecode signature or version"))?;
        let functions = serde_json::from_slice(payload)
            .map_err(|e| invalid(format!("malformed bytecode: {e}")))?;
        validate(&functions)?;
        Ok(Self(functions))
    }
}

fn invalid(message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(Span::default(), message)
}

/// Relocate symbolic labels into instruction offsets and validate the resulting bytecode.
pub fn emit(ir: Program) -> Result<Bytecode, Diagnostic> {
    let mut output = BTreeMap::new();
    for (name, mut function) in ir.0 {
        let mut labels = BTreeMap::new();
        let mut pc = 0;
        for ins in &function.code {
            if let Op::Label(label) = ins.op {
                if labels.insert(label, pc).is_some() {
                    return Err(Diagnostic::new(ins.span, "duplicate IR label"));
                }
            } else {
                pc += 1;
            }
        }
        let mut code = vec![];
        for mut ins in function.code {
            match &mut ins.op {
                Op::Label(_) => continue,
                Op::Jump(target) | Op::JumpFalse(target) => {
                    *target = *labels
                        .get(target)
                        .ok_or_else(|| Diagnostic::new(ins.span, "unknown IR label"))?;
                }
                Op::Switch(targets, default) => {
                    for target in targets.iter_mut().chain([default]) {
                        *target = *labels
                            .get(target)
                            .ok_or_else(|| Diagnostic::new(ins.span, "unknown IR label"))?;
                    }
                }
                _ => {}
            }
            code.push(ins);
        }
        function.code = code;
        output.insert(name, function);
    }
    validate(&output)?;
    Ok(Bytecode(output))
}

fn validate(functions: &BTreeMap<String, Function>) -> Result<(), Diagnostic> {
    if functions.len() > 4096
        || functions.values().map(|f| f.code.len()).sum::<usize>() > MAX_INSTRUCTIONS
    {
        return Err(invalid("program exceeds bytecode size limits"));
    }
    for (name, function) in functions {
        let end = function.code.len();
        if end == 0 || function.params.len() > function.slots || function.slots > 1024 {
            return Err(Diagnostic::new(
                function.span,
                format!("invalid frame in {name}"),
            ));
        }
        for ins in &function.code {
            let valid = match &ins.op {
                Op::Label(_) => false,
                Op::Load(slot) | Op::Store(slot) => *slot < function.slots,
                Op::Closure(target, captures) => {
                    functions
                        .get(target)
                        .is_some_and(|callee| captures.len() <= callee.params.len())
                        && captures.iter().all(|slot| *slot < function.slots)
                }
                Op::Call(target, n) => functions
                    .get(target)
                    .is_some_and(|callee| callee.params.len() == *n),
                Op::Jump(target) | Op::JumpFalse(target) => *target < end,
                Op::Switch(targets, default) => {
                    targets.len() <= end && targets.iter().chain([default]).all(|pc| *pc < end)
                }
                Op::Indirect(n) | Op::Field(n) => *n < 1024,
                Op::Construct(_, n) => *n <= 1024,
                _ => true,
            };
            if !valid {
                return Err(Diagnostic::new(
                    ins.span,
                    format!("invalid operand or target in {name}"),
                ));
            }
        }
        let mut seen = vec![None; end];
        let mut pending = vec![(0, 0usize)];
        while let Some((pc, height)) = pending.pop() {
            if pc >= end || height > 1024 {
                return Err(Diagnostic::new(
                    function.span,
                    "invalid fallthrough or stack limit exceeded",
                ));
            }
            if let Some(previous) = seen[pc].replace(height) {
                if previous != height {
                    return Err(Diagnostic::new(
                        function.code[pc].span,
                        "inconsistent stack height at join",
                    ));
                }
                continue;
            }
            let ins = &function.code[pc];
            let (read, write) = match ins.op {
                Op::Constant(_) | Op::Load(_) | Op::Closure(_, _) => (0, 1),
                Op::Store(_) | Op::Pop | Op::JumpFalse(_) | Op::Switch(_, _) => (1, 0),
                Op::Unary(_) | Op::IsTag(_) | Op::Field(_) | Op::Await => (1, 1),
                Op::Binary(_) => (2, 1),
                Op::Call(_, n) | Op::Construct(_, n) => (n, 1),
                Op::Indirect(n) => (n + 1, 1),
                Op::Native(native) => (native.arity(), 1),
                Op::Jump(_) | Op::Fail(_) | Op::RejectPrecondition => (0, 0),
                Op::Return => {
                    if height != 1 {
                        return Err(Diagnostic::new(
                            ins.span,
                            "return needs exactly one stack value",
                        ));
                    }
                    continue;
                }
                Op::Label(_) => unreachable!(),
            };
            if height < read {
                return Err(Diagnostic::new(ins.span, "stack underflow in bytecode"));
            }
            let height = height - read + write;
            match &ins.op {
                Op::Jump(target) => pending.push((*target, height)),
                Op::JumpFalse(target) => {
                    pending.push((*target, height));
                    pending.push((pc + 1, height));
                }
                Op::Switch(targets, default) => {
                    pending.extend(
                        targets
                            .iter()
                            .chain([default])
                            .map(|target| (*target, height)),
                    );
                }
                Op::Fail(_) | Op::RejectPrecondition => {}
                _ => pending.push((pc + 1, height)),
            }
        }
    }

    // Traverse the union of intention call graphs once, including cycles.
    let mut visited = BTreeSet::new();
    let mut pending: Vec<_> = functions
        .iter()
        .filter(|(_, f)| f.intention)
        .map(|(name, _)| name)
        .collect();
    while let Some(name) = pending.pop() {
        if !visited.insert(name) {
            continue;
        }
        let function = &functions[name];
        if function.asynchronous {
            return Err(Diagnostic::new(
                function.span,
                "intentions require synchronous functions",
            ));
        }
        for ins in &function.code {
            match &ins.op {
                Op::Native(native) if native.external() || *native == infinity_ir::Native::Join => {
                    return Err(Diagnostic::new(
                        ins.span,
                        "intentions require deterministic, effect-free calls",
                    ));
                }
                Op::Indirect(_) | Op::Await => {
                    return Err(Diagnostic::new(
                        ins.span,
                        "intentions cannot invoke closures or await tasks",
                    ));
                }
                Op::Call(target, _) => pending.push(target),
                _ => {}
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn versioned_format_roundtrips_and_rejects_bad_headers() {
        let bytecode = emit(Program::default()).unwrap();
        assert!(
            Bytecode::from_bytes(&bytecode.to_bytes().unwrap())
                .unwrap()
                .functions()
                .is_empty()
        );
        assert!(Bytecode::from_bytes(b"INFINITY-BC/0\n{}").is_err());
    }
    #[test]
    fn stack_underflow_is_rejected() {
        let span = Span::default();
        let f = Function {
            params: vec![],
            output: infinity_types::Type::Unit,
            generics: vec![],
            slots: 0,
            asynchronous: false,
            intention: false,
            span,
            code: vec![infinity_ir::Instruction { op: Op::Pop, span }],
        };
        assert!(emit(Program(BTreeMap::from([("main".into(), f)]))).is_err());
    }
}
