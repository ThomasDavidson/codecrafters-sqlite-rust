#![recursion_limit = "256"]

mod b_tree;
use b_tree::BTreeHeader;
mod cell;
use cell::{Cell, RecordBodyFormat, varint_decode};
mod sql;
use sql::{Row, Sql, SqlKeyword, SqlToken};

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
    fn get_rows(&self, table: &str) -> Option<Vec<Row>> {
        let cell = self
            .cells
            .iter()
            .find(|cell| cell.record_body.sqlite_table_name.as_str() == table)?;

        Some(cell.sql.as_ref()?.get_rows()?)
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
    // eprintln!("sqlite: {sqlite:#X?}");

    let page_offset = sqlite.header.as_ref().unwrap().page_size as u64;
    // eprintln!("{page_offset}");

    file.seek(SeekFrom::Start(page_offset))?;
    let b_tree = BTreeHeader::deserialize(&mut file)?;
    // eprintln!("b_tree: {b_tree:X?}");

    let cell_offsets = CellPointer::deserialize(&mut file, b_tree.number_tables)?;
    // eprintln!("cell_offsets: {cell_offsets:X?}");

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
            let sql = Sql::deserialize(command);

            let SqlToken::Literal {
                sql_keyword: command,
                string: row,
            } = &sql.sql_tokens[0]
            else {
                panic!()
            };

            let SqlToken::Literal {
                sql_keyword: command2,
                string: table,
            } = &sql.sql_tokens[1]
            else {
                panic!()
            };

            let sql_clause: Option<(&SqlKeyword, &str)> = if sql.sql_tokens.len() >= 3 {
                let SqlToken::Literal {
                    sql_keyword: command3,
                    string: filter,
                } = &sql.sql_tokens[2]
                else {
                    panic!()
                };
                Some((command3, filter))
            } else {
                None
            };

            if command != &SqlKeyword::Select {
                panic!()
            }

            if row == "count(*)" {
                let root = sqlite.get_table_root(&table);

                if root == Some(2) {
                    println!("{}", b_tree.number_tables);
                }
            } else {
                for offset in cell_offsets.pointers {
                    file.seek(SeekFrom::Start(offset as u64 + 0x1000))?;
                    let mut buffer = [0; 1];
                    file.read_exact(&mut buffer)?;
                    let (size, _) = varint_decode(&buffer);

                    let mut buffer = vec![0; 1 + size as usize];
                    file.read_exact(&mut buffer)?;

                    // skip two bytes for some reason
                    let buffer = &buffer[2..];

                    let sqlite_rows = sqlite.get_rows(&table).unwrap();

                    let table = RecordBodyFormat::read_rows(&sqlite_rows, &buffer);

                    let rows_sql: Vec<&str> = row.split(", ").collect();
                    for (i, select_row) in rows_sql.iter().enumerate() {
                        let (_row, value) = table
                            .iter()
                            .find(|(row, _value)| &row.name == select_row)
                            .unwrap();

                        if let Some((SqlKeyword::Where, filter)) = sql_clause {
                            let (clause_row, clause) = filter.split_once(" = ").unwrap();

                            let (_row, value) = table
                                .iter()
                                .find(|(row, _value)| &row.name == clause_row)
                                .unwrap();

                            if clause.starts_with("'") && clause.ends_with("'") {
                                let clause =
                                    clause.strip_prefix("'").unwrap().strip_suffix("'").unwrap();

                                if clause != value.as_str() {
                                    continue;
                                }
                            }
                        }

                        print!("{value}");

                        if i + 1 != rows_sql.len() {
                            print!("|")
                        }
                    }
                    println!();
                }
            }
        }
        _ => bail!("Missing or invalid command passed: {}", command),
    }

    Ok(())
}
