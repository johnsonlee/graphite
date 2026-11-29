// Generated from schema/legacy-edges.json by schema/generate_legacy_nodes.py.
use super::Edge;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[repr(u8)]
pub enum EdgeFamily {
    DataFlow = 0,
    Call = 1,
    Type = 2,
    ControlFlow = 3,
    Resource = 4,
}

pub const DATAFLOW_KINDS: [&str; 9] = [
    "ASSIGN",
    "PARAMETER_PASS",
    "RETURN_VALUE",
    "FIELD_STORE",
    "FIELD_LOAD",
    "ARRAY_STORE",
    "ARRAY_LOAD",
    "CAST",
    "PHI",
];
pub const TYPE_KINDS: [&str; 2] = ["EXTENDS", "IMPLEMENTS"];
pub const CONTROL_FLOW_KINDS: [&str; 7] = [
    "SEQUENTIAL",
    "BRANCH_TRUE",
    "BRANCH_FALSE",
    "SWITCH_CASE",
    "SWITCH_DEFAULT",
    "EXCEPTION",
    "RETURN",
];
pub const RESOURCE_KINDS: [&str; 5] =
    ["OPENS", "LOADS", "BUNDLE_CANDIDATE", "LOOKUP", "ENUMERATES"];
pub const RESOURCE_REL_TYPES: [&str; 5] = [
    "RESOURCE_OPEN",
    "RESOURCE_LOAD",
    "RESOURCE_BUNDLE_CANDIDATE",
    "RESOURCE_LOOKUP",
    "RESOURCE_KEYS",
];
pub const KNOWN_RELATIONSHIP_TYPES: [&str; 12] = [
    "DATAFLOW",
    "DATA_FLOW",
    "CALL",
    "TYPE",
    "CONTROL_FLOW",
    "CONTROLFLOW",
    "RESOURCE",
    "RESOURCE_OPEN",
    "RESOURCE_LOAD",
    "RESOURCE_BUNDLE_CANDIDATE",
    "RESOURCE_LOOKUP",
    "RESOURCE_KEYS",
];

impl Edge {
    #[inline]
    pub fn family(&self) -> EdgeFamily {
        let tag = self.label & if self.v2 { 3 } else { 7 };
        match tag {
            0 => EdgeFamily::DataFlow,
            1 => EdgeFamily::Call,
            2 => EdgeFamily::Type,
            3 => EdgeFamily::ControlFlow,
            _ => EdgeFamily::Resource,
        }
    }

    #[inline]
    pub fn kind_ordinal(&self) -> usize {
        let shift = if self.v2 { 2 } else { 3 };
        ((self.label >> shift) & 15) as usize
    }

    #[inline]
    pub fn is_virtual(&self) -> bool {
        let shift = if self.v2 { 6 } else { 3 };
        (self.label >> shift) & 1 != 0
    }

    #[inline]
    pub fn is_dynamic(&self) -> bool {
        let shift = if self.v2 { 7 } else { 4 };
        (self.label >> shift) & 1 != 0
    }

    pub fn kind_name(&self) -> Option<&'static str> {
        match self.family() {
            EdgeFamily::DataFlow => DATAFLOW_KINDS.get(self.kind_ordinal()).copied(),
            EdgeFamily::Call => None,
            EdgeFamily::Type => TYPE_KINDS.get(self.kind_ordinal()).copied(),
            EdgeFamily::ControlFlow => CONTROL_FLOW_KINDS.get(self.kind_ordinal()).copied(),
            EdgeFamily::Resource => RESOURCE_KINDS.get(self.kind_ordinal()).copied(),
        }
    }

    pub fn rest_type(&self) -> &'static str {
        match self.family() {
            EdgeFamily::DataFlow => "DataFlow",
            EdgeFamily::Call => "Call",
            EdgeFamily::Type => "Type",
            EdgeFamily::ControlFlow => "ControlFlow",
            EdgeFamily::Resource => "Resource",
        }
    }

    pub fn rel_type(&self) -> &'static str {
        match self.family() {
            EdgeFamily::DataFlow => "DATAFLOW",
            EdgeFamily::Call => "CALL",
            EdgeFamily::Type => "TYPE",
            EdgeFamily::ControlFlow => "CONTROL_FLOW",
            EdgeFamily::Resource => RESOURCE_REL_TYPES
                .get(self.kind_ordinal())
                .copied()
                .unwrap_or("RESOURCE"),
        }
    }

    pub fn matches_type(&self, requested: &str) -> bool {
        match self.family() {
            EdgeFamily::DataFlow => {
                requested.eq_ignore_ascii_case("DATAFLOW")
                    || requested.eq_ignore_ascii_case("DATA_FLOW")
            }
            EdgeFamily::Call => requested.eq_ignore_ascii_case("CALL"),
            EdgeFamily::Type => requested.eq_ignore_ascii_case("TYPE"),
            EdgeFamily::ControlFlow => {
                requested.eq_ignore_ascii_case("CONTROL_FLOW")
                    || requested.eq_ignore_ascii_case("CONTROLFLOW")
            }
            EdgeFamily::Resource => {
                requested.eq_ignore_ascii_case("RESOURCE")
                    || requested.eq_ignore_ascii_case(self.rel_type())
            }
        }
    }

    pub fn v3_call_label(is_virtual: bool, is_dynamic: bool) -> u8 {
        EdgeFamily::Call as u8 | (u8::from(is_virtual) << 3) | (u8::from(is_dynamic) << 4)
    }

    pub fn v3_kind_label(family: EdgeFamily, kind: &str) -> Option<u8> {
        let names: &[&str] = match family {
            EdgeFamily::DataFlow => &DATAFLOW_KINDS,
            EdgeFamily::Call => return None,
            EdgeFamily::Type => &TYPE_KINDS,
            EdgeFamily::ControlFlow => &CONTROL_FLOW_KINDS,
            EdgeFamily::Resource => &RESOURCE_KINDS,
        };
        let ordinal = names.iter().position(|name| *name == kind)? as u8;
        Some(family as u8 | (ordinal << 3))
    }

    /// Checked label interpretation for a schema export of an authoritative record.
    pub fn checked_family(&self) -> Option<EdgeFamily> {
        let family_mask = if self.v2 { 3 } else { 7 };
        if self.label & family_mask > 4 {
            return None;
        }
        let family = self.family();
        let used = if family == EdgeFamily::Call {
            if self.v2 {
                195
            } else {
                31
            }
        } else {
            self.kind_name()?;
            if self.v2 {
                63
            } else {
                127
            }
        };
        (self.label & !used == 0).then_some(family)
    }
}
