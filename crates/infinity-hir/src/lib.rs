//! Resolved, type-checked functions, slot identities, patterns, and contracts.
use infinity_ast::{Binary, Literal, Span, Unary};
use infinity_types::Type;
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Builtin {
    Print,
    Assert,
    Len,
    Infer,
    Join,
}

#[derive(Clone, Debug)]
pub struct Program(pub BTreeMap<String, Function>);

#[derive(Clone, Debug)]
pub struct Function {
    pub params: Vec<Type>,
    pub output: Type,
    pub asynchronous: bool,
    pub generics: Vec<String>,
    pub slots: usize,
    pub span: Span,
    pub body: Body,
}

#[derive(Clone, Debug)]
pub enum Body {
    Block(Block),
    Intent {
        requires: Vec<Expr>,
        candidates: Vec<Expr>,
        ensures: Vec<Expr>,
        result: usize,
    },
}

#[derive(Clone, Debug)]
pub struct Block {
    pub statements: Vec<Stmt>,
    pub tail: Option<Box<Expr>>,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum Stmt {
    Store(usize, Expr),
    While(Expr, Block),
    Discard(Expr),
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Constant(Literal),
    Local(usize),
    Unary(Unary, Box<Expr>),
    Binary(Binary, Box<Expr>, Box<Expr>),
    Call(String, Vec<Expr>),
    Indirect(Box<Expr>, Vec<Expr>),
    Builtin(Builtin, Vec<Expr>),
    Construct {
        tag: String,
        fields: Vec<Expr>,
    },
    Field(Box<Expr>, usize),
    If(Box<Expr>, Block, Option<Block>),
    Block(Block),
    Match {
        value: Box<Expr>,
        slot: usize,
        arms: Vec<(Pattern, Expr)>,
    },
    Closure {
        function: String,
        captures: Vec<usize>,
    },
    Await(Box<Expr>),
}

#[derive(Clone, Debug)]
pub enum Pattern {
    Any(Option<usize>),
    Constant(Literal),
    Variant {
        tag: String,
        fields: Vec<Option<usize>>,
    },
}

impl Program {
    /// Look up a function by its canonical module-qualified name.
    pub fn function(&self, path: &str) -> Option<&Function> {
        self.0.get(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn absent_function_does_not_resolve() {
        assert!(Program(BTreeMap::new()).function("math::missing").is_none());
    }
}
