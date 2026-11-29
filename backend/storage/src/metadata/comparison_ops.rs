// Generated from schema/legacy-edges.json by schema/generate_legacy_nodes.py.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ComparisonOp {
    Eq,
    Ne,
    Lt,
    Ge,
    Gt,
    Le,
}

impl ComparisonOp {
    pub fn checked_from_ordinal(ordinal: i32) -> Option<Self> {
        match ordinal {
            0 => Some(Self::Eq),
            1 => Some(Self::Ne),
            2 => Some(Self::Lt),
            3 => Some(Self::Ge),
            4 => Some(Self::Gt),
            5 => Some(Self::Le),
            _ => None,
        }
    }

    pub fn from_ordinal(ordinal: i32) -> Self {
        Self::checked_from_ordinal(ordinal).unwrap_or(Self::Le)
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Eq => "EQ",
            Self::Ne => "NE",
            Self::Lt => "LT",
            Self::Ge => "GE",
            Self::Gt => "GT",
            Self::Le => "LE",
        }
    }
}
