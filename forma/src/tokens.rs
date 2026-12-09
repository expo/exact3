//! Runtime token binding value types (LLP 1121 D12): name-addressed token
//! descriptors and resolved font parameters decoupled from `exact-runner`.

/// A generated constant (`contract forma gen rust`, LLP 1121 D12): a
/// token's name and kind, which a session resolves by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Token<K> {
    /// The token's name as the design writes it.
    pub name: &'static str,
    kind: core::marker::PhantomData<K>,
}

impl<K> Token<K> {
    /// The token named `name`.
    pub const fn new(name: &'static str) -> Token<K> {
        Token {
            name,
            kind: core::marker::PhantomData,
        }
    }
}

/// A colour token's kind.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color;

/// A length token's kind (stage 6 G): its points at the place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Length;

/// A number token's kind (stage 6 G).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Number;

/// A type token's kind (stage 6 G): the [`Font`] it draws at the place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Type;

/// A type token's font at a place, as a host draws it (LLP 1121 D6).
#[derive(Debug, Clone, PartialEq)]
pub struct Font {
    /// Points: a text style's at the person's text size, a `rem` by the
    /// root font size.
    pub size: f64,
    /// The weight: the token's, else its text style's on this platform
    /// (LLP 1115.000 D12.2), stepped by Bold Text on a system family.
    pub weight: u16,
    /// Italic.
    pub italic: bool,
    /// The line height in points, where the token writes one (`normal`:
    /// none).
    pub line_height: Option<f64>,
    /// The family's plan stack, where the token writes one.
    pub family: Option<u16>,
}
