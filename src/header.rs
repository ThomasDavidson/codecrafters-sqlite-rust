use std::fs::File;
use std::io;
use std::io::Read;
use std::ops::Range;

#[derive(Debug)]
pub struct Header {
    pub page_size: u16,
    _file_format_write_version: u8,
    _file_format_read_version: u8,
    pub database_size: u32,
    first_freelist_trunk_page: u32,
    freelist_page_amount: u32,
}

impl Header {
    pub fn deserialize(file: &mut File) -> Result<Self, io::Error> {
        let mut header = [0; 100];
        file.read_exact(&mut header)?;
        let string = header[0..16].iter().map(|c| *c as char).collect::<String>();
        if string != "SQLite format 3\0" {
            panic!("{string:?}");
        }

        Ok(Self {
            page_size: u16::from_be_bytes([header[16], header[17]]),
            _file_format_write_version: u8::from_be(header[18]),
            _file_format_read_version: u8::from_be(header[19]),
            database_size: u32::from_be_bytes(header[28..32].try_into().unwrap()),
            first_freelist_trunk_page: u32::from_be_bytes(header[32..36].try_into().unwrap()),
            freelist_page_amount: u32::from_be_bytes(header[36..40].try_into().unwrap()),
        })
    }
    pub fn freelist_range(&self) -> Range<usize> {
        (self.first_freelist_trunk_page as usize)
            ..((self.first_freelist_trunk_page + self.freelist_page_amount) as usize)
    }
}
