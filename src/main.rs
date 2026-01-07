#![recursion_limit = "256"]

mod header;

use header::Header;
use std::collections::HashMap;
mod b_tree;
use b_tree::BTreeHeader;
mod cell;
use cell::{Cell, Cells, Schema};
mod sql;

use sql::{Row, Sql, SqlKeyword, SqlToken};

use crate::b_tree::BTreeCellType;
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
    root_lookup: HashMap<i8, usize>,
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
                file.seek(SeekFrom::Start(*pointer as u64))?;
                Schema::deserialize(file)
            })
            .collect::<Result<Vec<Schema>, io::Error>>()?;

        let mut b_trees_contents: Vec<BTreeHeader> = Vec::new();

        let mut root_lookup: HashMap<i8, usize> = HashMap::new();

        for (i, schema) in schemas.iter().enumerate() {
            root_lookup.insert(schema.root_page, i);
        }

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

        for i in &root_lookup {
            eprintln!("{i:?}");
        }

        Ok(Self {
            header,
            schema: (schema_header, schemas),
            b_trees_contents,
            root_lookup,
        })
    }
    fn get_rows(&self, table: &str) -> Result<Vec<Row>> {
        self.get_schema(table)?.sql.get_rows()
    }
    fn get_schema(&self, table: &str) -> Result<&Schema> {
        let Some(schema) = self.schema.1.iter().find(|schema| schema.name == table) else {
            bail!("Schema not found {table}")
        };
        Ok(&schema)
    }
    fn get_cells(&self, root: i8, file: &mut File) -> std::result::Result<Cells, io::Error> {
        let index = self.root_lookup.get(&root).unwrap();

        // self.b_trees_contents[(root - 2) as usize].deserialize_cells(file)
        self.b_trees_contents[*index].deserialize_cells(file)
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

    // eprintln!("sqlite: {:#X?}", sqlite.b_trees_contents.len());
    // eprintln!("sqlite: {:#X?}", sqlite);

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
