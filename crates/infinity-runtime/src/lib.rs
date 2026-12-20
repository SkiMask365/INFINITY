//! Managed runtime values and the checked arithmetic shared by VM and optimizer.
use infinity_ast::{Binary, Literal, Unary};
use std::{fmt, sync::Arc};

#[derive(Clone, Debug)]
pub enum Value {
    Int(i64),
    Bool(bool),
    Text(Arc<str>),
    Unit,
    Object(Arc<Object>),
}

#[derive(Debug)]
pub struct Object {
    depth: usize,
    kind: ObjectKind,
}

#[derive(Debug)]
pub enum ObjectKind {
    Record {
        tag: String,
        fields: Vec<Value>,
    },
    Closure {
        function: String,
        captures: Vec<Value>,
    },
    Task {
        function: String,
        args: Vec<Value>,
    },
    Join([Value; 2]),
}

impl Value {
    /// Render a value without expanding a shared object graph past the byte limit.
    pub fn render(&self, limit: usize) -> Result<String, fmt::Error> {
        use fmt::Write;
        struct Buffer {
            text: String,
            limit: usize,
        }
        impl Write for Buffer {
            fn write_str(&mut self, text: &str) -> fmt::Result {
                if text.len() > self.limit.saturating_sub(self.text.len()) {
                    return Err(fmt::Error);
                }
                self.text.push_str(text);
                Ok(())
            }
        }
        let mut buffer = Buffer {
            text: String::new(),
            limit,
        };
        write!(&mut buffer, "{self}")?;
        Ok(buffer.text)
    }

    pub fn object(kind: ObjectKind) -> Result<Self, String> {
        let children: &[Self] = match &kind {
            ObjectKind::Record { fields, .. } => fields,
            ObjectKind::Closure { captures, .. } => captures,
            ObjectKind::Task { args, .. } => args,
            ObjectKind::Join(items) => items,
        };
        let depth = 1 + children
            .iter()
            .map(|value| match value {
                Self::Object(o) => o.depth,
                _ => 0,
            })
            .max()
            .unwrap_or(0);
        if depth > 64 {
            return Err("runtime value nesting limit exceeded".into());
        }
        Ok(Self::Object(Arc::new(Object { depth, kind })))
    }

    pub fn kind(&self) -> Option<&ObjectKind> {
        match self {
            Self::Object(o) => Some(&o.kind),
            _ => None,
        }
    }

    pub fn record(tag: &str, fields: Vec<Self>) -> Result<Self, String> {
        Self::object(ObjectKind::Record {
            tag: tag.into(),
            fields,
        })
    }

    pub fn literal(&self) -> Option<Literal> {
        match self {
            Self::Int(x) => Some(Literal::Int(*x)),
            Self::Bool(x) => Some(Literal::Bool(*x)),
            Self::Text(x) => Some(Literal::Text(x.to_string())),
            Self::Unit => Some(Literal::Unit),
            Self::Object(_) => None,
        }
    }
}

impl From<&Literal> for Value {
    fn from(value: &Literal) -> Self {
        match value {
            Literal::Int(x) => Self::Int(*x),
            Literal::Bool(x) => Self::Bool(*x),
            Literal::Text(x) => Self::Text(Arc::from(x.as_str())),
            Literal::Unit => Self::Unit,
        }
    }
}

impl fmt::Display for Value {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Int(x) => write!(out, "{x}"),
            Self::Bool(x) => write!(out, "{x}"),
            Self::Text(x) => write!(out, "{x}"),
            Self::Unit => write!(out, "()"),
            Self::Object(value) => match &value.kind {
                ObjectKind::Record { tag, fields } => {
                    write!(out, "{tag}(")?;
                    for (n, field) in fields.iter().enumerate() {
                        if n > 0 {
                            write!(out, ", ")?;
                        }
                        write!(out, "{field}")?;
                    }
                    write!(out, ")")
                }
                ObjectKind::Closure { .. } => write!(out, "<function>"),
                ObjectKind::Task { .. } | ObjectKind::Join(_) => write!(out, "<task>"),
            },
        }
    }
}

pub fn unary(op: Unary, x: Value) -> Result<Value, String> {
    match (op, x) {
        (Unary::Negate, Value::Int(x)) => x
            .checked_neg()
            .map(Value::Int)
            .ok_or_else(|| "Int overflow".into()),
        (Unary::Not, Value::Bool(x)) => Ok(Value::Bool(!x)),
        _ => Err("invalid unary operand".into()),
    }
}

/// Checked arithmetic and comparisons for two Int operands.
pub fn integer(op: Binary, a: i64, b: i64) -> Result<Value, String> {
    use Binary::*;
    let result = match op {
        Eq => return Ok(Value::Bool(a == b)),
        Ne => return Ok(Value::Bool(a != b)),
        Lt => return Ok(Value::Bool(a < b)),
        Le => return Ok(Value::Bool(a <= b)),
        Gt => return Ok(Value::Bool(a > b)),
        Ge => return Ok(Value::Bool(a >= b)),
        Div | Rem if b == 0 => return Err("division by zero".into()),
        Div => a.checked_div(b),
        Rem => a.checked_rem(b),
        Add => a.checked_add(b),
        Sub => a.checked_sub(b),
        Mul => a.checked_mul(b),
        And | Or => return Err("invalid logical operands".into()),
    };
    result.map(Value::Int).ok_or_else(|| "Int overflow".into())
}

pub fn binary(op: Binary, a: Value, b: Value) -> Result<Value, String> {
    use Binary::*;
    if let (Value::Int(a), Value::Int(b)) = (&a, &b) {
        return integer(op, *a, *b);
    }
    let equals = match (&a, &b) {
        (Value::Bool(a), Value::Bool(b)) => match op {
            And => return Ok(Value::Bool(*a && *b)),
            Or => return Ok(Value::Bool(*a || *b)),
            _ => a == b,
        },
        (Value::Text(a), Value::Text(b)) => a == b,
        (Value::Unit, Value::Unit) => true,
        _ => return Err("invalid binary operands".into()),
    };
    match op {
        Eq => Ok(Value::Bool(equals)),
        Ne => Ok(Value::Bool(!equals)),
        _ => Err("invalid binary operands".into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn arithmetic_has_defined_traps() {
        assert!(integer(Binary::Add, i64::MAX, 1).is_err());
        assert!(integer(Binary::Div, i64::MIN, -1).is_err());
        assert!(integer(Binary::Div, 1, 0).is_err());
    }
}
