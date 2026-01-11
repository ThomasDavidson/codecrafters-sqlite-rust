use crate::Sqlite;
use crate::b_tree::Cells;
use crate::record::{RecordBodyFormat, Schema};
use anyhow::{Error, Result, bail};
use regex::Regex;
use std::cmp::PartialEq;
use std::collections::{HashMap, VecDeque};
use std::io::{Read, Seek};
use std::rc::Rc;
use std::time::Instant;

#[derive(Debug, Clone)]
pub enum Sql {
    Command(Vec<SqlToken>),
}

impl Sql {
    pub fn deserialize(text: &str) -> Self {
        let strip_string = text
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect::<String>();

        let strip_string = strip_string.replace("  ", " ");
        let text = strip_string.as_str();

        let regex = Regex::new(r#"((?:[\w*]+|, | = | *\(.*\)|".*"|'.*')+)"#).unwrap();

        let mut keywords: Vec<&str> = Vec::new();
        for (_, [capture]) in regex.captures_iter(text).map(|c| c.extract()) {
            keywords.push(capture)
        }

        let sql_tokens = SqlToken::parse_multi(&mut keywords.into());

        Self::Command(sql_tokens)
    }
    fn sql_tokens(&self) -> &[SqlToken] {
        match self {
            Self::Command(sql_tokens) => sql_tokens,
        }
    }

    fn required_rows(&self) -> Vec<String> {
        self.sql_tokens()
            .iter()
            .flat_map(SqlToken::get_required_row)
            .collect()
    }

    pub fn get_row_names(&self) -> Result<Vec<String>> {
        if self.sql_tokens().is_empty() {
            bail!("No tokens");
        }
        let SqlToken::Complex {
            sql_keyword: _,
            inner,
        } = &self.sql_tokens()[0]
        else {
            bail!("Sql keyword has wrong type: {self:?}");
        };

        let rows = match &**inner {
            SqlToken::Table { _name: _, rows } => rows.iter().map(|row| row.name.clone()).collect(),
            SqlToken::Literal {
                sql_keyword: SqlKeyword::Index,
                ..
            } => {
                let SqlToken::Array {
                    sql_keyword: SqlKeyword::On,
                    strings,
                } = &self.sql_tokens()[1]
                else {
                    bail!("Sql keyword has wrong type: {self:?}");
                };
                let row_name = &strings[1..];
                row_name.to_vec()
            }
            _ => bail!("Sql keyword has wrong type: {self:?}"),
        };

        Ok(rows)
    }
    pub fn get_rows(&self, sqlite: &Sqlite) -> Result<Vec<Row>> {
        let SqlToken::Complex {
            sql_keyword: _,
            inner,
        } = &self.sql_tokens()[0]
        else {
            bail!("Sql keyword has wrong type: {self:?}");
        };

        let rows = match &**inner {
            SqlToken::Table { _name: _, rows } => rows.to_owned(),
            SqlToken::Literal {
                sql_keyword: SqlKeyword::Index,
                ..
            } => {
                let SqlToken::Array {
                    sql_keyword: SqlKeyword::On,
                    strings,
                } = &self.sql_tokens()[1]
                else {
                    bail!("Sql keyword has wrong type: {self:?}");
                };
                let table_name = &strings[0];
                let row_name = &strings[1..];

                let (schema, _) = sqlite.get_schema(table_name, None)?;
                let rows = schema.sql.get_rows(sqlite)?;

                let mut select_rows: Vec<Row> = rows
                    .iter()
                    .filter(|row| row_name.contains(&row.name))
                    .cloned()
                    .collect();

                select_rows.append(
                    &mut rows
                        .into_iter()
                        .filter(|row| row.sql_keywords.contains(&SqlKeyword::Primary))
                        .collect(),
                );

                select_rows
            }
            _ => bail!("Sql keyword has wrong type: {self:?}"),
        };

        Ok(rows)
    }

    pub fn execute<T: Read + Seek>(&self, sqlite: &Sqlite, file: &mut T) -> Result<(), Error> {
        let mut output: Vec<HashMap<usize, RecordBodyFormat>> = Vec::new();
        let mut table_schema: Option<&Schema> = None;
        let mut rows: Vec<Row> = Vec::new();
        let mut output_select: Vec<usize> = Vec::new();
        let mut output_count: bool = false;

        let required_rows = self.required_rows();

        let order: Vec<usize> = match (self.sql_tokens()[0].keyword(), self.sql_tokens().len()) {
            (SqlKeyword::Select, 2) => [1, 0].to_vec(),
            (SqlKeyword::Select, 3) => [1, 2, 0].to_vec(),
            _ => bail!("Not implemented: {self:?}"),
        };

        for i in order {
            let now = Instant::now();
            eprintln!(
                "SqlKeyword::{:?}, num: {}",
                self.sql_tokens()[i].keyword(),
                output.len(),
            );
            match &self.sql_tokens()[i] {
                SqlToken::Literal {
                    sql_keyword: SqlKeyword::From,
                    string: table,
                } => {
                    let (schema, is_index) = sqlite.get_schema(table, Some(&required_rows))?;

                    eprintln!("is_index: {is_index}, {:?}", now.elapsed());
                    table_schema = Some(schema);
                    rows = schema.sql.get_rows(sqlite)?;
                    eprintln!("get_rows: {:?}", now.elapsed());
                }
                SqlToken::Literal {
                    sql_keyword: SqlKeyword::Select,
                    string: select_row,
                } => {
                    let Some(schema) = table_schema else { panic!() };

                    if output.is_empty() {
                        let mut cells = Cells::read_cells_from_file(
                            sqlite.header.page_size as u64,
                            file,
                            schema.root_page as usize,
                            None,
                        )?;
                        if let Some(id) = get_rows_pos(&rows, "id") {
                            cells.set_id_row(id);
                        }
                        output = cells.get_all();
                    };
                    let find = match get_rows_pos(&rows, select_row) {
                        Some(find) => find,
                        None => {
                            eprintln!("Missing Rows");
                            sqlite.append_cell_with_row(
                                &mut output,
                                &mut rows,
                                schema,
                                select_row,
                                file,
                            )?;

                            get_rows_pos(&rows, select_row).unwrap()
                        }
                    };

                    output_select = vec![find];
                }
                SqlToken::Array {
                    sql_keyword: SqlKeyword::Select,
                    strings: select_rows,
                } => {
                    let Some(schema) = table_schema else { panic!() };
                    if output.is_empty() {
                        let mut cells = Cells::read_cells_from_file(
                            sqlite.header.page_size as u64,
                            file,
                            schema.root_page as usize,
                            None,
                        )?;
                        if let Some(id) = get_rows_pos(&rows, "id") {
                            cells.set_id_row(id);
                        }
                        output = cells.get_all();
                    };
                    // eprintln!("{output:?}");

                    let mut positions: Vec<usize> = Vec::new();

                    for select_row in select_rows {
                        let find = match get_rows_pos(&rows, select_row) {
                            Some(find) => find,
                            None => {
                                eprintln!("Missing Cells");
                                sqlite.append_cell_with_row(
                                    &mut output,
                                    &mut rows,
                                    schema,
                                    select_row,
                                    file,
                                )?;

                                get_rows_pos(&rows, select_row).unwrap()
                            }
                        };

                        positions.push(find)
                    }
                    output_select = positions;
                }
                SqlToken::Array {
                    sql_keyword: SqlKeyword::Where,
                    strings: condition,
                } => {
                    eprintln!("Where");
                    let Some(schema) = table_schema else { panic!() };

                    if condition.len() != 3 {
                        bail!("Not implemented, {condition:?}")
                    }
                    let Some(select_row) = get_rows_pos(&rows, &condition[0]) else {
                        bail!("Row not found")
                    };

                    let now = Instant::now();
                    let mut cells = Cells::read_cells_from_file(
                        sqlite.header.page_size as u64,
                        file,
                        schema.root_page as usize,
                        Some((select_row, condition[2].as_str(), condition[1].as_str())),
                    )?;
                    eprintln!("Read cells: {:?}", now.elapsed());

                    if let Some(id) = get_rows_pos(&rows, "id") {
                        cells.set_id_row(id);
                    }

                    output = cells.get_all();
                }
                SqlToken::Complex {
                    sql_keyword: SqlKeyword::Select,
                    inner,
                } if *inner
                    == Rc::from(SqlToken::Literal {
                        sql_keyword: SqlKeyword::Count,
                        string: "*".to_string(),
                    }) =>
                {
                    let Some(schema) = table_schema else { panic!() };
                    if output.is_empty() {
                        let mut cells = Cells::read_cells_from_file(
                            sqlite.header.page_size as u64,
                            file,
                            schema.root_page as usize,
                            None,
                        )?;
                        if let Some(id) = get_rows_pos(&rows, "id") {
                            cells.set_id_row(id);
                        }
                        output = cells.get_all();
                    };

                    output_count = true
                }
                _ => bail!("Not implemented: {:?}", &self.sql_tokens()[i]),
            }
            eprintln!(
                "End: SqlKeyword::{:?}: {:?}",
                self.sql_tokens()[i].keyword(),
                now.elapsed()
            );
        }

        if output_count {
            println!("{}", output.len());
            return Ok(());
        };

        for content in &output {
            let output_select: Vec<usize> = if output_select.is_empty() {
                content.keys().cloned().collect()
            } else {
                output_select.clone()
            };

            let len = output_select.len();
            for (i, k) in output_select.iter().enumerate() {
                let out = content.get(k).unwrap();

                print!("{out}");

                if i + 1 != len {
                    print!("|")
                }
            }

            println!()
        }

        Ok(())
    }
}

#[derive(Debug, Clone, PartialEq)]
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
    fn get_required_row(&self) -> Vec<String> {
        match self {
            SqlToken::Literal {
                sql_keyword: SqlKeyword::Select,
                string: select_row,
            } => vec![select_row.to_string()],
            SqlToken::Array {
                sql_keyword: SqlKeyword::Select,
                strings: select_rows,
            } => select_rows.to_owned(),
            SqlToken::Array {
                sql_keyword: SqlKeyword::Where,
                strings: condition,
            } => vec![condition[0].to_string()],
            _ => Vec::new(),
        }
    }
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

        let regex = Regex::new(r#""([^"]*)"|'([^']*)'|([\w!=*]+)"#).unwrap();
        let text2_tokens: Vec<&str> = regex
            .captures_iter(text2)
            .map(|c| c.extract())
            .map(|(_, [capture])| capture)
            .collect();
        let text2_tokens_count = text2_tokens.len();

        // eprintln!(
        //     "PRIMARY: {:?}, TEXT: {:?}, SECONDARY_KEYWORD: {:?}, TEXT2: {:?}, TEXT2_TOKENS_COUNT: {:?}",
        //     primary, text, secondary_keyword, text2, text2_tokens_count
        // );
        //
        let new = match (primary, text, secondary_keyword, text2, text2_tokens_count) {
            (Some(sql_keyword), _, None, string, 1) => Self::Literal {
                sql_keyword,
                string: string.to_string(),
            },
            (Some(SqlKeyword::Table), _, None, string, ..) => {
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
            (Some(sql_keyword), _, Some(_), _, _) => {
                iter.push_front(text2);

                Self::Complex {
                    sql_keyword,
                    inner: Rc::new(Self::parse(iter)?),
                }
            }
            (Some(sql_keyword), ..) => {
                if SqlKeyword::parse(text2_tokens[0]).is_some() {
                    Self::Complex {
                        sql_keyword,
                        inner: Rc::new(Self::parse(&mut text2_tokens.clone().into())?),
                    }
                } else {
                    Self::Array {
                        sql_keyword,
                        strings: text2_tokens.iter().map(|s| s.to_string()).collect(),
                    }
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
            Self::Array { sql_keyword, .. } => sql_keyword.clone(),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub name: String,
    _sql_type: SqlType,
    pub(crate) sql_keywords: Vec<SqlKeyword>,
}
impl Row {
    fn parse(str: &str) -> Self {
        let mut name = String::new();
        let mut sql_type = SqlType::None;
        let mut sql_keywords = Vec::new();

        for str in str.split(" ") {
            if str.is_empty() {
                continue;
            }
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
            _sql_type: sql_type,
        }
    }
}

pub fn get_rows_pos(rows: &[Row], select_row: &str) -> Option<usize> {
    let (pos, _row) = rows
        .iter()
        .enumerate()
        .find(|(_i, row)| row.name == select_row)?;

    Some(pos)
}

#[derive(Debug, Clone, PartialEq)]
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
    Count,
    Index,
    On,
    Foreign,
    References,
    Delete,
    Update,
    Action,
    No,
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
            "count" => Self::Count,
            "index" => Self::Index,
            "on" => Self::On,
            "foreign" => Self::Foreign,
            "references" => Self::References,
            "delete" => Self::Delete,
            "update" => Self::Update,
            "action" => Self::Action,
            "no" => Self::No,
            _ => return None,
        })
    }
}

pub fn check_condition(
    values: &[RecordBodyFormat],
    (row, condition, operator): (usize, &str, &str),
) -> bool {
    let Ok(cond): Result<&str> = values[row].as_str() else {
        return false;
    };
    match operator {
        "=" => cond == condition,
        "!=" => cond != condition,
        _ => panic!("Not implemented"),
    }
}
