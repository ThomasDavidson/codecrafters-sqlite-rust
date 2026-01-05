use regex::Regex;

#[derive(Debug)]
pub enum Sql {
    Create { rows: Vec<Row> },
    Select { table: String, rows: Vec<String> },
}
impl Sql {
    pub fn deserialize(text: &str) -> Self {
        let regex = Regex::new(r"(?<type>\w+)").unwrap();
        let caps = regex.captures(&text).unwrap();
        let sql_type = SqlKeyword::parse(&caps["type"]).unwrap();

        match sql_type {
            SqlKeyword::Select => {
                let regex =
                    Regex::new(r"(?<from>\w+) (?<row>[\w()*, ]+) (?<select>\w+) (?<table>\w+)")
                        .unwrap();
                let caps = regex.captures(&text).unwrap();

                let table = caps["table"].to_string();
                let row = caps["row"].to_string();
                let rows = row.split(", ").map(|str| str.to_string()).collect();

                Sql::Select { table, rows }
            }
            SqlKeyword::Create => {
                let regex = Regex::new(r"([\w ]+)").unwrap();

                let (_, last) = text.split_once("(").unwrap();
                let mut rows = Vec::new();
                for (_, [capture]) in regex.captures_iter(last).map(|c| c.extract()) {
                    rows.push(Row::parse(capture))
                }

                Sql::Create { rows }
            }
            _ => panic!(),
        }
    }
}

#[derive(Debug)]
pub struct SqlTable {
    sql_type: SqlKeyword,
    rows: Vec<Row>,
}

#[derive(Debug, Clone)]
pub struct Row {
    pub name: String,
    pub sql_type: SqlType,
    sql_keywords: Vec<SqlKeyword>,
}
impl Row {
    fn parse(str: &str) -> Self {
        let mut name = String::new();
        let mut sql_type = SqlType::None;
        let mut sql_keywords = Vec::new();

        for str in str.split(" ") {
            if let Some(sql) = SqlKeyword::parse(str) {
                sql_keywords.push(sql);
            } else if let Some(sql) = SqlType::parse(str) {
                sql_type = sql;
            } else {
                name = str.to_string();
            }
        }

        Self {
            name,
            sql_keywords,
            sql_type,
        }
    }
}

#[derive(Debug, Clone)]
pub enum SqlType {
    None,
    Text,
    Integer,
}
impl SqlType {
    fn parse(str: &str) -> Option<Self> {
        Some(match str.to_ascii_lowercase().as_str() {
            "text" => Self::Text,
            "integer" => Self::Integer,
            _ => return None,
        })
    }
}

#[derive(Debug, Clone)]
enum SqlKeyword {
    Create,
    Select,
    Table,
    Primary,
    Key,
    AutoIncrement,
}
impl SqlKeyword {
    fn parse(str: &str) -> Option<Self> {
        Some(match str.to_ascii_lowercase().as_str() {
            "create" => Self::Create,
            "select" => Self::Select,
            "table" => Self::Table,
            "primary" => Self::Primary,
            "key" => Self::Key,
            "autoincrement" => Self::AutoIncrement,
            _ => return None,
        })
    }
}
