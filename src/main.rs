use anyhow::{Result, bail};
use std::fs::File;
use std::io::prelude::*;

struct Header {
    page_size: u16,
}
impl Header {
    fn deserialize(header: [u8; 100]) -> Self {
        Self {
            page_size: u16::from_be_bytes([header[16], header[17]]),
        }
    }
}
struct BTreeHeader {
    number_tables: u16,
}
impl BTreeHeader {
    fn deserialize(header: [u8; 12]) -> Self {
        Self {
            number_tables: u16::from_be_bytes([header[3], header[4]]),
        }
    }
}

fn main() -> Result<()> {
    // Parse arguments
    let args = std::env::args().collect::<Vec<_>>();
    match args.len() {
        0 | 1 => bail!("Missing <database path> and <command>"),
        2 => bail!("Missing <command>"),
        _ => {}
    }

    // Parse command and act accordingly
    let command = &args[2];
    match command.as_str() {
        ".dbinfo" => {
            let mut file = File::open(&args[1])?;
            let mut header = [0; 100];
            file.read_exact(&mut header)?;
            let header = Header::deserialize(header);

            let mut b_tree_header = [0; 12];
            file.read_exact(&mut b_tree_header)?;
            let b_tree_header = BTreeHeader::deserialize(b_tree_header);

            // You can use print statements as follows for debugging, they'll be visible when running tests.
            eprintln!("Logs from your program will appear here!");

            println!("database page size: {}", header.page_size);
            println!("number of tables: {}", b_tree_header.number_tables);
        }
        _ => bail!("Missing or invalid command passed: {}", command),
    }

    Ok(())
}
