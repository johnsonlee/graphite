// Generated from backend/storage/schema/graph-files.txt by schema/generate_legacy_nodes.py.
pub const REQUIRED_FILES: [&str; 9] = [
    "forward.graph",
    "forward.offsets",
    "forward.properties",
    "graph.labels",
    "graph.metadata",
    "graph.nodedata",
    "graph.nodeoffsets",
    "graph.strings",
    "graph.typeindex",
];

pub(crate) const FACT_BASE_COMPONENTS: &[(&str, bool)] = &[
    ("forward.graph", true),
    ("forward.properties", true),
    ("graph.branchdefs", false),
    ("graph.callsite-ordinals", false),
    ("graph.comparisons", false),
    ("graph.completeness", false),
    ("graph.labels", true),
    ("graph.metadata", true),
    ("graph.nodedata", true),
    ("graph.nodeoffsets", false),
    ("graph.resources", false),
    ("graph.strings", true),
    ("graph.types", false),
];
