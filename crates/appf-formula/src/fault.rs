use std::fmt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Place {
    pub line: usize,
    pub column: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fault {
    pub message: String,
    pub place: Option<Place>,
}

impl Fault {
    pub fn at(place: Place, message: impl Into<String>) -> Self {
        Fault {
            message: message.into(),
            place: Some(place),
        }
    }
}

impl fmt::Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.place {
            Some(Place { line: 1, column }) => {
                write!(f, "{} (at character {column})", self.message)
            }
            Some(Place { line, column }) => {
                write!(f, "{} (line {line}, character {column})", self.message)
            }
            None => f.write_str(&self.message),
        }
    }
}

impl std::error::Error for Fault {}

pub type Outcome<T> = Result<T, Fault>;
