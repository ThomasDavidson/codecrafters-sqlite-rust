use regex::Regex;
use std::cmp::PartialEq;
use std::collections::VecDeque;
use std::rc::Rc;

#[derive(Debug)]
pub struct Sql {
    pub sql_tokens: Vec<SqlToken>,
}

impl Sql {
    pub fn deserialize(text: &str) -> Self {
        let strip_string = text.chars().filter(|c| !c.is_control()).collect::<String>();
        let text = strip_string.as_str();

        let regex = Regex::new(r"((?:[\w'*]+|, | = | ?\(.*\))+)").unwrap();

        let mut keywords: Vec<&str> = Vec::new();
        for (_, [capture]) in regex.captures_iter(text).map(|c| c.extract()) {
            keywords.push(capture)
        }

        let sql_tokens = SqlToken::parse_multi(&mut keywords.into());

        Self { sql_tokens }
    }

    pub fn get_rows(&self) -> Option<Vec<Row>> {
        let token = self
            .sql_tokens
            .iter()
            .find(|token| token.keyword() == SqlKeyword::Create)?;

        token.rows()
    }
}

#[derive(Debug)]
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
        modifiers: Vec<SqlKeyword>,
        name: String,
    },
    Table {
        name: String,
        rows: Vec<Row>,
    },
    Row {
        name: String,
        sql_type: SqlType,
        sql_keywords: Vec<SqlKeyword>,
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
                    name: name.to_string(),
                    rows,
                }
            }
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
    fn rows(&self) -> Option<Vec<Row>> {
        let Self::Complex { sql_keyword, inner } = self else {
            return None;
        };

        let Self::Table { name, rows } = &**inner else {
            return None;
        };

        Some(rows.to_owned())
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
            _ => return None,
        })
    }
}
