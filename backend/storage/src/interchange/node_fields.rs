//! Primitive operations shared by the JSON string collector and v3 record writer.
use super::{int, signed, Method};
use std::collections::{HashMap, HashSet};

pub(super) trait JsonNodeFields<'a> {
    fn string(&mut self, value: &'a str);
    fn integer(&mut self, value: i32);
    fn boolean(&mut self, value: bool);
    fn double(&mut self, value: f64);
    fn node_ids(&mut self, ids: &[u32]);

    fn optional_string(&mut self, value: Option<&'a str>) {
        self.boolean(value.is_some());
        if let Some(s) = value {
            self.string(s);
        }
    }

    fn method(&mut self, method: &'a Method) {
        self.string(&method.declaring_class);
        self.string(&method.name);
        self.integer(method.parameter_types.len() as i32);
        for param in &method.parameter_types {
            self.string(param);
        }
        self.string(&method.return_type);
    }
}

impl<'a> JsonNodeFields<'a> for HashSet<&'a str> {
    fn string(&mut self, value: &'a str) {
        self.insert(value);
    }
    fn integer(&mut self, _: i32) {}
    fn boolean(&mut self, _: bool) {}
    fn double(&mut self, _: f64) {}
    fn node_ids(&mut self, _: &[u32]) {}
}

pub(super) struct FieldWriter<'a, 'd> {
    pub(super) out: &'a mut Vec<u8>,
    pub(super) dictionary: &'a HashMap<&'d str, usize>,
}
impl<'a> JsonNodeFields<'a> for FieldWriter<'_, '_> {
    fn string(&mut self, value: &str) {
        int(self.out, self.dictionary[value]);
    }
    fn integer(&mut self, value: i32) {
        signed(self.out, value);
    }
    fn boolean(&mut self, value: bool) {
        self.out.push(u8::from(value));
    }
    fn double(&mut self, value: f64) {
        self.out.extend(value.to_be_bytes());
    }
    fn node_ids(&mut self, ids: &[u32]) {
        int(self.out, ids.len());
        for id in ids {
            self.out.extend(id.to_be_bytes());
        }
    }
}
