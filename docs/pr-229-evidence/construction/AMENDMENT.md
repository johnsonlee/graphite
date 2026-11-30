Amendment, 2026-11-30T06:38Z, before any run of this protocol: the head's JMH jar is built from 649ab7f, the head
after Attempts 334 to 336. `git diff 2e68eda 649ab7f -- frontend ir` is empty (the three commits touch
backend/storage, backend/cypher and docs only), so the JVM construction fork measures the same code as at 2e68eda.
