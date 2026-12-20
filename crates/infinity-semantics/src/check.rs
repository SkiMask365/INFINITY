use super::*;
use ast::{Binary, Literal, Unary};
use infinity_types::Inference;

#[derive(Clone)]
struct Binding {
    slot: usize,
    ty: Type,
    mutable: bool,
}

#[derive(Default)]
struct Frame {
    scopes: Vec<BTreeMap<String, Binding>>,
    slots: usize,
    allow_await: bool,
}

pub(super) struct Checker<'a> {
    world: &'a World,
    module: &'a str,
    output: &'a mut BTreeMap<String, hir::Function>,
    function_name: String,
    closures: Vec<String>,
    inference: Inference,
    generics: BTreeMap<String, Type>,
    frame: Frame,
}

impl<'a> Checker<'a> {
    pub fn new(
        world: &'a World,
        module: &'a str,
        output: &'a mut BTreeMap<String, hir::Function>,
    ) -> Self {
        Self {
            world,
            module,
            output,
            function_name: String::new(),
            closures: vec![],
            inference: Inference::default(),
            generics: BTreeMap::new(),
            frame: Frame::default(),
        }
    }

    pub fn function(
        &mut self,
        name: &str,
        function: &ast::Function,
        self_ty: Option<Type>,
    ) -> Checked<hir::Function> {
        let (sig, _) = &self.world.calls[name];
        self.function_name = name.into();
        let span = function.signature.span;
        self.generics = rigid(&sig.generics);
        if let Some(ty) = self_ty {
            self.generics.insert("Self".into(), ty);
        }
        self.frame = Frame {
            scopes: vec![BTreeMap::new()],
            slots: 0,
            allow_await: sig.asynchronous || name == "main",
        };
        for (param, ty) in function.signature.params.iter().zip(&sig.params) {
            self.bind(&param.name, ty.clone(), false, span)?;
        }
        let body = match &function.body {
            ast::Body::Block(block) => hir::Body::Block(self.block(block, Some(&sig.output))?.0),
            ast::Body::Intent {
                requires,
                candidates,
                ensures,
            } => {
                if candidates.is_empty() || ensures.is_empty() {
                    return Err(error(
                        span,
                        "an intention needs at least one candidate and one postcondition",
                    ));
                }
                if self.local("result").is_some() {
                    return Err(error(span, "result is reserved in intention signatures"));
                }
                let requires = self.expressions(requires, &vec![Type::Bool; requires.len()])?;
                let candidates =
                    self.expressions(candidates, &vec![sig.output.clone(); candidates.len()])?;
                let result = self.bind("result", sig.output.clone(), false, span)?;
                let ensures = self.expressions(ensures, &vec![Type::Bool; ensures.len()])?;
                hir::Body::Intent {
                    requires,
                    candidates,
                    ensures,
                    result,
                }
            }
        };
        if !self.inference.is_complete() {
            return Err(error(
                span,
                "cannot infer all type arguments; add an annotation or explicit ::<types>",
            ));
        }
        for closure in &self.closures {
            let f = self.output.get_mut(closure).unwrap();
            f.params = f.params.iter().map(|t| self.inference.resolve(t)).collect();
            f.output = self.inference.resolve(&f.output);
        }
        Ok(hir::Function {
            params: sig.params.clone(),
            output: sig.output.clone(),
            asynchronous: sig.asynchronous,
            generics: sig.generics.clone(),
            slots: self.frame.slots,
            span,
            body,
        })
    }

    fn local(&self, name: &str) -> Option<&Binding> {
        self.frame
            .scopes
            .iter()
            .rev()
            .find_map(|scope| scope.get(name))
    }
    fn slot(&mut self) -> usize {
        let slot = self.frame.slots;
        self.frame.slots += 1;
        slot
    }
    fn bind(&mut self, name: &str, ty: Type, mutable: bool, span: Span) -> Checked<usize> {
        let slot = self.slot();
        let bindings = self.frame.scopes.last_mut().unwrap();
        if name == "_"
            || bindings
                .insert(name.into(), Binding { slot, ty, mutable })
                .is_some()
        {
            return Err(error(span, format!("invalid or duplicate local {name}")));
        }
        Ok(slot)
    }
    fn constrain(&mut self, actual: &Type, expected: &Type, span: Span) -> Checked<()> {
        self.inference
            .constrain(actual, expected)
            .map_err(|message| error(span, message))
    }
    fn ty(&self, syntax: &ast::TypeRef) -> Checked<Type> {
        self.world.ty(self.module, &self.generics, syntax)
    }

    fn block(
        &mut self,
        block: &ast::Block,
        expected: Option<&Type>,
    ) -> Checked<(hir::Block, Type)> {
        self.frame.scopes.push(BTreeMap::new());
        let mut statements = vec![];
        for statement in &block.statements {
            statements.push(match statement {
                ast::Stmt::Let {
                    name,
                    mutable,
                    annotation,
                    value,
                    span,
                } => {
                    let ty = annotation.as_ref().map(|t| self.ty(t)).transpose()?;
                    let (value, actual) = self.expr(value, ty.as_ref())?;
                    hir::Stmt::Store(self.bind(name, actual, *mutable, *span)?, value)
                }
                ast::Stmt::Set { name, value, span } => {
                    let local = self
                        .local(name)
                        .cloned()
                        .ok_or_else(|| error(*span, format!("unknown local {name}")))?;
                    if !local.mutable {
                        return Err(error(*span, format!("{name} is immutable")));
                    }
                    hir::Stmt::Store(local.slot, self.expr(value, Some(&local.ty))?.0)
                }
                ast::Stmt::While { condition, body } => hir::Stmt::While(
                    self.expr(condition, Some(&Type::Bool))?.0,
                    self.block(body, Some(&Type::Unit))?.0,
                ),
                ast::Stmt::Discard(expr) => hir::Stmt::Discard(self.expr(expr, None)?.0),
            });
        }
        let (tail, ty) = if let Some(tail) = &block.tail {
            let (expr, ty) = self.expr(tail, expected)?;
            (Some(Box::new(expr)), ty)
        } else {
            if let Some(expected) = expected {
                self.constrain(&Type::Unit, expected, block.span)?;
            }
            (None, Type::Unit)
        };
        self.frame.scopes.pop();
        Ok((
            hir::Block {
                statements,
                tail,
                span: block.span,
            },
            ty,
        ))
    }

    fn expressions(&mut self, items: &[ast::Expr], types: &[Type]) -> Checked<Vec<hir::Expr>> {
        items
            .iter()
            .zip(types)
            .map(|(expr, ty)| self.expr(expr, Some(ty)).map(|(expr, _)| expr))
            .collect()
    }

    fn expr(&mut self, expr: &ast::Expr, expected: Option<&Type>) -> Checked<(hir::Expr, Type)> {
        let span = expr.span;
        use ast::ExprKind as A;
        use hir::ExprKind as H;
        let (kind, ty) = match &expr.kind {
            A::Literal(value) => (H::Constant(value.clone()), literal_type(value)),
            A::Name(name) => {
                if let Some(local) = self.local(name) {
                    (H::Local(local.slot), local.ty.clone())
                } else {
                    let (path, (sig, Target::Function)) =
                        lookup(&self.world.calls, self.module, name)
                            .ok_or_else(|| error(span, format!("unknown value {name}")))?
                    else {
                        return Err(error(span, format!("{name} must be called")));
                    };
                    if !sig.generics.is_empty() {
                        return Err(error(
                            span,
                            "generic function values need a closure wrapper",
                        ));
                    }
                    (
                        H::Closure {
                            function: path.clone(),
                            captures: vec![],
                        },
                        Type::Function(sig.params.clone(), Box::new(sig.call_output())),
                    )
                }
            }
            A::Unary(op, value) => {
                let ty = match op {
                    Unary::Negate => Type::Int,
                    Unary::Not => Type::Bool,
                };
                (H::Unary(*op, Box::new(self.expr(value, Some(&ty))?.0)), ty)
            }
            A::Binary(op, left, right) => {
                let (input, output) = match op {
                    Binary::And | Binary::Or => (Type::Bool, Type::Bool),
                    Binary::Eq | Binary::Ne => (self.inference.fresh(), Type::Bool),
                    Binary::Le | Binary::Lt | Binary::Ge | Binary::Gt => (Type::Int, Type::Bool),
                    _ => (Type::Int, Type::Int),
                };
                let left = self.expr(left, Some(&input))?.0;
                let right = self.expr(right, Some(&input))?.0;
                if matches!(op, Binary::Eq | Binary::Ne)
                    && !matches!(
                        self.inference.resolve(&input),
                        Type::Int | Type::String | Type::Bool | Type::Unit
                    )
                {
                    return Err(error(
                        span,
                        "equality is defined for Int, Bool, String and Unit",
                    ));
                }
                (H::Binary(*op, Box::new(left), Box::new(right)), output)
            }
            A::Call {
                callee,
                types,
                args,
            } => self.call(callee, types, args, expected, span)?,
            A::Field(value, name) => {
                let (value, ty) = self.expr(value, None)?;
                let Type::Named(owner, arguments) = self.inference.resolve(&ty) else {
                    return Err(error(span, "field access needs a struct"));
                };
                let data = &self.world.data[&owner];
                let Shape::Record(fields) = &data.shape else {
                    return Err(error(span, "field access needs a struct"));
                };
                let (index, (_, ty)) = fields
                    .iter()
                    .enumerate()
                    .find(|(_, (field, _))| field == name)
                    .ok_or_else(|| error(span, format!("{owner} has no field {name}")))?;
                let substitutions = data.generics.iter().cloned().zip(arguments).collect();
                (
                    H::Field(Box::new(value), index),
                    ty.substitute(&substitutions),
                )
            }
            A::Block(block) => {
                let (block, ty) = self.block(block, expected)?;
                (H::Block(block), ty)
            }
            A::If { condition, yes, no } => {
                let condition = self.expr(condition, Some(&Type::Bool))?.0;
                let branches = if no.is_none() {
                    Type::Unit
                } else {
                    expected.cloned().unwrap_or_else(|| self.inference.fresh())
                };
                let yes = self.block(yes, Some(&branches))?.0;
                let no = no
                    .as_ref()
                    .map(|block| self.block(block, Some(&branches)).map(|(block, _)| block))
                    .transpose()?;
                (H::If(Box::new(condition), yes, no), branches)
            }
            A::Await(task) => {
                if !self.frame.allow_await {
                    return Err(error(
                        span,
                        "await is available in async functions and main",
                    ));
                }
                let output = expected.cloned().unwrap_or_else(|| self.inference.fresh());
                let (task, _) = self.expr(task, Some(&Type::task(output.clone())))?;
                (H::Await(Box::new(task)), output)
            }
            A::Closure {
                params,
                output,
                body,
            } => self.closure(params, output.as_ref(), body, expected, span)?,
            A::Match { value, arms } => self.match_expr(value, arms, expected, span)?,
        };
        if let Some(expected) = expected {
            self.constrain(&ty, expected, span)?;
        }
        Ok((hir::Expr { kind, span }, self.inference.resolve(&ty)))
    }

    fn call(
        &mut self,
        callee: &ast::Expr,
        types: &[ast::TypeRef],
        args: &[ast::Expr],
        expected: Option<&Type>,
        span: Span,
    ) -> Checked<(hir::ExprKind, Type)> {
        use hir::ExprKind as H;
        if let ast::ExprKind::Name(name) = &callee.kind {
            if self.local(name).is_none() {
                if let Some((path, (signature, target))) =
                    lookup(&self.world.calls, self.module, name)
                {
                    let arguments = if types.is_empty() {
                        signature
                            .generics
                            .iter()
                            .map(|_| self.inference.fresh())
                            .collect::<Vec<_>>()
                    } else {
                        if types.len() != signature.generics.len() {
                            return Err(error(span, "wrong number of explicit type arguments"));
                        }
                        types.iter().map(|ty| self.ty(ty)).collect::<Checked<_>>()?
                    };
                    if args.len() != signature.params.len() {
                        return Err(error(
                            span,
                            format!("{name} expects {} arguments", signature.params.len()),
                        ));
                    }
                    let map = signature.generics.iter().cloned().zip(arguments).collect();
                    let output = signature.call_output().substitute(&map);
                    if let Some(expected) = expected {
                        self.constrain(&output, expected, span)?;
                    }
                    let inputs: Vec<_> = signature
                        .params
                        .iter()
                        .map(|ty| ty.substitute(&map))
                        .collect();
                    let args = self.expressions(args, &inputs)?;
                    let kind = match target {
                        Target::Function => H::Call(path.clone(), args),
                        Target::Constructor(tag) => H::Construct {
                            tag: tag.clone(),
                            fields: args,
                        },
                        Target::Builtin(builtin) => H::Builtin(*builtin, args),
                    };
                    return Ok((kind, output));
                }
                if let Some((trait_name, method)) = name.rsplit_once("::") {
                    if let Some((path, _)) = lookup(&self.world.traits, self.module, trait_name) {
                        let Some(first) = args.first() else {
                            return Err(error(span, "trait call requires a receiver"));
                        };
                        let (receiver, ty) = self.expr(first, None)?;
                        let function = self
                            .world
                            .implementations
                            .get(&(path.clone(), ty.clone(), method.into()))
                            .ok_or_else(|| {
                                error(span, format!("{ty} does not implement {path}::{method}"))
                            })?;
                        let (sig, _) = &self.world.calls[function];
                        if !types.is_empty() || args.len() != sig.params.len() {
                            return Err(error(span, "wrong arguments for trait method"));
                        }
                        let mut inputs = vec![receiver];
                        inputs.extend(self.expressions(&args[1..], &sig.params[1..])?);
                        return Ok((H::Call(function.clone(), inputs), sig.call_output()));
                    }
                }
            }
        }
        if !types.is_empty() {
            return Err(error(span, "type arguments need a named generic callable"));
        }
        let (callee, actual) = self.expr(callee, None)?;
        let Type::Function(params, output) = actual else {
            return Err(error(span, "value is not a callable function"));
        };
        if args.len() != params.len() {
            return Err(error(span, format!("expected {} arguments", params.len())));
        }
        if let Some(expected) = expected {
            self.constrain(&output, expected, span)?;
        }
        Ok((
            H::Indirect(Box::new(callee), self.expressions(args, &params)?),
            *output,
        ))
    }

    fn closure(
        &mut self,
        params: &[ast::Param],
        output: Option<&ast::TypeRef>,
        body: &ast::Block,
        expected: Option<&Type>,
        span: Span,
    ) -> Checked<(hir::ExprKind, Type)> {
        let mut captured = BTreeMap::new();
        for scope in &self.frame.scopes {
            captured.extend(scope.clone());
        }
        for param in params {
            captured.remove(&param.name);
        }
        let param_types = params
            .iter()
            .map(|p| self.ty(&p.ty))
            .collect::<Checked<Vec<_>>>()?;
        let output = output
            .map(|ty| self.ty(ty))
            .transpose()?
            .unwrap_or_else(|| self.inference.fresh());
        let ty = Type::Function(param_types.clone(), Box::new(output.clone()));
        if let Some(expected) = expected {
            self.constrain(&ty, expected, span)?;
        }
        let name = format!("#closure:{}:{}", self.function_name, self.closures.len());
        self.closures.push(name.clone());
        let enclosing = std::mem::replace(
            &mut self.frame,
            Frame {
                scopes: vec![BTreeMap::new()],
                ..Frame::default()
            },
        );
        let mut capture_slots = vec![];
        let mut inputs = vec![];
        for (name, binding) in captured {
            capture_slots.push(binding.slot);
            inputs.push(binding.ty.clone());
            self.bind(&name, binding.ty, false, span)?;
        }
        inputs.extend(param_types.iter().cloned());
        for (param, ty) in params.iter().zip(param_types) {
            self.bind(&param.name, ty, false, span)?;
        }
        let block = self.block(body, Some(&output))?.0;
        let slots = std::mem::replace(&mut self.frame, enclosing).slots;
        self.output.insert(
            name.clone(),
            hir::Function {
                params: inputs,
                output,
                asynchronous: false,
                generics: vec![],
                slots,
                span,
                body: hir::Body::Block(block),
            },
        );
        Ok((
            hir::ExprKind::Closure {
                function: name,
                captures: capture_slots,
            },
            ty,
        ))
    }

    fn match_expr(
        &mut self,
        value: &ast::Expr,
        arms: &[(ast::Pattern, ast::Expr)],
        expected: Option<&Type>,
        span: Span,
    ) -> Checked<(hir::ExprKind, Type)> {
        let (value, ty) = self.expr(value, None)?;
        let slot = self.slot();
        let outcome = expected.cloned().unwrap_or_else(|| self.inference.fresh());
        let mut checked = vec![];
        let mut variants = BTreeSet::new();
        let mut constants = vec![];
        let mut covered = false;
        for (pattern, arm) in arms {
            if covered {
                return Err(error(pattern.span, "unreachable match arm"));
            }
            self.frame.scopes.push(BTreeMap::new());
            use ast::PatternKind as A;
            use hir::Pattern as H;
            let resolved = match &pattern.kind {
                A::Bind(name) => {
                    covered = true;
                    H::Any(Some(self.bind(name, ty.clone(), false, pattern.span)?))
                }
                A::Ignore => {
                    covered = true;
                    H::Any(None)
                }
                A::Literal(value) => {
                    self.constrain(&literal_type(value), &ty, pattern.span)?;
                    if constants.contains(value) {
                        return Err(error(pattern.span, "duplicate match literal"));
                    }
                    constants.push(value.clone());
                    H::Constant(value.clone())
                }
                A::Variant(name, fields) => {
                    let Some((_, (sig, Target::Constructor(tag)))) =
                        lookup(&self.world.calls, self.module, name)
                    else {
                        return Err(error(pattern.span, format!("unknown variant {name}")));
                    };
                    let Type::Named(owner, _) = &sig.output else {
                        unreachable!()
                    };
                    if !matches!(self.world.data[owner].shape, Shape::Enum(_)) {
                        return Err(error(
                            pattern.span,
                            format!("{name} is not an enum variant"),
                        ));
                    }
                    if !variants.insert(tag.clone()) {
                        return Err(error(pattern.span, "duplicate match variant"));
                    }
                    let map: BTreeMap<_, _> = sig
                        .generics
                        .iter()
                        .map(|name| (name.clone(), self.inference.fresh()))
                        .collect();
                    self.constrain(&sig.output.substitute(&map), &ty, pattern.span)?;
                    if fields.len() != sig.params.len() {
                        return Err(error(pattern.span, "wrong number of payload bindings"));
                    }
                    let bindings = fields
                        .iter()
                        .zip(&sig.params)
                        .map(|(name, ty)| {
                            name.as_ref()
                                .map(|n| self.bind(n, ty.substitute(&map), false, pattern.span))
                                .transpose()
                        })
                        .collect::<Checked<_>>()?;
                    H::Variant {
                        tag: tag.clone(),
                        fields: bindings,
                    }
                }
            };
            checked.push((resolved, self.expr(arm, Some(&outcome))?.0));
            self.frame.scopes.pop();
        }
        let exhaustive = covered
            || match self.inference.resolve(&ty) {
                Type::Bool => constants.len() == 2,
                Type::Unit => constants.contains(&Literal::Unit),
                Type::Named(owner, _) => {
                    matches!(&self.world.data[&owner].shape, Shape::Enum(items) if items.len() == variants.len())
                }
                _ => false,
            };
        if !exhaustive {
            return Err(error(span, "non-exhaustive match"));
        }
        Ok((
            hir::ExprKind::Match {
                value: Box::new(value),
                slot,
                arms: checked,
            },
            outcome,
        ))
    }
}

fn literal_type(literal: &Literal) -> Type {
    match literal {
        Literal::Int(_) => Type::Int,
        Literal::Bool(_) => Type::Bool,
        Literal::Text(_) => Type::String,
        Literal::Unit => Type::Unit,
    }
}
