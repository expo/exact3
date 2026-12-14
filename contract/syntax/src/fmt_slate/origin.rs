//! Project a refusal through the token and declaration groups that produced its text.
use super::{rewrite_declarations_and_blocks_slate, rewrite_tokens_slate};
use crate::{Span, SyntaxError};
use std::ops::Range;

fn lines(text: &str) -> Vec<usize> {
    std::iter::once(0)
        .chain(text.match_indices('\n').map(|(i, _)| i + 1))
        .collect()
}

/// A boundary is the byte offset in the output and the corresponding byte offset in the input.
#[derive(Default)]
pub(crate) struct Boundaries(Vec<(usize, usize)>);

impl Boundaries {
    pub(crate) fn mark(&mut self, output: usize, input: usize) {
        self.0.push((output, input));
    }

    pub(crate) fn restore_errors(&self, source: &str, output: &str, errors: &mut [SyntaxError]) {
        let converted_lines = lines(output);
        let source_lines = lines(source);
        for error in errors {
            let span = error.span;
            let line = converted_lines
                .get(span.line.saturating_sub(1) as usize)
                .copied()
                .unwrap_or(output.len());
            let offset = |col: u32| (line + col.saturating_sub(1) as usize).min(output.len());
            let range = self.project(source, output, offset(span.col)..offset(span.end_col));
            let row = source_lines.partition_point(|&at| at <= range.start) - 1;
            let line = source_lines[row];
            let end = source_lines.get(row + 1).map_or(source.len(), |at| at - 1);
            let end = end - usize::from(source[line..end].ends_with('\r'));
            error.span = Span::at(
                row as u32 + 1,
                (source.floor_char_boundary(range.start).min(end) - line + 1) as u32,
                (source.ceil_char_boundary(range.end).min(end) - line + 1) as u32,
                span.source_id,
            );
        }
    }

    fn project(&self, input: &str, output: &str, range: Range<usize>) -> Range<usize> {
        if range.start == output.len() {
            return input.len()..input.len();
        }
        let source_byte = |offset| {
            let at = self.0.partition_point(|&(out, _)| out <= offset);
            let (out, old) = self.0[at - 1];
            let (next_out, next_old) = self.0[at];
            let before = &input.as_bytes()[old..next_old];
            let after = &output.as_bytes()[out..next_out];
            let i = offset - out;
            let prefix = before.iter().zip(after).take_while(|(a, b)| a == b).count();
            if i < prefix {
                return old + i..old + i + 1;
            }
            let suffix = before[prefix..]
                .iter()
                .rev()
                .zip(after[prefix..].iter().rev())
                .take_while(|(a, b)| a == b)
                .count();
            if after.len() - i <= suffix {
                let start = next_old - (next_out - offset);
                return start..start + 1;
            }
            // A generated token refers to the source spelling consumed by this group.
            old + prefix..next_old - suffix
        };
        let start = source_byte(range.start).start;
        let end = if range.is_empty() {
            start
        } else {
            source_byte(range.end - 1).end
        };
        start..end
    }
}

/// Replaying the two deterministic passes on refusal keeps the successful conversion free of maps.
pub(crate) fn authored_errors(source: &str, errors: &mut [SyntaxError]) {
    let mut tokens = Boundaries::default();
    let intermediate = rewrite_tokens_slate(source, |out, input| tokens.0.push((out, input)));
    tokens.0.push((intermediate.len(), source.len()));
    let middle_lines = lines(&intermediate);
    let mut blocks = Boundaries::default();
    let converted = rewrite_declarations_and_blocks_slate(&intermediate, |out, line, col| {
        blocks.0.push((out, middle_lines[line] + col));
    });
    blocks.0.push((converted.len(), intermediate.len()));
    blocks.restore_errors(&intermediate, &converted, errors);
    tokens.restore_errors(source, &intermediate, errors);
}
