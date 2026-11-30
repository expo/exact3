//! The optional argument table travels with the program inside a checkpoint.
use super::*;
use exact_js_vm_api::{
    bytecode::{BytecodeArtifact, Op},
    platform::{DeclaredHostEntry, HostEntry},
};
use wire::{require, Checked, Reader, WriteWire};

pub(crate) struct Signature {
    pub asynchronous: bool,
    pub name: String,
    pub parameters: Vec<(String, Shape)>,
}

fn parameter_error(entry: &DeclaredHostEntry<'_>, name: &str, error: Refusal) -> Refusal {
    Refusal {
        message: format!("{}.{name}: {}", entry.name, error.message),
        ..error
    }
}

impl Realm {
    /// Encode a compiled module with its declared host operation signatures.
    pub fn encode_with_host_entries(
        artifact: &BytecodeArtifact,
        entries: &[DeclaredHostEntry<'_>],
    ) -> Checked<Vec<u8>> {
        let mut bytes = artifact.encode_for_authoring();
        if !entries.is_empty() {
            bytes.extend(b"ARGS");
            bytes.word(entries.len() as u32);
            for entry in entries {
                bytes.word(entry.operation);
                bytes.push(u8::from(entry.asynchronous));
                bytes.blob(entry.name.as_bytes());
                bytes.word(entry.parameters.len() as u32);
                for (name, shape) in entry.parameters {
                    bytes.blob(name.as_bytes());
                    snapshot::write_shape(&mut bytes, shape, 0)
                        .map_err(|error| parameter_error(entry, name, error))?;
                }
            }
        }
        Ok(bytes)
    }

    pub(super) fn declared_host_arg(&mut self, v: V) -> Run<Option<HostArg>> {
        if self.program_ref()?.host_entries.is_empty() {
            return Ok(None);
        }
        let program = self.program()?;
        let frame = self.frames.last().unwrap();
        let body = &program.functions[frame.func as usize];
        let op = body.unpack(body.code[frame.pc as usize - 1].word).args[1];
        let Some(signature) = program.host_entries.get(&op) else {
            return Ok(None);
        };
        let index = self.host_parameter;
        let (key, shape) = &signature.parameters[index];
        let mut path = signature.name.clone();
        views::field_path(&mut path, key);
        let next = if index + 1 == signature.parameters.len() {
            0
        } else {
            index + 1
        };
        // All arguments are read consecutively, without running script. On
        // refusal the next host instruction starts at its first parameter.
        self.host_parameter = 0;
        let layout = self.declared_layout(shape)?;
        let value = self.export_layout(v, &layout, &mut path)?;
        self.host_parameter = next;
        Ok(Some(HostArg::Plan(value, shape.clone())))
    }
}

impl VerifiedBytecode {
    /// Admit the external operations of an already-built module before evaluating it.
    pub fn admit_host_entries(
        &self,
        declared: &[DeclaredHostEntry<'_>],
        platform: &[HostEntry<'_>],
    ) -> Checked<()> {
        for entry in declared {
            for (name, shape) in entry.parameters {
                seam::shape_bytes(shape, 0).map_err(|failure| {
                    let error = match failure {
                        Failure::Refused(r) => r,
                        _ => Refusal::new("Shape", "shape exceeds the size limit"),
                    };
                    parameter_error(entry, name, error)
                })?;
            }
        }
        for body in &self.0.functions {
            for cell in &body.code {
                let inst = body.unpack(cell.word);
                if !matches!(inst.op, Op::HostCall | Op::CallBuiltin) {
                    continue;
                }
                let operation = inst.args[1];
                if let Some(signature) = self.0.host_entries.get(&operation) {
                    let matches = declared.iter().any(|e| {
                        e.operation == operation
                            && e.name == signature.name
                            && e.asynchronous == signature.asynchronous
                            && e.parameters.len() == signature.parameters.len()
                            && e.parameters
                                .iter()
                                .zip(&signature.parameters)
                                .all(|((key, ty), (name, shape))| *key == name && ty == shape)
                    });
                    if !matches {
                        return Err(Refusal::new("HostDeclaration", format!(
                            "register {} with its recorded parameter shapes and call kind for operation {operation}",
                            signature.name
                        )));
                    }
                } else if !platform.iter().any(|e| {
                    e.operation == operation
                        && e.arguments == inst.args[3]
                        && e.asynchronous == (inst.op == Op::HostCall)
                }) {
                    return Err(Refusal::new(
                        "HostDeclaration",
                        format!(
                        "operation {operation} requires a declared host entry or its platform unit"
                    ),
                    ));
                }
            }
        }
        Ok(())
    }
}

pub(crate) fn read(r: &mut Reader<'_>) -> Checked<BTreeMap<u32, Signature>> {
    let mut entries = BTreeMap::new();
    if !r.0.is_empty() {
        require(r.take(4)? == b"ARGS", "host argument table")?;
        for _ in 0..r.word()? {
            let op = r.word()?;
            let asynchronous = r.byte()?;
            require(asynchronous <= 1, "host operation kind")?;
            let name = r.text()?;
            let mut parameters = Vec::new();
            let mut names = std::collections::BTreeSet::new();
            for _ in 0..r.word()? {
                let key = r.text()?;
                require(names.insert(key.clone()), "duplicate host parameter")?;
                let mut room = usize::MAX;
                let shape = snapshot::shape(r, 0, &mut room)?;
                views::distinct_fields(&shape)
                    .map_err(|_| wire::invalid("duplicate declared field"))?;
                parameters.push((key, shape));
            }
            require(
                entries
                    .insert(
                        op,
                        Signature {
                            asynchronous: asynchronous == 1,
                            name,
                            parameters,
                        },
                    )
                    .is_none(),
                "duplicate host operation",
            )?;
        }
    }
    Ok(entries)
}
