use crate::sql::{Row, Sql};
use anyhow::bail;
use std::fmt::Formatter;
use std::fs::File;
use std::io::prelude::*;
use std::ops::Rem;
use std::{fmt, io};

#[derive(Debug, Clone)]
pub struct Schema {
    sqlite_type: String,
    pub name: String,
    tbl_name: String,
    pub root_page: i8,
    sql_text: String,
    pub sql: Sql,
}
impl Schema {
    pub fn deserialize(file: &mut File) -> Result<Self, io::Error> {
        let contents = Cell::deserialize(file)?.record_body_formats;

        if contents.len() != 5 {
            panic!("{contents:?}{}", contents.len())
        }

        let RecordBodyFormat::Int8(root_page) = contents[3] else {
            panic!()
        };

        let sql_text = contents[4].to_string();

        let sql = Sql::deserialize(sql_text.as_str());

        Ok(Self {
            sqlite_type: contents[0].to_string(),
            name: contents[1].to_string(),
            tbl_name: contents[2].to_string(),
            root_page,
            sql_text,
            sql,
        })
    }
    pub fn internal(&self) -> bool {
        self.name.starts_with("sqlite_")
    }
}
#[derive(Debug)]
pub struct Cells {
    cells: Vec<Cell>,
}
impl Cells {
    pub fn new(cells: Vec<Cell>) -> Self {
        Self { cells }
    }
    pub fn new_empty() -> Self {
        Self { cells: Vec::new() }
    }
    fn filter_rows(&self) -> &Self {
        todo!()
    }
    pub fn get_content(&self, position: usize) -> Vec<&RecordBodyFormat> {
        self.cells
            .iter()
            .map(|cell| &cell.record_body_formats[position])
            .collect()
    }
    pub fn get_contents(&self, positions: Vec<usize>) -> Vec<Vec<&RecordBodyFormat>> {
        self.cells
            .iter()
            .map(|cell| {
                positions
                    .iter()
                    .map(|pos| &cell.record_body_formats[*pos])
                    .collect()
            })
            .collect()
    }
    pub fn get_all(&self) -> Vec<Vec<&RecordBodyFormat>> {
        self.cells
            .iter()
            .map(|cell| cell.record_body_formats.iter().map(|rbf| rbf).collect())
            .collect()
    }
}
#[derive(Debug)]
pub struct Cell {
    row_id: u64,
    record_body_formats: Vec<RecordBodyFormat>,
}

impl Cell {
    pub fn deserialize(file: &mut File) -> Result<Self, io::Error> {
        let record_size = varint_decode_file(file)?.0;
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
        let read_header = read_total;

        let mut record_body_formats: Vec<RecordBodyFormat> = Vec::new();

        for record in &record_formats {
            let size = record.size();
            read_total += size;
            if read_total > record_size as usize {
                eprintln!("Header: {read_header}/{header_size}");
                eprintln!("Formats: {record_formats:?}");
                eprintln!("Total: {record_size} / {read_total}");
                panic!("");
            }
            let mut buffer = vec![0; record.size()];
            file.read_exact(&mut buffer)?;

            let record_body = RecordBodyFormat::deserialize(&record, &buffer);
            record_body_formats.push(record_body);
        }

        Ok(Self {
            row_id,
            record_body_formats,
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
    fn parse_header(byte: u64) -> Self {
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
    fn size(&self) -> usize {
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

#[derive(Debug)]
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
    fn deserialize(record_header_format: &RecordFormat, bytes: &[u8]) -> Self {
        match record_header_format {
            RecordFormat::String(size) => Self::String(
                bytes[0..(*size as usize)]
                    .iter()
                    .map(|b| *b as char)
                    .collect::<String>(),
            ),
            RecordFormat::Blob(size) => {
                eprintln!("Blob: {size}: {:?}", bytes);
                Self::Blob(bytes[0..(*size as usize)].to_vec())
            }
            RecordFormat::Int32 => {
                Self::Int32(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            }
            RecordFormat::Int8 => Self::Int8(i8::from_be_bytes([bytes[0]])),
            RecordFormat::Int16 => Self::Int16(i16::from_be_bytes([bytes[0], bytes[1]])),
            RecordFormat::Int24 => {
                Self::Int24(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], 0]))
            }
            RecordFormat::Int32 => {
                Self::Int32(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
            }
            RecordFormat::Int48 => Self::Int48(i64::from_be_bytes([
                bytes[0], bytes[1], bytes[2], bytes[3], bytes[4], bytes[5], 0, 0,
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
    pub fn as_str(&self) -> &str {
        match self {
            Self::String(str) => str,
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
            Self::Blob(bytes) => write!(f, "{bytes:?}"),
            Self::Int8(i) => write!(f, "{i:02X}"),
            Self::Int16(i) => write!(f, "{i:04X}"),
            Self::Int24(i) => write!(f, "{i:06X}"),
            Self::Int32(i) => write!(f, "{i:08X}"),
            Self::Int48(i) => write!(f, "{i:012X}"),
            Self::Int64(i) => write!(f, "{i:016X}"),
            Self::Null => write!(f, "Null"),
            Self::Zero => write!(f, "0"),
            Self::One => write!(f, "1"),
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
