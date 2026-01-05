use crate::sql::{Row, Sql};
use std::fmt::Formatter;
use std::fs::File;
use std::io::SeekFrom;
use std::io::prelude::*;
use std::{fmt, io};

#[derive(Debug)]
pub struct Cell {
    pub size: u64,
    row_id: u64,
    record_header: RecordHeader,
    pub record_body: RecordBody,
    pub sql: Option<Sql>,
    pub internal: bool,
}

impl Cell {
    pub fn deserialize(file: &mut File) -> Result<Self, io::Error> {
        let size = varint_decode_file(file)?.0;
        let row_id = varint_decode_file(file)?.0;

        let record_header = RecordHeader::deserialize(file)?;
        let record_body = RecordBody::deserialize(&record_header, file)?;

        let internal = if let RecordBodyFormat::String(sqlite_name) = &record_body.sqlite_name {
            sqlite_name.starts_with("sqlite_")
        } else {
            false
        };

        let sql = if !internal {
            Some(Sql::deserialize(record_body.sqlite_schema.as_str()))
        } else {
            None
        };

        Ok(Self {
            size,
            row_id,
            record_header,
            record_body,
            internal,
            sql,
        })
    }
}

#[derive(Debug)]
struct RecordHeader {
    record_header_size: u64,
    type_size: RecordFormat,
    name_size: RecordFormat,
    table_size: RecordFormat,
    twos_complement_integer: RecordFormat,
    sqlite_schema: RecordFormat,
}
impl RecordHeader {
    pub fn deserialize(file: &mut File) -> Result<Self, io::Error> {
        Ok(Self {
            record_header_size: varint_decode_file(file)?.0,
            type_size: RecordFormat::parse_header(varint_decode_file(file)?.0),
            name_size: RecordFormat::parse_header(varint_decode_file(file)?.0),
            table_size: RecordFormat::parse_header(varint_decode_file(file)?.0),
            twos_complement_integer: RecordFormat::parse_header(varint_decode_file(file)?.0),
            sqlite_schema: RecordFormat::parse_header(varint_decode_file(file)?.0),
        })
    }
    fn body_size(&self) -> usize {
        self.type_size.size() + self.name_size.size() + self.table_size.size() + 1
    }
}

#[derive(Debug)]
pub struct RecordBody {
    sqlite_type: RecordBodyFormat,
    sqlite_name: RecordBodyFormat,
    pub sqlite_table_name: RecordBodyFormat,
    pub root_page: u8,
    sqlite_schema: RecordBodyFormat,
}
impl RecordBody {
    fn deserialize(record_header: &RecordHeader, file: &mut File) -> Result<Self, io::Error> {
        let mut buffer = vec![0; record_header.type_size.size()];
        file.read_exact(&mut buffer)?;
        let sqlite_type = RecordBodyFormat::deserialize(&record_header.type_size, &buffer);

        let mut buffer = vec![0; record_header.name_size.size()];
        file.read_exact(&mut buffer)?;
        let sqlite_name = RecordBodyFormat::deserialize(&record_header.name_size, &buffer);

        let mut buffer = vec![0; record_header.table_size.size()];
        file.read_exact(&mut buffer)?;
        let sqlite_table_name = RecordBodyFormat::deserialize(&record_header.table_size, &buffer);

        let mut buffer = [0; 1];
        file.read_exact(&mut buffer)?;
        let root_page = buffer[0];

        let mut buffer = vec![0; record_header.sqlite_schema.size()];
        file.read_exact(&mut buffer)?;
        let sqlite_schema = RecordBodyFormat::deserialize(&record_header.sqlite_schema, &buffer);

        Ok(Self {
            sqlite_type,
            sqlite_name,
            sqlite_table_name,
            root_page,
            sqlite_schema,
        })
    }
}

#[derive(Debug)]
enum RecordFormat {
    Null,
    Int8,
    Int32,
    Float,
    String(u64),
    One,
    Internal,
}
impl RecordFormat {
    fn parse_header(byte: u64) -> Self {
        match byte {
            0 => Self::Null,
            1 => Self::Int8,
            4 => Self::Int32,
            7 => Self::Float,
            9 => Self::One,
            10 | 11 => Self::Internal,
            b if byte >= 13 => Self::String((b - 13) / 2),
            b => panic!("{b}"),
        }
    }
    fn size(&self) -> usize {
        match self {
            Self::Null => 0,
            Self::Int8 => 1,
            Self::Int32 => 4,
            Self::Float => 8,
            Self::String(size) => *size as usize,
            Self::Internal => 0,
            Self::One => 1,
        }
    }
}

#[derive(Debug)]
pub enum RecordBodyFormat {
    String(String),
    Int32(i32),
    Int8(i8),
    Float(f32),
    Null,
}
impl RecordBodyFormat {
    fn deserialize(record_header_format: &RecordFormat, bytes: &[u8]) -> Self {
        match record_header_format {
            RecordFormat::String(size) => Self::String(
                bytes[0..(*size as usize)]
                    .iter()
                    .map(|b| *b as char)
                    .collect::<String>(),
            ),
            RecordFormat::Int32 => {
                Self::Int32(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            }
            RecordFormat::Int8 => Self::Int8(i8::from_be_bytes([bytes[0]])),
            RecordFormat::Null => Self::Null,
            RecordFormat::Float => {
                Self::Float(f32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            }
            _ => panic!("{record_header_format:?}"),
        }
    }
    pub fn as_str(&self) -> &str {
        match self {
            Self::String(str) => &str,
            _ => panic!("{self:?}"),
        }
    }

    pub fn read_rows(rows: &Vec<Row>, bytes: &[u8]) -> Vec<(Row, Self)> {
        let mut i: usize = 0;
        let mut ret = Vec::new();

        let mut record_formats: Vec<RecordFormat> = Vec::new();
        for _row in rows {
            let (record_len, len) = varint_decode(&bytes[i..]);
            let record_format = RecordFormat::parse_header(record_len);
            i += len;
            record_formats.push(record_format)
        }

        for (row, record_format) in rows.iter().zip(record_formats) {
            let record_body = RecordBodyFormat::deserialize(&record_format, &bytes[i..]);
            i += record_format.size();
            ret.push((row.clone(), record_body));
        }

        ret
    }
}
impl fmt::Display for RecordBodyFormat {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::String(string) => write!(f, "{string}"),
            Self::Int32(i) => write!(f, "{i:08X}"),
            Self::Int8(i) => write!(f, "{i:02X}"),
            Self::Null => write!(f, "Null"),
            Self::Float(i) => write!(f, "{i}"),
        }
    }
}

pub fn varint_decode(bytes: &[u8]) -> (u64, usize) {
    let mut varint = 0;
    let mut len = 0;

    loop {
        let byte = bytes[len];
        len += 1;

        varint = varint * 128 + ((byte & 0x7F) as u64);
        if byte & 0x80 == 0 {
            break;
        }
    }

    (varint, len)
}

pub fn varint_decode_file(file: &mut File) -> Result<(u64, usize), io::Error> {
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
