//! Local, trap-preserving constant folding over symbolic stack IR.
use infinity_ir::{Instruction, Op, Program};
use infinity_runtime::{Value, binary, unary};

/// Fold adjacent constants without reordering effects or crossing branch labels.
pub fn optimize(program: &mut Program) -> usize {
    let mut count = 0;
    for function in program.0.values_mut() {
        let mut optimized: Vec<Instruction> = Vec::with_capacity(function.code.len());
        for Instruction { op, span } in function.code.drain(..) {
            let rule = match (optimized.as_slice(), &op) {
                (
                    [
                        ..,
                        Instruction {
                            op: Op::Constant(a),
                            ..
                        },
                    ],
                    Op::Unary(op),
                ) => unary(*op, Value::from(a))
                    .ok()
                    .and_then(|v| v.literal())
                    .map(|v| (1, v)),
                (
                    [
                        ..,
                        Instruction {
                            op: Op::Constant(a),
                            ..
                        },
                        Instruction {
                            op: Op::Constant(b),
                            ..
                        },
                    ],
                    Op::Binary(op),
                ) => binary(*op, Value::from(a), Value::from(b))
                    .ok()
                    .and_then(|v| v.literal())
                    .map(|v| (2, v)),
                _ => None,
            };
            if let Some((remove, value)) = rule {
                optimized.truncate(optimized.len() - remove);
                optimized.push(Instruction {
                    op: Op::Constant(value),
                    span,
                });
                count += 1;
            } else {
                optimized.push(Instruction { op, span });
            }
        }
        function.code = optimized;
    }
    count
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn empty_program_is_a_fixed_point() {
        assert_eq!(optimize(&mut Program::default()), 0);
    }
}
