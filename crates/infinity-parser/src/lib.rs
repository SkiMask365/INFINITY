//! Recursive-descent declarations and Pratt parsing for INFINITY expressions.
use infinity_ast::*;
use infinity_lexer::{Kind, Kind::*, Token, lex};

type Parsed<T> = Result<T, Diagnostic>;

/// Parse a complete source file with a bounded nesting depth.
pub fn parse(source: &str) -> Parsed<Program> {
    let mut parser = Parser {
        tokens: lex(source)?,
        cursor: 0,
        depth: 0,
    };
    parser.program(&Eof)
}

struct Parser {
    tokens: Vec<Token>,
    cursor: usize,
    depth: usize,
}

impl Parser {
    fn token(&self) -> &Token {
        &self.tokens[self.cursor]
    }
    fn at(&self, kind: &Kind) -> bool {
        self.token().kind == *kind
    }
    fn next_is(&self, kind: &Kind) -> bool {
        self.tokens
            .get(self.cursor + 1)
            .is_some_and(|t| t.kind == *kind)
    }
    fn advance(&mut self) -> Token {
        let token = self.token().clone();
        if token.kind != Eof {
            self.cursor += 1;
        }
        token
    }
    fn take(&mut self, kind: &Kind) -> bool {
        if self.at(kind) {
            self.advance();
            true
        } else {
            false
        }
    }
    fn expect(&mut self, kind: &Kind) -> Parsed<Token> {
        if self.at(kind) {
            Ok(self.advance())
        } else {
            Err(self.error(format!("expected {kind:?}")))
        }
    }
    fn error(&self, message: impl Into<String>) -> Diagnostic {
        Diagnostic::new(self.token().span, message)
    }
    fn since(&self, start: usize) -> Span {
        Span {
            start,
            end: self.tokens[self.cursor.saturating_sub(1)].span.end,
        }
    }
    fn nested<T>(&mut self, f: impl FnOnce(&mut Self) -> Parsed<T>) -> Parsed<T> {
        if self.depth == 32 {
            return Err(self.error("syntax nesting limit exceeded"));
        }
        self.depth += 1;
        let result = f(self);
        self.depth -= 1;
        result
    }
    fn name(&mut self) -> Parsed<String> {
        let token = self.advance();
        match token.kind {
            Name(name) => Ok(name),
            _ => Err(Diagnostic::new(token.span, "expected identifier")),
        }
    }
    fn path(&mut self) -> Parsed<String> {
        let mut path = self.name()?;
        while self.at(&Path) && !self.next_is(&Less) {
            self.advance();
            path.push_str("::");
            path.push_str(&self.name()?);
        }
        Ok(path)
    }
    fn list<T>(
        &mut self,
        end: &Kind,
        mut item: impl FnMut(&mut Self) -> Parsed<T>,
    ) -> Parsed<Vec<T>> {
        let mut items = Vec::new();
        while !self.at(end) {
            items.push(item(self)?);
            if !self.take(&Comma) {
                break;
            }
        }
        self.expect(end)?;
        Ok(items)
    }
    fn generics(&mut self) -> Parsed<Vec<String>> {
        if self.take(&Less) {
            self.list(&Greater, Self::name)
        } else {
            Ok(vec![])
        }
    }
    fn ty(&mut self) -> Parsed<TypeRef> {
        self.nested(|p| {
            let start = p.token().span.start;
            let kind = if p.take(&Fn) {
                p.expect(&LeftParen)?;
                let params = p.list(&RightParen, Self::ty)?;
                p.expect(&Arrow)?;
                TypeKind::Function(params, Box::new(p.ty()?))
            } else {
                let name = p.path()?;
                let args = if p.take(&Less) {
                    p.list(&Greater, Self::ty)?
                } else {
                    vec![]
                };
                TypeKind::Named(name, args)
            };
            Ok(TypeRef {
                kind,
                span: p.since(start),
            })
        })
    }
    fn param(&mut self) -> Parsed<Param> {
        let name = self.name()?;
        self.expect(&Colon)?;
        Ok(Param {
            name,
            ty: self.ty()?,
        })
    }
    fn output(&mut self) -> Parsed<TypeRef> {
        if self.take(&Arrow) {
            self.ty()
        } else {
            Ok(TypeRef {
                kind: TypeKind::Named("Unit".into(), vec![]),
                span: self.token().span,
            })
        }
    }
    fn signature(&mut self) -> Parsed<Signature> {
        let start = self.token().span.start;
        let asynchronous = self.take(&Async);
        self.expect(&Fn)?;
        let name = self.name()?;
        self.signature_tail(start, name, asynchronous)
    }
    fn signature_tail(
        &mut self,
        start: usize,
        name: String,
        asynchronous: bool,
    ) -> Parsed<Signature> {
        let generics = self.generics()?;
        self.expect(&LeftParen)?;
        let params = self.list(&RightParen, Self::param)?;
        let output = self.output()?;
        Ok(Signature {
            name,
            generics,
            params,
            output,
            asynchronous,
            span: self.since(start),
        })
    }
    fn function(&mut self) -> Parsed<Function> {
        let signature = self.signature()?;
        Ok(Function {
            signature,
            body: Body::Block(self.block()?),
        })
    }
    fn program(&mut self, end: &Kind) -> Parsed<Program> {
        self.nested(|p| {
            let mut items = Vec::new();
            while !p.at(end) {
                items.push(p.item()?);
            }
            p.expect(end)?;
            Ok(Program(items))
        })
    }
    fn item(&mut self) -> Parsed<Item> {
        let start = self.token().span.start;
        let item = match self.token().kind {
            Fn | Async => Item::Function(self.function()?),
            Intent => {
                self.advance();
                let name = self.name()?;
                let signature = self.signature_tail(start, name, false)?;
                let (mut requires, mut candidates, mut ensures) = (vec![], vec![], vec![]);
                self.expect(&LeftBrace)?;
                while !self.take(&RightBrace) {
                    let clause = self.advance();
                    let list = match clause.kind {
                        Requires => &mut requires,
                        Candidate => &mut candidates,
                        Ensures => &mut ensures,
                        _ => {
                            return Err(Diagnostic::new(
                                clause.span,
                                "expected requires, candidate, or ensures",
                            ));
                        }
                    };
                    list.push(self.expr(0)?);
                    self.expect(&Semi)?;
                }
                Item::Function(Function {
                    signature,
                    body: Body::Intent {
                        requires,
                        candidates,
                        ensures,
                    },
                })
            }
            Struct => {
                self.advance();
                let name = self.name()?;
                let generics = self.generics()?;
                self.expect(&LeftBrace)?;
                let fields = self.list(&RightBrace, Self::param)?;
                Item::Struct {
                    name,
                    generics,
                    fields,
                    span: self.since(start),
                }
            }
            Enum => {
                self.advance();
                let name = self.name()?;
                let generics = self.generics()?;
                self.expect(&LeftBrace)?;
                let variants = self.list(&RightBrace, |p| {
                    let name = p.name()?;
                    let fields = if p.take(&LeftParen) {
                        p.list(&RightParen, Self::ty)?
                    } else {
                        vec![]
                    };
                    Ok((name, fields))
                })?;
                Item::Enum {
                    name,
                    generics,
                    variants,
                    span: self.since(start),
                }
            }
            Mod => {
                self.advance();
                let name = self.name()?;
                self.expect(&LeftBrace)?;
                let program = self.program(&RightBrace)?;
                Item::Module {
                    name,
                    program,
                    span: self.since(start),
                }
            }
            Trait => {
                self.advance();
                let name = self.name()?;
                self.expect(&LeftBrace)?;
                let mut methods = vec![];
                while !self.take(&RightBrace) {
                    methods.push(self.signature()?);
                    self.expect(&Semi)?;
                }
                Item::Trait {
                    name,
                    methods,
                    span: self.since(start),
                }
            }
            Impl => {
                self.advance();
                let trait_name = self.path()?;
                self.expect(&For)?;
                let target = self.ty()?;
                self.expect(&LeftBrace)?;
                let mut methods = vec![];
                while !self.take(&RightBrace) {
                    methods.push(self.function()?);
                }
                Item::Impl {
                    trait_name,
                    target,
                    methods,
                    span: self.since(start),
                }
            }
            _ => {
                return Err(self.error(
                    "expected a function, intention, type, trait, implementation, or module",
                ));
            }
        };
        Ok(item)
    }
    fn block(&mut self) -> Parsed<Block> {
        self.nested(|p| {
            let start = p.expect(&LeftBrace)?.span.start;
            let mut statements = vec![];
            let mut tail = None;
            while !p.at(&RightBrace) {
                let begin = p.token().span.start;
                let statement = if p.take(&Let) {
                    let mutable = p.take(&Mut);
                    let name = p.name()?;
                    let annotation = if p.take(&Colon) { Some(p.ty()?) } else { None };
                    p.expect(&Equal)?;
                    let value = p.expr(0)?;
                    p.expect(&Semi)?;
                    Stmt::Let {
                        name,
                        mutable,
                        annotation,
                        value,
                        span: p.since(begin),
                    }
                } else if p.take(&While) {
                    Stmt::While {
                        condition: p.expr(0)?,
                        body: p.block()?,
                    }
                } else if matches!(p.token().kind, Name(_)) && p.next_is(&Equal) {
                    let name = p.name()?;
                    p.expect(&Equal)?;
                    let value = p.expr(0)?;
                    p.expect(&Semi)?;
                    Stmt::Set {
                        name,
                        value,
                        span: p.since(begin),
                    }
                } else {
                    let value = p.expr(0)?;
                    if !p.take(&Semi) {
                        tail = Some(Box::new(value));
                        break;
                    }
                    Stmt::Discard(value)
                };
                statements.push(statement);
            }
            p.expect(&RightBrace)?;
            Ok(Block {
                statements,
                tail,
                span: p.since(start),
            })
        })
    }
    fn pattern(&mut self) -> Parsed<Pattern> {
        let start = self.token().span.start;
        let kind = match self.token().kind.clone() {
            Name(_) => {
                let name = self.path()?;
                if self.take(&LeftParen) {
                    PatternKind::Variant(
                        name,
                        self.list(&RightParen, |p| {
                            let name = p.name()?;
                            Ok((name != "_").then_some(name))
                        })?,
                    )
                } else if name == "_" {
                    PatternKind::Ignore
                } else if name.contains("::") {
                    PatternKind::Variant(name, vec![])
                } else {
                    PatternKind::Bind(name)
                }
            }
            LeftParen => {
                self.advance();
                self.expect(&RightParen)?;
                PatternKind::Literal(Literal::Unit)
            }
            Minus => {
                let token = self.advance();
                let numeral = self.advance();
                let Int(digits) = numeral.kind else {
                    return Err(Diagnostic::new(numeral.span, "expected integer"));
                };
                PatternKind::Literal(Literal::Int(
                    self.integer(&format!("-{digits}"), token.span)?,
                ))
            }
            _ => {
                let token = self.advance();
                PatternKind::Literal(self.literal(token)?)
            }
        };
        Ok(Pattern {
            kind,
            span: self.since(start),
        })
    }
    fn integer(&self, digits: &str, span: Span) -> Parsed<i64> {
        digits
            .parse()
            .map_err(|_| Diagnostic::new(span, "integer is outside the Int range"))
    }
    fn literal(&self, token: Token) -> Parsed<Literal> {
        Ok(match token.kind {
            Int(digits) => Literal::Int(self.integer(&digits, token.span)?),
            Text(value) => Literal::Text(value),
            True => Literal::Bool(true),
            False => Literal::Bool(false),
            _ => {
                return Err(Diagnostic::new(
                    token.span,
                    "expected expression or literal pattern",
                ));
            }
        })
    }
    fn expr(&mut self, minimum: u8) -> Parsed<Expr> {
        self.nested(|p| p.pratt(minimum))
    }
    fn pratt(&mut self, minimum: u8) -> Parsed<Expr> {
        let start = self.token().span.start;
        let mut left = self.prefix()?;
        for _ in 0..=32 {
            let kind = if minimum <= 20 && (self.at(&LeftParen) || self.at(&Path)) {
                let types = if self.take(&Path) {
                    self.expect(&Less)?;
                    self.list(&Greater, Self::ty)?
                } else {
                    vec![]
                };
                self.expect(&LeftParen)?;
                ExprKind::Call {
                    callee: Box::new(left),
                    types,
                    args: self.list(&RightParen, |p| p.expr(0))?,
                }
            } else if minimum <= 20 && self.take(&Dot) {
                ExprKind::Field(Box::new(left), self.name()?)
            } else if let Some((precedence, op)) =
                binary(&self.token().kind).filter(|(level, _)| *level >= minimum)
            {
                self.advance();
                ExprKind::Binary(op, Box::new(left), Box::new(self.expr(precedence + 1)?))
            } else {
                return Ok(left);
            };
            left = Expr {
                kind,
                span: self.since(start),
            };
        }
        Err(self.error("expression is too long"))
    }
    fn prefix(&mut self) -> Parsed<Expr> {
        let start = self.token().span.start;
        let kind = match self.token().kind {
            Name(_) => ExprKind::Name(self.path()?),
            LeftBrace => ExprKind::Block(self.block()?),
            LeftParen => {
                self.advance();
                if self.take(&RightParen) {
                    ExprKind::Literal(Literal::Unit)
                } else {
                    let value = self.expr(0)?;
                    self.expect(&RightParen)?;
                    return Ok(value);
                }
            }
            Minus if matches!(&self.tokens[self.cursor + 1].kind, Int(digits) if digits == "9223372036854775808") =>
            {
                self.advance();
                self.advance();
                ExprKind::Literal(Literal::Int(i64::MIN))
            }
            Minus | Bang => {
                let op = if self.take(&Minus) {
                    Unary::Negate
                } else {
                    self.advance();
                    Unary::Not
                };
                ExprKind::Unary(op, Box::new(self.expr(15)?))
            }
            Await => {
                self.advance();
                ExprKind::Await(Box::new(self.expr(15)?))
            }
            If => {
                self.advance();
                let condition = Box::new(self.expr(0)?);
                let yes = self.block()?;
                let no = if self.take(&Else) {
                    if self.at(&If) {
                        let node = self.expr(0)?;
                        Some(Block {
                            statements: vec![],
                            span: node.span,
                            tail: Some(Box::new(node)),
                        })
                    } else {
                        Some(self.block()?)
                    }
                } else {
                    None
                };
                ExprKind::If { condition, yes, no }
            }
            Match => {
                self.advance();
                let value = Box::new(self.expr(0)?);
                self.expect(&LeftBrace)?;
                let arms = self.list(&RightBrace, |p| {
                    let pattern = p.pattern()?;
                    p.expect(&FatArrow)?;
                    Ok((pattern, p.expr(0)?))
                })?;
                ExprKind::Match { value, arms }
            }
            Pipe | Or => {
                let params = if self.take(&Or) {
                    vec![]
                } else {
                    self.expect(&Pipe)?;
                    self.list(&Pipe, Self::param)?
                };
                let output = if self.take(&Arrow) {
                    Some(self.ty()?)
                } else {
                    None
                };
                ExprKind::Closure {
                    params,
                    output,
                    body: self.block()?,
                }
            }
            _ => {
                let token = self.advance();
                ExprKind::Literal(self.literal(token)?)
            }
        };
        Ok(Expr {
            kind,
            span: self.since(start),
        })
    }
}

fn binary(kind: &Kind) -> Option<(u8, Binary)> {
    use Binary::*;
    Some(match kind {
        Kind::Or => (1, Or),
        Kind::And => (2, And),
        EqEq => (3, Eq),
        NotEq => (3, Ne),
        Less => (4, Lt),
        LessEq => (4, Le),
        Greater => (4, Gt),
        GreaterEq => (4, Ge),
        Plus => (5, Add),
        Minus => (5, Sub),
        Star => (6, Mul),
        Slash => (6, Div),
        Percent => (6, Rem),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn precedence_and_generics() {
        let ast = parse("fn main() -> Int { id::<Int>(2 + 3 * 4) }").unwrap();
        let Item::Function(func) = &ast.0[0] else {
            panic!()
        };
        let Body::Block(block) = &func.body else {
            panic!()
        };
        let ExprKind::Call { args, types, .. } = &block.tail.as_ref().unwrap().kind else {
            panic!()
        };
        assert_eq!(types.len(), 1);
        assert!(matches!(args[0].kind, ExprKind::Binary(Binary::Add, _, _)));
        assert!(parse("fn main() { let x = ; }").is_err());
    }
}
