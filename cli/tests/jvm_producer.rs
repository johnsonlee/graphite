//! Consumes the real SootUp build and ServiceLoader fixture from ProducerSchemaBuildTest.
use serde_json::Value;
use std::collections::BTreeSet;
use std::process::Command;

#[test]
fn native_selection_reads_unfamiliar_extension_and_overloaded_declaration_headers() {
    let Ok(input) = std::env::var("GRAPHITE_SOOTUP_FACT_FIXTURE") else {
        return;
    };
    let select = |namespace: &str, name: &str| {
        let result = Command::new(env!("CARGO_BIN_EXE_graphite"))
            .args([
                "facts",
                "select",
                &input,
                "--namespace",
                namespace,
                "--name",
                name,
                "--version",
                "1",
            ])
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
        let mut lines: Vec<Value> = String::from_utf8(result.stdout)
            .unwrap()
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .collect();
        let summary = lines.pop().unwrap();
        assert_eq!(summary["execution_complete"], true);
        assert_eq!(summary["records_emitted"], lines.len());
        (lines, summary)
    };
    let (unknown, summary) = select("fixture.framework", "VisibleClass");
    assert_eq!(unknown.len(), 1);
    assert_eq!(
        unknown[0]["record"]["roles"]["name"]["value"],
        "fixture.Observed"
    );
    assert_eq!(summary["coverage"][0]["coverage"]["kind"], "complete");
    let (contexts, _) = select("graphite.jvm", "ResolutionContext");
    assert_eq!(
        unknown[0]["record"]["roles"]["context"]["value"],
        contexts[0]["record"]["reference"]
    );
    let (classes, _) = select("graphite.jvm", "ClassDeclaration");
    assert_eq!(classes.len(), 1);
    assert_eq!(
        classes[0]["record"]["roles"]["descriptor"]["value"],
        "Lfixture/Observed;"
    );
    let (methods, _) = select("graphite.jvm", "MethodDeclaration");
    let signatures: BTreeSet<_> = methods
        .iter()
        .map(|row| {
            assert_eq!(
                row["record"]["roles"]["owner"]["value"],
                classes[0]["record"]["reference"]
            );
            row["record"]["roles"]["descriptor"]["value"]
                .as_str()
                .unwrap()
        })
        .collect();
    assert_eq!(
        signatures,
        BTreeSet::from(["(I)I", "(Ljava/lang/String;)I"])
    );
}
