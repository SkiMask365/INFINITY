//! Source spans, diagnostics, and the lossless-in-meaning surface syntax tree.
use serde::{Deserialize, Serialize};

/// Half-open UTF-8 byte range in a source document.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

/// A phase error associated with a source range.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    pub span: Span,
    pub message: String,
}

impl Diagnostic {
    pub fn new(span: Span, message: impl Into<String>) -> Self {
        Self {
            span,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for Diagnostic {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            out,
            "{}..{}: {}",
            self.span.start, self.span.end, self.message
        )
    }
}

impl std::error::Error for Diagnostic {}

#[derive(Clone, Debug, Default)]
pub struct Program(pub Vec<Item>);

#[derive(Clone, Debug)]
pub enum Item {
    Function(Function),
    Struct {
        name: String,
        generics: Vec<String>,
        fields: Vec<Param>,
        span: Span,
    },
    Enum {
        name: String,
        generics: Vec<String>,
        variants: Vec<(String, Vec<TypeRef>)>,
        span: Span,
    },
    Module {
        name: String,
        program: Program,
        span: Span,
    },
    Trait {
        name: String,
        methods: Vec<Signature>,
        span: Span,
    },
    Impl {
        trait_name: String,
        target: TypeRef,
        methods: Vec<Function>,
        span: Span,
    },
}

#[derive(Clone, Debug)]
pub struct TypeRef {
    pub kind: TypeKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum TypeKind {
    Named(String, Vec<TypeRef>),
    Function(Vec<TypeRef>, Box<TypeRef>),
}

#[derive(Clone, Debug)]
pub struct Param {
    pub name: String,
    pub ty: TypeRef,
}

#[derive(Clone, Debug)]
pub struct Signature {
    pub name: String,
    pub generics: Vec<String>,
    pub params: Vec<Param>,
    pub output: TypeRef,
    pub asynchronous: bool,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub struct Function {
    pub signature: Signature,
    pub body: Body,
}

#[derive(Clone, Debug)]
pub enum Body {
    Block(Block),
    Intent {
        requires: Vec<Expr>,
        candidates: Vec<Expr>,
        ensures: Vec<Expr>,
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
    Let {
        name: String,
        mutable: bool,
        annotation: Option<TypeRef>,
        value: Expr,
        span: Span,
    },
    Set {
        name: String,
        value: Expr,
        span: Span,
    },
    While {
        condition: Expr,
        body: Block,
    },
    Discard(Expr),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Unary {
    Negate,
    Not,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Binary {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    And,
    Or,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Literal {
    Int(i64),
    Bool(bool),
    Text(String),
    Unit,
}

#[derive(Clone, Debug)]
pub struct Expr {
    pub kind: ExprKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum ExprKind {
    Literal(Literal),
    Name(String),
    Unary(Unary, Box<Expr>),
    Binary(Binary, Box<Expr>, Box<Expr>),
    Call {
        callee: Box<Expr>,
        types: Vec<TypeRef>,
        args: Vec<Expr>,
    },
    If {
        condition: Box<Expr>,
        yes: Block,
        no: Option<Block>,
    },
    Block(Block),
    Field(Box<Expr>, String),
    Match {
        value: Box<Expr>,
        arms: Vec<(Pattern, Expr)>,
    },
    Closure {
        params: Vec<Param>,
        output: Option<TypeRef>,
        body: Block,
    },
    Await(Box<Expr>),
}

#[derive(Clone, Debug)]
pub struct Pattern {
    pub kind: PatternKind,
    pub span: Span,
}

#[derive(Clone, Debug)]
pub enum PatternKind {
    Bind(String),
    Ignore,
    Literal(Literal),
    Variant(String, Vec<Option<String>>),
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn diagnostic_displays_range() {
        assert_eq!(
            Diagnostic::new(Span { start: 5, end: 9 }, "expected type").to_string(),
            "5..9: expected type"
        );
    }
}
