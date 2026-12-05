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
            || bytes[..4] != crate::sidecar_wire::GCP_HEADER.to_be_bytes()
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
        object(
            generated::ModifiedUtf8 {
                text: self.text.map_or(Value::Null, Value::String),
                encoded: Value::Opaque(OpaqueValue {
                    grammar: GRAMMAR.into(),
                    text: super::super::hex(&self.raw),
                }),
            }
            .fields(),
        )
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
                generated::AnalysisScopeOption {
                    scope: Value::RecordRef(fact_ref(s, NS, SCOPE, 0)),
                    option: Value::String(key.into()),
                    position: Value::U32(i),
                    value: v.field(),
                }
                .fields()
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
    fn duplicate_name(
        &mut self,
        i: u32,
        keys: &mut Keys<'_>,
        out: &mut Output<'_>,
    ) -> Result<(), FactError> {
        let scope = out.scope;
        let name = self.unique(keys, 3)?;
        out.row(DUP, i, || {
            generated::DuplicateClass {
                scope: Value::RecordRef(fact_ref(scope, NS, SCOPE, 0)),
                name: name.field(),
            }
            .fields()
        })?;
        Ok(())
    }
    fn duplicate_sources(&mut self, i: u32, out: &mut Output<'_>) -> Result<(), FactError> {
        let scope = out.scope;
        for j in 0..self.count()? {
            let source = self.text()?;
            out.row(SOURCE, format!("{i}/{j}"), || {
                generated::DuplicateClassSource {
                    duplicate: Value::RecordRef(fact_ref(scope, NS, DUP, i)),
                    position: Value::U32(j),
                    source: source.field(),
                }
                .fields()
            })?;
        }
        Ok(())
    }
    fn gap_node(
        &mut self,
        keys: &mut Keys<'_>,
        nodes: &LegacyDomain,
        control: &dyn FactControl,
    ) -> Result<u32, FactError> {
        let id = self.count()?;
        let mut key = [4u8; 5];
        key[1..].copy_from_slice(&id.to_be_bytes());
        keys.insert(&key)?;
        if nodes
            .checked_frame(id, control)?
            .is_none_or(|f| f[4] != crate::node::TAG_CALL_SITE_NODE)
        {
            return Err(invalid("completeness gap has no matching call-site node"));
        }
        Ok(id)
    }
    fn scan(&mut self, nodes: &LegacyDomain, out: &mut Output<'_>) -> Result<(), FactError> {
        let s = out.scope;
        // BEGIN generated sidecar scope-read
        self.options("include_packages", out)?;
        self.options("exclude_packages", out)?;
        let libraries = self.boolean()?;
        self.options("library_filters", out)?;
        let platform = self.optional()?;
        self.options("dependency_artifacts", out)?;
        self.options("dependency_packages", out)?;
        let budget = self.int()?;
        self.options("dependency_roots", out)?;
        // END generated sidecar scope-read
        out.row(SCOPE, 0, || {
            generated::AnalysisScope {
                include_libraries: Value::Bool(libraries),
                android_platform_sha256: platform,
                dependency_reachable: if budget == -1 {
                    Value::Null
                } else {
                    Value::I32(budget)
                },
            }
            .fields()
        })?;
        let mut dictionaries = [0; 3];
        // BEGIN generated sidecar dictionary-order
        let domains = ["status", "role", "gap"];
        // END generated sidecar dictionary-order
        for (size, domain) in dictionaries.iter_mut().zip(domains) {
            *size = self.count()?;
            for i in 0..*size {
                let name = self.text()?;
                out.row(CODE, format!("{domain}/{i}"), || {
                    generated::AnalysisEvidenceCode {
                        domain: Value::String(domain.into()),
                        code: Value::U32(i),
                        name: name.field(),
                    }
                    .fields()
                })?;
            }
        }
        // BEGIN generated sidecar dictionary-bind
        let [statuses, roles, gaps] = dictionaries;
        // END generated sidecar dictionary-bind
        let mut keys = Keys::new(0, out.control)?;
        for i in 0..self.count()? {
            // BEGIN generated sidecar artifact-read
            let name = self.unique(&mut keys, 0)?;
            let role = self.code(s, "role", roles)?;
            let multi = self.boolean()?;
            // END generated sidecar artifact-read
            out.row(ARTIFACT, i, || {
                generated::ArtifactEvidence {
                    scope: Value::RecordRef(fact_ref(s, NS, SCOPE, 0)),
                    name: name.field(),
                    role,
                    multi_release: Value::Bool(multi),
                }
                .fields()
            })?;
        }
        for i in 0..self.count()? {
            // BEGIN generated sidecar class-read
            let name = self.unique(&mut keys, 1)?;
            let origin = self.optional()?;
            let status = self.code(s, "status", statuses)?;
            // END generated sidecar class-read
            out.row(CLASS, i, || {
                generated::ClassEvidence {
                    scope: Value::RecordRef(fact_ref(s, NS, SCOPE, 0)),
                    name: name.field(),
                    origin,
                    status,
                }
                .fields()
            })?;
        }
        for i in 0..self.count()? {
            // BEGIN generated sidecar method-read
            let name = self.unique(&mut keys, 2)?;
            let status = self.code(s, "status", statuses)?;
            let message = self.optional()?;
            // END generated sidecar method-read
            out.row(METHOD, i, || {
                generated::MethodEvidence {
                    scope: Value::RecordRef(fact_ref(s, NS, SCOPE, 0)),
                    identity: name.field(),
                    status,
                    message,
                }
                .fields()
            })?;
        }
        for i in 0..self.count()? {
            // BEGIN generated sidecar duplicate-read
            self.duplicate_name(i, &mut keys, out)?;
            self.duplicate_sources(i, out)?;
            // END generated sidecar duplicate-read
        }
        for i in 0..self.count()? {
            // BEGIN generated sidecar gap-read
            let id = self.gap_node(&mut keys, nodes, out.control)?;
            let reason = self.code(s, "gap", gaps)?;
            // END generated sidecar gap-read
            out.row(GAP, i, || {
                generated::CallSiteGap {
                    scope: Value::RecordRef(fact_ref(s, NS, SCOPE, 0)),
                    call_site: node(s, id),
                    reason,
                }
                .fields()
            })?;
        }
        Ok(())
    }
}
