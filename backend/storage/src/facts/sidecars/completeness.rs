//! GCP01 stores evidence about one analysis. Status/role codes refer to names
//! carried by the producer; no status is inferred from an absent row.
use super::super::{edges::SideBindings, keys::Keys, pinned::Pinned};
use super::*;
use flate2::bufread::GzDecoder;
use sha2::{Digest, Sha256};
use std::io::{BufReader, Read};
const SCOPE: &str = "AnalysisScope";
const OPTION: &str = "AnalysisScopeOption";
const CODE: &str = "AnalysisEvidenceCode";
const ARTIFACT: &str = "ArtifactEvidence";
const CLASS: &str = "ClassEvidence";
const METHOD: &str = "MethodEvidence";
const DUP: &str = "DuplicateClass";
const SOURCE: &str = "DuplicateClassSource";
const GAP: &str = "CallSiteGap";
const GRAMMAR: &str = "java-modified-utf8-hex";
fn text_type() -> ValueType {
    record([
        ("text", nullable(ValueType::String)),
        (
            "encoded",
            ValueType::Opaque {
                grammar: GRAMMAR.into(),
            },
        ),
    ])
}
fn rf(name: &str) -> ValueType {
    reference_type(NS, name)
}
pub(super) fn definitions() -> Vec<Definition> {
    Vec::from([
        definition(
           SCOPE,
           "Analysis options recorded by the build, with ordered string options enumerated independently.",
           [
               ("include_libraries",ValueType::Bool),
               ("android_platform_sha256",nullable(text_type())),
               ("dependency_reachable",nullable(ValueType::I32)),
           ],
        ),
        definition(
           OPTION,
           "One ordered occurrence in a named list of analysis scope options.",
           [
               ("scope",rf(SCOPE)),
               ("option",ValueType::String),
               ("position",ValueType::U32),
               ("value",text_type()),
           ],
        ),
        definition(
           CODE,
           "The producer's in-file code-to-name binding for a status, role or call-site gap.",
           [
               ("domain",ValueType::String),
               ("code",ValueType::U32),
               ("name",text_type()),
           ],
        ),
        definition(
           ARTIFACT,
           "A stored analysis artifact with its role and multi-release flag.",
           [
               ("scope",rf(SCOPE)),
               ("name",text_type()),
               ("role",rf(CODE)),
               ("multi_release",ValueType::Bool),
           ],
        ),
        definition(
           CLASS,
           "A class status and optional origin recorded in analysis completeness evidence.",
           [
               ("scope",rf(SCOPE)),
               ("name",text_type()),
               ("origin",nullable(text_type())),
               ("status",rf(CODE)),
           ],
        ),
        definition(
           METHOD,
           "A method status and optional diagnostic in the analysis evidence map.",
           [
               ("scope",rf(SCOPE)),
               ("identity",text_type()),
               ("status",rf(CODE)),
               ("message",nullable(text_type())),
           ],
        ),
        definition(
           DUP,
           "A class with a recorded duplicate-source inventory, including an empty inventory.",
           [
               ("scope",rf(SCOPE)),
               ("name",text_type()),
           ],
        ),
        definition(
           SOURCE,
           "One ordered source occurrence for a duplicate class.",
           [
               ("duplicate",rf(DUP)),
               ("position",ValueType::U32),
               ("source",text_type()),
           ],
        ),
        definition(
           GAP,
           "A recorded gap at a concrete saved call site.",
           [
               ("scope",rf(SCOPE)),
               ("call_site",ValueType::NodeRef),
               ("reason",rf(CODE)),
           ],
        ),
    ])
}
pub(in crate::facts) struct Evidence {
    bytes: Bytes,
}
impl Evidence {
    pub(in crate::facts) fn open(
        file: Option<&(Pinned, [u8; 32])>,
        bindings: &SideBindings,
        node_digest: [u8; 32],
        control: &dyn FactControl,
    ) -> Result<Option<Self>, FactError> {
        let Some(binding) = bindings.completeness else {
            return Ok(None);
        };
        if bindings.layout != Some(node_digest) {
            return Err(invalid(
                "completeness layout binding differs from graph.nodedata",
            ));
        }
        let (file, digest) = file.ok_or_else(|| invalid("bound graph.completeness is missing"))?;
        let bytes = file.verified_copy(digest, control)?;
        if bytes.len() < 68
            || bytes[..4] != 0x47435001i32.to_be_bytes()
            || bytes[4..36] != node_digest
            || bytes[bytes.len() - 32..] != binding
        {
            return Err(invalid("invalid graph.completeness header or binding"));
        }
        let mut hash = Sha256::new();
        for chunk in bytes[..bytes.len() - 32].chunks(65536) {
            control.checkpoint(1, chunk.len() as u64)?;
            hash.update(chunk);
        }
        if hash.finalize().as_slice() != binding {
            return Err(invalid("graph.completeness payload digest mismatch"));
        }
        Ok(Some(Self { bytes }))
    }
    pub(super) fn scan(&self, nodes: &LegacyDomain, out: &mut Output<'_>) -> Result<(), FactError> {
        let compressed = &self.bytes[36..self.bytes.len() - 32];
        let saved = std::cell::Cell::new(None);
        let checked = Input {
            bytes: compressed,
            control: out.control,
            error: &saved,
        };
        let decoder = GzDecoder::new(BufReader::new(checked));
        let mut r = Reader {
            input: BufReader::new(decoder),
            control: out.control,
        };
        let result = r.scan(nodes, out).and_then(|_| {
            let mut extra = [0];
            if r.input.read(&mut extra)? != 0 {
                return Err(invalid("trailing decompressed completeness data"));
            }
            let compressed = r.input.into_inner().into_inner();
            if !compressed.buffer().is_empty() || !compressed.get_ref().bytes.is_empty() {
                return Err(invalid("trailing bytes after completeness gzip member"));
            }
            Ok(())
        });
        if let Some(e) = saved.take() {
            return Err(e);
        }
        result
    }
}
struct Input<'a> {
    bytes: &'a [u8],
    control: &'a dyn FactControl,
    error: &'a std::cell::Cell<Option<FactError>>,
}
impl Read for Input<'_> {
    fn read(&mut self, dst: &mut [u8]) -> std::io::Result<usize> {
        let n = dst.len().min(self.bytes.len()).min(65536);
        if let Err(e) = self.control.checkpoint(1, n as u64) {
            self.error.set(Some(e));
            return Err(std::io::Error::other("compressed read interrupted"));
        }
        dst[..n].copy_from_slice(&self.bytes[..n]);
        self.bytes = &self.bytes[n..];
        Ok(n)
    }
}
struct Text {
    raw: Vec<u8>,
    text: Option<String>,
}
impl Text {
    fn field(self) -> Value {
        object([
            ("text", self.text.map_or(Value::Null, Value::String)),
            (
                "encoded",
                Value::Opaque(OpaqueValue {
                    grammar: GRAMMAR.into(),
                    text: super::super::hex(&self.raw),
                }),
            ),
        ])
    }
}
struct Reader<'a, R> {
    input: R,
    control: &'a dyn FactControl,
}
impl<R: Read> Reader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> Result<(), FactError> {
        self.control.checkpoint(1, buf.len() as u64)?;
        self.input.read_exact(buf)?;
        Ok(())
    }
    fn one(&mut self) -> Result<u8, FactError> {
        let mut buf = [0];
        self.read(&mut buf)?;
        Ok(buf[0])
    }
    fn boolean(&mut self) -> Result<bool, FactError> {
        match self.one()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(invalid("invalid completeness boolean")),
        }
    }
    fn int(&mut self) -> Result<i32, FactError> {
        let mut buf = [0; 4];
        self.read(&mut buf)?;
        Ok(i32::from_be_bytes(buf))
    }
    fn count(&mut self) -> Result<u32, FactError> {
        u32::try_from(self.int()?).map_err(|_| invalid("negative completeness count"))
    }
    fn text(&mut self) -> Result<Text, FactError> {
        let mut len = [0; 2];
        self.read(&mut len)?;
        let mut raw = vec![0; u16::from_be_bytes(len) as usize];
        self.read(&mut raw)?;
        let mut units = Vec::with_capacity(raw.len());
        let mut pos = 0;
        let cont = |b: &u8| b & 0xc0 == 0x80;
        while pos < raw.len() {
            let (unit, used) = match &raw[pos..] {
                [a @ 1..=0x7f, ..] => (u16::from(*a), 1),
                [0xc0, 0x80, ..] => (0, 2),
                [a @ 0xc2..=0xdf, b, ..] if cont(b) => {
                    ((u16::from(*a & 31) << 6) | u16::from(*b & 63), 2)
                }
                [a @ 0xe0..=0xef, b, c, ..] if cont(b) && cont(c) && (*a != 0xe0 || *b >= 0xa0) => {
                    (
                        (u16::from(*a & 15) << 12) | (u16::from(*b & 63) << 6) | u16::from(*c & 63),
                        3,
                    )
                }
                _ => return Err(invalid("invalid Java modified UTF-8 in completeness text")),
            };
            units.push(unit);
            pos += used;
        }
        Ok(Text {
            text: String::from_utf16(&units).ok(),
            raw,
        })
    }
    fn optional(&mut self) -> Result<Value, FactError> {
        if self.boolean()? {
            Ok(self.text()?.field())
        } else {
            Ok(Value::Null)
        }
    }
    fn options(&mut self, key: &str, out: &mut Output<'_>) -> Result<(), FactError> {
        let s = out.scope;
        for i in 0..self.count()? {
            let v = self.text()?;
            out.row(OPTION, format!("{key}/{i}"), || {
                [
                    ("scope", Value::RecordRef(fact_ref(s, NS, SCOPE, 0))),
                    ("option", Value::String(key.into())),
                    ("position", Value::U32(i)),
                    ("value", v.field()),
                ]
            })?;
        }
        Ok(())
    }
    fn code(&mut self, s: &str, k: &str, n: u32) -> Result<Value, FactError> {
        let i = u32::from(self.one()?);
        if i >= n {
            return Err(invalid(
                "completeness value references absent dictionary entry",
            ));
        }
        Ok(Value::RecordRef(fact_ref(s, NS, CODE, format!("{k}/{i}"))))
    }
    fn unique(&mut self, keys: &mut Keys<'_>, kind: u8) -> Result<Text, FactError> {
        let t = self.text()?;
        let mut key = Vec::with_capacity(1 + t.raw.len());
        key.push(kind);
        key.extend(&t.raw);
        keys.insert(&key)?;
        Ok(t)
    }
    fn scan(&mut self, nodes: &LegacyDomain, out: &mut Output<'_>) -> Result<(), FactError> {
        let s = out.scope;
        self.options("include_packages", out)?;
        self.options("exclude_packages", out)?;
        let libraries = self.boolean()?;
        self.options("library_filters", out)?;
        let platform = self.optional()?;
        self.options("dependency_artifacts", out)?;
        self.options("dependency_packages", out)?;
        let budget = self.int()?;
        self.options("dependency_roots", out)?;
        out.row(SCOPE, 0, || {
            [
                ("include_libraries", Value::Bool(libraries)),
                ("android_platform_sha256", platform),
                (
                    "dependency_reachable",
                    if budget == -1 {
                        Value::Null
                    } else {
                        Value::I32(budget)
                    },
                ),
            ]
        })?;
        let mut dictionaries = [0; 3];
        for (size, domain) in dictionaries.iter_mut().zip(["status", "role", "gap"]) {
            *size = self.count()?;
            for i in 0..*size {
                let name = self.text()?;
                out.row(CODE, format!("{domain}/{i}"), || {
                    [
                        ("domain", Value::String(domain.into())),
                        ("code", Value::U32(i)),
                        ("name", name.field()),
                    ]
                })?;
            }
        }
        let [statuses, roles, gaps] = dictionaries;
        let mut keys = Keys::new(0, out.control)?;
        for i in 0..self.count()? {
            let name = self.unique(&mut keys, 0)?;
            let role = self.code(s, "role", roles)?;
            let multi = self.boolean()?;
            out.row(ARTIFACT, i, || {
                [
                    ("scope", Value::RecordRef(fact_ref(s, NS, SCOPE, 0))),
                    ("name", name.field()),
                    ("role", role),
                    ("multi_release", Value::Bool(multi)),
                ]
            })?;
        }
        for i in 0..self.count()? {
            let name = self.unique(&mut keys, 1)?;
            let origin = self.optional()?;
            let status = self.code(s, "status", statuses)?;
            out.row(CLASS, i, || {
                [
                    ("scope", Value::RecordRef(fact_ref(s, NS, SCOPE, 0))),
                    ("name", name.field()),
                    ("origin", origin),
                    ("status", status),
                ]
            })?;
        }
        for i in 0..self.count()? {
            let name = self.unique(&mut keys, 2)?;
            let status = self.code(s, "status", statuses)?;
            let message = self.optional()?;
            out.row(METHOD, i, || {
                [
                    ("scope", Value::RecordRef(fact_ref(s, NS, SCOPE, 0))),
                    ("identity", name.field()),
                    ("status", status),
                    ("message", message),
                ]
            })?;
        }
        for i in 0..self.count()? {
            let name = self.unique(&mut keys, 3)?;
            out.row(DUP, i, || {
                [
                    ("scope", Value::RecordRef(fact_ref(s, NS, SCOPE, 0))),
                    ("name", name.field()),
                ]
            })?;
            for j in 0..self.count()? {
                let source = self.text()?;
                out.row(SOURCE, format!("{i}/{j}"), || {
                    [
                        ("duplicate", Value::RecordRef(fact_ref(s, NS, DUP, i))),
                        ("position", Value::U32(j)),
                        ("source", source.field()),
                    ]
                })?;
            }
        }
        for i in 0..self.count()? {
            let id = self.count()?;
            let mut key = [4u8; 5];
            key[1..].copy_from_slice(&id.to_be_bytes());
            keys.insert(&key)?;
            if nodes
                .checked_frame(id, out.control)?
                .is_none_or(|f| f[4] != crate::node::TAG_CALL_SITE_NODE)
            {
                return Err(invalid("completeness gap has no matching call-site node"));
            }
            let reason = self.code(s, "gap", gaps)?;
            out.row(GAP, i, || {
                [
                    ("scope", Value::RecordRef(fact_ref(s, NS, SCOPE, 0))),
                    ("call_site", node(s, id)),
                    ("reason", reason),
                ]
            })?;
        }
        Ok(())
    }
}
