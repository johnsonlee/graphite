// Generated from schema/legacy-sidecars.json by schema/generate_legacy_nodes.py.
use super::Value;

pub(super) struct StoredComponent {
    pub attached: Value,
    pub name: Value,
    pub present: Value,
}
#[rustfmt::skip]
impl StoredComponent {
    pub fn fields(self) -> [(&'static str, Value); 3] {
        [
            ("attached", self.attached),
            ("name", self.name),
            ("present", self.present),
        ]
    }
}

pub(super) struct ResourceFile {
    pub byte_length: Value,
    pub path: Value,
    pub sha256: Value,
    pub source: Value,
}
#[rustfmt::skip]
impl ResourceFile {
    pub fn fields(self) -> [(&'static str, Value); 4] {
        [
            ("byte_length", self.byte_length),
            ("path", self.path),
            ("sha256", self.sha256),
            ("source", self.source),
        ]
    }
}

pub(super) struct ResourceContentChunk {
    pub bytes: Value,
    pub file: Value,
    pub ordinal: Value,
}
#[rustfmt::skip]
impl ResourceContentChunk {
    pub fn fields(self) -> [(&'static str, Value); 3] {
        [
            ("bytes", self.bytes),
            ("file", self.file),
            ("ordinal", self.ordinal),
        ]
    }
}

pub(super) struct BranchSide {
    pub branch_scope: Value,
    pub true_side: Value,
}
#[rustfmt::skip]
impl BranchSide {
    pub fn fields(self) -> [(&'static str, Value); 2] {
        [
            ("branch_scope", self.branch_scope),
            ("true_side", self.true_side),
        ]
    }
}

pub(super) struct BranchWrite {
    pub constant: Value,
    pub group: Value,
    pub local: Value,
    pub position: Value,
    pub statement_ordinal: Value,
}
#[rustfmt::skip]
impl BranchWrite {
    pub fn fields(self) -> [(&'static str, Value); 5] {
        [
            ("constant", self.constant),
            ("group", self.group),
            ("local", self.local),
            ("position", self.position),
            ("statement_ordinal", self.statement_ordinal),
        ]
    }
}

pub(super) struct LocalWriteGroup {
    pub local: Value,
}
#[rustfmt::skip]
impl LocalWriteGroup {
    pub fn fields(self) -> [(&'static str, Value); 1] {
        [
            ("local", self.local),
        ]
    }
}

pub(super) struct DeclaredType {
    pub arguments: Value,
    pub component: Value,
    pub kind: Value,
    pub name: Value,
    pub owner: Value,
    pub scope: Value,
    pub variance: Value,
}
#[rustfmt::skip]
impl DeclaredType {
    pub fn fields(self) -> [(&'static str, Value); 7] {
        [
            ("arguments", self.arguments),
            ("component", self.component),
            ("kind", self.kind),
            ("name", self.name),
            ("owner", self.owner),
            ("scope", self.scope),
            ("variance", self.variance),
        ]
    }
}

pub(super) struct ErasedMethodSignature {
    pub parameters: Value,
    pub returns: Value,
}
#[rustfmt::skip]
impl ErasedMethodSignature {
    pub fn fields(self) -> [(&'static str, Value); 2] {
        [
            ("parameters", self.parameters),
            ("returns", self.returns),
        ]
    }
}

pub(super) struct DeclaredField {
    pub declared_type: Value,
    pub descriptor: Value,
    pub erased_type: Value,
    pub name: Value,
    pub owner: Value,
}
#[rustfmt::skip]
impl DeclaredField {
    pub fn fields(self) -> [(&'static str, Value); 5] {
        [
            ("declared_type", self.declared_type),
            ("descriptor", self.descriptor),
            ("erased_type", self.erased_type),
            ("name", self.name),
            ("owner", self.owner),
        ]
    }
}

pub(super) struct DeclaredMethod {
    pub descriptor: Value,
    pub erased_signature: Value,
    pub name: Value,
    pub owner: Value,
    pub parameters: Value,
    pub returns: Value,
}
#[rustfmt::skip]
impl DeclaredMethod {
    pub fn fields(self) -> [(&'static str, Value); 6] {
        [
            ("descriptor", self.descriptor),
            ("erased_signature", self.erased_signature),
            ("name", self.name),
            ("owner", self.owner),
            ("parameters", self.parameters),
            ("returns", self.returns),
        ]
    }
}

pub(super) struct DeclaredClass {
    pub interfaces: Value,
    pub name: Value,
    pub superclass: Value,
}
#[rustfmt::skip]
impl DeclaredClass {
    pub fn fields(self) -> [(&'static str, Value); 3] {
        [
            ("interfaces", self.interfaces),
            ("name", self.name),
            ("superclass", self.superclass),
        ]
    }
}

pub(super) struct MethodTypeParameter {
    pub bounds: Value,
    pub declaration: Value,
    pub name: Value,
    pub position: Value,
    pub scope: Value,
}
#[rustfmt::skip]
impl MethodTypeParameter {
    pub fn fields(self) -> [(&'static str, Value); 5] {
        [
            ("bounds", self.bounds),
            ("declaration", self.declaration),
            ("name", self.name),
            ("position", self.position),
            ("scope", self.scope),
        ]
    }
}

pub(super) struct ClassTypeParameter {
    pub bounds: Value,
    pub declaration: Value,
    pub name: Value,
    pub position: Value,
    pub scope: Value,
}
#[rustfmt::skip]
impl ClassTypeParameter {
    pub fn fields(self) -> [(&'static str, Value); 5] {
        [
            ("bounds", self.bounds),
            ("declaration", self.declaration),
            ("name", self.name),
            ("position", self.position),
            ("scope", self.scope),
        ]
    }
}

pub(super) struct AnalysisScope {
    pub android_platform_sha256: Value,
    pub dependency_reachable: Value,
    pub include_libraries: Value,
}
#[rustfmt::skip]
impl AnalysisScope {
    pub fn fields(self) -> [(&'static str, Value); 3] {
        [
            ("android_platform_sha256", self.android_platform_sha256),
            ("dependency_reachable", self.dependency_reachable),
            ("include_libraries", self.include_libraries),
        ]
    }
}

pub(super) struct AnalysisScopeOption {
    pub option: Value,
    pub position: Value,
    pub scope: Value,
    pub value: Value,
}
#[rustfmt::skip]
impl AnalysisScopeOption {
    pub fn fields(self) -> [(&'static str, Value); 4] {
        [
            ("option", self.option),
            ("position", self.position),
            ("scope", self.scope),
            ("value", self.value),
        ]
    }
}

pub(super) struct AnalysisEvidenceCode {
    pub code: Value,
    pub domain: Value,
    pub name: Value,
}
#[rustfmt::skip]
impl AnalysisEvidenceCode {
    pub fn fields(self) -> [(&'static str, Value); 3] {
        [
            ("code", self.code),
            ("domain", self.domain),
            ("name", self.name),
        ]
    }
}

pub(super) struct ArtifactEvidence {
    pub multi_release: Value,
    pub name: Value,
    pub role: Value,
    pub scope: Value,
}
#[rustfmt::skip]
impl ArtifactEvidence {
    pub fn fields(self) -> [(&'static str, Value); 4] {
        [
            ("multi_release", self.multi_release),
            ("name", self.name),
            ("role", self.role),
            ("scope", self.scope),
        ]
    }
}

pub(super) struct ClassEvidence {
    pub name: Value,
    pub origin: Value,
    pub scope: Value,
    pub status: Value,
}
#[rustfmt::skip]
impl ClassEvidence {
    pub fn fields(self) -> [(&'static str, Value); 4] {
        [
            ("name", self.name),
            ("origin", self.origin),
            ("scope", self.scope),
            ("status", self.status),
        ]
    }
}

pub(super) struct MethodEvidence {
    pub identity: Value,
    pub message: Value,
    pub scope: Value,
    pub status: Value,
}
#[rustfmt::skip]
impl MethodEvidence {
    pub fn fields(self) -> [(&'static str, Value); 4] {
        [
            ("identity", self.identity),
            ("message", self.message),
            ("scope", self.scope),
            ("status", self.status),
        ]
    }
}

pub(super) struct DuplicateClass {
    pub name: Value,
    pub scope: Value,
}
#[rustfmt::skip]
impl DuplicateClass {
    pub fn fields(self) -> [(&'static str, Value); 2] {
        [
            ("name", self.name),
            ("scope", self.scope),
        ]
    }
}

pub(super) struct DuplicateClassSource {
    pub duplicate: Value,
    pub position: Value,
    pub source: Value,
}
#[rustfmt::skip]
impl DuplicateClassSource {
    pub fn fields(self) -> [(&'static str, Value); 3] {
        [
            ("duplicate", self.duplicate),
            ("position", self.position),
            ("source", self.source),
        ]
    }
}

pub(super) struct CallSiteGap {
    pub call_site: Value,
    pub reason: Value,
    pub scope: Value,
}
#[rustfmt::skip]
impl CallSiteGap {
    pub fn fields(self) -> [(&'static str, Value); 3] {
        [
            ("call_site", self.call_site),
            ("reason", self.reason),
            ("scope", self.scope),
        ]
    }
}

pub(super) struct GtyScope {
    pub class: Value,
    pub method: Value,
    pub tag: Value,
    pub text: Value,
}
#[rustfmt::skip]
impl GtyScope {
    pub fn fields(self) -> [(&'static str, Value); 4] {
        [
            ("class", self.class),
            ("method", self.method),
            ("tag", self.tag),
            ("text", self.text),
        ]
    }
}

pub(super) struct ModifiedUtf8 {
    pub encoded: Value,
    pub text: Value,
}
#[rustfmt::skip]
impl ModifiedUtf8 {
    pub fn fields(self) -> [(&'static str, Value); 2] {
        [
            ("encoded", self.encoded),
            ("text", self.text),
        ]
    }
}

#[rustfmt::skip]
pub(super) fn is_resources(name: &str) -> bool {
    matches!(name, "ResourceFile" | "ResourceContentChunk")
}

#[rustfmt::skip]
pub(super) fn is_branches(name: &str) -> bool {
    matches!(name, "BranchSide" | "BranchSideWrite" | "LocalWriteGroup" | "LocalWrite")
}

#[rustfmt::skip]
pub(super) fn is_types(name: &str) -> bool {
    matches!(name, "DeclaredType" | "ErasedMethodSignature" | "DeclaredField" | "DeclaredMethod" | "DeclaredClass" | "MethodTypeParameter" | "ClassTypeParameter")
}

#[rustfmt::skip]
pub(super) fn is_completeness(name: &str) -> bool {
    matches!(name, "AnalysisScope" | "AnalysisScopeOption" | "AnalysisEvidenceCode" | "ArtifactEvidence" | "ClassEvidence" | "MethodEvidence" | "DuplicateClass" | "DuplicateClassSource" | "CallSiteGap")
}
