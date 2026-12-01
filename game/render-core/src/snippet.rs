//! A typed shader snippet shared by effects and materials.

use exact_game_core::data::Data;
#[cfg(any(debug_assertions, not(target_arch = "wasm32")))]
use exact_game_core::data::Shape;

/// How one shader parameter changes between presented ticks.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldBlend {
    Blend,
    Step,
}

/// One typed parameter, in its `Data` record order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SnippetField {
    pub name: &'static str,
    pub blend: FieldBlend,
}

/// One field read from a packed pair at a presentation phase.
pub type SnippetValue = crate::frame::ParameterReport;

/// A fragment-function snippet, its typed fields, and its private namespace.
///
/// The field list is the authority for packing, reporting and interpolation. The
/// constructor refuses a list whose names or order differ from `T`'s `Data` shape.
/// Assembly gives every module declaration a private prefix and validation checks
/// both the function's fixed signature and the assembled module.
pub struct ShaderSnippet {
    name: &'static str,
    source: &'static str,
    fields: &'static [SnippetField],
}

impl ShaderSnippet {
    pub fn new<T: Data>(
        name: &'static str,
        source: &'static str,
        fields: &'static [SnippetField],
    ) -> Self {
        validate(name, source, true);
        Self::module::<T>(name, source, fields)
    }

    /// Packs and reports parameters for a complete shader module. The producer
    /// validates the module with its globals and entry points at registration.
    pub fn module<T: Data>(
        name: &'static str,
        source: &'static str,
        fields: &'static [SnippetField],
    ) -> Self {
        validate_fields::<T>(name, fields);
        Self {
            name,
            source,
            fields,
        }
    }

    /// The source before the producer adds its globals or namespace.
    pub fn source(&self) -> &'static str {
        self.source
    }

    pub fn fields(&self) -> &'static [SnippetField] {
        self.fields
    }

    /// A stable digest of what the snippet's assembled text is made from, its
    /// source (FNV-1a over its bytes): two snippets with one digest assemble one
    /// text under one namespace, whatever their types are named.
    pub fn digest(&self) -> u64 {
        exact_game_core::data::fnv1a(self.source.as_bytes())
    }

    /// Packs two generations and the interpolation mask from the field list.
    pub fn pack<const SLOTS: usize>(&self, before: &[[f32; 4]], now: &[[f32; 4]]) -> Vec<u8> {
        let fields = self.fields.len();
        assert_eq!(before.len(), fields, "pack every declared field");
        assert_eq!(now.len(), fields, "pack every declared field");
        assert!(fields <= SLOTS, "increase the snippet's packed slots");
        let mut bytes = Vec::with_capacity(SLOTS * 32 + 4);
        for values in [before, now] {
            let end = bytes.len() + SLOTS * 16;
            for value in values.iter().flatten() {
                bytes.extend(value.to_le_bytes());
            }
            bytes.resize(end, 0);
        }
        let stepped = self.fields.iter().enumerate().fold(0, |mask, (at, field)| {
            mask | (u32::from(field.blend == FieldBlend::Step) << at)
        });
        bytes.extend(stepped.to_le_bytes());
        bytes
    }

    /// Reads the values the shader sees at `phase` from a packed pair.
    pub fn blend<const SLOTS: usize>(&self, bytes: &[u8], phase: f32) -> Vec<SnippetValue> {
        let read = |generation: usize, field: usize| {
            let start = generation * SLOTS * 16 + field * 16;
            std::array::from_fn(|word| {
                let at = start + word * 4;
                f32::from_le_bytes(bytes[at..at + 4].try_into().unwrap())
            })
        };
        self.fields
            .iter()
            .enumerate()
            .map(|(field, declared)| {
                let (before, now) = (read(0, field), read(1, field));
                let value = match declared.blend {
                    FieldBlend::Step if phase < 1.0 => before,
                    FieldBlend::Step => now,
                    FieldBlend::Blend => std::array::from_fn(|word| {
                        before[word] + (now[word] - before[word]) * phase
                    }),
                };
                SnippetValue {
                    name: declared.name,
                    stepped: declared.blend == FieldBlend::Step,
                    value,
                }
            })
            .collect()
    }

    /// Returns this module with each module-scope declaration (a function,
    /// struct, alias, `const`, `override` or `var` outside any function) and each
    /// reference to one prefixed by `namespace`. A member or swizzle after `.`, a
    /// struct's field name, an attribute's name and comments keep their text.
    ///
    /// # Panics
    /// When a function's parameter or local (`let`, `var`, `const`) has the name
    /// of a module declaration of the snippet: rename one.
    pub fn assemble<N: AsRef<str>>(&self, namespace: N) -> String {
        self.namespaced(namespace.as_ref(), false)
    }

    /// Assembles with no scope: a declaration at any depth is the module's, and
    /// every token of its name is prefixed, members and fields included.
    #[doc(hidden)]
    #[cfg(debug_assertions)]
    pub fn assemble_seeded<N: AsRef<str>>(&self, namespace: N) -> String {
        self.namespaced(namespace.as_ref(), true)
    }

    fn namespaced(&self, namespace: &str, unscoped: bool) -> String {
        let source = self.source;
        let tokens = tokens(source);
        let text = |at: usize| tokens.get(at).map_or("", |&(s, e)| &source[s..e]);
        // The token naming what the keyword at `at` declares: past `var`'s `<…>`.
        let named = |at: usize| match text(at + 1) {
            "<" => (at + 1..tokens.len())
                .find(|&n| text(n) == ">")
                .map_or(at + 1, |n| n + 1),
            _ => at + 1,
        };
        let declares = |token| {
            matches!(
                token,
                "fn" | "struct" | "alias" | "const" | "override" | "var"
            )
        };
        let (mut depth, mut declarations) = (0, Vec::new());
        for at in 0..tokens.len() {
            match text(at) {
                "{" => depth += 1,
                "}" => depth -= 1,
                token if declares(token) && (depth == 0 || unscoped) => {
                    declarations.push(text(named(at)))
                }
                _ => {}
            }
        }
        assert!(
            declarations.contains(&"effect"),
            "effect `{}` has no `fn effect`",
            self.name
        );
        let mut out = String::with_capacity(source.len() + declarations.len() * namespace.len());
        let (mut from, mut depth, mut parens, mut item, mut local) = (0, 0, 0, "", usize::MAX);
        // The `)` that closes an attribute whose arguments are the language's own
        // names (`@builtin(position)`), which no module declaration renames.
        let mut enumerants = 0;
        for (at, &(start, _)) in tokens.iter().enumerate() {
            let token = text(at);
            if token == "@" && matches!(text(at + 1), "builtin" | "interpolate" | "diagnostic") {
                enumerants = (at..tokens.len()).find(|&n| text(n) == ")").unwrap_or(at);
            }
            match token {
                "{" => depth += 1,
                "}" => depth -= 1,
                "(" if depth == 0 => parens += 1,
                ")" if depth == 0 => parens -= 1,
                "let" | "var" | "const" if depth > 0 => local = named(at),
                _ if depth == 0 && declares(token) => item = token,
                _ => {}
            }
            let parameter = depth == 0 && parens > 0 && item == "fn" && text(at + 1) == ":";
            if (parameter || at == local) && declarations.contains(&token) && !unscoped {
                crate::refusal::post_shadowed(self.name, token);
            }
            let member =
                !unscoped && (matches!(text(at.wrapping_sub(1)), "." | "@") || at < enumerants);
            let field = !unscoped && depth == 1 && item == "struct" && text(at + 1) == ":";
            if declarations.contains(&token) && !member && !field {
                out.push_str(&source[from..start]);
                out.push_str(namespace);
                out.push('_');
                from = start;
            }
        }
        out.push_str(&source[from..]);
        out
    }
}

/// Validates a complete producer shader after snippets have been assembled.
pub fn validate_shader<N: AsRef<str>, S: AsRef<str>>(name: N, source: S) {
    #[cfg(any(debug_assertions, not(target_arch = "wasm32")))]
    {
        let whole = crate::Shader::assemble("snippet", source.as_ref());
        validate(name.as_ref(), &whole.text, false);
    }
    let _ = (name, source);
}

#[cfg(any(debug_assertions, not(target_arch = "wasm32")))]
// Keep the validator with the snippet that calls it. An ELF link can retain
// unwind data from an archive pulled in by even an unused reference.
#[inline]
fn validate(name: &str, source: &str, signature: bool) {
    use naga::valid::{Capabilities, ValidationFlags, Validator};
    let check = if signature {
        format!(
            "{source}\nfn exact_check_signature() {{ let exact_value: vec4f = effect(vec4f(0.0), vec4f(0.0), vec2f(0.0), vec2f(0.0), array<vec4f, 8>()); }}"
        )
    } else {
        source.to_owned()
    };
    let module = naga::front::wgsl::parse_str(&check).unwrap_or_else(|error| {
        panic!(
            "effect `{name}`, WGSL diagnostic: {}",
            error.emit_to_string(&check)
        )
    });
    Validator::new(ValidationFlags::all(), Capabilities::all())
        .validate(&module)
        .unwrap_or_else(|error| {
            panic!("effect `{name}` has an invalid signature or module: {error}")
        });
}

#[cfg(all(not(debug_assertions), target_arch = "wasm32"))]
fn validate(_name: &str, _source: &str, _signature: bool) {}

#[cfg(any(debug_assertions, not(target_arch = "wasm32")))]
fn validate_fields<T: Data>(name: &str, fields: &[SnippetField]) {
    let Shape::Record(record) = T::shape() else {
        panic!("shader snippet `{name}` parameters must be a Data struct");
    };
    let names: Vec<_> = record.fields.iter().map(|field| field.name).collect();
    let declared: Vec<_> = fields.iter().map(|field| field.name).collect();
    assert_eq!(
        declared, names,
        "shader snippet `{name}` fields disagree with its Data shape; list {names:?} in that order"
    );
}

#[cfg(all(not(debug_assertions), target_arch = "wasm32"))]
fn validate_fields<T: Data>(_name: &str, _fields: &[SnippetField]) {}

/// The source's tokens as byte ranges: words (identifiers and numbers) and single
/// characters, with whitespace and comments (line, and nested block) left out.
fn tokens(source: &str) -> Vec<(usize, usize)> {
    let bytes = source.as_bytes();
    // A byte outside ASCII is part of an identifier: WGSL has no string, and a
    // comment is skipped, so `curveé` is one word and no slice splits a character.
    let word = |b: u8| b.is_ascii_alphanumeric() || b == b'_' || !b.is_ascii();
    let (mut out, mut at) = (Vec::new(), 0);
    while at < bytes.len() {
        let start = at;
        if bytes[at..].starts_with(b"//") {
            at += bytes[at..]
                .iter()
                .position(|&b| b == b'\n')
                .unwrap_or(bytes.len() - at);
            continue;
        }
        if bytes[at..].starts_with(b"/*") {
            let mut open = 0;
            while at < bytes.len() {
                match &bytes[at..(at + 2).min(bytes.len())] {
                    b"/*" => (open, at) = (open + 1, at + 2),
                    b"*/" => (open, at) = (open - 1, at + 2),
                    _ => at += 1,
                }
                if open == 0 {
                    break;
                }
            }
            continue;
        }
        if word(bytes[at]) {
            // A number keeps its fraction: `1.5` is one token, not `1`, `.`, `5`.
            let number = bytes[at].is_ascii_digit();
            while at < bytes.len() && (word(bytes[at]) || (number && bytes[at] == b'.')) {
                at += 1;
            }
        } else {
            at += source[at..].chars().next().map_or(1, char::len_utf8);
            if bytes[start].is_ascii_whitespace() {
                continue;
            }
        }
        out.push((start, at));
    }
    out
}
