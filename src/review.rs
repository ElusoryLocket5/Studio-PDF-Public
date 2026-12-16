//! Revisione locale di copie immutabili. Nessuno scambio con servizi esterni.
mod comments;
mod comparison;
pub use comments::*;
pub use comparison::*;

fn tsv_cell(value: &str) -> String {
    let value = value.replace(['\n', '\r', '\t'], " ");
    if value.trim_start().starts_with(['=', '+', '-', '@']) {
        format!("'{value}")
    } else {
        value
    }
}
