//! Resolve declarations, infer local types, and lower checked source into HIR.
mod check;

use infinity_ast as ast;
use infinity_ast::{Diagnostic, Span};
use infinity_hir as hir;
use infinity_types::Type;
use std::collections::{BTreeMap, BTreeSet};

type Checked<T> = Result<T, Diagnostic>;

fn error(span: Span, message: impl Into<String>) -> Diagnostic {
    Diagnostic::new(span, message)
}

fn qualify(module: &str, name: &str) -> String {
    if module.is_empty() {
        name.into()
    } else {
        format!("{module}::{name}")
    }
}

fn lookup<'a, V>(
    table: &'a BTreeMap<String, V>,
    module: &str,
    name: &str,
) -> Option<(&'a String, &'a V)> {
    table
        .get_key_value(&qualify(module, name))
        .or_else(|| table.get_key_value(name))
}

fn unique<'a>(names: impl IntoIterator<Item = &'a str>, span: Span) -> Checked<()> {
    let mut seen = BTreeSet::new();
    for name in names {
        if name == "_" || !seen.insert(name) {
            return Err(error(
                span,
                format!("invalid or duplicate declaration of {name}"),
            ));
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
enum Shape {
    Record(Vec<(String, Type)>),
    Enum(Vec<(String, Vec<Type>)>),
    Opaque,
}

#[derive(Clone, Debug)]
struct Data {
    generics: Vec<String>,
    shape: Shape,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Signature {
    generics: Vec<String>,
    params: Vec<Type>,
    output: Type,
    asynchronous: bool,
}

impl Signature {
    fn call_output(&self) -> Type {
        if self.asynchronous {
            Type::task(self.output.clone())
        } else {
            self.output.clone()
        }
    }
}

#[derive(Clone)]
enum Target {
    Function,
    Constructor(String),
    Builtin(hir::Builtin),
}

#[derive(Default)]
struct World {
    data: BTreeMap<String, Data>,
    calls: BTreeMap<String, (Signature, Target)>,
    traits: BTreeMap<String, BTreeMap<String, Signature>>,
    implementations: BTreeMap<(String, Type, String), String>,
}

fn generic(name: &str) -> Type {
    Type::Generic(name.into())
}
fn nominal(name: &str, arguments: Vec<Type>) -> Type {
    Type::Named(name.into(), arguments)
}

impl World {
    fn ty(
        &self,
        module: &str,
        generics: &BTreeMap<String, Type>,
        reference: &ast::TypeRef,
    ) -> Checked<Type> {
        Ok(match &reference.kind {
            ast::TypeKind::Function(params, out) => Type::Function(
                params
                    .iter()
                    .map(|ty| self.ty(module, generics, ty))
                    .collect::<Checked<_>>()?,
                Box::new(self.ty(module, generics, out)?),
            ),
            ast::TypeKind::Named(name, arguments) => {
                let single = match name.as_str() {
                    "Int" => Some(Type::Int),
                    "Bool" => Some(Type::Bool),
                    "String" => Some(Type::String),
                    "Unit" => Some(Type::Unit),
                    _ => generics.get(name).cloned(),
                };
                if let Some(ty) = single {
                    if !arguments.is_empty() {
                        return Err(error(
                            reference.span,
                            format!("{name} takes no type arguments"),
                        ));
                    }
                    ty
                } else {
                    let (path, data) = lookup(&self.data, module, name)
                        .ok_or_else(|| error(reference.span, format!("unknown type {name}")))?;
                    if arguments.len() != data.generics.len() {
                        return Err(error(
                            reference.span,
                            format!("{name} expects {} type arguments", data.generics.len()),
                        ));
                    }
                    nominal(
                        path,
                        arguments
                            .iter()
                            .map(|ty| self.ty(module, generics, ty))
                            .collect::<Checked<_>>()?,
                    )
                }
            }
        })
    }

    fn signature(
        &self,
        module: &str,
        syntax: &ast::Signature,
        self_ty: Option<Type>,
    ) -> Checked<Signature> {
        let span = syntax.span;
        unique(syntax.generics.iter().map(String::as_str), span)?;
        unique(syntax.params.iter().map(|p| p.name.as_str()), span)?;
        for name in &syntax.generics {
            if matches!(name.as_str(), "Int" | "Bool" | "String" | "Unit" | "Self") {
                return Err(error(
                    span,
                    format!("{name} is reserved in type parameters"),
                ));
            }
        }
        let mut generics = rigid(&syntax.generics);
        if let Some(ty) = self_ty {
            generics.insert("Self".into(), ty);
        }
        Ok(Signature {
            generics: syntax.generics.clone(),
            params: syntax
                .params
                .iter()
                .map(|p| self.ty(module, &generics, &p.ty))
                .collect::<Checked<_>>()?,
            output: self.ty(module, &generics, &syntax.output)?,
            asynchronous: syntax.asynchronous,
        })
    }

    fn call(
        &mut self,
        name: String,
        signature: Signature,
        target: Target,
        span: Span,
    ) -> Checked<()> {
        if self
            .calls
            .insert(name.clone(), (signature, target))
            .is_some()
        {
            return Err(error(span, format!("duplicate callable {name}")));
        }
        Ok(())
    }

    fn prelude(&mut self) {
        use hir::Builtin::*;
        let a = generic("A");
        let b = generic("B");
        self.data.insert(
            "Option".into(),
            Data {
                generics: vec!["A".into()],
                shape: Shape::Enum(vec![
                    ("None".into(), vec![]),
                    ("Some".into(), vec![a.clone()]),
                ]),
            },
        );
        self.data.insert(
            "Result".into(),
            Data {
                generics: vec!["A".into(), "B".into()],
                shape: Shape::Enum(vec![
                    ("Ok".into(), vec![a.clone()]),
                    ("Err".into(), vec![b.clone()]),
                ]),
            },
        );
        self.data.insert(
            "Task".into(),
            Data {
                generics: vec!["A".into()],
                shape: Shape::Opaque,
            },
        );
        self.data.insert(
            "Pair".into(),
            Data {
                generics: vec!["A".into(), "B".into()],
                shape: Shape::Record(vec![
                    ("first".into(), a.clone()),
                    ("second".into(), b.clone()),
                ]),
            },
        );
        for (name, builtin, generics, params, output) in [
            (
                "print",
                Print,
                vec!["A".into()],
                vec![a.clone()],
                Type::Unit,
            ),
            ("assert", Assert, vec![], vec![Type::Bool], Type::Unit),
            ("len", Len, vec![], vec![Type::String], Type::Int),
            (
                "infer",
                Infer,
                vec![],
                vec![Type::String],
                nominal("Result", vec![Type::String, Type::String]),
            ),
            (
                "join",
                Join,
                vec!["A".into(), "B".into()],
                vec![Type::task(a.clone()), Type::task(b.clone())],
                Type::task(nominal("Pair", vec![a, b])),
            ),
        ] {
            self.calls.insert(
                name.into(),
                (
                    Signature {
                        generics,
                        params,
                        output,
                        asynchronous: false,
                    },
                    Target::Builtin(builtin),
                ),
            );
        }
    }

    fn constructors(&mut self) -> Checked<()> {
        for (path, data) in self.data.clone() {
            let span = Span::default();
            let output = nominal(&path, data.generics.iter().map(|n| generic(n)).collect());
            let make = |params| Signature {
                generics: data.generics.clone(),
                params,
                output: output.clone(),
                asynchronous: false,
            };
            match data.shape {
                Shape::Record(fields) => self.call(
                    path.clone(),
                    make(fields.into_iter().map(|(_, ty)| ty).collect()),
                    Target::Constructor(path),
                    span,
                )?,
                Shape::Enum(variants) => {
                    for (name, params) in variants {
                        let full = qualify(&path, &name);
                        self.call(
                            full.clone(),
                            make(params.clone()),
                            Target::Constructor(full.clone()),
                            span,
                        )?;
                        if path == "Option" || path == "Result" {
                            self.call(name, make(params), Target::Constructor(full), span)?;
                        }
                    }
                }
                Shape::Opaque => {}
            }
        }
        Ok(())
    }
}

fn rigid(names: &[String]) -> BTreeMap<String, Type> {
    names.iter().map(|n| (n.clone(), generic(n))).collect()
}

fn flatten<'a>(
    module: &str,
    program: &'a ast::Program,
    result: &mut Vec<(String, &'a ast::Item)>,
) -> Checked<()> {
    let mut modules = BTreeSet::new();
    for item in &program.0 {
        if let ast::Item::Module {
            name,
            program,
            span,
        } = item
        {
            if !modules.insert(name) || name == "_" {
                return Err(error(*span, format!("invalid or duplicate module {name}")));
            }
            flatten(&qualify(module, name), program, result)?;
        } else {
            result.push((module.into(), item));
        }
    }
    Ok(())
}

/// Resolve all top-level signatures before checking bodies, permitting recursion and forward references.
pub fn analyze(program: &ast::Program) -> Checked<hir::Program> {
    let mut world = World::default();
    world.prelude();
    let mut items = vec![];
    flatten("", program, &mut items)?;
    let mut declarations = vec![];
    for (module, item) in &items {
        use ast::Item::*;
        let (name, generics, span) = match item {
            Struct {
                name,
                generics,
                span,
                ..
            }
            | Enum {
                name,
                generics,
                span,
                ..
            } => (name, generics, *span),
            _ => continue,
        };
        unique(generics.iter().map(String::as_str), span)?;
        for n in std::iter::once(name).chain(generics) {
            if matches!(
                n.as_str(),
                "Int" | "Bool" | "String" | "Unit" | "Self" | "_"
            ) {
                return Err(error(span, format!("reserved type name {n}")));
            }
        }
        let path = qualify(module, name);
        if world
            .data
            .insert(
                path.clone(),
                Data {
                    generics: generics.clone(),
                    shape: Shape::Opaque,
                },
            )
            .is_some()
        {
            return Err(error(span, format!("duplicate type {path}")));
        }
        declarations.push((path, module, *item, generics, span));
    }
    for (path, module, item, generics, span) in declarations {
        let vars = rigid(generics);
        let shape = match item {
            ast::Item::Struct { fields, .. } => {
                unique(fields.iter().map(|f| f.name.as_str()), span)?;
                Shape::Record(
                    fields
                        .iter()
                        .map(|f| Ok((f.name.clone(), world.ty(module, &vars, &f.ty)?)))
                        .collect::<Checked<_>>()?,
                )
            }
            ast::Item::Enum { variants, .. } => {
                unique(variants.iter().map(|(n, _)| n.as_str()), span)?;
                if variants.is_empty() {
                    return Err(error(span, "an enum needs at least one variant"));
                }
                Shape::Enum(
                    variants
                        .iter()
                        .map(|(n, ts)| {
                            Ok((
                                n.clone(),
                                ts.iter()
                                    .map(|t| world.ty(module, &vars, t))
                                    .collect::<Checked<_>>()?,
                            ))
                        })
                        .collect::<Checked<_>>()?,
                )
            }
            _ => unreachable!(),
        };
        world.data.get_mut(&path).unwrap().shape = shape;
    }
    world.constructors()?;
    let mut queue = vec![];
    for (module, item) in &items {
        match item {
            ast::Item::Function(function) => {
                let name = qualify(module, &function.signature.name);
                let signature = world.signature(module, &function.signature, None)?;
                if name == "main"
                    && (!signature.generics.is_empty() || !signature.params.is_empty())
                {
                    return Err(error(
                        function.signature.span,
                        "main must have no parameters or type parameters",
                    ));
                }
                world.call(
                    name.clone(),
                    signature,
                    Target::Function,
                    function.signature.span,
                )?;
                queue.push((name, module.as_str(), function, None));
            }
            ast::Item::Trait {
                name,
                methods,
                span,
            } => {
                unique(methods.iter().map(|m| m.name.as_str()), *span)?;
                let signatures = methods.iter().map(|method| {
                    let ty = world.signature(module, method, Some(generic("Self")))?;
                    if ty.params.first() != Some(&generic("Self")) || !ty.generics.is_empty() {
                        return Err(error(method.span, "trait methods need a first parameter of type Self and no method type parameters"));
                    }
                    Ok((method.name.clone(), ty))
                }).collect::<Checked<_>>()?;
                if world
                    .traits
                    .insert(qualify(module, name), signatures)
                    .is_some()
                {
                    return Err(error(*span, format!("duplicate trait {name}")));
                }
            }
            _ => {}
        }
    }
    for (module, item) in &items {
        let ast::Item::Impl {
            trait_name,
            target,
            methods,
            span,
        } = item
        else {
            continue;
        };
        let ty = world.ty(module, &BTreeMap::new(), target)?;
        let (trait_path, expected) = lookup(&world.traits, module, trait_name)
            .ok_or_else(|| error(*span, format!("unknown trait {trait_name}")))?;
        let path = trait_path.clone();
        let expected = expected.clone();
        unique(methods.iter().map(|m| m.signature.name.as_str()), *span)?;
        if methods.len() != expected.len() {
            return Err(error(
                *span,
                format!("implementation of {path} needs all trait methods"),
            ));
        }
        for method in methods {
            let signature = world.signature(module, &method.signature, Some(ty.clone()))?;
            let method_name = &method.signature.name;
            let mut reference = expected.get(method_name).cloned().ok_or_else(|| {
                error(
                    method.signature.span,
                    format!("{path} does not declare {method_name}"),
                )
            })?;
            let self_ty = BTreeMap::from([("Self".into(), ty.clone())]);
            reference.params = reference
                .params
                .iter()
                .map(|t| t.substitute(&self_ty))
                .collect();
            reference.output = reference.output.substitute(&self_ty);
            if signature != reference {
                return Err(error(
                    method.signature.span,
                    format!("signature of {method_name} differs from trait"),
                ));
            }
            let name = format!("#impl:{}::{method_name}", world.implementations.len());
            if world
                .implementations
                .insert(
                    (path.clone(), ty.clone(), method_name.clone()),
                    name.clone(),
                )
                .is_some()
            {
                return Err(error(
                    *span,
                    format!("duplicate implementation of {path} for {ty}"),
                ));
            }
            world.call(
                name.clone(),
                signature,
                Target::Function,
                method.signature.span,
            )?;
            queue.push((name, module.as_str(), method, Some(ty.clone())));
        }
    }
    let mut output = BTreeMap::new();
    for (name, module, function, self_ty) in queue {
        let mut checker = check::Checker::new(&world, module, &mut output);
        let lowered = checker.function(&name, function, self_ty)?;
        output.insert(name, lowered);
    }
    Ok(hir::Program(output))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn prelude_has_distinct_error_variants() {
        let mut world = World::default();
        world.prelude();
        world.constructors().unwrap();
        assert!(matches!(&world.calls["Err"].1, Target::Constructor(tag) if tag == "Result::Err"));
    }
}
