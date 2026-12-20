//! INFINITY prelude operations implemented against the VM's host boundary.
use infinity_ai::Provider;
use infinity_ir::Native;
use infinity_runtime::{ObjectKind, Value};

/// Run a standard operation with checked arguments and explicit I/O.
pub fn invoke(
    native: Native,
    args: &[Value],
    provider: &dyn Provider,
    print: impl FnOnce(&Value) -> Result<(), String>,
) -> Result<Value, String> {
    match (native, args) {
        (Native::Print, [value]) => {
            print(value)?;
            Ok(Value::Unit)
        }
        (Native::Assert, [Value::Bool(true)]) => Ok(Value::Unit),
        (Native::Assert, [Value::Bool(false)]) => Err("assertion failed".into()),
        (Native::Len, [Value::Text(text)]) => Ok(Value::Int(text.chars().count() as i64)),
        (Native::Infer, [Value::Text(prompt)]) => {
            let (variant, text) = match provider.infer(prompt) {
                Ok(text) => ("Result::Ok", text),
                Err(message) => ("Result::Err", message),
            };
            if text.len() > 64 * 1024 {
                return Value::record(
                    "Result::Err",
                    vec![Value::Text("AI response exceeds 64 KiB".into())],
                );
            }
            Value::record(variant, vec![Value::Text(text.into())])
        }
        (Native::Join, [a, b])
            if a.kind().is_some_and(is_task) && b.kind().is_some_and(is_task) =>
        {
            Value::object(ObjectKind::Join([a.clone(), b.clone()]))
        }
        _ => Err("invalid prelude arguments".into()),
    }
}

fn is_task(kind: &ObjectKind) -> bool {
    matches!(kind, ObjectKind::Task { .. } | ObjectKind::Join(_))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn length_counts_unicode_scalars() {
        let v = invoke(
            Native::Len,
            &[Value::Text("∞é".into())],
            &infinity_ai::Disabled,
            |_| Ok(()),
        )
        .unwrap();
        assert!(matches!(v, Value::Int(2)));
    }
}
