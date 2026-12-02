package states.lib;

/** Reached by the application: read within the budget, and its own callee is the frontier. */
public final class Near {
    private Near() {}

    public static int read() {
        return Far.read();
    }
}
