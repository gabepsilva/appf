use crate::fault::Place;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    Add,
    Join,
    Subtract,
    Multiply,
    Divide,
    Remainder,
    Power,
    Equal,
    Unequal,
    Less,
    LessOrEqual,
    Greater,
    GreaterOrEqual,
    And,
    Or,
}

impl Sign {
    pub fn written(self) -> &'static str {
        match self {
            Sign::Add | Sign::Join => "+",
            Sign::Subtract => "-",
            Sign::Multiply => "*",
            Sign::Divide => "/",
            Sign::Remainder => "%",
            Sign::Power => "^",
            Sign::Equal => "==",
            Sign::Unequal => "!=",
            Sign::Less => "<",
            Sign::LessOrEqual => "<=",
            Sign::Greater => ">",
            Sign::GreaterOrEqual => ">=",
            Sign::And => "and",
            Sign::Or => "or",
        }
    }

    pub fn compares(self) -> bool {
        self.orders() || matches!(self, Sign::Equal | Sign::Unequal)
    }

    pub fn orders(self) -> bool {
        matches!(
            self,
            Sign::Less | Sign::LessOrEqual | Sign::Greater | Sign::GreaterOrEqual
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Expr {
    Number(f64),
    Text(String),
    Boolean(bool),
    List(Vec<Node>),
    Field(String),
    Name(String),
    Call(String, Vec<Node>),
    Negative(Box<Node>),
    Not(Box<Node>),
    Pair(Sign, Box<Node>, Box<Node>),
    Choice(Box<Node>, Box<Node>, Box<Node>),
}

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub expr: Expr,
    pub place: Place,
}

impl Node {
    pub fn new(place: Place, expr: Expr) -> Self {
        Node { expr, place }
    }
}
