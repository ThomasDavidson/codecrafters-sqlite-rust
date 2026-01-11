use crate::record::{RecordBodyFormat, RecordFormat, varint_decode_file};
use crate::sql::check_condition;
use anyhow::{Result, bail};
use std::collections::{HashMap, VecDeque};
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
    pub cell_content_start: u32,
    _fragmented_free_bytes: u8,
    pub cell_pointer: CellPointer,
    pub right_most_pointer: Option<u32>,
}

impl BTreeHeader {
    pub fn deserialize<T: Read + Seek>(file: &mut T, offset: u64) -> Result<Self, io::Error> {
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

        let cell_content_start = match u16::from_be_bytes([b_tree_header[5], b_tree_header[6]]) {
            0 => 65536,
            a => a as u32,
        } + offset as u32;

        let number_tables = u16::from_be_bytes([b_tree_header[3], b_tree_header[4]]);

        let cell_pointer = CellPointer::deserialize(file, number_tables, offset)?;

        Ok(Self {
            flag,
            _freeblock: Freeblock::parse(b_tree_header[1]),
            number_tables,
            cell_content_start,
            _fragmented_free_bytes: b_tree_header[7],
            cell_pointer,
            right_most_pointer,
        })
    }

    pub fn cell_pointers(&self) -> &[u64] {
        &self.cell_pointer.pointers
    }
    pub fn read_header_from_file<T: Read + Seek>(
        file: &mut T,
        root: usize,
        page_size: u64,
    ) -> Result<BTreeHeader, io::Error> {
        let (page_offset, cell_offset) = if root == 0 {
            (100, 0)
        } else {
            let offset = page_size * (root - 1) as u64;
            (offset, offset)
        };
        file.seek(SeekFrom::Start(page_offset))?;

        BTreeHeader::deserialize(file, cell_offset)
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
    fn deserialize<T: Read>(
        file: &mut T,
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
    pub fn read_cells_from_file<T: Read + Seek>(
        page_size: u64,
        file: &mut T,
        root: usize,
        condition: Option<(usize, &str, &str)>,
    ) -> Result<Self> {
        let header: BTreeHeader = BTreeHeader::read_header_from_file(file, root, page_size)?;

        let mut headers: VecDeque<(BTreeHeader, u64)> = vec![(header, root as u64)].into();

        let mut conditional_root: u64 = u64::MAX;

        let mut ret = Cells::new(Vec::new());

        while let Some((header, root)) = headers.pop_front() {
            let cells = BTreeCell::deserialize_cells(file, &header)?;

            // eprintln!("{header:#X?}");
            for cell in cells {
                // eprintln!("{root}\t{:#?}", cell);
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
                            BTreeHeader::read_header_from_file(
                                file,
                                interior_table.left_child_page as usize,
                                page_size,
                            )?,
                            interior_table.left_child_page as u64,
                        ));
                    }
                    BTreeCell::IndexInterior(index_interior) => {
                        headers.push_back((
                            BTreeHeader::read_header_from_file(
                                file,
                                index_interior.left_child_page as usize,
                                page_size,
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
                let header =
                    BTreeHeader::read_header_from_file(file, right_leaf as usize, page_size)?;
                headers.push_back((header, right_leaf as u64));
            }
        }

        Ok(ret)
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
    pub fn deserialize<T: Read>(file: &mut T, cell_type: &BTreeCellType) -> Result<Self> {
        let left_child = match cell_type {
            BTreeCellType::IndexInterior | BTreeCellType::TableInterior => {
                let mut buffer = [0; 4];
                file.read_exact(&mut buffer)?;
                Some(u32::from_be_bytes(buffer))
            }
            BTreeCellType::IndexLeaf | BTreeCellType::TableLeaf => None,
        };

        let payload_len = match cell_type {
            BTreeCellType::IndexLeaf | BTreeCellType::TableLeaf | BTreeCellType::IndexInterior => {
                Some(varint_decode_file(file)?.0)
            }
            BTreeCellType::TableInterior => None,
        };

        let row_id = match cell_type {
            BTreeCellType::TableInterior | BTreeCellType::TableLeaf => {
                Some(varint_decode_file(file)?.0)
            }
            BTreeCellType::IndexInterior | BTreeCellType::IndexLeaf => None,
        };

        let payload = match cell_type {
            BTreeCellType::IndexLeaf | BTreeCellType::TableLeaf | BTreeCellType::IndexInterior => {
                let payload_len = payload_len.unwrap();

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
                    if read_total > payload_len as usize {
                        bail!("Error Reading Cell");
                    }
                    let size = record.size();
                    read_total += size;
                    let mut buffer = vec![0; record.size()];
                    file.read_exact(&mut buffer)?;

                    let record_body = RecordBodyFormat::deserialize(record, &buffer);
                    payload.push(record_body);
                }
                let overflow_page = if read_total < payload_len as usize {
                    let mut buffer = [0; 4];
                    file.read_exact(&mut buffer)?;
                    let overflow_page = u32::from_be_bytes(buffer);
                    eprintln!("Overflow: {overflow_page}");

                    Some(overflow_page)
                } else {
                    None
                };
                Some((payload, overflow_page))
            }
            BTreeCellType::TableInterior => None,
        };

        Ok(match cell_type {
            BTreeCellType::TableLeaf => Self::TableLeaf(BTreeLeafCell {
                row_id: row_id.unwrap(),
                overflow_page: payload.as_ref().unwrap().1,
                payload: payload.unwrap().0,
            }),
            BTreeCellType::TableInterior => Self::InteriorTable(InteriorTableCell {
                row_id: row_id.unwrap(),
                left_child_page: left_child.unwrap(),
            }),
            BTreeCellType::IndexLeaf => Self::IndexLeaf(IndexLeaf {
                overflow_page: payload.as_ref().unwrap().1,
                payload: payload.unwrap().0,
            }),
            BTreeCellType::IndexInterior => Self::IndexInterior(IndexInterior {
                left_child_page: left_child.unwrap(),
                overflow_page: payload.as_ref().unwrap().1,
                payload: payload.unwrap().0,
            }),
        })
    }

    pub fn deserialize_cells<T: Read + Seek>(
        file: &mut T,
        btree_header: &BTreeHeader,
    ) -> Result<Vec<Self>> {
        let mut b_tree_cells = Vec::new();

        for cell_offset in btree_header.cell_pointers() {
            file.seek(SeekFrom::Start(*cell_offset))?;
            let cell = BTreeCell::deserialize(file, &btree_header.flag)?;
            b_tree_cells.push(cell);
        }

        Ok(b_tree_cells)
    }

    pub fn row_id(&self) -> Option<u64> {
        Some(match self {
            BTreeCell::TableLeaf(table) => table.row_id,
            BTreeCell::InteriorTable(table) => table.row_id,
            _ => return None,
        })
    }
    pub fn _cell_type(&self) -> BTreeCellType {
        match self {
            BTreeCell::InteriorTable(_) => BTreeCellType::TableInterior,
            BTreeCell::IndexInterior(_) => BTreeCellType::IndexInterior,
            BTreeCell::TableLeaf(_) => BTreeCellType::TableLeaf,
            BTreeCell::IndexLeaf(_) => BTreeCellType::IndexLeaf,
        }
    }
    pub fn left_child(&self) -> Option<u32> {
        match self {
            BTreeCell::InteriorTable(c) => Some(c.left_child_page),
            BTreeCell::IndexInterior(c) => Some(c.left_child_page),
            BTreeCell::TableLeaf(_) => None,
            BTreeCell::IndexLeaf(_) => None,
        }
    }
    pub fn payload(&self) -> Option<&Vec<RecordBodyFormat>> {
        match self {
            BTreeCell::IndexInterior(c) => Some(&c.payload),
            BTreeCell::TableLeaf(c) => Some(&c.payload),
            BTreeCell::IndexLeaf(c) => Some(&c.payload),
            BTreeCell::InteriorTable(_) => None,
        }
    }
}
#[derive(Debug)]
pub struct IndexLeaf {
    pub payload: Vec<RecordBodyFormat>,
    pub overflow_page: Option<u32>,
}

#[derive(Debug)]
pub struct IndexInterior {
    pub left_child_page: u32,
    pub payload: Vec<RecordBodyFormat>,
    pub overflow_page: Option<u32>,
}

#[derive(Debug)]
pub struct InteriorTableCell {
    pub row_id: u64,
    pub left_child_page: u32,
}

#[derive(Debug)]
pub struct BTreeLeafCell {
    pub row_id: u64,
    pub payload: Vec<RecordBodyFormat>,
    pub overflow_page: Option<u32>,
}

impl BTreeLeafCell {
    fn set_id(&mut self, row: usize) {
        if self.payload[row] == RecordBodyFormat::Null {
            self.payload[row] = RecordBodyFormat::Int64(self.row_id as i64);
        }
    }
}
