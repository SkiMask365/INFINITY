//! Structural types, generic substitution, and local unification.
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Type {
    Int,
    Bool,
    String,
    Unit,
    Named(String, Vec<Type>),
    Function(Vec<Type>, Box<Type>),
    Generic(String),
    Variable(usize),
}

impl Type {
    /// Build the type of a cold asynchronous computation.
    pub fn task(output: Self) -> Self {
        Self::Named("Task".into(), vec![output])
    }

    pub fn substitute(&self, arguments: &BTreeMap<String, Type>) -> Self {
        match self {
            Self::Generic(name) => arguments.get(name).unwrap_or(self).clone(),
            Self::Named(name, types) => Self::Named(
                name.clone(),
                types.iter().map(|t| t.substitute(arguments)).collect(),
            ),
            Self::Function(params, out) => Self::Function(
                params.iter().map(|t| t.substitute(arguments)).collect(),
                Box::new(out.substitute(arguments)),
            ),
            _ => self.clone(),
        }
    }

    fn contains(&self, needle: usize) -> bool {
        match self {
            Self::Variable(var) => *var == needle,
            Self::Named(_, types) => types.iter().any(|t| t.contains(needle)),
            Self::Function(params, out) => {
                params.iter().any(|t| t.contains(needle)) || out.contains(needle)
            }
            _ => false,
        }
    }
}

impl fmt::Display for Type {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fn list(f: &mut fmt::Formatter<'_>, types: &[Type]) -> fmt::Result {
            for (index, ty) in types.iter().enumerate() {
                if index > 0 {
                    write!(f, ", ")?;
                }
                write!(f, "{ty}")?;
            }
            Ok(())
        }
        match self {
            Self::Int => write!(f, "Int"),
            Self::Bool => write!(f, "Bool"),
            Self::String => write!(f, "String"),
            Self::Unit => write!(f, "Unit"),
            Self::Generic(name) => write!(f, "{name}"),
            Self::Variable(n) => write!(f, "?{n}"),
            Self::Named(name, types) => {
                write!(f, "{name}")?;
                if !types.is_empty() {
                    write!(f, "<")?;
                    list(f, types)?;
                    write!(f, ">")?;
                }
                Ok(())
            }
            Self::Function(params, out) => {
                write!(f, "fn(")?;
                list(f, params)?;
                write!(f, ") -> {out}")
            }
        }
    }
}

/// A function-local set of unification variables. Declared generics are rigid.
#[derive(Default)]
pub struct Inference {
    bindings: Vec<Option<Type>>,
}

impl Inference {
    pub fn fresh(&mut self) -> Type {
        let id = self.bindings.len();
        self.bindings.push(None);
        Type::Variable(id)
    }

    pub fn resolve(&self, ty: &Type) -> Type {
        match ty {
            Type::Variable(id) => self
                .bindings
                .get(*id)
                .and_then(Option::as_ref)
                .map_or_else(|| ty.clone(), |t| self.resolve(t)),
            Type::Named(name, types) => Type::Named(
                name.clone(),
                types.iter().map(|t| self.resolve(t)).collect(),
            ),
            Type::Function(params, out) => Type::Function(
                params.iter().map(|t| self.resolve(t)).collect(),
                Box::new(self.resolve(out)),
            ),
            _ => ty.clone(),
        }
    }

    pub fn constrain(&mut self, actual: &Type, expected: &Type) -> Result<(), String> {
        let actual = self.resolve(actual);
        let expected = self.resolve(expected);
        if actual == expected {
            return Ok(());
        }
        match (&actual, &expected) {
            (Type::Variable(id), ty) | (ty, Type::Variable(id)) => {
                if ty.contains(*id) {
                    return Err("recursive inferred type".into());
                }
                self.bindings[*id] = Some(ty.clone());
            }
            (Type::Named(a, left), Type::Named(b, right))
                if a == b && left.len() == right.len() =>
            {
                for (a, b) in left.iter().zip(right) {
                    self.constrain(a, b)?;
                }
            }
            (Type::Function(left, a), Type::Function(right, b)) if left.len() == right.len() => {
                for (a, b) in left.iter().zip(right) {
                    self.constrain(a, b)?;
                }
                self.constrain(a, b)?;
            }
            _ => return Err(format!("expected {expected}, found {actual}")),
        }
        Ok(())
    }

    pub fn is_complete(&self) -> bool {
        self.bindings
            .iter()
            .enumerate()
            .all(|(id, _)| !matches!(self.resolve(&Type::Variable(id)), Type::Variable(_)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unification_rejects_recursive_types() {
        let mut i = Inference::default();
        let x = i.fresh();
        assert!(i.constrain(&x, &Type::task(x.clone())).is_err());
        i.constrain(&x, &Type::Bool).unwrap();
        assert!(i.is_complete());
    }
}
