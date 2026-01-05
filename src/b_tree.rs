use std::fs::File;
use std::io;
use std::io::prelude::*;

#[derive(Debug)]
pub struct BTreeHeader {
    flag: u8,
    freeblock: Freeblock,
    pub number_tables: u16,
    pub cell_content_start: u32,
    fragmented_free_bytes: u8,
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
            _ => Self::parse(byte),
        }
    }
}

impl BTreeHeader {
    pub fn deserialize(file: &mut File) -> std::result::Result<Self, io::Error> {
        let mut b_tree_header = [0; 8];
        file.read_exact(&mut b_tree_header)?;

        Ok(Self {
            flag: b_tree_header[0],
            freeblock: Freeblock::parse(b_tree_header[1]),
            number_tables: u16::from_be_bytes([b_tree_header[3], b_tree_header[4]]),
            cell_content_start: match u16::from_be_bytes([b_tree_header[5], b_tree_header[6]]) {
                0 => 65536,
                a => a as u32,
            },
            fragmented_free_bytes: b_tree_header[7],
        })
    }
}
