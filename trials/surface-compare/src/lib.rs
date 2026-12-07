//! A bounded TSX-like trial surface lowered to Contract's syntax tree, and the
//! grader of a six-task comparison between it and Contract (LLP 1172.013
//! step 13). The surface is built for the experiment and is not maintained.

pub mod compile;
pub mod component;
pub mod diag_map;
pub mod expr;
pub mod grade;
pub mod jsx;
pub mod lexer;
pub mod lower_ast;
pub mod parser;
pub mod structure;

use contract::CompileError;

/// A trial-surface text to Contract's tree, or the refusal, in its words.
pub fn front_end(text: &str) -> Result<contract_syntax::File, CompileError> {
    let module = parser::parse(text)?;
    Ok(lower_ast::lower(&module)?)
}

/// A trial-surface text to a plan; every diagnostic in its words.
pub fn compile_tsx(text: &str) -> Result<exact_plan::Plan, Vec<CompileError>> {
    let file = front_end(text).map_err(|e| vec![e])?;
    let names: Vec<&str> = text.split(|c: char| !diag_map::ident_char(c)).collect();
    compile::compile(file)
        .map_err(|all| all.iter().map(|e| diag_map::translate(e, &names)).collect())
}
