use crate::Sqlite;
use crate::record::{RecordBodyFormat, RecordFormat, varint_decode_file};
use anyhow::{Result, bail};
use std::collections::HashMap;
use std::fs::File;
use std::io;
use std::io::SeekFrom;
use std::io::prelude::*;

#[derive(Debug, PartialEq)]
pub enum BTreeCellType {
    TableLeaf,
    TableInterior,
    IndexLeaf,
    IndexInterior,
}
impl BTreeCellType {
    fn parse(byte: u8) -> Result<Self> {
        Ok(match byte {
            0xd => Self::TableLeaf,
            0x5 => Self::TableInterior,
            0xa => Self::IndexLeaf,
            0x2 => Self::IndexInterior,
            _ => bail!("Wrong b tree type: {byte}"),
        })
    }
}
#[derive(Debug)]
pub struct BTreeHeader {
    pub flag: BTreeCellType,
    _freeblock: Freeblock,
    pub number_tables: u16,
    _cell_content_start: u32,
    _fragmented_free_bytes: u8,
    pub cell_pointer: CellPointer,
    pub right_most_pointer: Option<u32>,
}

impl BTreeHeader {
    pub fn deserialize(file: &mut File, offset: u64) -> Result<Self, io::Error> {
        let mut b_tree_header = [0; 8];
        file.read_exact(&mut b_tree_header)?;
        let flag = BTreeCellType::parse(b_tree_header[0]).unwrap();

        let right_most_pointer =
            if flag == BTreeCellType::TableInterior || flag == BTreeCellType::IndexInterior {
                let mut buffer = [0; 4];
                file.read_exact(&mut buffer)?;
                Some(u32::from_be_bytes(buffer))
            } else {
                None
            };

        let _cell_content_start = match u16::from_be_bytes([b_tree_header[5], b_tree_header[6]]) {
            0 => 65536,
            a => a as u32,
        } + offset as u32;

        let number_tables = u16::from_be_bytes([b_tree_header[3], b_tree_header[4]]);

        let cell_pointer = CellPointer::deserialize(file, number_tables, offset)?;

        Ok(Self {
            flag,
            _freeblock: Freeblock::parse(b_tree_header[1]),
            number_tables,
            _cell_content_start,
            _fragmented_free_bytes: b_tree_header[7],
            cell_pointer,
            right_most_pointer,
        })
    }

    pub fn cell_pointers(&self) -> &[u64] {
        &self.cell_pointer.pointers
    }
}

#[derive(Debug)]
enum Freeblock {
    None,
    First(u8),
}
impl Freeblock {
    fn parse(byte: u8) -> Self {
        match byte {
            0 => Self::None,
            _ => Self::First(byte),
        }
    }
}

#[derive(Debug)]
pub struct CellPointer {
    pub pointers: Vec<u64>,
}
impl CellPointer {
    fn deserialize(
        file: &mut File,
        number_tables: u16,
        offset: u64,
    ) -> anyhow::Result<Self, io::Error> {
        let pointers = {
            let mut cell_offsets = Vec::new();
            for _ in 0..number_tables {
                let mut cell_offset = [0; 2];
                file.read_exact(&mut cell_offset)?;
                cell_offsets
                    .push(u16::from_be_bytes([cell_offset[0], cell_offset[1]]) as u64 + offset)
            }
            cell_offsets
        };

        Ok(Self { pointers })
    }
}

#[derive(Debug)]
pub struct Cells {
    pub cells: Vec<BTreeLeafCell>,
}

impl Cells {
    pub fn new(cells: Vec<BTreeLeafCell>) -> Self {
        Self { cells }
    }

    pub fn get_all(self) -> Vec<HashMap<usize, RecordBodyFormat>> {
        self.cells
            .iter()
            .map(|cell| cell.payload.clone().into_iter().enumerate().collect())
            .collect()
    }
    pub fn set_id_row(&mut self, row: usize) {
        for cell in self.cells.iter_mut() {
            cell.set_id(row)
        }
    }
}

#[derive(Debug)]
pub enum BTreeCell {
    InteriorTable(InteriorTableCell),
    TableLeaf(BTreeLeafCell),
    IndexLeaf(IndexLeaf),
    IndexInterior(IndexInterior),
}

impl BTreeCell {
    pub fn deserialize(
        file: &mut File,
        btree_cell_type: &BTreeCellType,
    ) -> Result<Self, io::Error> {
        Ok(match btree_cell_type {
            BTreeCellType::TableInterior => {
                Self::InteriorTable(InteriorTableCell::deserialize(file)?)
            }
            BTreeCellType::TableLeaf => Self::TableLeaf(BTreeLeafCell::deserialize(file)?),
            BTreeCellType::IndexInterior => Self::IndexInterior(IndexInterior::deserialize(file)?),
            BTreeCellType::IndexLeaf => Self::IndexLeaf(IndexLeaf::deserialize(file)?),
        })
    }
    pub fn deserialize_cells(
        file: &mut File,
        btree_header: &BTreeHeader,
    ) -> Result<Vec<Self>, io::Error> {
        let mut b_tree_cells = Vec::new();

        for cell_offset in btree_header.cell_pointers() {
            file.seek(SeekFrom::Start(*cell_offset))?;
            let cell = BTreeCell::deserialize(file, &btree_header.flag)?;
            b_tree_cells.push(cell);
        }

        Ok(b_tree_cells)
    }

    // returns the cells and header that interior page types are pointing to
    pub fn traverse_b_tree(
        &self,
        file: &mut File,
        sqlite: &Sqlite,
    ) -> Result<Option<(BTreeHeader, Vec<BTreeCell>)>> {
        Ok(Some(match self {
            BTreeCell::InteriorTable(interior_table) => {
                sqlite.get_b_tree(file, interior_table.left_child_page as usize)?
            }
            BTreeCell::IndexInterior(index_interior) => {
                sqlite.get_b_tree(file, index_interior.left_child_page as usize)?
            }
            BTreeCell::TableLeaf(_) => return Ok(None),
            BTreeCell::IndexLeaf(_) => return Ok(None),
        }))
    }
}
#[derive(Debug)]
pub struct IndexLeaf {
    pub payload: Vec<RecordBodyFormat>,
    pub overflow_page: Option<u32>,
}
impl IndexLeaf {
    pub fn deserialize(file: &mut File) -> Result<Self, io::Error> {
        let record_size = varint_decode_file(file)?.0;
        let (header_size, len) = varint_decode_file(file)?;
        let mut read_total = len;

        let mut record_formats: Vec<RecordFormat> = Vec::new();

        while header_size as usize > read_total {
            let (record_size, len) = varint_decode_file(file)?;
            read_total += len;

            let record_format = RecordFormat::parse_header(record_size);
            record_formats.push(record_format)
        }
        let mut payload: Vec<RecordBodyFormat> = Vec::new();

        for record in &record_formats {
            let size = record.size();
            read_total += size;
            if read_total > record_size as usize {
                break;
            }
            let mut buffer = vec![0; record.size()];
            file.read_exact(&mut buffer)?;

            let record_body = RecordBodyFormat::deserialize(record, &buffer);
            payload.push(record_body);
        }

        let overflow_page = if read_total < record_size as usize {
            let mut buffer = [0; 4];
            file.read_exact(&mut buffer)?;
            let overflow_page = u32::from_be_bytes(buffer);

            Some(overflow_page)
        } else {
            None
        };

        Ok(Self {
            payload,
            overflow_page,
        })
    }
}

#[derive(Debug)]
pub struct IndexInterior {
    pub left_child_page: u32,
    pub payload: Vec<RecordBodyFormat>,
    pub overflow_page: Option<u32>,
}
impl IndexInterior {
    pub fn deserialize(file: &mut File) -> Result<Self, io::Error> {
        let mut buffer = [0; 4];
        file.read_exact(&mut buffer)?;
        let left_child_page = u32::from_be_bytes(buffer);

        let record_size = varint_decode_file(file)?.0;

        let mut record_formats: Vec<RecordFormat> = Vec::new();

        let (header_size, len) = varint_decode_file(file)?;
        let mut read_total = len;

        while header_size as usize > read_total {
            let (record_size, len) = varint_decode_file(file)?;
            read_total += len;

            let record_format = RecordFormat::parse_header(record_size);
            record_formats.push(record_format)
        }
        let mut payload: Vec<RecordBodyFormat> = Vec::new();

        for record in &record_formats {
            let size = record.size();
            read_total += size;
            if read_total > record_size as usize {
                break;
            }
            let mut buffer = vec![0; record.size()];
            file.read_exact(&mut buffer)?;

            let record_body = RecordBodyFormat::deserialize(record, &buffer);
            payload.push(record_body);
        }

        let overflow_page = if read_total < record_size as usize {
            let mut buffer = [0; 4];
            file.read_exact(&mut buffer)?;
            let overflow_page = u32::from_be_bytes(buffer);
            eprintln!("Overflow: {overflow_page}");

            Some(overflow_page)
        } else {
            None
        };

        Ok(Self {
            left_child_page,
            payload,
            overflow_page,
        })
    }
}

#[derive(Debug)]
pub struct InteriorTableCell {
    pub row_id: u64,
    pub left_child_page: u32,
}

impl InteriorTableCell {
    pub fn deserialize(file: &mut File) -> Result<Self, io::Error> {
        let mut buffer = [0; 4];
        file.read_exact(&mut buffer)?;
        let left_child_page = u32::from_be_bytes(buffer);

        let row_id = varint_decode_file(file)?.0;

        Ok(Self {
            row_id,
            left_child_page,
        })
    }
}

#[derive(Debug)]
pub struct BTreeLeafCell {
    pub row_id: u64,
    pub payload: Vec<RecordBodyFormat>,
    pub overflow_page: Option<u32>,
}

impl BTreeLeafCell {
    pub fn deserialize(file: &mut File) -> Result<Self, io::Error> {
        let record_size = varint_decode_file(file)?.0;

        // let mut buffer = vec![0; record_size as usize];
        // file.read_exact(&mut buffer)?;
        //
        // file.seek(SeekFrom::Current(-(record_size as i64)))?;

        let row_id = varint_decode_file(file)?.0;

        let (header_size, len) = varint_decode_file(file)?;

        let mut record_formats: Vec<RecordFormat> = Vec::new();

        let mut read_total = len;

        while header_size as usize > read_total {
            let (record_size, len) = varint_decode_file(file)?;
            read_total += len;

            let record_format = RecordFormat::parse_header(record_size);
            record_formats.push(record_format)
        }

        let mut payload: Vec<RecordBodyFormat> = Vec::new();

        for record in &record_formats {
            let size = record.size();
            read_total += size;
            if read_total > record_size as usize {
                break;
            }
            let mut buffer = vec![0; record.size()];
            file.read_exact(&mut buffer)?;

            let record_body = RecordBodyFormat::deserialize(record, &buffer);
            payload.push(record_body);
        }
        let overflow_page = if read_total < record_size as usize {
            let mut buffer = [0; 4];
            file.read_exact(&mut buffer)?;
            let overflow_page = u32::from_be_bytes(buffer);
            eprintln!("Overflow: {overflow_page}");

            Some(overflow_page)
        } else {
            None
        };

        Ok(Self {
            row_id,
            payload,
            overflow_page,
        })
    }

    fn set_id(&mut self, row: usize) {
        self.payload[row] = RecordBodyFormat::Int64(self.row_id as i64);
    }
}
