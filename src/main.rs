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
use std::io::SeekFrom;
use std::io::prelude::*;
use std::time::Instant;

#[derive(Debug)]
struct Sqlite {
    header: Header,
    pub schema: (BTreeHeader, Vec<Schema>),
    // pub b_trees_contents: Vec<BTreeHeader>,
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

        // let mut b_trees_contents: Vec<BTreeHeader> = Vec::new();

        // let freelist_range = header.freelist_range();
        // for i in 1..header.database_size {
        //     if freelist_range.contains(&((i + 1) as usize)) {
        //         continue;
        //     }
        //
        //     let page_offset = header.page_size as u64 * i as u64;
        //
        //     file.seek(SeekFrom::Start(page_offset))?;
        //     let b_tree = BTreeHeader::deserialize(file, page_offset)?;
        //
        //     b_trees_contents.push(b_tree);
        // }

        Ok(Self {
            header,
            schema: (schema_header, schemas),
            // b_trees_contents,
        })
    }

    fn read_header_from_file(
        &self,
        file: &mut File,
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
    fn append_cell_with_row(
        &self,
        values_list: &mut [HashMap<usize, RecordBodyFormat>],
        rows: &mut Vec<Row>,
        schema: &Schema,
        select_row: &str,
        file: &mut File,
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

        for values in values_list.iter_mut() {
            let Some(id) = values.get(&primary) else {
                bail!("primary not found");
            };
            let found_values = self.find_cell_with_id(id.as_u64().unwrap(), schema, file)?;

            let value = found_values[row_position].clone();

            values.insert(pos, value);
        }

        Ok(())
    }
    fn find_cell_with_id(
        &self,
        id: u64,
        schema: &Schema,
        file: &mut File,
    ) -> Result<Vec<RecordBodyFormat>> {
        let full_schema: &Schema = if schema.schema_type == SchemaType::Index {
            self.get_schema(&schema.table_name, None)?.0
        } else {
            schema
        };

        let header: BTreeHeader =
            self.read_header_from_file(file, full_schema.root_page as usize)?;
        let mut headers: VecDeque<BTreeHeader> = vec![header].into();

        while let Some(header) = headers.pop_front() {
            let cells = BTreeCell::deserialize_cells(file, &header)?;

            if let Some(right_leaf) = header.right_most_pointer {
                let header = self.read_header_from_file(file, right_leaf as usize)?;
                headers.push_back(header);
            }

            for cell in cells {
                match cell {
                    BTreeCell::TableLeaf(table_leaf) => {
                        if id != table_leaf.row_id {
                            continue;
                        }
                        return Ok(table_leaf.payload);
                    }
                    BTreeCell::InteriorTable(interior_table) => {
                        if id > interior_table.row_id {
                            continue;
                        }

                        headers.push_back(self.read_header_from_file(
                            file,
                            interior_table.left_child_page as usize,
                        )?);
                    }
                    _ => todo!("{cell:?}"),
                }
            }
        }

        bail!("Id not found")
    }

    fn read_cells_from_file(
        &self,
        file: &mut File,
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
                            // if !ret.cells.is_empty() {
                            //     return Ok(ret);
                            // }
                            if root > conditional_root || ret.cells.len() > 1 {
                                eprintln!("{:?}", ret);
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
                            continue;
                        } else {
                            conditional_root = index_interior.left_child_page as u64;
                            headers
                                .retain(|(_, root)| *root >= index_interior.left_child_page as u64);
                        }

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

        eprintln!("{:?}", ret);
        Ok(ret)
    }

    fn read_cells_from_file_(
        &self,
        file: &mut File,
        root: usize,
        condition: Option<(usize, &str, &str)>,
    ) -> Result<Cells> {
        let now = Instant::now();

        let mut cells = Cells::new(Vec::new());

        let (header, new_cells) = self.get_b_tree(file, root)?;

        if let Some(right_leaf) = header.right_most_pointer {
            let mut new_cells = self.read_cells_from_file(file, right_leaf as usize, condition)?;

            cells.cells.append(&mut new_cells.cells)
        }

        let mut time = 0;

        for cell in new_cells {
            let new_time = now.elapsed().as_secs();

            if new_time != time {
                time = new_time;
                eprintln!(
                    "Read cells progress: {} {:?}",
                    cells.cells.len(),
                    now.elapsed()
                );
            }

            match cell {
                BTreeCell::TableLeaf(table_leaf_cell) => {
                    if let Some(condition) = condition
                        && !check_condition(&table_leaf_cell.payload, condition)
                    {
                        continue;
                    }
                    cells.cells.push(table_leaf_cell);
                }
                BTreeCell::InteriorTable(interior_table) => {
                    let mut new_cells = self.read_cells_from_file(
                        file,
                        interior_table.left_child_page as usize,
                        condition,
                    )?;

                    if let Some(condition) = condition {
                        new_cells
                            .cells
                            .retain(|cell| check_condition(&cell.payload, condition));
                    }

                    cells.cells.append(&mut new_cells.cells)
                }
                BTreeCell::IndexInterior(index_interior) => {
                    let mut new_cells = self.read_cells_from_file(
                        file,
                        index_interior.left_child_page as usize,
                        condition,
                    )?;
                    cells.cells.append(&mut new_cells.cells);
                }
                BTreeCell::IndexLeaf(index_leaf) => {
                    if let Some(condition) = condition
                        && !check_condition(&index_leaf.payload, condition)
                    {
                        continue;
                    }

                    let new_cell = BTreeLeafCell {
                        row_id: 0,
                        payload: index_leaf.payload,
                        overflow_page: index_leaf.overflow_page,
                    };

                    cells.cells.push(new_cell);
                }
            }
        }

        Ok(cells)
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

    let mut file = File::open(&args[1])?;
    eprintln!("\tStarting {:?}", now.elapsed());
    let sqlite = Sqlite::deserialize(&mut file)?;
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

            sql_input.execute(&sqlite, &mut file)?;
        }
        _ => bail!("Missing or invalid command passed: {}", command),
    }

    eprintln!("End {:?}", now.elapsed());

    Ok(())
}
