use crate::b_tree::{BTreeCell, BTreeCellType};
use crate::sql::Sql;
use anyhow::{Result, bail};
use std::fmt::Formatter;
use std::io::prelude::*;
use std::ops::Rem;
use std::{fmt, io};

#[derive(Clone, Debug, PartialEq)]
pub enum SchemaType {
    Index,
    Table,
}
impl SchemaType {
    fn parse(text: &str) -> Self {
        match text.to_ascii_lowercase().as_str() {
            "index" => Self::Index,
            "table" => Self::Table,
            _ => panic!("{text:?}"),
        }
    }
}
#[derive(Debug, Clone)]
pub struct Schema {
    pub schema_type: SchemaType,
    pub name: String,
    pub table_name: String,
    pub root_page: u64,
    pub sql: Sql,
    rows: Vec<String>,
}

impl Schema {
    pub fn deserialize<T: Read>(file: &mut T) -> Result<Self> {
        let BTreeCell::TableLeaf(cell) = BTreeCell::deserialize(file, &BTreeCellType::TableLeaf)?
        else {
            bail!("Wrong cell type")
        };
        let contents = cell.payload;

        let schema_type = SchemaType::parse(contents[0].as_str().unwrap());

        if contents.len() != 5 {
            panic!("{contents:?}{}", contents.len())
        }

        let Ok(root_page) = contents[3].as_u64() else {
            panic!("{contents:X?}")
        };

        let sql_text = contents[4].to_string();

        let sql = Sql::deserialize(sql_text.as_str());

        let name = contents[1].to_string();

        let rows = sql.get_row_names().unwrap();

        Ok(Self {
            schema_type,
            name,
            table_name: contents[2].to_string(),
            root_page,
            sql,
            rows,
        })
    }
    pub fn contains_row(&self, find_row: &str) -> bool {
        self.rows.iter().any(|row| row == find_row)
    }

    pub fn internal(&self) -> bool {
        self.name.starts_with("sqlite_")
    }
}

#[derive(Debug)]
pub(crate) enum RecordFormat {
    Null,
    Int8,
    Int16,
    Int24,
    Int32,
    Int48,
    Int64,
    Float,
    Zero,
    String(u64),
    Blob(u64),
    One,
    Internal,
}
impl RecordFormat {
    pub(crate) fn parse_header(byte: u64) -> Self {
        match byte {
            0 => Self::Null,
            1 => Self::Int8,
            2 => Self::Int16,
            3 => Self::Int24,
            4 => Self::Int32,
            5 => Self::Int48,
            6 => Self::Int64,
            7 => Self::Float,
            8 => Self::Zero,
            9 => Self::One,
            10 | 11 => Self::Internal,
            b if byte >= 12 && byte.rem(2) == 0 => Self::Blob((b - 12) / 2),
            b if byte >= 13 && byte.rem(2) == 1 => Self::String((b - 13) / 2),
            b => panic!("{b}"),
        }
    }
    pub(crate) fn size(&self) -> usize {
        match self {
            Self::Null => 0,
            Self::Int8 => 1,
            Self::Int16 => 2,
            Self::Int24 => 3,
            Self::Int32 => 4,
            Self::Int48 => 6,
            Self::Int64 => 8,
            Self::Float => 8,
            Self::Zero => 0,
            Self::String(size) => *size as usize,
            Self::Blob(size) => *size as usize,
            Self::Internal => 0,
            Self::One => 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum RecordBodyFormat {
    Int8(i8),
    Int16(i16),
    Int24(i32),
    Int32(i32),
    Int48(i64),
    Int64(i64),
    String(String),
    Blob(Vec<u8>),
    Float(f32),
    Zero,
    One,
    Null,
}
impl RecordBodyFormat {
    pub(crate) fn deserialize(record_header_format: &RecordFormat, bytes: &[u8]) -> Self {
        match record_header_format {
            RecordFormat::String(size) => Self::String(
                bytes[0..(*size as usize)]
                    .iter()
                    .map(|b| *b as char)
                    .collect::<String>(),
            ),
            RecordFormat::Blob(size) => Self::Blob(bytes[0..(*size as usize)].to_vec()),
            RecordFormat::Int32 => {
                Self::Int32(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            }
            RecordFormat::Int8 => Self::Int8(i8::from_be_bytes([bytes[0]])),
            RecordFormat::Int16 => Self::Int16(i16::from_be_bytes([bytes[0], bytes[1]])),
            RecordFormat::Int24 => {
                Self::Int24(i32::from_be_bytes([0, bytes[0], bytes[1], bytes[2]]))
            }
            RecordFormat::Int48 => Self::Int48(i64::from_be_bytes([
                0, 0, bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5],
            ])),
            RecordFormat::Int64 => Self::Int64(i64::from_be_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], bytes[6], bytes[7],
            ])),
            RecordFormat::Null => Self::Null,
            RecordFormat::Zero => Self::Zero,
            RecordFormat::One => Self::One,
            RecordFormat::Float => {
                Self::Float(f32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            }
            RecordFormat::Internal => panic!("{record_header_format:?}"),
        }
    }
    pub fn as_str(&self) -> Result<&str> {
        match self {
            Self::String(str) => Ok(str),
            _ => bail!("Not string"),
        }
    }
    pub fn as_u64(&self) -> Result<u64> {
        Ok(match self {
            Self::Int8(i) => (*i).try_into()?,
            Self::Int16(i) => (*i).try_into()?,
            Self::Int24(i) => (*i).try_into()?,
            Self::Int32(i) => (*i).try_into()?,
            Self::Int48(i) => (*i).try_into()?,
            Self::Int64(i) => (*i).try_into()?,
            _ => bail!("Not number"),
        })
    }
}
impl fmt::Display for RecordBodyFormat {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::String(string) => write!(f, "{string}"),
            Self::Blob(bytes) => write!(f, "{bytes:?}"),
            Self::Int8(i) => write!(f, "{i}"),
            Self::Int16(i) => write!(f, "{i}"),
            Self::Int24(i) => write!(f, "{i}"),
            Self::Int32(i) => write!(f, "{i}"),
            Self::Int48(i) => write!(f, "{i}"),
            Self::Int64(i) => write!(f, "{i}"),
            Self::Null => write!(f, "Null"),
            Self::Zero => write!(f, "0"),
            Self::One => write!(f, "1"),
            Self::Float(i) => write!(f, "{i}"),
        }
    }
}

pub fn varint_decode_file<T: Read>(file: &mut T) -> Result<(u64, usize), io::Error> {
    let mut varint = 0;
    let mut len = 0;

    loop {
        let mut buffer = [0; 1];
        file.read_exact(&mut buffer)?;
        let byte = u8::from_be_bytes([buffer[0]]);
        len += 1;

        varint = varint * 128 + ((byte & 0x7F) as u64);
        if byte & 0x80 == 0 {
            break;
        }
    }

    Ok((varint, len))
}
