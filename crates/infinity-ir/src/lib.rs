//! Stack-oriented IR with symbolic branch labels and source mappings.
use infinity_ast::{Binary, Literal, Span, Unary};
use infinity_hir as hir;
use infinity_types::Type;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Native {
    Print,
    Assert,
    Len,
    Infer,
    Join,
}

impl Native {
    pub fn arity(self) -> usize {
        if self == Self::Join { 2 } else { 1 }
    }
    pub fn external(self) -> bool {
        matches!(self, Self::Print | Self::Infer)
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Op {
    Constant(Literal),
    Load(usize),
    Store(usize),
    Pop,
    Unary(Unary),
    Binary(Binary),
    Label(usize),
    Jump(usize),
    JumpFalse(usize),
    Switch(Vec<usize>, usize),
    Call(String, usize),
    Indirect(usize),
    Native(Native),
    Construct(String, usize),
    IsTag(String),
    Field(usize),
    Closure(String, Vec<usize>),
    Await,
    Fail(String),
    RejectPrecondition,
    Return,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Instruction {
    pub op: Op,
    pub span: Span,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Function {
    pub params: Vec<Type>,
    pub output: Type,
    pub generics: Vec<String>,
    pub slots: usize,
    pub asynchronous: bool,
    pub intention: bool,
    pub span: Span,
    pub code: Vec<Instruction>,
}

#[derive(Clone, Debug, Default)]
pub struct Program(pub BTreeMap<String, Function>);

/// Lower resolved HIR into portable stack operations with explicit control flow.
pub fn lower(program: &hir::Program) -> Program {
    Program(
        program
            .0
            .iter()
            .map(|(name, f)| {
                let mut builder = Builder::default();
                let intention = matches!(f.body, hir::Body::Intent { .. });
                match &f.body {
                    hir::Body::Block(block) => builder.block(block),
                    hir::Body::Intent {
                        requires,
                        candidates,
                        ensures,
                        result,
                    } => {
                        let rejected = builder.label();
                        for requirement in requires {
                            builder.expr(requirement);
                            builder.emit(Op::JumpFalse(rejected), requirement.span);
                        }
                        let dispatch = builder.label();
                        let check = builder.label();
                        let retry = builder.label();
                        let exhausted = builder.label();
                        let index = f.slots;
                        let entries: Vec<_> =
                            (0..candidates.len()).map(|_| builder.label()).collect();
                        builder.emit(Op::Constant(Literal::Int(0)), f.span);
                        builder.emit(Op::Store(index), f.span);
                        builder.emit(Op::Label(dispatch), f.span);
                        builder.emit(Op::Load(index), f.span);
                        builder.emit(Op::Switch(entries.clone(), exhausted), f.span);
                        for (candidate, entry) in candidates.iter().zip(entries) {
                            builder.emit(Op::Label(entry), candidate.span);
                            builder.expr(candidate);
                            builder.emit(Op::Store(*result), candidate.span);
                            builder.emit(Op::Jump(check), candidate.span);
                        }
                        builder.emit(Op::Label(retry), f.span);
                        builder.emit(Op::Load(index), f.span);
                        builder.emit(Op::Constant(Literal::Int(1)), f.span);
                        builder.emit(Op::Binary(Binary::Add), f.span);
                        builder.emit(Op::Store(index), f.span);
                        builder.emit(Op::Jump(dispatch), f.span);
                        builder.emit(Op::Label(exhausted), f.span);
                        builder.emit(
                            Op::Fail("no candidate satisfies the postconditions".into()),
                            f.span,
                        );
                        builder.emit(Op::Label(rejected), f.span);
                        builder.emit(Op::RejectPrecondition, f.span);
                        builder.emit(Op::Label(check), f.span);
                        for condition in ensures {
                            builder.expr(condition);
                            builder.emit(Op::JumpFalse(retry), condition.span);
                        }
                        builder.emit(Op::Load(*result), f.span);
                    }
                }
                builder.emit(Op::Return, f.span);
                (
                    name.clone(),
                    Function {
                        params: f.params.clone(),
                        output: f.output.clone(),
                        generics: f.generics.clone(),
                        slots: f.slots + usize::from(intention),
                        asynchronous: f.asynchronous,
                        intention,
                        span: f.span,
                        code: builder.code,
                    },
                )
            })
            .collect(),
    )
}

#[derive(Default)]
struct Builder {
    labels: usize,
    code: Vec<Instruction>,
}

impl Builder {
    fn label(&mut self) -> usize {
        let label = self.labels;
        self.labels += 1;
        label
    }
    fn emit(&mut self, op: Op, span: Span) {
        self.code.push(Instruction { op, span });
    }

    fn block(&mut self, block: &hir::Block) {
        for statement in &block.statements {
            match statement {
                hir::Stmt::Store(slot, value) => {
                    self.expr(value);
                    self.emit(Op::Store(*slot), value.span);
                }
                hir::Stmt::Discard(value) => {
                    self.expr(value);
                    self.emit(Op::Pop, value.span);
                }
                hir::Stmt::While(condition, body) => {
                    let start = self.label();
                    let end = self.label();
                    self.emit(Op::Label(start), condition.span);
                    self.expr(condition);
                    self.emit(Op::JumpFalse(end), condition.span);
                    self.block(body);
                    self.emit(Op::Pop, body.span);
                    self.emit(Op::Jump(start), body.span);
                    self.emit(Op::Label(end), body.span);
                }
            }
        }
        if let Some(tail) = &block.tail {
            self.expr(tail);
        } else {
            self.emit(Op::Constant(Literal::Unit), block.span);
        }
    }

    fn expr(&mut self, expr: &hir::Expr) {
        use hir::ExprKind::*;
        let span = expr.span;
        match &expr.kind {
            Constant(value) => self.emit(Op::Constant(value.clone()), span),
            Local(slot) => self.emit(Op::Load(*slot), span),
            Unary(op, value) => {
                self.expr(value);
                self.emit(Op::Unary(*op), span);
            }
            Binary(op @ (infinity_ast::Binary::And | infinity_ast::Binary::Or), left, right) => {
                let alternate = self.label();
                let end = self.label();
                self.expr(left);
                self.emit(Op::JumpFalse(alternate), span);
                if *op == infinity_ast::Binary::And {
                    self.expr(right);
                } else {
                    self.emit(Op::Constant(Literal::Bool(true)), span);
                }
                self.emit(Op::Jump(end), span);
                self.emit(Op::Label(alternate), span);
                if *op == infinity_ast::Binary::Or {
                    self.expr(right);
                } else {
                    self.emit(Op::Constant(Literal::Bool(false)), span);
                }
                self.emit(Op::Label(end), span);
            }
            Binary(op, left, right) => {
                self.expr(left);
                self.expr(right);
                self.emit(Op::Binary(*op), span);
            }
            Call(name, args) => {
                for arg in args {
                    self.expr(arg);
                }
                self.emit(Op::Call(name.clone(), args.len()), span);
            }
            Indirect(callee, args) => {
                self.expr(callee);
                for arg in args {
                    self.expr(arg);
                }
                self.emit(Op::Indirect(args.len()), span);
            }
            Builtin(builtin, args) => {
                for arg in args {
                    self.expr(arg);
                }
                let native = match builtin {
                    hir::Builtin::Print => Native::Print,
                    hir::Builtin::Assert => Native::Assert,
                    hir::Builtin::Len => Native::Len,
                    hir::Builtin::Infer => Native::Infer,
                    hir::Builtin::Join => Native::Join,
                };
                self.emit(Op::Native(native), span);
            }
            Construct { tag, fields } => {
                for field in fields {
                    self.expr(field);
                }
                self.emit(Op::Construct(tag.clone(), fields.len()), span);
            }
            Field(value, index) => {
                self.expr(value);
                self.emit(Op::Field(*index), span);
            }
            If(condition, yes, no) => {
                let otherwise = self.label();
                let end = self.label();
                self.expr(condition);
                self.emit(Op::JumpFalse(otherwise), span);
                self.block(yes);
                self.emit(Op::Jump(end), span);
                self.emit(Op::Label(otherwise), span);
                if let Some(no) = no {
                    self.block(no);
                } else {
                    self.emit(Op::Constant(Literal::Unit), span);
                }
                self.emit(Op::Label(end), span);
            }
            Block(block) => self.block(block),
            Closure { function, captures } => {
                self.emit(Op::Closure(function.clone(), captures.clone()), span)
            }
            Await(task) => {
                self.expr(task);
                self.emit(Op::Await, span);
            }
            Match { value, slot, arms } => {
                let end = self.label();
                self.expr(value);
                self.emit(Op::Store(*slot), span);
                for (pattern, arm) in arms {
                    let next = self.label();
                    match pattern {
                        hir::Pattern::Any(binding) => {
                            if let Some(binding) = binding {
                                self.emit(Op::Load(*slot), span);
                                self.emit(Op::Store(*binding), span);
                            }
                        }
                        hir::Pattern::Constant(value) => {
                            self.emit(Op::Load(*slot), span);
                            self.emit(Op::Constant(value.clone()), span);
                            self.emit(Op::Binary(infinity_ast::Binary::Eq), span);
                            self.emit(Op::JumpFalse(next), span);
                        }
                        hir::Pattern::Variant { tag, fields } => {
                            self.emit(Op::Load(*slot), span);
                            self.emit(Op::IsTag(tag.clone()), span);
                            self.emit(Op::JumpFalse(next), span);
                            for (index, binding) in fields.iter().enumerate() {
                                if let Some(binding) = binding {
                                    self.emit(Op::Load(*slot), span);
                                    self.emit(Op::Field(index), span);
                                    self.emit(Op::Store(*binding), span);
                                }
                            }
                        }
                    }
                    self.expr(arm);
                    self.emit(Op::Jump(end), arm.span);
                    self.emit(Op::Label(next), span);
                }
                self.emit(Op::Fail("match did not select an arm".into()), span);
                self.emit(Op::Label(end), span);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn native_effect_metadata() {
        assert!(Native::Infer.external());
        assert_eq!(Native::Join.arity(), 2);
    }
}
