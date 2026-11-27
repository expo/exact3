use super::*;
use exact_js_builtins_core::{Group, Operation};
use heap::type_error;
use seam::Key;

pub(super) fn intrinsic_identity(heap: &Heap, class: V) -> Option<u32> {
    class.handle_id(K::Class)?;
    let constructor = heap.words(class).ok()?.next()?;
    let (Group::Errors, _) = constructor.core_operation()? else {
        return None;
    };
    Some(u32::from(constructor.core_id()?))
}

impl Realm {
    pub(super) fn error_class(&mut self, identity: V) -> Run<V> {
        let Some((Group::Errors, operation)) = identity.core_operation() else {
            return Err(type_error());
        };
        let key = u32::from(identity.core_id().unwrap());
        if let Some(&class) = self.state.intrinsics.get(&key) {
            return Ok(class);
        }
        let parent = if operation == Operation::NewError {
            V::NULL
        } else {
            self.error_class(V::builtin("errors", b"Error").unwrap())?
        };
        let name = operation.name().as_bytes();
        let length = if operation == Operation::NewAggregateError {
            2
        } else {
            1
        };
        let class = self.new_class(identity, parent, name, length)?;
        let proto = self.word(class, K::Class, 2)?;
        let label = self.text(name)?;
        self.named_hidden(proto, b"name", label)?;
        let empty = self.text(b"")?;
        self.named_hidden(proto, b"message", empty)?;
        self.remember_intrinsic(key, class)?;
        Ok(class)
    }

    #[cold]
    pub(super) fn thrown_value(&mut self, header: &str) -> Run<V> {
        if let Some(value) = self.thrown.take() {
            return Ok(value);
        }
        let (name, message) = header.split_once(':').unwrap_or((header, ""));
        let Some(identity) = V::builtin("errors", name.as_bytes()) else {
            return self.text(header.as_bytes());
        };
        let class = self.error_class(identity)?;
        let object = self.instance(self.word(class, K::Class, 2)?)?;
        self.root(object)?;
        let message = message.strip_prefix(' ').unwrap_or(message);
        let message = self.text(message.as_bytes())?;
        self.named_hidden(object, b"message", message)?;
        let stack = self.stack_text(header.as_bytes())?;
        self.named_hidden(object, b"stack", stack)?;
        Ok(object)
    }

    #[cold]
    pub(super) fn describe_thrown(&mut self, value: V) -> Run<String> {
        if value.handle_id(K::Instance).is_some() {
            let identity = V::builtin("errors", b"Error").unwrap();
            if let Some(&class) = self
                .state
                .intrinsics
                .get(&u32::from(identity.core_id().unwrap()))
            {
                let error_proto = self.word(class, K::Class, 2)?;
                let mut parent = self.proto_of(value)?;
                while parent != V::NULL {
                    self.spend(1)?;
                    if parent == error_proto {
                        let field = |realm: &mut Self, key| {
                            let v = realm.lookup(value, Key::Name(key))?.unwrap_or(V::UNDEFINED);
                            Ok::<_, Failure>(if v == V::UNDEFINED {
                                String::new()
                            } else {
                                realm.describe(v)
                            })
                        };
                        let name = field(self, b"name")?;
                        let message = field(self, b"message")?;
                        return Ok(match (name.is_empty(), message.is_empty()) {
                            (_, true) => name,
                            (true, false) => message,
                            _ => format!("{name}: {message}"),
                        });
                    }
                    parent = self.proto_of(parent)?;
                }
            }
        }
        Ok(self.describe(value))
    }
}
