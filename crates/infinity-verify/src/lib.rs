//! Exhaustive verification over explicit finite argument domains for intentions.
use infinity_ast::{Diagnostic, Span};
use infinity_codegen::Bytecode;
use infinity_runtime::Value;
use infinity_types::Type;
use infinity_vm::{Failure, Limits, execute};

const MAX_CASES: usize = 1024;

/// Successful verification counts admissible and excluded inputs separately.
#[derive(Debug, PartialEq, Eq)]
pub struct Proof {
    pub admissible: usize,
    pub excluded: usize,
}

/// Check every combination of Bool, Unit and optionally Int values in an inclusive range.
///
/// Each admissible input must produce a candidate satisfying every postcondition.
pub fn verify(
    program: &Bytecode,
    name: &str,
    ints: Option<(i64, i64)>,
) -> Result<Proof, Diagnostic> {
    let f = program
        .functions()
        .get(name)
        .ok_or_else(|| Diagnostic::new(Span::default(), "unknown intention"))?;
    let error = |message: String| Diagnostic::new(f.span, message);
    if !f.intention || !f.generics.is_empty() {
        return Err(error("verification needs a concrete intention".into()));
    }
    let mut domains = vec![];
    let mut cases = 1usize;
    for ty in &f.params {
        let domain = match ty {
            Type::Bool => vec![Value::Bool(false), Value::Bool(true)],
            Type::Unit => vec![Value::Unit],
            Type::Int => {
                let (low, high) = ints.ok_or_else(|| {
                    error("Int verification needs an explicit inclusive range".into())
                })?;
                if low > high || (i128::from(high) - i128::from(low) + 1) > MAX_CASES as i128 {
                    return Err(error(format!(
                        "invalid Int domain or more than {MAX_CASES} values"
                    )));
                }
                (low..=high).map(Value::Int).collect()
            }
            _ => return Err(error(format!("unsupported verification domain {ty}"))),
        };
        cases *= domain.len();
        if cases > MAX_CASES {
            return Err(error(format!(
                "verification exceeds {MAX_CASES} combinations"
            )));
        }
        domains.push(domain);
    }
    let mut proof = Proof {
        admissible: 0,
        excluded: 0,
    };
    for mut n in 0..cases {
        let input: Vec<_> = domains
            .iter()
            .map(|options| {
                let item = options[n % options.len()].clone();
                n /= options.len();
                item
            })
            .collect();
        let limits = Limits {
            fuel: 25_000,
            workers: 1,
            adaptive: false,
        };
        match execute(program, name, input.clone(), &infinity_ai::Disabled, limits) {
            Ok(_) => proof.admissible += 1,
            Err(failure) if failure.kind == Failure::RejectedPrecondition && failure.depth == 0 => {
                proof.excluded += 1
            }
            Err(failure) => {
                let values = input
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ");
                return Err(Diagnostic::new(
                    failure.diagnostic.span,
                    format!(
                        "verification failed for {name}({values}): {}",
                        failure.diagnostic.message
                    ),
                ));
            }
        }
    }
    if proof.admissible == 0 {
        return Err(error(
            "no inputs satisfy the preconditions in this domain".into(),
        ));
    }
    Ok(proof)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_intentions_can_be_verified() {
        let program = infinity_codegen::emit(infinity_ir::Program::default()).unwrap();
        assert!(verify(&program, "unknown", None).is_err());
    }
}
