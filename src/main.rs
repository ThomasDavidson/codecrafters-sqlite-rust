mod header;

use header::Header;
use std::collections::{HashMap, VecDeque};
mod b_tree;
use b_tree::{BTreeCell, BTreeHeader, BTreeLeafCell, Cells};
mod record;
use record::{Schema, SchemaType};
mod sql;
use sql::{Row, Sql, SqlKeyword, check_condition, get_rows_pos};

use crate::record::RecordBodyFormat;
use anyhow::{Result, bail};
use std::fs::File;
use std::io;
use std::io::prelude::*;
use std::io::{BufReader, SeekFrom};
use std::time::Instant;

#[derive(Debug)]
struct Sqlite {
    header: Header,
    pub schema: (BTreeHeader, Vec<Schema>),
    // pub b_trees_contents: Vec<BTreeHeader>,
}

impl Sqlite {
    fn deserialize<T: Read + Seek>(file: &mut T) -> Result<Self> {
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
            .collect::<Result<Vec<Schema>>>()?;

        Ok(Self {
            header,
            schema: (schema_header, schemas),
            // b_trees_contents,
        })
    }

    fn read_header_from_file<T: Read + Seek>(
        &self,
        file: &mut T,
        root: usize,
    ) -> Result<BTreeHeader, io::Error> {
        let page_offset = self.header.page_size as u64 * (root - 1) as u64;
        file.seek(SeekFrom::Start(page_offset))?;

        BTreeHeader::deserialize(file, page_offset)
    }

    fn get_b_tree(&self, file: &mut File, root: usize) -> Result<(BTreeHeader, Vec<BTreeCell>)> {
        let Ok(header) = self.read_header_from_file(file, root) else {
            bail!("deserialize error")
        };

        let btree_cells = BTreeCell::deserialize_cells(file, &header)?;

        Ok((header, btree_cells))
    }

    fn get_schema(&self, table: &str, index_rows: Option<&Vec<String>>) -> Result<(&Schema, bool)> {
        // eprintln!("{:#?}", self.schema);
        if let Some(index_rows) = index_rows
            && let Some(schema) = self.schema.1.iter().find(|schema| {
                schema.table_name == table
                    && schema.schema_type == SchemaType::Index
                    && index_rows
                        .iter()
                        .any(|index_row| schema.contains_row(index_row))
            })
        {
            return Ok((schema, true));
        }

        let Some(schema) = self.schema.1.iter().find(|schema| schema.name == table) else {
            bail!("Schema not found {table:?}\n{:?}", self.schema.1)
        };

        Ok((schema, false))
    }
    fn append_cell_with_row<T: Read + Seek>(
        &self,
        values_list: &mut [HashMap<usize, RecordBodyFormat>],
        rows: &mut Vec<Row>,
        schema: &Schema,
        select_row: &str,
        file: &mut T,
    ) -> Result<()> {
        let Some((primary, _)) = rows
            .iter()
            .enumerate()
            .find(|(_, row)| row.sql_keywords.contains(&SqlKeyword::Primary))
        else {
            bail!("No primary row")
        };

        // eprintln!("{schema:?}");
        let full_schema: &Schema = if schema.schema_type == SchemaType::Index {
            self.get_schema(&schema.table_name, None)?.0
        } else {
            schema
        };

        let full_rows = full_schema.sql.get_rows(self)?;
        let Some(row_position) = get_rows_pos(&full_rows, select_row) else {
            bail!("Row not found")
        };
        let row = full_rows[row_position].clone();

        let pos = rows.len();
        rows.push(row);

        let vln = values_list.len();
        for (i, values) in values_list.iter_mut().enumerate() {
            let now = Instant::now();

            let Some(id) = values.get(&primary) else {
                bail!("primary not found");
            };
            eprintln!("{id}\t{i}/{vln}");
            let found_values = self.find_cell_with_id(id.as_u64().unwrap(), schema, file)?;

            let value = found_values[row_position].clone();

            values.insert(pos, value);
            eprintln!("{:?}", now.elapsed());
        }

        Ok(())
    }
    fn find_cell_with_id<T: Read + Seek>(
        &self,
        id: u64,
        schema: &Schema,
        file: &mut T,
    ) -> Result<Vec<RecordBodyFormat>> {
        let full_schema: &Schema = if schema.schema_type == SchemaType::Index {
            self.get_schema(&schema.table_name, None)?.0
        } else {
            schema
        };

        let header: BTreeHeader =
            self.read_header_from_file(file, full_schema.root_page as usize)?;

        let mut headers: VecDeque<(BTreeHeader, u64)> =
            vec![(header, full_schema.root_page)].into();

        while let Some((header, root)) = headers.pop_front() {
            file.seek(SeekFrom::Start(header.cell_content_start as u64))?;
            let largest_cell = BTreeCell::deserialize(file, &header.flag)?;

            let largest_id = largest_cell.row_id().unwrap();

            if largest_id > id {
                let p: Vec<_> = header.cell_pointers().iter().enumerate().collect();

                let mut pointers = &p[..];

                let mut mid_point = usize::MAX;
                loop {
                    if mid_point == 0 || pointers.len() / 2 == mid_point {
                        break;
                    }
                    mid_point = pointers.len() / 2;
                    if mid_point >= pointers.len() {
                        break;
                    }

                    let pointer = pointers[mid_point];
                    file.seek(SeekFrom::Start(*pointer.1))?;
                    let cell = BTreeCell::deserialize(file, &header.flag)?;

                    if cell.row_id().unwrap() <= id {
                        pointers = &pointers[mid_point..];
                    } else {
                        pointers = &pointers[..mid_point];
                    }

                    match cell {
                        BTreeCell::TableLeaf(table_leaf) => {
                            if id != table_leaf.row_id {
                                continue;
                            }

                            return Ok(table_leaf.payload);
                        }
                        BTreeCell::InteriorTable(interior_table) => {
                            let new_header = (
                                self.read_header_from_file(
                                    file,
                                    interior_table.left_child_page as usize,
                                )?,
                                interior_table.left_child_page as u64,
                            );
                            if id > interior_table.row_id {
                                headers.push_back(new_header);
                            } else {
                                headers.push_front(new_header);
                            }
                        }
                        _ => panic!("Index cells not supported for searching"),
                    }
                }
            } else if let Some(right_leaf) = header.right_most_pointer {
                let header = self.read_header_from_file(file, right_leaf as usize)?;

                if largest_id > id {
                    headers.push_back((header, right_leaf as u64));
                } else {
                    headers.push_front((header, right_leaf as u64));
                }
            }
        }

        bail!("Id not found")
    }

    fn read_cells_from_file<T: Read + Seek>(
        &self,
        file: &mut T,
        root: usize,
        condition: Option<(usize, &str, &str)>,
    ) -> Result<Cells> {
        eprintln!("{:?}", condition);

        let header: BTreeHeader = self.read_header_from_file(file, root)?;
        let mut headers: VecDeque<(BTreeHeader, u64)> = vec![(header, root as u64)].into();

        let mut conditional_root: u64 = u64::MAX;

        let mut ret = Cells::new(Vec::new());

        while let Some((header, root)) = headers.pop_front() {
            let cells = BTreeCell::deserialize_cells(file, &header)?;

            // eprintln!("{header:?}");
            for cell in cells {
                // eprintln!("{root}\t{:?}", cell);
                match cell {
                    BTreeCell::TableLeaf(table_leaf) => {
                        if let Some(condition) = condition
                            && !check_condition(&table_leaf.payload, condition)
                        {
                            continue;
                        }

                        ret.cells.push(table_leaf);
                    }
                    BTreeCell::IndexLeaf(index_leaf) => {
                        if let Some(condition) = condition
                            && !check_condition(&index_leaf.payload, condition)
                        {
                            if root > conditional_root || ret.cells.len() > 1 {
                                return Ok(ret);
                            }
                            continue;
                        }

                        let table_leaf = BTreeLeafCell {
                            row_id: 0,
                            payload: index_leaf.payload,
                            overflow_page: index_leaf.overflow_page,
                        };
                        ret.cells.push(table_leaf);
                    }
                    BTreeCell::InteriorTable(interior_table) => {
                        headers.push_back((
                            self.read_header_from_file(
                                file,
                                interior_table.left_child_page as usize,
                            )?,
                            interior_table.left_child_page as u64,
                        ));
                    }
                    BTreeCell::IndexInterior(index_interior) => {
                        headers.push_back((
                            self.read_header_from_file(
                                file,
                                index_interior.left_child_page as usize,
                            )?,
                            index_interior.left_child_page as u64,
                        ));

                        if let Some(condition) = condition
                            && !check_condition(&index_interior.payload, condition)
                        {
                            if !ret.cells.is_empty() {
                                break;
                            }
                            continue;
                        }

                        conditional_root = index_interior.left_child_page as u64;
                        headers.retain(|(_, root)| *root >= index_interior.left_child_page as u64);

                        let table_leaf = BTreeLeafCell {
                            row_id: 0,
                            payload: index_interior.payload,
                            overflow_page: index_interior.overflow_page,
                        };
                        ret.cells.push(table_leaf);
                    }
                }
            }

            if let Some(right_leaf) = header.right_most_pointer {
                let header = self.read_header_from_file(file, right_leaf as usize)?;
                headers.push_back((header, right_leaf as u64));
            }
        }

        Ok(ret)
    }
}

fn main() -> Result<()> {
    let now = Instant::now();
    // Parse arguments
    let args = std::env::args().collect::<Vec<_>>();
    match args.len() {
        0 | 1 => bail!("Missing <database path> and <command>"),
        2 => bail!("Missing <command>"),
        _ => {}
    }

    // skip first args so flamegraph works
    let args = &args[(args.len() - 3)..args.len()];

    eprintln!("{:?}", args);

    let file = File::open(&args[1])?;
    let mut reader = BufReader::new(file);

    eprintln!("\tStarting {:?}", now.elapsed());
    let sqlite = Sqlite::deserialize(&mut reader)?;
    eprintln!("\tDeserialize {:?}", now.elapsed());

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

            sql_input.execute(&sqlite, &mut reader)?;
        }
        _ => bail!("Missing or invalid command passed: {}", command),
    }

    eprintln!("End {:?}", now.elapsed());

    Ok(())
}
