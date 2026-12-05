//! Structured diagnostics for the bounded-TSX trial frontend (LLP 1210.001 D1).
//! Every refusal carries a stable diagnostic id, source span, message, and fix (P13).

use contract_analyze::AnalyzeError;
use contract_lower::LowerError;
use contract_syntax::Span;
use contract_types::TypeError;
use std::fmt;

/// A bounded-TSX frontend syntax or static-subset refusal (P13).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsxError {
    /// Stable diagnostic identifier (`tsx-no-eval`, `tsx-no-any`, ...).
    pub id: &'static str,
    /// Human-readable description of what was refused.
    pub message: String,
    /// Concrete fix the author can apply (P13).
    pub fix: String,
    /// 1-based source location in the bounded-TSX file.
    pub span: Span,
}

impl TsxError {
    /// Construct a new frontend refusal with an actionable fix.
    pub fn new(
        id: &'static str,
        message: impl Into<String>,
        fix: impl Into<String>,
        span: Span,
    ) -> Self {
        Self {
            id,
            message: message.into(),
            fix: fix.into(),
            span,
        }
    }
}

impl fmt::Display for TsxError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} [{}] {} (fix: {})",
            self.span, self.id, self.message, self.fix
        )
    }
}

impl std::error::Error for TsxError {}

/// A unified compilation diagnostic across frontend, type, analysis, and lowering passes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CompileError {
    /// Pass name (`tsx-syntax`, `type`, `analyze`, `lower`).
    pub pass: &'static str,
    /// Stable diagnostic identifier (e.g. `analyze-read-after-assign`, `tsx-no-eval`).
    pub id: String,
    /// Diagnostic message, including actionable fix where provided.
    pub message: String,
    /// 1-based source location.
    pub span: Span,
}

impl fmt::Display for CompileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{} [{}:{}] {}",
            self.span, self.pass, self.id, self.message
        )
    }
}

impl std::error::Error for CompileError {}

impl From<TsxError> for CompileError {
    fn from(e: TsxError) -> Self {
        Self {
            pass: "tsx-syntax",
            id: e.id.to_owned(),
            message: format!("{} (fix: {})", e.message, e.fix),
            span: e.span,
        }
    }
}

impl From<TypeError> for CompileError {
    fn from(e: TypeError) -> Self {
        Self {
            pass: "type",
            id: e.id.to_owned(),
            message: e.message,
            span: e.span,
        }
    }
}

impl From<AnalyzeError> for CompileError {
    fn from(e: AnalyzeError) -> Self {
        Self {
            pass: "analyze",
            id: e.id.to_owned(),
            message: e.message,
            span: e.span,
        }
    }
}

impl From<LowerError> for CompileError {
    fn from(e: LowerError) -> Self {
        Self {
            pass: "lower",
            id: e.id.to_owned(),
            message: e.message,
            span: e.span,
        }
    }
}
