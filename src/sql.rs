use crate::Sqlite;
use crate::b_tree::Cells;
use crate::record::{RecordBodyFormat, Schema};
use anyhow::{Error, Result, bail};
use regex::Regex;
use std::cmp::PartialEq;
use std::collections::VecDeque;
use std::fs::File;
use std::rc::Rc;

#[derive(Debug, Clone)]
pub struct Sql {
    pub sql_tokens: Vec<SqlToken>,
}

impl Sql {
    pub fn deserialize(text: &str) -> Self {
        // eprintln!("{text}");
        let strip_string = text.chars().filter(|c| !c.is_control()).collect::<String>();
        let text = strip_string.as_str();

        let regex = Regex::new(r#"((?:[\w*]+|, | = | *\(.*\)|".*"|'.*')+)"#).unwrap();

        let mut keywords: Vec<&str> = Vec::new();
        for (_, [capture]) in regex.captures_iter(text).map(|c| c.extract()) {
            keywords.push(capture)
        }

        let sql_tokens = SqlToken::parse_multi(&mut keywords.into());

        Self { sql_tokens }
    }

    pub fn get_rows(&self) -> Result<Vec<Row>> {
        let Some(token) = self
            .sql_tokens
            .iter()
            .find(|token| token.keyword() == SqlKeyword::Create)
        else {
            bail!("Rows not found");
        };

        token.rows()
    }
    pub fn _row_count(&self) -> usize {
        self.sql_tokens
            .iter()
            .find(|token| token.keyword() == SqlKeyword::Create)
            .unwrap()
            .rows()
            .unwrap()
            .len()
    }

    pub fn execute(&self, sqlite: &Sqlite, file: &mut File) -> Result<(), Error> {
        let mut cells: Option<Cells>;
        let mut output: Vec<Vec<&RecordBodyFormat>> = Vec::new();
        let mut table_schema: Option<&Schema> = None;

        let order: Vec<usize> = match (self.sql_tokens[0].keyword(), self.sql_tokens.len()) {
            (SqlKeyword::Select, 2) => [1, 0].to_vec(),
            (SqlKeyword::Select, 3) => [1, 2, 0].to_vec(),
            _ => bail!("Not implemented"),
        };

        for i in order {
            match &self.sql_tokens[i] {
                SqlToken::Literal {
                    sql_keyword: SqlKeyword::From,
                    string: table,
                } => {
                    let schema = sqlite.get_schema(table)?;
                    table_schema = Some(schema);

                    let mut schema_cells =
                        sqlite.read_cells_from_file(file, schema.root_page as usize)?;
                    // let Ok(mut schema_cells) =
                    //     sqlite.read_cells_from_file(file, schema.root_page as usize)
                    // else {
                    //     bail!("Schema Error")
                    // };

                    let rows = schema.sql.get_rows()?;
                    if let Some(id_pos) = get_rows_pos(&rows, "id") {
                        schema_cells.set_id_row(id_pos)
                    };

                    cells = Some(schema_cells);
                    output = cells.as_ref().unwrap().get_all();
                }
                SqlToken::Literal {
                    sql_keyword: SqlKeyword::Select,
                    string: select_rows,
                } => {
                    let Some(schema) = table_schema else { panic!() };
                    let rows = schema.sql.get_rows()?;
                    let mut positions: Vec<usize> = Vec::new();

                    for select_row in select_rows.split(", ") {
                        let Some(find) = get_rows_pos(&rows, select_row) else {
                            eprintln!("{schema:#?}");
                            eprintln!("{rows:#?}");
                            bail!("Row does not exist {select_row:?}");
                        };

                        positions.push(find)
                    }
                    output = output
                        .into_iter()
                        .map(|cell| {
                            cell.into_iter()
                                .enumerate()
                                .filter(|(i, _)| positions.contains(i))
                                .map(|(_, rbf)| rbf)
                                .collect()
                        })
                        .collect();
                }
                SqlToken::Array {
                    sql_keyword: SqlKeyword::Where,
                    strings: condition,
                } => {
                    let Some(schema) = table_schema else { panic!() };

                    let rows = schema.sql.get_rows()?;
                    if condition.len() != 3 {
                        bail!("Not implemented, {condition:?}")
                    }
                    let Some(select_row) = get_rows_pos(&rows, &condition[0]) else {
                        bail!("Row not found")
                    };

                    output.retain(|cell| {
                        let Ok(cond): Result<&str> = cell[select_row].as_str() else {
                            return false;
                        };

                        match condition[1].as_str() {
                            "=" => cond == condition[2],
                            "!=" => cond != condition[2],
                            _ => panic!("Not implemented"),
                        }
                    });
                }
                _ => bail!("Not implemented"),
            }
        }

        for content in &output {
            for j in 0..output[0].len() {
                print!("{}", content[j]);

                if j + 1 != content.len() {
                    print!("|")
                }
            }
            println!()
        }

        Ok(())
    }
}

#[derive(Debug, Clone)]
pub enum SqlToken {
    Literal {
        sql_keyword: SqlKeyword,
        string: String,
    },
    Complex {
        sql_keyword: SqlKeyword,
        inner: Rc<Self>,
    },
    Array {
        sql_keyword: SqlKeyword,
        strings: Vec<String>,
    },
    Table {
        _name: String,
        rows: Vec<Row>,
    },
}
impl SqlToken {
    fn parse_multi(iter: &mut VecDeque<&str>) -> Vec<Self> {
        let mut ret = Vec::new();

        while let Some(s) = Self::parse(iter) {
            ret.push(s);
        }

        ret
    }
    fn parse(iter: &mut VecDeque<&str>) -> Option<Self> {
        let text = iter.pop_front()?;

        let primary = SqlKeyword::parse(text);

        let text2 = iter.pop_front()?;

        let secondary_keyword = SqlKeyword::parse(text2);

        let new = match (primary, text, secondary_keyword, text2) {
            (Some(SqlKeyword::Table), _, None, string) => {
                let regex = Regex::new(r"([\w ]+)").unwrap();

                let (name, last) = string.split_once("(").unwrap();
                let mut rows = Vec::new();

                for (_, [capture]) in regex.captures_iter(last).map(|c| c.extract()) {
                    rows.push(Row::parse(capture))
                }

                Self::Table {
                    _name: name.to_string(),
                    rows,
                }
            }
            (Some(SqlKeyword::Where), _, None, string) => Self::Array {
                sql_keyword: SqlKeyword::Where,
                strings: {
                    let regex = Regex::new(r#""(.*)"|'(.*)'|([\w!=]+)"#).unwrap();
                    let mut strings: Vec<String> = Vec::new();
                    for (_, [capture]) in regex.captures_iter(string).map(|c| c.extract()) {
                        strings.push(capture.to_string())
                    }
                    strings
                },
            },
            (Some(sql_keyword), _, None, string) => Self::Literal {
                sql_keyword,
                string: string.to_string(),
            },
            (Some(sql_keyword), _, Some(_), _) => {
                iter.push_front(text2);

                Self::Complex {
                    sql_keyword,
                    inner: Rc::new(Self::parse(iter)?),
                }
            }
            _ => return None,
        };

        Some(new)
    }
    fn keyword(&self) -> SqlKeyword {
        match self {
            Self::Literal { sql_keyword, .. } => sql_keyword.clone(),
            Self::Complex { sql_keyword, .. } => sql_keyword.clone(),
            Self::Table { .. } => SqlKeyword::Table,
            _ => panic!(),
        }
    }
    fn rows(&self) -> Result<Vec<Row>> {
        let Self::Complex {
            sql_keyword: _,
            inner,
        } = self
        else {
            bail!("Sql keyword has wrong type");
        };

        let Self::Table { _name: _, rows } = &**inner else {
            bail!("Sql keyword has wrong type");
        };

        Ok(rows.to_owned())
    }
}

#[derive(Debug, Clone)]
pub struct Row {
    pub name: String,
    _sql_type: SqlType,
    _sql_keywords: Vec<SqlKeyword>,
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
            _sql_keywords: sql_keywords,
            _sql_type: sql_type,
        }
    }
}

fn get_rows_pos(rows: &[Row], select_row: &str) -> Option<usize> {
    let (pos, _row) = rows
        .iter()
        .enumerate()
        .find(|(_i, row)| row.name == select_row)?;

    Some(pos)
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

#[derive(Debug, Clone, PartialEq)]
pub enum SqlKeyword {
    Create,
    Select,
    Table,
    Primary,
    Key,
    AutoIncrement,
    StartGroup,
    EndGroup,
    Where,
    From,
    Not,
    Null,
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
            "(" => Self::StartGroup,
            ")" => Self::EndGroup,
            "where" => Self::Where,
            "from" => Self::From,
            "not" => Self::Not,
            "null" => Self::Null,
            _ => return None,
        })
    }
}
