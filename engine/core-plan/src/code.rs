use exact_plan::{bytes::Reader, Opcode, Stdlib, StrId};

pub(crate) struct Instruction {
    pub op: Opcode,
    pub operand: u64,
    pub string: Option<StrId>,
    pub number: Option<f64>,
    pub function: Option<Stdlib>,
}
#[derive(Default)]
pub(crate) struct Scan {
    #[cfg(test)]
    pub instructions: usize,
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
                number: (op == Opcode::Number).then(|| f64::from_bits(args[0])),
                function: (op == Opcode::Call).then(|| Stdlib::from_wire(args[0] as u8).unwrap()),
            };
            #[cfg(test)]
            {
                self.instructions += 1;
            }
            f(i);
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub(crate) enum Value {
    Number(f64),
    Str(StrId),
}

#[derive(Debug)]
pub(crate) enum ExpressionError {
    Opcode(Opcode),
    Shape,
}

impl Scan {
    pub fn literal(&mut self, bytes: &[u8]) -> Result<Value, ExpressionError> {
        let mut value = None;
        let mut returned = false;
        let mut error = None;
        self.walk(bytes, |i| match i.op {
            Opcode::Str | Opcode::Number if value.is_none() && !returned => {
                value = i
                    .string
                    .map(Value::Str)
                    .or_else(|| i.number.map(Value::Number));
            }
            Opcode::Return if value.is_some() && !returned => returned = true,
            Opcode::Str | Opcode::Number | Opcode::Return => {
                error.get_or_insert(ExpressionError::Shape);
            }
            other => {
                error = Some(ExpressionError::Opcode(other));
            }
        });
        match (error, returned, value) {
            (Some(error), _, _) => Err(error),
            (None, true, Some(value)) => Ok(value),
            _ => Err(ExpressionError::Shape),
        }
    }
}
