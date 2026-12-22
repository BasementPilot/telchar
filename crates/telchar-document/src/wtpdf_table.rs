//! Tables in WTPDF (8.2.5.26): regular rows, and header cells that a program
//! can assign to data cells (ISO 32000-2 14.8.4.8.3).

use crate::standard::StandardType as T;
use crate::tags::StructureTree;
use telchar_syntax::Object;

/// Upper bound on the cells of the grid, guarding against malicious spans.
const MAX_GRID: usize = 4_000_000;

/// The same for the columns of a row, and for those of all rows together.
const MAX_COLUMNS: usize = 100_000;
const MAX_EXAMINED: usize = 100_000_000;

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
    let mut examined = 0;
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
                if columns > MAX_COLUMNS || column > MAX_COLUMNS {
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
            examined += next.len();
            if examined > MAX_EXAMINED {
                return Err("its spans are implausible".into());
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
    // Whether the cell is a header cell, and those of its row and its column.
    let kinds: Vec<(bool, bool, bool)> = cells
        .iter()
        .map(|cell| {
            let (row, column) = if is_header(cell) { scope(cell) } else { (false, false) };
            (is_header(cell), row || is_header(cell) && explicit(cell), column || is_header(cell) && explicit(cell))
        })
        .collect();
    // Searches towards the first cell of a row or column, past data cells to
    // the first header cells, and on while they are header cells. The results
    // are those from a place on, before and after the first header cell.
    let next = |(before, after): (bool, bool), slot: usize, in_row: bool| match grid[slot].map(|i| kinds[i]) {
        None => (before, after),
        Some((false, ..)) => (before, false),
        Some((true, row, column)) => {
            let found = after || if in_row { row } else { column };
            (found, found)
        }
    };
    let (mut to_the_left, mut above) = (vec![false; grid.len()], vec![false; grid.len()]);
    let mut from_above = vec![(false, false); columns];
    for r in 0..rows {
        let mut from_left = (false, false);
        for (c, from_above) in from_above.iter_mut().enumerate() {
            let slot = r * columns + c;
            (to_the_left[slot], above[slot]) = (from_left.0, from_above.0);
            from_left = next(from_left, slot, true);
            *from_above = next(*from_above, slot, false);
        }
    }
    let found = |cell: &Cell| {
        (cell.row..cell.row + cell.rows).any(|r| to_the_left[r * columns + cell.column])
            || (cell.column..cell.column + cell.columns).any(|c| above[cell.row * columns + c])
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
