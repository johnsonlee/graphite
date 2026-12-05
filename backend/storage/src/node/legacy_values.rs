// Generated from schema/legacy-values.json by schema/generate_legacy_nodes.py.
use super::*;

pub(super) fn read(c: &mut Cursor<'_>, version: u8, depth: usize) -> Result<AnyValue, Truncated> {
    Ok(match c.u8()? {
        0 => AnyValue::Int(c.i32()?),
        1 => AnyValue::Long(c.i64()?),
        2 => AnyValue::Str(c.u32()?),
        3 => AnyValue::Float(c.f32()?),
        4 => AnyValue::Double(c.f64()?),
        5 => AnyValue::Bool(c.bool()?),
        6 => AnyValue::Null,
        7 => AnyValue::EnumRef {
            enum_class: c.u32()?,
            enum_name: c.u32()?,
        },
        8 => {
            if version < 2 || depth >= MAX_VALUE_LIST_DEPTH {
                return Err(Truncated(c.position() - 1));
            }
            AnyValue::List(read_list(c, 1, |c| read(c, version, depth + 1))?)
        }
        _ => AnyValue::Str(c.u32()?), // Historical reader fallback.
    })
}

impl<const CHECK_REFERENCES: bool> NodeFrame<'_, CHECK_REFERENCES> {
    pub(super) fn value(&mut self, depth: usize) -> Result<(), NodeDecodeError> {
        match self.cursor.u8()? {
            0 => self.cursor.skip(4)?,
            1 => self.cursor.skip(8)?,
            2 => self.string_id()?,
            3 => self.cursor.skip(4)?,
            4 => self.cursor.skip(8)?,
            5 => self.cursor.skip(1)?,
            6 => {}
            7 => self.string_ids(2)?,
            8 => {
                if self.version < 2 || depth >= MAX_VALUE_LIST_DEPTH {
                    return Err(self.invalid("unsupported value list version or nesting depth"));
                }
                self.values(depth + 1)?;
            }
            _ if self.legacy => self.string_id()?,
            _ => return Err(self.invalid("unknown value tag")),
        }
        Ok(())
    }
}

#[rustfmt::skip]
impl AnyValue {
    pub(crate) fn visit_string_ids<E>(&self, visit: &mut impl FnMut(StrId) -> Result<(), E>) -> Result<(), E> {
        match self {
            Self::Str(id) => visit(*id)?,
            Self::EnumRef { enum_class, enum_name } => { visit(*enum_class)?; visit(*enum_name)?; },
            Self::List(items) => { for item in items { item.visit_string_ids(visit)?; } },
            _ => {}
        }
        Ok(())
    }
}
