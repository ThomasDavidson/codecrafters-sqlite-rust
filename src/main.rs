mod b_tree;
use b_tree::BTreeHeader;
mod cell;
use cell::Cell;

use anyhow::{Result, bail};
use std::fs::File;
use std::io;
use std::io::SeekFrom;
use std::io::prelude::*;

#[derive(Debug)]
struct Header {
    page_size: u16,
}
impl Header {
    fn deserialize(file: &mut File) -> std::result::Result<Self, io::Error> {
        let mut header = [0; 100];
        file.read_exact(&mut header)?;

        Ok(Self {
            page_size: u16::from_be_bytes([header[16], header[17]]),
        })
    }
}

#[derive(Debug)]
struct CellPointer {
    pointers: Vec<u16>,
}
impl CellPointer {
    fn deserialize(file: &mut File, number_tables: u16) -> Result<Self, io::Error> {
        let pointers = {
            let mut cell_offsets = Vec::new();
            for _ in 0..number_tables {
                let mut cell_offset = [0; 2];
                file.read_exact(&mut cell_offset)?;
                cell_offsets.push(u16::from_be_bytes([cell_offset[0], cell_offset[1]]))
            }
            cell_offsets
        };

        Ok(Self { pointers })
    }
}

#[derive(Debug)]
struct Sqlite {
    header: Option<Header>,
    btree_header: BTreeHeader,
    cells: Vec<Cell>,
}
impl Sqlite {
    fn deserialize(file: &mut File, has_header: bool) -> Result<Self, io::Error> {
        let header = if has_header {
            Some(Header::deserialize(file)?)
        } else {
            None
        };

        let btree_header = BTreeHeader::deserialize(file)?;

        let cell_offsets = CellPointer::deserialize(file, btree_header.number_tables)?;

        let cells = {
            let mut cells = Vec::new();
            for cell_offset in &cell_offsets.pointers {
                file.seek(SeekFrom::Start(*cell_offset as u64))?;
                let cell = Cell::deserialize(file)?;
                cells.push(cell);
            }
            cells
        };

        Ok(Self {
            header,
            btree_header,
            cells,
        })
    }
    fn get_table_root(&self, table: &str) -> Option<u8> {
        let cell = self
            .cells
            .iter()
            .find(|cell| cell.record_body.sqlite_table_name.as_str() == table)?;

        Some(cell.record_body.root_page)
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
    let sqlite = Sqlite::deserialize(&mut file, true)?;

    let page_offset = sqlite.header.as_ref().unwrap().page_size as u64;

    file.seek(SeekFrom::Start(page_offset))?;
    let b_tree = BTreeHeader::deserialize(&mut file)?;

    eprintln!("sqlite: {sqlite:#X?}");
    eprintln!("b_tree: {b_tree:X?}");

    // Parse command and act accordingly
    let command = &args[2];
    match command.as_str() {
        ".dbinfo" => {
            println!("database page size: {}", sqlite.header.unwrap().page_size);
            println!("number of tables: {}", sqlite.btree_header.number_tables);
        }
        ".tables" => {
            for cell in &sqlite.cells {
                if cell.internal {
                    continue;
                }
                print!("{} ", cell.record_body.sqlite_table_name);
            }
            println!();
        }
        command if command.to_ascii_lowercase().starts_with("select") => {
            let table = command.split(" ").last().unwrap();
            eprintln!("table: {table}");

            let root = sqlite.get_table_root(table);

            eprintln!("root: {root:?}");

            if root == Some(2) {
                println!("{}", b_tree.number_tables);
            }
        }
        _ => bail!("Missing or invalid command passed: {}", command),
    }

    Ok(())
}
