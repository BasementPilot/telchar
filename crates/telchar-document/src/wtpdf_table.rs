//! Tables in WTPDF (8.2.5.26): regular rows, and header cells that a program
//! can assign to data cells (ISO 32000-2 14.8.4.8.3).

use crate::standard::StandardType as T;
use crate::tags::StructureTree;
use telchar_syntax::Object;

/// Upper bound on the cells of the grid, guarding against malicious spans.
const MAX_GRID: usize = 4_000_000;

/// A cell and the rows and columns it covers.
struct Cell {
    element: usize,
    row: usize,
    column: usize,
    rows: usize,
    columns: usize,
}

/// What is wrong with a table.
pub(crate) fn problems(tree: &StructureTree, table: usize) -> Vec<String> {
    match regular_cells(tree, table, &|i| tree.child_elements(i).collect(), false) {
        Err(reason) => vec![format!("is not regular: {reason}")],
        Ok((cells, rows, columns)) => headers(tree, &cells, rows, columns),
    }
}

/// Why a table is not regular for PDF/UA-1, where cells may span row groups.
/// `kids` returns the children of an element.
pub(crate) fn irregularity(tree: &StructureTree, table: usize, kids: &dyn Fn(usize) -> Vec<usize>) -> Option<String> {
    regular_cells(tree, table, kids, true).err()
}

/// Checks that all rows of a table have the same number of logical cells and
/// that no cell spans several row groups, unless the whole table `is_group`.
/// Returns the cells with the number of rows and columns.
fn regular_cells(
    tree: &StructureTree,
    table: usize,
    kids: &dyn Fn(usize) -> Vec<usize>,
    is_group: bool,
) -> Result<(Vec<Cell>, usize, usize), String> {
    let span = |cell: usize, key: &str| -> usize {
        let v = tree.elements[cell].attribute("Table", key).and_then(Object::as_integer).unwrap_or(1);
        usize::try_from(v).unwrap_or(1).max(1)
    };
    // Row groups; consecutive rows directly in the table form one group.
    let mut groups: Vec<Vec<usize>> = Vec::new();
    let mut direct = false;
    for i in kids(table) {
        match tree.elements[i].standard {
            Some(T::THead | T::TBody | T::TFoot) => {
                let rows = kids(i).into_iter().filter(|&r| tree.elements[r].standard == Some(T::Tr));
                groups.push(rows.collect());
                direct = false;
            }
            Some(T::Tr) => {
                if !direct {
                    groups.push(Vec::new());
                }
                direct = true;
                if let Some(g) = groups.last_mut() {
                    g.push(i);
                }
            }
            _ => {}
        }
    }
    if is_group {
        groups = vec![groups.concat()];
    }
    let mut width: Option<usize> = None;
    let mut out = Vec::new();
    let mut before = 0;
    for rows in &groups {
        // Rows each column is still occupied for by cells from above.
        let mut occupied: Vec<usize> = Vec::new();
        for (r, &row) in rows.iter().enumerate() {
            let mut column = 0;
            let mut next: Vec<usize> = occupied.iter().map(|n| n.saturating_sub(1)).collect();
            let cells = kids(row).into_iter().filter(|&c| matches!(tree.elements[c].standard, Some(T::Th | T::Td)));
            for cell in cells {
                while occupied.get(column).is_some_and(|&n| n > 0) {
                    column += 1;
                }
                let (rows_spanned, columns) = (span(cell, "RowSpan"), span(cell, "ColSpan"));
                if columns > 100_000 {
                    return Err(format!("ColSpan {columns} is implausible"));
                }
                if rows_spanned > rows.len() - r && !is_group {
                    return Err("a cell spans beyond its row group".into());
                }
                for c in column..column + columns {
                    if occupied.get(c).is_some_and(|&n| n > 0) {
                        return Err("cells overlap".into());
                    }
                    if next.len() <= c {
                        next.resize(c + 1, 0);
                    }
                    next[c] = rows_spanned - 1;
                }
                out.push(Cell { element: cell, row: before + r, column, rows: rows_spanned, columns });
                column += columns;
            }
            let covered = (0..next.len().max(occupied.len()))
                .filter(|&c| c < column || occupied.get(c).is_some_and(|&n| n > 0))
                .count();
            if *width.get_or_insert(covered) != covered {
                return Err(format!("a row has {covered} cells instead of {}", width.unwrap_or(0)));
            }
            occupied = next;
        }
        // All cells of the last row may span the same rows below it.
        if occupied.iter().any(|n| *n != occupied[0]) {
            return Err("a cell spans beyond its table".into());
        }
        before += rows.len();
    }
    Ok((out, before, width.unwrap_or(0)))
}

/// Whether the header cells of the data cells can be determined, either from
/// `Headers` or by the algorithm of ISO 32000-2 14.8.4.8.3.
fn headers(tree: &StructureTree, cells: &[Cell], rows: usize, columns: usize) -> Vec<String> {
    let is_header = |c: &Cell| tree.elements[c.element].standard == Some(T::Th);
    let explicit = |c: &Cell| {
        let list = tree.elements[c.element].attribute("Table", "Headers").and_then(Object::as_array);
        list.is_some_and(|a| !a.is_empty())
    };
    if !cells.iter().any(is_header) || rows.checked_mul(columns).is_none_or(|n| n > MAX_GRID) {
        return Vec::new();
    }
    let mut grid: Vec<Option<usize>> = vec![None; rows * columns];
    for (i, cell) in cells.iter().enumerate() {
        for r in cell.row..cell.row + cell.rows {
            for c in cell.column..cell.column + cell.columns {
                if let Some(slot) = grid.get_mut(r * columns + c) {
                    *slot = Some(i);
                }
            }
        }
    }
    // Whether a header cell belongs to its row, and to its column (Table 384).
    let scope = |cell: &Cell| {
        let name = tree.elements[cell.element].attribute("Table", "Scope").and_then(Object::as_name);
        match name.map(telchar_syntax::Name::as_bytes) {
            Some(b"Row") => (true, false),
            Some(b"Column") => (false, true),
            Some(b"Both") => (true, true),
            _ => match (cell.row, cell.column) {
                (0, 0) => (true, true),
                (0, _) => (false, true),
                (_, 0) => (true, false),
                _ => (true, true),
            },
        }
    };
    // Searches towards the first cell of a row or column.
    let search = |slots: &mut dyn Iterator<Item = usize>, in_row: bool| {
        let mut seen = false;
        for cell in slots.filter_map(|slot| grid[slot]).map(|i| &cells[i]) {
            if !is_header(cell) {
                if seen {
                    break;
                }
                continue;
            }
            seen = true;
            let (row, column) = scope(cell);
            if explicit(cell) || if in_row { row } else { column } {
                return true;
            }
        }
        false
    };
    let found = |cell: &Cell| {
        (cell.row..cell.row + cell.rows).any(|r| search(&mut (0..cell.column).rev().map(|c| r * columns + c), true))
            || (cell.column..cell.column + cell.columns)
                .any(|c| search(&mut (0..cell.row).rev().map(|r| r * columns + c), false))
    };
    // Cells without headers are allowed, so only header cells that describe
    // nothing at all are certainly wrong.
    let uses_headers = cells.iter().any(explicit);
    let data: Vec<&Cell> = cells.iter().filter(|c| !is_header(c)).collect();
    let implicit = data.iter().filter(|c| !explicit(c) && found(c)).count();
    if uses_headers && implicit > 0 {
        vec![format!("uses Headers, but {implicit} data cells with header cells do not have it")]
    } else if !uses_headers && implicit == 0 && !data.is_empty() {
        vec!["has header cells that apply to no data cell, so they need Scope or cells need Headers".into()]
    } else {
        Vec::new()
    }
}
