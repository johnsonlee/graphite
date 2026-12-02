package states.app;

import java.util.function.Supplier;

/**
 * One call per completeness status the JVM frontend can record for real bytecode. The build in
 * `backend/bench/completeness-states-e2e.py` gives each callee the status its method name says.
 */
public final class States {
    private States() {}

    interface Shape {
        int area();
    }

    static native long now();

    static Supplier<String> many;

    /** ANALYZED: an application method with a body. */
    public static int analyzed() {
        return Small.read();
    }

    /** ABSTRACT: the declared callee is an interface method. */
    public static int abstractCallee(Shape shape) {
        return shape.area();
    }

    /** NATIVE. */
    public static long nativeCallee() {
        return now();
    }

    /** ANALYZED_WITHOUT_CONTROL_FLOW: more statements than the control-flow pass takes. */
    public static int withoutControlFlow() {
        return Big.run(1);
    }

    /** EXTERNAL: the JDK is never loaded. */
    public static int external(String text) {
        return text.length();
    }

    /** EXCLUDED_BY_SCOPE: an application class the build excludes. */
    public static int excluded() {
        return states.dropped.Dropped.read();
    }

    /** UNKNOWN_MEMBER: the class is analysed, the method it was compiled against is gone. */
    public static int unknownMember() {
        return Gone.vanished();
    }

    /** RESOLUTION_FAILED: the callee's bytecode cannot be converted. */
    public static int resolutionFailed() {
        return Broken.run(3);
    }

    /** NO_BODY: neither abstract nor native, and the class file holds no code for it. */
    public static int noBody() {
        return Hollow.stub();
    }

    /** Library classes within the reachable budget are ANALYZED; the frontier past it is NOT_EXPANDED. */
    public static int reached() {
        return states.lib.Near.read();
    }

    /** DISPATCH_UNRESOLVED: nothing known reaches the receiver. */
    public static String unresolved(Supplier<String> supplier) {
        return supplier.get();
    }

    /** DISPATCH_PARTIAL: a lambda and a value from outside the scope both reach the receiver. */
    public static String partial(boolean own, Supplier<String> other) {
        Supplier<String> chosen = own ? () -> "own" : other;
        return chosen.get();
    }
}
