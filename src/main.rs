#![recursion_limit = "256"]

mod header;
use header::Header;
mod b_tree;
use b_tree::{BTreeCell, BTreeHeader, Cells};
mod record;
use record::Schema;
mod sql;
use sql::Sql;

use anyhow::{Result, bail};
use std::fs::File;
use std::io;
use std::io::SeekFrom;
use std::io::prelude::*;

#[derive(Debug)]
struct Sqlite {
    header: Header,
    pub schema: (BTreeHeader, Vec<Schema>),
    pub b_trees_contents: Vec<BTreeHeader>,
}
impl Sqlite {
    fn deserialize(file: &mut File) -> Result<Self, io::Error> {
        let header = Header::deserialize(file)?;

        let schema_header = BTreeHeader::deserialize(file, 0)?;

        let schemas: Vec<Schema> = schema_header
            .cell_pointer
            .pointers
            .iter()
            .map(|pointer| {
                file.seek(SeekFrom::Start(*pointer))?;
                Schema::deserialize(file)
            })
            .collect::<Result<Vec<Schema>, io::Error>>()?;

        let mut b_trees_contents: Vec<BTreeHeader> = Vec::new();

        let freelist_range = header.freelist_range();
        for i in 1..header.database_size {
            if freelist_range.contains(&((i + 1) as usize)) {
                continue;
            }

            let page_offset = header.page_size as u64 * i as u64;

            file.seek(SeekFrom::Start(page_offset))?;
            let b_tree = BTreeHeader::deserialize(file, page_offset)?;

            b_trees_contents.push(b_tree);
        }

        Ok(Self {
            header,
            schema: (schema_header, schemas),
            b_trees_contents,
        })
    }
    fn get_b_tree(&self, file: &mut File, root: usize) -> Result<(BTreeHeader, Vec<BTreeCell>)> {
        if self.header.freelist_range().contains(&(root)) {
            bail!("Freelist page: {root}");
        }
        let page_offset = self.header.page_size as u64 * (root - 1) as u64;

        file.seek(SeekFrom::Start(page_offset))?;

        let Ok(header) = BTreeHeader::deserialize(file, page_offset) else {
            bail!("deserialize error")
        };

        let btree_cells = BTreeCell::deserialize_cells(file, &header)?;

        Ok((header, btree_cells))
    }

    fn get_schema(&self, table: &str) -> Result<&Schema> {
        let Some(schema) = self.schema.1.iter().find(|schema| schema.name == table) else {
            bail!("Schema not found {table}")
        };
        Ok(schema)
    }

    fn read_cells_from_file(&self, file: &mut File, root: usize) -> Result<Cells> {
        let mut cells = Cells::new(Vec::new());

        if self.header.freelist_range().contains(&(root)) {
            return Ok(cells);
        }
        let (header, new_cells) = self.get_b_tree(file, root)?;

        if let Some(right_leaf) = header.right_most_pointer {
            let mut new_cells = self.read_cells_from_file(file, right_leaf as usize)?;
            cells.cells.append(&mut new_cells.cells)
        }

        for cell in new_cells {
            match cell {
                BTreeCell::TableLeaf(table_leaf_cell) => cells.cells.push(table_leaf_cell),
                BTreeCell::InteriorTable(interior_table) => {
                    let mut new_cells =
                        self.read_cells_from_file(file, interior_table.left_child_page as usize)?;
                    cells.cells.append(&mut new_cells.cells)
                }
            }
        }

        Ok(cells)
    }
}

fn main() -> Result<()> {
    // Parse arguments
    let args = std::env::args().collect::<Vec<_>>();
    match args.len() {
        0 | 1 => bail!("Missing <database path> and <command>"),
        2 => bail!("Missing <command>"),
        _ => {}
    }

    let mut file = File::open(&args[1])?;
    let sqlite = Sqlite::deserialize(&mut file)?;

    // Parse command and act accordingly
    let command = &args[2];
    match command.as_str() {
        ".dbinfo" => {
            println!("database page size: {}", sqlite.header.page_size);
            println!("number of tables: {}", sqlite.schema.0.number_tables);
        }
        ".tables" => {
            for cell in &sqlite.schema.1 {
                if cell.internal() {
                    continue;
                }
                print!("{} ", cell.name);
            }
            println!();
        }
        command if command.to_ascii_lowercase().starts_with("select") => {
            let sql_input = Sql::deserialize(command);

            sql_input.execute(&sqlite, &mut file)?;
        }
        _ => bail!("Missing or invalid command passed: {}", command),
    }

    Ok(())
}
