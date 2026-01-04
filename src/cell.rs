use std::fmt::Formatter;
use std::fs::File;
use std::io::prelude::*;
use std::{fmt, io};

#[derive(Debug)]
pub struct Cell {
    size: u8,
    rowid: u8,
    record_header: RecordHeader,
    pub record_body: RecordBody,
    pub internal: bool,
}

impl Cell {
    pub fn deserialize(file: &mut File) -> Result<Self, io::Error> {
        let mut buffer = [0; 2];
        file.read_exact(&mut buffer)?;

        let record_header = RecordHeader::deserialize(file)?;
        let record_body = RecordBody::deserialize(&record_header, file)?;

        let internal = if let RecordBodyFormat::String(sqlite_name) = &record_body.sqlite_name {
            sqlite_name.starts_with("sqlite_")
        } else {
            false
        };

        Ok(Self {
            size: buffer[0],
            rowid: buffer[1],
            record_header,
            record_body,
            internal,
        })
    }
}

#[derive(Debug)]
struct RecordHeader {
    record_header_size: u8,
    type_size: RecordHeaderFormat,
    name_size: RecordHeaderFormat,
    table_size: RecordHeaderFormat,
    twos_complement_integer: RecordHeaderFormat,
}
impl RecordHeader {
    pub fn deserialize(file: &mut File) -> Result<Self, io::Error> {
        let mut size = [0; 1];
        file.read_exact(&mut size)?;

        let mut buffer = vec![0; (size[0] - 1) as usize];
        file.read_exact(&mut buffer)?;

        Ok(Self {
            record_header_size: size[0],
            type_size: RecordHeaderFormat::parse_header(buffer[0]),
            name_size: RecordHeaderFormat::parse_header(buffer[1]),
            table_size: RecordHeaderFormat::parse_header(buffer[2]),
            twos_complement_integer: RecordHeaderFormat::parse_header(buffer[3]),
        })
    }
}

#[derive(Debug)]
pub struct RecordBody {
    sqlite_type: RecordBodyFormat,
    sqlite_name: RecordBodyFormat,
    pub sqlite_table_name: RecordBodyFormat,
    pub root_page: u8,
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

        Ok(Self {
            sqlite_type,
            sqlite_name,
            sqlite_table_name,
            root_page,
        })
    }
}

#[derive(Debug)]
enum RecordHeaderFormat {
    Null,
    Twos8,
    String(u8),
    One,
    Internal,
}
impl RecordHeaderFormat {
    fn parse_header(byte: u8) -> Self {
        match byte {
            0 => Self::Null,
            1 => Self::Twos8,
            9 => Self::One,
            10 | 11 => Self::Internal,
            b if byte >= 13 => Self::String((b - 13) / 2),
            b => panic!("{b}"),
        }
    }
    fn size(&self) -> usize {
        match self {
            Self::Null => 0,
            Self::Twos8 => 1,
            Self::String(size) => *size as usize,
            Self::Internal => 0,
            Self::One => 1,
        }
    }
}

#[derive(Debug)]
pub enum RecordBodyFormat {
    String(String),
}
impl RecordBodyFormat {
    fn deserialize(record_header_format: &RecordHeaderFormat, bytes: &[u8]) -> Self {
        match record_header_format {
            RecordHeaderFormat::String(size) => {
                Self::String(bytes.iter().map(|b| *b as char).collect::<String>())
            }
            _ => panic!("{record_header_format:?}"),
        }
    }
    pub fn as_str(&self) -> &str {
        match self {
            Self::String(str) => &str,
        }
    }
}
impl fmt::Display for RecordBodyFormat {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::String(string) => write!(f, "{string}"),
        }
    }
}
