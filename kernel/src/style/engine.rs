//! Values lowered into the layout engine.
use super::StyleProps;
use crate::generated::{GridAutoFlow, Overflow};

pub(super) fn rare(style: &StyleProps, env: &crate::Env) -> crate::solver::style::Rare {
    crate::solver::style::RareStyle {
        grid_template_columns: style.rare.grid_template_columns.taffy_components(env),
        grid_template_column_names: style.rare.grid_template_columns.line_names(),
        grid_template_rows: style.rare.grid_template_rows.taffy_components(env),
        grid_template_row_names: style.rare.grid_template_rows.line_names(),
        grid_column: style.rare.grid_column.taffy(),
        grid_row: style.rare.grid_row.taffy(),
        ..crate::solver::style::RareStyle::DEFAULT
    }
    .into()
}

pub(super) fn overflow(v: Overflow) -> crate::solver::style::Overflow {
    match v {
        Overflow::Visible => crate::solver::style::Overflow::Visible,
        Overflow::Hidden => crate::solver::style::Overflow::Hidden,
        Overflow::Clip => crate::solver::style::Overflow::Clip,
        Overflow::Scroll | Overflow::Auto => crate::solver::style::Overflow::Scroll,
    }
}

pub(super) fn grid_auto_flow(v: GridAutoFlow) -> crate::solver::style::GridAutoFlow {
    match v {
        GridAutoFlow::Row => crate::solver::style::GridAutoFlow::Row,
        GridAutoFlow::Column => crate::solver::style::GridAutoFlow::Column,
        GridAutoFlow::Dense | GridAutoFlow::RowDense => {
            crate::solver::style::GridAutoFlow::RowDense
        }
        GridAutoFlow::ColumnDense => crate::solver::style::GridAutoFlow::ColumnDense,
    }
}
