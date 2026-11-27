use exact_plan::{bytes::Reader, Opcode, Stdlib, StrId};

pub(crate) struct Instruction {
    pub op: Opcode,
    pub operand: u64,
    pub string: Option<StrId>,
    pub function: Option<Stdlib>,
}
#[derive(Default)]
pub(crate) struct Scan {
    #[cfg(test)]
    pub instructions: usize,
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Value {
    Bool(bool),
    Number(f64),
    Str(StrId),
}

#[derive(Debug)]
pub(crate) enum ExpressionError {
    Opcode(Opcode),
    Shape,
}

impl Scan {
    pub fn walk(&mut self, bytes: &[u8], mut f: impl FnMut(Instruction)) {
        // Called only on a row range accepted by Plan::validate.
        let mut r = Reader::new(bytes);
        while !r.is_empty() {
            let (op, args) = exact_core_eval::instruction(&mut r).expect("validated instruction");
            let i = Instruction {
                op,
                operand: args[0],
                string: op
                    .operands()
                    .iter()
                    .position(|o| matches!(o, exact_plan::Operand::Str))
                    .map(|at| StrId(args[at] as u32)),
                function: (op == Opcode::Call).then(|| Stdlib::from_wire(args[0] as u8).unwrap()),
            };
            #[cfg(test)]
            {
                self.instructions += 1;
            }
            f(i);
        }
    }

    pub fn literal(&mut self, bytes: &[u8]) -> Result<Value, ExpressionError> {
        let (mut count, mut value, mut returned) = (0, None, false);
        let mut error = ExpressionError::Shape;
        self.walk(bytes, |i| {
            count += 1;
            returned = i.op == Opcode::Return;
            match i.op {
                Opcode::Bool => value = Some(Value::Bool(i.operand != 0)),
                Opcode::Str => value = i.string.map(Value::Str),
                Opcode::Number => value = Some(Value::Number(f64::from_bits(i.operand))),
                Opcode::Return => {}
                op => error = ExpressionError::Opcode(op),
            }
        });
        value.filter(|_| count == 2 && returned).ok_or(error)
    }
}

/// Rank settled roots once. A successor only enters the queue after every
/// referenced derive has had a chance to propagate its changed value.
pub(super) fn derive_order(p: &exact_plan::Plan) -> Result<Vec<usize>, &'static str> {
    let mut order = exact_core::demand::bindings::DependencyOrder::new(p.derives.len());
    for (i, row) in p.derives.iter().enumerate() {
        Scan::default().walk(p.code(row.body), |s| {
            if s.op == Opcode::LoadDerive {
                order.reads(i, s.operand as usize);
            }
        });
    }
    order.finish().ok_or("derives.cycle")
}
