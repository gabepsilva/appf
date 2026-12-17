use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Kind {
    Text,
    Number,
    Boolean,
    Date,
    Nothing,
    Unknown,
    List(Box<Kind>),
}

impl Kind {
    pub fn list_of(item: Kind) -> Kind {
        Kind::List(Box::new(item))
    }

    fn is_open(&self) -> bool {
        matches!(self, Kind::Nothing | Kind::Unknown)
    }

    pub fn fits(&self, other: &Kind) -> bool {
        self.merge(other).is_some()
    }

    pub fn merge(&self, other: &Kind) -> Option<Kind> {
        if self.is_open() {
            return Some(other.clone());
        }
        if other.is_open() {
            return Some(self.clone());
        }
        match (self, other) {
            (Kind::List(a), Kind::List(b)) => a.merge(b).map(Kind::list_of),
            (a, b) => (a == b).then(|| a.clone()),
        }
    }

    pub fn item(&self) -> Kind {
        match self {
            Kind::List(item) => item.as_ref().clone(),
            open if open.is_open() => Kind::Unknown,
            single => single.clone(),
        }
    }
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Kind::Text => f.write_str("text"),
            Kind::Number => f.write_str("a number"),
            Kind::Boolean => f.write_str("true or false"),
            Kind::Date => f.write_str("a date"),
            Kind::Nothing => f.write_str("nothing"),
            Kind::Unknown => f.write_str("any value"),
            Kind::List(item) => write!(f, "a list of {item}"),
        }
    }
}
